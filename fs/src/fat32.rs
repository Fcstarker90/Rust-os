//! FAT32 volume: BPB parsing, cluster chains (loop-safe), 8.3
//! directory traversal, file read, and root-level file creation (M8).
//!
//! Corruption discipline: cluster chains are walked with a hard step
//! bound (`total_clusters`), out-of-range links and cycles are
//! `STATUS_INVALID_IMAGE_FORMAT` — a corrupt FAT can never spin the
//! kernel. All LBA arithmetic is checked against device capacity.
//! LFN entries are skipped (8.3 names only, S11).

use crate::blockdev::BlockDevice;
use ntabi::{KernelResult, NtStatus};

const FAT_EOC: u32 = 0x0FFF_FFF8;
const FAT_MASK: u32 = 0x0FFF_FFFF;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_LFN: u8 = 0x0F;

fn err() -> NtStatus {
    NtStatus::INVALID_IMAGE_FORMAT
}

/// File/dir metadata returned by `stat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub size: u32,
    pub is_dir: bool,
    pub first_cluster: u32,
}

/// Parsed FAT32 geometry + mounted device handle (by value: the
/// volume borrows the device for each operation via `dev` params so
/// callers keep ownership; geometry is copied out at mount).
#[derive(Clone, Copy, Debug)]
pub struct Fat32Volume {
    pub bytes_per_sector: u32,
    pub sectors_per_cluster: u32,
    pub reserved_sectors: u32,
    pub num_fats: u32,
    pub fat_size_sectors: u32,
    pub total_sectors: u32,
    pub root_cluster: u32,
    pub partition_lba: u64,
}

impl Fat32Volume {
    fn fat_start(&self) -> u64 {
        self.partition_lba + self.reserved_sectors as u64
    }
    fn data_start(&self) -> u64 {
        self.fat_start() + self.num_fats as u64 * self.fat_size_sectors as u64
    }
    fn total_clusters(&self) -> u32 {
        let data_sectors = self
            .total_sectors
            .saturating_sub(self.reserved_sectors + self.num_fats * self.fat_size_sectors);
        data_sectors / self.sectors_per_cluster.max(1)
    }
    fn cluster_lba(&self, cluster: u32) -> KernelResult<u64> {
        if cluster < 2 || cluster >= self.total_clusters() + 2 {
            return Err(err());
        }
        Ok(self.data_start() + (cluster - 2) as u64 * self.sectors_per_cluster as u64)
    }
    fn cluster_bytes(&self) -> u64 {
        self.bytes_per_sector as u64 * self.sectors_per_cluster as u64
    }
}

/// Mount a FAT32 volume whose boot sector is at `partition_lba`.
pub fn mount(dev: &mut dyn BlockDevice, partition_lba: u64) -> KernelResult<Fat32Volume> {
    let bps = dev.sector_size();
    if bps < 512 || !bps.is_power_of_two() {
        return Err(err());
    }
    let mut boot = [0u8; 512];
    // BPB lives in the first sector; larger sectors just read more.
    let mut first = [0u8; 4096];
    let n = (bps as usize).min(first.len());
    dev.read_sectors(partition_lba, &mut first[..n])?;
    boot.copy_from_slice(&first[..bps.min(512) as usize]);
    let b = &boot;
    let bytes_per_sector = u16::from_le_bytes(b[11..13].try_into().unwrap()) as u32;
    let sectors_per_cluster = b[13] as u32;
    let reserved = u16::from_le_bytes(b[14..16].try_into().unwrap()) as u32;
    let num_fats = b[16] as u32;
    let root_entries = u16::from_le_bytes(b[17..19].try_into().unwrap());
    let total16 = u16::from_le_bytes(b[19..21].try_into().unwrap()) as u32;
    let fat16 = u16::from_le_bytes(b[22..24].try_into().unwrap()) as u32;
    let total32 = u32::from_le_bytes(b[32..36].try_into().unwrap());
    let fat32_size = u32::from_le_bytes(b[36..40].try_into().unwrap());
    let root_cluster = u32::from_le_bytes(b[44..48].try_into().unwrap());
    let total = if total32 != 0 { total32 } else { total16 };
    if bytes_per_sector != bps
        || !sectors_per_cluster.is_power_of_two()
        || reserved == 0
        || num_fats == 0
        || root_entries != 0
        || fat16 != 0
        || fat32_size == 0
        || total == 0
        || root_cluster < 2
    {
        return Err(err());
    }
    let vol = Fat32Volume {
        bytes_per_sector,
        sectors_per_cluster,
        reserved_sectors: reserved,
        num_fats,
        fat_size_sectors: fat32_size,
        total_sectors: total,
        root_cluster,
        partition_lba,
    };
    if vol.total_clusters() < 1 {
        return Err(err());
    }
    // Data area must fit on the device (partition-relative).
    crate::blockdev::validate_sector_range(vol.data_start(), 1, dev.sector_count())
        .map_err(|_| err())?;
    Ok(vol)
}

/// Read one FAT entry reusing a single-sector FAT cache (`cached_sec`).
fn fat_entry_cached(
    vol: &Fat32Volume,
    dev: &mut dyn BlockDevice,
    cluster: u32,
    cached_sec: &mut u64,
    fat_buf: &mut [u8; 512],
) -> KernelResult<u32> {
    let offset = cluster as u64 * 4;
    let sector = vol.fat_start() + offset / vol.bytes_per_sector as u64;
    let within = (offset % vol.bytes_per_sector as u64) as usize;
    let n = (vol.bytes_per_sector as usize).min(fat_buf.len());
    if *cached_sec != sector {
        dev.read_sectors(sector, &mut fat_buf[..n])?;
        *cached_sec = sector;
    }
    let v = u32::from_le_bytes(fat_buf[within..within + 4].try_into().unwrap());
    Ok(v & FAT_MASK)
}

/// Cached cluster cursor for sequential `read_file_at_hint` calls.
/// Callers must invalidate on any write, create, delete, or handle close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHint {
    pub first_cluster: u32,
    pub size: u32,
    pub cur_cluster: u32,
    pub cur_cluster_idx: u32,
}

fn write_fat_entry(
    vol: &Fat32Volume,
    dev: &mut dyn BlockDevice,
    cluster: u32,
    value: u32,
) -> KernelResult<()> {
    // Update every FAT copy (v1: all copies kept in sync).
    let offset = cluster as u64 * 4;
    let within_sector = (offset % vol.bytes_per_sector as u64) as usize;
    for fat in 0..vol.num_fats {
        let sector = vol.fat_start()
            + fat as u64 * vol.fat_size_sectors as u64
            + offset / vol.bytes_per_sector as u64;
        let mut buf = [0u8; 512];
        let n = (vol.bytes_per_sector as usize).min(buf.len());
        dev.read_sectors(sector, &mut buf[..n])?;
        buf[within_sector..within_sector + 4].copy_from_slice(&(value & FAT_MASK).to_le_bytes());
        dev.write_sectors(sector, &buf[..n])?;
    }
    Ok(())
}

/// Walk a cluster chain with loop/corruption protection, invoking
/// `f(cluster, dev)` per cluster (dev passed in, not captured, to
/// satisfy the borrow checker). Err on cycle, bad link, or overrun.
fn walk_chain<F: FnMut(u32, &mut dyn BlockDevice) -> KernelResult<()>>(
    vol: &Fat32Volume,
    dev: &mut dyn BlockDevice,
    start: u32,
    mut f: F,
) -> KernelResult<()> {
    if start < 2 {
        return Err(err());
    }
    let mut cluster = start;
    let mut steps: u32 = 0;
    let mut cached_sec = u64::MAX;
    let mut fat_buf = [0u8; 512];
    loop {
        if cluster < 2 || cluster >= vol.total_clusters() + 2 {
            return Err(err());
        }
        f(cluster, dev)?;
        steps += 1;
        if steps > vol.total_clusters() {
            return Err(err()); // cycle: more steps than clusters exist
        }
        let next = fat_entry_cached(vol, dev, cluster, &mut cached_sec, &mut fat_buf)?;
        if next >= FAT_EOC {
            return Ok(());
        }
        if next < 2 {
            return Err(err()); // free/bad link mid-chain
        }
        cluster = next;
    }
}

/// One listed root entry (display name + size + raw DOS
/// date/time words for a "modified" column; see
/// [`dos_date_parts`]/[`dos_time_parts`]/[`format_dos_datetime`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootEntry {
    pub name: [u8; 13],
    pub name_len: usize,
    pub size: u32,
    pub is_dir: bool,
    /// Raw FAT date word (dir-entry bytes 24..26, little-endian).
    pub dos_date: u16,
    /// Raw FAT time word (dir-entry bytes 22..24, little-endian).
    pub dos_time: u16,
}

/// One directory entry decoded.
#[derive(Clone, Copy, Debug)]
struct DirEntryRaw {
    name: [u8; 11],
    attr: u8,
    first_cluster: u32,
    size: u32,
    dos_date: u16,
    dos_time: u16,
}

/// Unpack a raw FAT date word into `(year, month, day)`:
/// bits 15..9 year-1980 (so the returned year is 1980..=2107),
/// bits 8..5 month, bits 4..0 day. No validation: out-of-range
/// fields (e.g. month/day 0) are returned as-is.
/// Pack calendar parts into `(dos_date, dos_time)` words (DOS
/// 1980 epoch; fields clamped to their bit widths, seconds /2).
pub const fn dos_datetime_from_parts(
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> (u16, u16) {
    const fn clamp(v: u16, max: u16) -> u16 {
        if v > max {
            max
        } else {
            v
        }
    }
    let y = if year >= 1980 {
        clamp(year - 1980, 127)
    } else {
        0
    };
    let date = (y << 9) | (clamp(month, 15) << 5) | clamp(day, 31);
    let time = (clamp(hour, 31) << 11) | (clamp(minute, 63) << 5) | (clamp(second, 59) / 2);
    (date, time)
}

pub const fn dos_date_parts(d: u16) -> (u16, u16, u16) {
    let year = ((d >> 9) & 0x7F) + 1980;
    let month = (d >> 5) & 0x0F;
    let day = d & 0x1F;
    (year, month, day)
}

/// Unpack a raw FAT time word into `(hour, minute, second)`:
/// bits 15..11 hour, bits 10..5 minute, bits 4..0 second/2
/// (so the returned second is even, 0..=62). No validation of
/// out-of-range fields.
pub const fn dos_time_parts(t: u16) -> (u16, u16, u16) {
    let hour = (t >> 11) & 0x1F;
    let minute = (t >> 5) & 0x3F;
    let second = (t & 0x1F) * 2;
    (hour, minute, second)
}

/// Format a raw DOS date/time pair as `YYYY-MM-DD HH:MM`
/// (zero-padded, 16 bytes) into `out`, truncated safely to
/// `out.len()`; returns the number of bytes written
/// (`<= out.len()`, 0 for an empty buffer) and never panics.
/// Invalid field values (month/day/hour/minute 0 or above the
/// calendar range) are formatted as-is from the unpacked numbers
/// — e.g. a zero date/time pair formats as `1980-00-00 00:00` —
/// because the stored words always fit the field widths above.
pub fn format_dos_datetime(date: u16, time: u16, out: &mut [u8]) -> usize {
    let (year, month, day) = dos_date_parts(date);
    let (hour, minute, _second) = dos_time_parts(time);
    let mut tmp = [0u8; 16];
    tmp[0] = b'0' + ((year / 1000) % 10) as u8;
    tmp[1] = b'0' + ((year / 100) % 10) as u8;
    tmp[2] = b'0' + ((year / 10) % 10) as u8;
    tmp[3] = b'0' + (year % 10) as u8;
    tmp[4] = b'-';
    tmp[5] = b'0' + ((month / 10) % 10) as u8;
    tmp[6] = b'0' + (month % 10) as u8;
    tmp[7] = b'-';
    tmp[8] = b'0' + ((day / 10) % 10) as u8;
    tmp[9] = b'0' + (day % 10) as u8;
    tmp[10] = b' ';
    tmp[11] = b'0' + ((hour / 10) % 10) as u8;
    tmp[12] = b'0' + (hour % 10) as u8;
    tmp[13] = b':';
    tmp[14] = b'0' + ((minute / 10) % 10) as u8;
    tmp[15] = b'0' + (minute % 10) as u8;
    let n = core::cmp::min(out.len(), tmp.len());
    out[..n].copy_from_slice(&tmp[..n]);
    n
}

fn decode_name(raw: &[u8; 11], out: &mut [u8; 13]) -> usize {
    // 8.3 → "NAMEEXT" display form (trim space padding).
    let mut n = 0usize;
    let mut i = 0;
    while i < 8 && raw[i] != b' ' {
        out[n] = raw[i];
        n += 1;
        i += 1;
    }
    let mut j = 8;
    let mut ext_any = false;
    while j < 11 && raw[j] != b' ' {
        ext_any = true;
        j += 1;
    }
    if ext_any {
        out[n] = b'.';
        n += 1;
        let mut k = 8;
        while k < 11 && raw[k] != b' ' {
            out[n] = raw[k];
            n += 1;
            k += 1;
        }
    }
    n
}

fn encode_name_83(display: &str, out: &mut [u8; 11]) -> KernelResult<()> {
    for b in out.iter_mut() {
        *b = b' ';
    }
    let (base, ext) = match display.split_once('.') {
        Some((b, e)) => (b, e),
        None => (display, ""),
    };
    if base.is_empty() || base.len() > 8 || ext.len() > 3 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    for (i, &c) in base.as_bytes().iter().enumerate() {
        if !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'~' || c == b'$') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        out[i] = c.to_ascii_uppercase();
    }
    for (i, &c) in ext.as_bytes().iter().enumerate() {
        if !(c.is_ascii_alphanumeric() || c == b'_' || c == b'-' || c == b'~' || c == b'$') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        out[8 + i] = c.to_ascii_uppercase();
    }
    Ok(())
}

impl Fat32Volume {
    /// Iterate a directory cluster chain, calling `f` per live entry.
    fn for_each_entry<F: FnMut(&DirEntryRaw) -> KernelResult<bool>>(
        &self,
        dev: &mut dyn BlockDevice,
        start_cluster: u32,
        mut f: F,
    ) -> KernelResult<()> {
        let mut stop = false;
        let mut sector_buf = [0u8; 512];
        walk_chain(self, dev, start_cluster, |cluster, dev| {
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                if stop {
                    break;
                }
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for e in 0..(n / 32) {
                    let raw = &sector_buf[e * 32..e * 32 + 32];
                    match raw[0] {
                        0x00 => {
                            stop = true;
                            break;
                        }
                        0xE5 => continue,
                        _ => {}
                    }
                    let attr = raw[11];
                    if attr == ATTR_LFN || attr & ATTR_VOLUME_ID != 0 {
                        continue;
                    }
                    let mut name = [0u8; 11];
                    name.copy_from_slice(&raw[0..11]);
                    let entry = DirEntryRaw {
                        name,
                        attr,
                        first_cluster: ((u16::from_le_bytes(raw[20..22].try_into().unwrap())
                            as u32)
                            << 16)
                            | u16::from_le_bytes(raw[26..28].try_into().unwrap()) as u32,
                        size: u32::from_le_bytes(raw[28..32].try_into().unwrap()),
                        dos_time: u16::from_le_bytes(raw[22..24].try_into().unwrap()),
                        dos_date: u16::from_le_bytes(raw[24..26].try_into().unwrap()),
                    };
                    if !f(&entry)? {
                        stop = true;
                        break;
                    }
                }
            }
            Ok(())
        })
    }

    fn find_in_dir(
        &self,
        dev: &mut dyn BlockDevice,
        dir_cluster: u32,
        display_name: &str,
    ) -> KernelResult<Option<DirEntryRaw>> {
        let mut found = None;
        self.for_each_entry(dev, dir_cluster, |entry| {
            let mut buf = [0u8; 13];
            let len = decode_name(&entry.name, &mut buf);
            if &buf[..len] == display_name.as_bytes() {
                found = Some(*entry);
                return Ok(false);
            }
            Ok(true)
        })?;
        Ok(found)
    }

    /// Resolve a `/`-separated relative path from the root.
    fn resolve(&self, dev: &mut dyn BlockDevice, path: &str) -> KernelResult<DirEntryRaw> {
        let mut dir_cluster = self.root_cluster;
        let mut last: Option<DirEntryRaw> = None;
        for component in path.split('/').filter(|c| !c.is_empty() && *c != ".") {
            let entry = self
                .find_in_dir(dev, dir_cluster, component)?
                .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
            let is_dir = entry.attr & ATTR_DIRECTORY != 0;
            last = Some(entry);
            if is_dir {
                dir_cluster = entry.first_cluster;
                if entry.first_cluster < 2 {
                    return Err(err());
                }
            }
        }
        last.ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)
    }

    /// Collect up to `out.len()` live entries of one directory
    /// cluster chain (shared by root/dir listings). LFN/volume/
    /// deleted entries are skipped by the walker; overflow entries
    /// are dropped (bounded snapshot, never unbounded).
    fn collect_entries(
        &self,
        dev: &mut dyn BlockDevice,
        cluster: u32,
        out: &mut [RootEntry],
    ) -> KernelResult<usize> {
        let mut count = 0usize;
        self.for_each_entry(dev, cluster, |entry| {
            // Skip "." / ".." navigation entries (never listed).
            if &entry.name[..1] == b"." {
                let is_dotdot = &entry.name[1..2] == b".";
                let rest_blank = entry.name[if is_dotdot { 2 } else { 1 }..]
                    .iter()
                    .all(|&b| b == b' ');
                if rest_blank {
                    return Ok(true);
                }
            }
            if count < out.len() {
                let mut name = [0u8; 13];
                let name_len = decode_name(&entry.name, &mut name);
                out[count] = RootEntry {
                    name,
                    name_len,
                    size: entry.size,
                    is_dir: entry.attr & ATTR_DIRECTORY != 0,
                    dos_date: entry.dos_date,
                    dos_time: entry.dos_time,
                };
                count += 1;
            }
            Ok(true)
        })?;
        Ok(count)
    }

    /// List root-directory entries (Files window, M15+desktop):
    /// up to 16 (name, size, is_dir, dos_date, dos_time);
    /// LFN/volume/deleted skipped by the shared entry walker.
    pub fn list_root(&self, dev: &mut dyn BlockDevice) -> KernelResult<([RootEntry; 16], usize)> {
        let mut out = [RootEntry {
            name: [0; 13],
            name_len: 0,
            size: 0,
            is_dir: false,
            dos_date: 0,
            dos_time: 0,
        }; 16];
        let n = self.collect_entries(dev, self.root_cluster, &mut out)?;
        Ok((out, n))
    }

    /// List a directory by path (File Explorer): `""`/`"/"`/`"\\"`
    /// select the root; any other path must resolve to a directory
    /// (`STATUS_INVALID_PARAMETER` for files, name-not-found for
    /// missing components — never a panic on bad input). Up to 32
    /// entries (name, size, is_dir, dos_date, dos_time); overflow
    /// dropped.
    pub fn list_dir(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
    ) -> KernelResult<([RootEntry; 32], usize)> {
        let cluster = if path.is_empty() || path == "/" || path == "\\" {
            self.root_cluster
        } else {
            let e = self.resolve(dev, path)?;
            if e.attr & ATTR_DIRECTORY == 0 {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            e.first_cluster
        };
        let mut out = [RootEntry {
            name: [0; 13],
            name_len: 0,
            size: 0,
            is_dir: false,
            dos_date: 0,
            dos_time: 0,
        }; 32];
        let n = self.collect_entries(dev, cluster, &mut out)?;
        Ok((out, n))
    }

    /// Delete a root-level file by display name (8.3): the entry is
    /// marked deleted (0xE5) via the shared walker bookkeeping;
    /// clusters are leaked in v1 like truncate-replace (S11b).
    /// Missing files → `OBJECT_NAME_NOT_FOUND`; directories and
    /// path separators → `INVALID_PARAMETER`. Never panics.
    pub fn delete_root_file(
        &self,
        dev: &mut dyn BlockDevice,
        display_name: &str,
    ) -> KernelResult<()> {
        if display_name.contains('/') || display_name.contains('\\') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let mut raw_name = [0u8; 11];
        encode_name_83(display_name, &mut raw_name)?;
        let entry = self
            .find_in_dir(dev, self.root_cluster, display_name)?
            .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
        if entry.attr & ATTR_DIRECTORY != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.mark_deleted(dev, self.root_cluster, &raw_name)
    }

    /// Delete a file by `/`-separated path (any directory): parent
    /// resolved, entry marked deleted (clusters leaked in v1 like
    /// the root helper). Directories → `INVALID_PARAMETER`.
    pub fn delete_file(&self, dev: &mut dyn BlockDevice, path: &str) -> KernelResult<()> {
        let (parent, file) = match path.rfind('/') {
            Some(i) => (&path[..i], &path[i + 1..]),
            None => ("", path),
        };
        if file.is_empty() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let parent_cluster = if parent.is_empty() {
            self.root_cluster
        } else {
            let e = self.resolve(dev, parent)?;
            if e.attr & ATTR_DIRECTORY == 0 {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            e.first_cluster
        };
        let mut raw_name = [0u8; 11];
        encode_name_83(file, &mut raw_name)?;
        let entry = self
            .find_in_dir(dev, parent_cluster, file)?
            .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
        if entry.attr & ATTR_DIRECTORY != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.mark_deleted(dev, parent_cluster, &raw_name)
    }

    /// Rename a file within its parent directory (`FileRenameInformation`).
    pub fn rename_file(
        &self,
        dev: &mut dyn BlockDevice,
        old_path: &str,
        new_name: &str,
    ) -> KernelResult<()> {
        let (parent, old_file) = match old_path.rfind('/') {
            Some(i) => (&old_path[..i], &old_path[i + 1..]),
            None => ("", old_path),
        };
        let new_file = match new_name.rfind('/') {
            Some(i) => &new_name[i + 1..],
            None => new_name,
        };
        if old_file.is_empty() || new_file.is_empty() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let parent_cluster = if parent.is_empty() {
            self.root_cluster
        } else {
            let e = self.resolve(dev, parent)?;
            if e.attr & ATTR_DIRECTORY == 0 {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            e.first_cluster
        };
        let mut old_raw = [0u8; 11];
        let mut new_raw = [0u8; 11];
        encode_name_83(old_file, &mut old_raw)?;
        encode_name_83(new_file, &mut new_raw)?;
        if self.find_in_dir(dev, parent_cluster, new_file)?.is_some() {
            return Err(NtStatus::OBJECT_NAME_COLLISION);
        }
        let mut sector = [0u8; 512];
        let mut renamed = false;
        walk_chain(self, dev, parent_cluster, |cluster, dev| {
            if renamed {
                return Ok(());
            }
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let n = (self.bytes_per_sector as usize).min(sector.len());
                dev.read_sectors(lba + s as u64, &mut sector[..n])?;
                for e in 0..(n / 32) {
                    let off = e * 32;
                    if sector[off] == 0x00 {
                        return Ok(());
                    }
                    if sector[off] == 0xE5 || sector[off + 11] == ATTR_LFN {
                        continue;
                    }
                    if sector[off..off + 11] == old_raw {
                        sector[off..off + 11].copy_from_slice(&new_raw);
                        dev.write_sectors(lba + s as u64, &sector[..n])?;
                        renamed = true;
                        return Ok(());
                    }
                }
            }
            Ok(())
        })?;
        if renamed {
            Ok(())
        } else {
            Err(NtStatus::OBJECT_NAME_NOT_FOUND)
        }
    }

    /// Stat a path (file or directory).
    pub fn stat(&self, dev: &mut dyn BlockDevice, path: &str) -> KernelResult<FileInfo> {
        if path.is_empty() || path == "/" {
            return Ok(FileInfo {
                size: 0,
                is_dir: true,
                first_cluster: self.root_cluster,
            });
        }
        let e = self.resolve(dev, path)?;
        Ok(FileInfo {
            size: e.size,
            is_dir: e.attr & ATTR_DIRECTORY != 0,
            first_cluster: e.first_cluster,
        })
    }

    /// Read a file into `buf` (prefix copy). Returns bytes copied
    /// (≤ file size). Directories are rejected.
    pub fn read_file(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        buf: &mut [u8],
    ) -> KernelResult<usize> {
        let e = self.resolve(dev, path)?;
        if e.attr & ATTR_DIRECTORY != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if e.first_cluster < 2 {
            // Empty file (size 0) has cluster 0 legally.
            if e.size == 0 {
                return Ok(0);
            }
            return Err(err());
        }
        let want = core::cmp::min(buf.len() as u64, e.size as u64);
        let bps = self.bytes_per_sector as u64;
        let spc = self.sectors_per_cluster as u64;
        let cluster_bytes = bps * spc;
        let mut done: u64 = 0;
        let mut run_start: u32 = 0;
        let mut run_len: u32 = 0;
        let mut tail_buf = [0u8; 512];
        let flush_run = |dev: &mut dyn BlockDevice,
                         start_c: u32,
                         count_c: u32,
                         done: &mut u64,
                         buf: &mut [u8],
                         tail_buf: &mut [u8; 512]|
         -> KernelResult<()> {
            if count_c == 0 || *done >= want {
                return Ok(());
            }
            let lba = self.cluster_lba(start_c)?;
            let run_bytes = (count_c as u64) * cluster_bytes;
            let remain = want - *done;
            let copy_bytes = core::cmp::min(run_bytes, remain) as usize;
            let full_secs = (copy_bytes as u64) / bps;
            if full_secs > 0 {
                let full_bytes = (full_secs * bps) as usize;
                dev.read_sectors(lba, &mut buf[*done as usize..*done as usize + full_bytes])?;
                *done += full_bytes as u64;
            }
            let tail = copy_bytes - (full_secs * bps) as usize;
            if tail > 0 && *done < want {
                let n = (bps as usize).min(tail_buf.len());
                dev.read_sectors(lba + full_secs, &mut tail_buf[..n])?;
                buf[*done as usize..*done as usize + tail].copy_from_slice(&tail_buf[..tail]);
                *done += tail as u64;
            }
            Ok(())
        };
        let mut cur = e.first_cluster;
        let mut steps = 0usize;
        let mut cached_sec = u64::MAX;
        let mut fat_buf = [0u8; 512];
        while cur >= 2 && cur < FAT_EOC {
            steps += 1;
            if steps > self.total_clusters() as usize {
                return Err(err());
            }
            let next = fat_entry_cached(self, dev, cur, &mut cached_sec, &mut fat_buf)?;
            if run_len == 0 {
                run_start = cur;
                run_len = 1;
            } else if cur == run_start + run_len && (run_len as u64) * cluster_bytes < 65_536 {
                run_len += 1;
            } else {
                flush_run(dev, run_start, run_len, &mut done, buf, &mut tail_buf)?;
                run_start = cur;
                run_len = 1;
            }
            if next >= FAT_EOC || next < 2 {
                break;
            }
            cur = next;
        }
        flush_run(dev, run_start, run_len, &mut done, buf, &mut tail_buf)?;
        Ok(done as usize)
    }

    /// Create (or truncate-replace) an 8.3 file in any directory
    /// with `data`. Parent from the path is resolved first.
    pub fn create_file(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        data: &[u8],
    ) -> KernelResult<()> {
        let (dir_cluster, file) = self.parent_and_file(dev, path)?;
        self.create_in_dir(dev, dir_cluster, file, data)
    }

    /// Resolve `path` to (parent dir cluster, file component).
    fn parent_and_file<'a>(
        &self,
        dev: &mut dyn BlockDevice,
        path: &'a str,
    ) -> KernelResult<(u32, &'a str)> {
        let (parent, file) = match path.rfind('/') {
            Some(i) => (&path[..i], &path[i + 1..]),
            None => ("", path),
        };
        if file.is_empty() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let dir_cluster = if parent.is_empty() {
            self.root_cluster
        } else {
            let e = self.resolve(dev, parent)?;
            if e.attr & ATTR_DIRECTORY == 0 {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            e.first_cluster
        };
        Ok((dir_cluster, file))
    }

    /// Create (or truncate-replace) a root-level 8.3 file with `data`.
    pub fn create_root_file(
        &self,
        dev: &mut dyn BlockDevice,
        display_name: &str,
        data: &[u8],
    ) -> KernelResult<()> {
        if display_name.contains('/') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.create_in_dir(dev, self.root_cluster, display_name, data)
    }

    fn create_in_dir(
        &self,
        dev: &mut dyn BlockDevice,
        dir_cluster: u32,
        display_name: &str,
        data: &[u8],
    ) -> KernelResult<()> {
        let mut raw_name = [0u8; 11];
        encode_name_83(display_name, &mut raw_name)?;

        // Remove existing entry with same name (mark deleted) if any.
        if let Some(existing) = self.find_in_dir(dev, dir_cluster, display_name)? {
            self.mark_deleted(dev, dir_cluster, &existing.name)?;
            // Old clusters are leaked in v1 (documented S11) rather
            // than freed under a live reader.
        }

        // Allocate clusters: first-fit free run scan of the FAT.
        let cluster_bytes = self.cluster_bytes();
        let needed = if data.is_empty() {
            0u32
        } else {
            ((data.len() as u64).div_ceil(cluster_bytes)) as u32
        };
        let mut chain: [u32; 256] = [0; 256];
        if needed > 256 {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let mut first_cluster = 0u32;
        if needed > 0 {
            let mut allocated = 0u32;
            let mut c = 2u32;
            let mut cached_sec = u64::MAX;
            let mut fat_buf = [0u8; 512];
            while allocated < needed {
                if c >= self.total_clusters() + 2 {
                    return Err(NtStatus::NO_MEMORY);
                }
                if fat_entry_cached(self, dev, c, &mut cached_sec, &mut fat_buf)? == 0 {
                    chain[allocated as usize] = c;
                    if allocated == 0 {
                        first_cluster = c;
                    }
                    allocated += 1;
                }
                c += 1;
            }
            for i in 0..needed as usize {
                let next = if i + 1 < needed as usize {
                    chain[i + 1]
                } else {
                    0x0FFF_FFFF
                };
                write_fat_entry(self, dev, chain[i], next)?;
            }
            // Write data (zero-pad the tail cluster).
            let mut written = 0u64;
            let mut sector_buf = [0u8; 512];
            let mut idx = 0usize;
            while written < data.len() as u64 {
                let cluster = chain[idx];
                let lba = self.cluster_lba(cluster)?;
                for s in 0..self.sectors_per_cluster {
                    if written >= data.len() as u64 {
                        break;
                    }
                    let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                    for b in sector_buf[..n].iter_mut() {
                        *b = 0;
                    }
                    let take = core::cmp::min(n as u64, data.len() as u64 - written) as usize;
                    sector_buf[..take]
                        .copy_from_slice(&data[written as usize..written as usize + take]);
                    dev.write_sectors(lba + s as u64, &sector_buf[..n])?;
                    written += take as u64;
                }
                idx += 1;
            }
        }

        // Find a free directory slot in the root chain and write it.
        let mut slot_lba: Option<u64> = None;
        let mut slot_off = 0usize;
        let mut sector_buf = [0u8; 512];
        let mut found_slot = false;
        walk_chain(self, dev, dir_cluster, |cluster, dev| {
            if found_slot {
                return Ok(());
            }
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for e in 0..(n / 32) {
                    let tag = sector_buf[e * 32];
                    if tag == 0x00 || tag == 0xE5 {
                        slot_lba = Some(lba + s as u64);
                        slot_off = e * 32;
                        found_slot = true;
                        break;
                    }
                }
                if found_slot {
                    break;
                }
            }
            Ok(())
        })?;
        let lba = slot_lba.ok_or(NtStatus::NO_MEMORY)?;
        let mut entry = [0u8; 32];
        entry[0..11].copy_from_slice(&raw_name);
        entry[11] = 0x20; // archive
        entry[20..22].copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(first_cluster as u16).to_le_bytes());
        entry[28..32].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let n = (self.bytes_per_sector as usize).min(sector_buf.len());
        dev.read_sectors(lba, &mut sector_buf[..n])?;
        sector_buf[slot_off..slot_off + 32].copy_from_slice(&entry);
        dev.write_sectors(lba, &sector_buf[..n])?;
        // Best-effort FSInfo free-count refresh (ignore failure: the
        // field is advisory; FATs/dir/data above are authoritative).
        let _ = self.refresh_fsinfo_free(dev);
        Ok(())
    }

    /// Read a range of a root file at byte `offset` into `buf`
    /// (sparse-window read for handle-based file IO). Returns
    /// bytes copied (0 at/after EOF). Directories rejected.
    pub fn read_file_at(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        offset: u64,
        buf: &mut [u8],
    ) -> KernelResult<usize> {
        self.read_file_at_hint(dev, path, offset, buf, None)
            .map(|(n, _)| n)
    }

    /// Fast handle-based read with optional cluster cursor hint.
    /// Uses a 1-sector FAT cache, stops as soon as `want_end` is
    /// satisfied, and issues multi-sector reads for aligned full
    /// sectors inside each cluster.
    pub fn read_file_at_hint(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        offset: u64,
        buf: &mut [u8],
        hint: Option<FileHint>,
    ) -> KernelResult<(usize, Option<FileHint>)> {
        let (first_cluster, size) = match hint {
            Some(h) => (h.first_cluster, h.size),
            None => {
                let e = self.resolve(dev, path)?;
                if e.attr & ATTR_DIRECTORY != 0 {
                    return Err(NtStatus::INVALID_PARAMETER);
                }
                (e.first_cluster, e.size)
            }
        };
        if offset >= size as u64 || buf.is_empty() {
            return Ok((
                0,
                hint.or(Some(FileHint {
                    first_cluster,
                    size,
                    cur_cluster: first_cluster,
                    cur_cluster_idx: 0,
                })),
            ));
        }
        let want_end = (offset + buf.len() as u64).min(size as u64);
        if first_cluster < 2 {
            return Err(err());
        }
        let bps = (self.bytes_per_sector as usize).min(512);
        let spc = self.sectors_per_cluster as u64;
        let cluster_bytes = bps as u64 * spc;
        let total_clusters = self.total_clusters();

        let (mut cluster, mut idx) = match hint {
            Some(h) if h.cur_cluster >= 2 && offset >= h.cur_cluster_idx as u64 * cluster_bytes => {
                (h.cur_cluster, h.cur_cluster_idx)
            }
            _ => (first_cluster, 0),
        };
        let mut cached_fat_sec = u64::MAX;
        let mut fat_buf = [0u8; 512];
        let mut sector_buf = [0u8; 512];
        let mut done: usize = 0;
        let mut steps: u32 = 0;

        loop {
            if cluster < 2 || cluster >= total_clusters + 2 {
                return Err(err());
            }
            let c_start = idx as u64 * cluster_bytes;
            let c_end = c_start + cluster_bytes;
            if c_end > offset {
                let lba = self.cluster_lba(cluster)?;
                let mut s = 0u64;
                while s < spc {
                    let sec_start = c_start + s * bps as u64;
                    if sec_start >= want_end {
                        break;
                    }
                    if sec_start + bps as u64 <= offset {
                        s += 1;
                        continue;
                    }
                    if sec_start >= offset && sec_start + bps as u64 <= want_end {
                        let mut run = 1u64;
                        while s + run < spc && sec_start + (run + 1) * bps as u64 <= want_end {
                            run += 1;
                        }
                        let dst = (sec_start - offset) as usize;
                        let nbytes = run as usize * bps;
                        dev.read_sectors(lba + s, &mut buf[dst..dst + nbytes])?;
                        done = dst + nbytes;
                        s += run;
                    } else {
                        dev.read_sectors(lba + s, &mut sector_buf[..bps])?;
                        let lo = (offset.max(sec_start) - sec_start) as usize;
                        let hi = (want_end.min(sec_start + bps as u64) - sec_start) as usize;
                        let dst = (sec_start + lo as u64 - offset) as usize;
                        buf[dst..dst + (hi - lo)].copy_from_slice(&sector_buf[lo..hi]);
                        done = dst + (hi - lo);
                        s += 1;
                    }
                }
            }
            if c_end >= want_end {
                return Ok((
                    done,
                    Some(FileHint {
                        first_cluster,
                        size,
                        cur_cluster: cluster,
                        cur_cluster_idx: idx,
                    }),
                ));
            }
            steps += 1;
            if steps > total_clusters {
                return Err(err());
            }
            let next = fat_entry_cached(self, dev, cluster, &mut cached_fat_sec, &mut fat_buf)?;
            if next >= FAT_EOC {
                return Ok((
                    done,
                    Some(FileHint {
                        first_cluster,
                        size,
                        cur_cluster: cluster,
                        cur_cluster_idx: idx,
                    }),
                ));
            }
            cluster = next;
            idx += 1;
        }
    }

    /// Write `data` at byte `offset` in an existing root file,
    /// extending the file (cluster chain growth + zero-filled gap)
    /// when the write passes EOF. Never shrinks the file.
    /// Returns bytes written (always `data.len()` on success).
    pub fn write_file_at(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        offset: u64,
        data: &[u8],
    ) -> KernelResult<usize> {
        let e = self.resolve(dev, path)?;
        if e.attr & ATTR_DIRECTORY != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let old_size = e.size as u64;
        let end = offset.checked_add(data.len() as u64).ok_or_else(err)?;
        let cluster_bytes = self.cluster_bytes();
        let needed = ((end + cluster_bytes - 1) / cluster_bytes) as u32;
        // Count existing chain + remember tail/first cluster.
        let mut existing: u32 = 0;
        let mut tail: u32 = 0;
        if e.first_cluster >= 2 {
            walk_chain(self, dev, e.first_cluster, |cluster, _dev| {
                existing += 1;
                tail = cluster;
                Ok(())
            })?;
        }
        let mut first_cluster = e.first_cluster;
        // Grow the chain with first-fit clusters (linked into both
        // FAT copies via write_fat_entry, same as create).
        let mut prev = tail;
        let mut search = 2u32;
        let mut cached_sec = u64::MAX;
        let mut fat_buf = [0u8; 512];
        while existing < needed {
            let mut found = 0u32;
            while search < self.total_clusters() + 2 {
                let c = search;
                search += 1;
                if fat_entry_cached(self, dev, c, &mut cached_sec, &mut fat_buf)? == 0 {
                    found = c;
                    break;
                }
            }
            if found == 0 {
                return Err(NtStatus::NO_MEMORY);
            }
            if prev != 0 {
                write_fat_entry(self, dev, prev, found)?;
            }
            write_fat_entry(self, dev, found, 0x0FFF_FFFF)?;
            cached_sec = u64::MAX;
            if first_cluster < 2 {
                first_cluster = found;
            }
            prev = found;
            existing += 1;
        }
        // Sector-level read-modify-write over [write_lo, end):
        // bytes before old EOF keep their content outside the
        // data range; bytes at/past old EOF are zero unless they
        // fall inside the data (gap zero-fill).
        let write_lo = offset.min(old_size);
        let mut file_pos: u64 = 0;
        let mut sector_buf = [0u8; 512];
        walk_chain(self, dev, first_cluster, |cluster, dev| {
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let sec_start = file_pos;
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                file_pos += n as u64;
                if sec_start >= end || sec_start + n as u64 <= write_lo {
                    continue;
                }
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for i in 0..n {
                    let abs = sec_start + i as u64;
                    if abs < offset && abs >= old_size {
                        sector_buf[i] = 0;
                    } else if abs >= offset && abs < end {
                        sector_buf[i] = data[(abs - offset) as usize];
                    } else if abs >= old_size {
                        sector_buf[i] = 0;
                    }
                }
                dev.write_sectors(lba + s as u64, &sector_buf[..n])?;
            }
            Ok(())
        })?;
        // Patch the directory entry (size + first cluster).
        let new_size = end.max(old_size) as u32;
        let raw_name = e.name;
        let mut patched = false;
        walk_chain(self, dev, self.root_cluster, |cluster, dev| {
            if patched {
                return Ok(());
            }
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for idx in 0..(n / 32) {
                    if &sector_buf[idx * 32..idx * 32 + 11] == raw_name.as_slice() {
                        sector_buf[idx * 32 + 20..idx * 32 + 22]
                            .copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
                        sector_buf[idx * 32 + 26..idx * 32 + 28]
                            .copy_from_slice(&(first_cluster as u16).to_le_bytes());
                        sector_buf[idx * 32 + 28..idx * 32 + 32]
                            .copy_from_slice(&new_size.to_le_bytes());
                        dev.write_sectors(lba + s as u64, &sector_buf[..n])?;
                        patched = true;
                        break;
                    }
                }
                if patched {
                    break;
                }
            }
            Ok(())
        })?;
        if !patched {
            return Err(err());
        }
        let _ = self.refresh_fsinfo_free(dev);
        Ok(data.len())
    }

    /// Disk geometry + free space for `GetDiskFreeSpaceA`:
    /// `(sectors_per_cluster, bytes_per_sector, free_clusters,
    /// total_clusters)`. Free count scans the FAT (bounded by
    /// `total_clusters`).
    pub fn disk_free_space(&self, dev: &mut dyn BlockDevice) -> KernelResult<(u32, u32, u32, u32)> {
        let total = self.total_clusters();
        let mut free = 0u32;
        let mut c = 2u32;
        let mut cached_sec = u64::MAX;
        let mut fat_buf = [0u8; 512];
        while c < total + 2 {
            if fat_entry_cached(self, dev, c, &mut cached_sec, &mut fat_buf)? == 0 {
                free += 1;
            }
            c += 1;
        }
        Ok((self.sectors_per_cluster, self.bytes_per_sector, free, total))
    }

    /// Stamp DOS write date/time words (offsets 24/22) on an
    /// existing root file. `OBJECT_NAME_NOT_FOUND` when absent.
    /// Best-effort metadata: callers may ignore failure.
    pub fn stamp_root_file_datetime(
        &self,
        dev: &mut dyn BlockDevice,
        display_name: &str,
        dos_date: u16,
        dos_time: u16,
    ) -> KernelResult<()> {
        if display_name.contains('/') || display_name.contains('\\') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.stamp_file_datetime(dev, display_name, dos_date, dos_time)
    }

    /// Stamp write-datetime fields of the file at `path` (any dir).
    pub fn stamp_file_datetime(
        &self,
        dev: &mut dyn BlockDevice,
        path: &str,
        dos_date: u16,
        dos_time: u16,
    ) -> KernelResult<()> {
        let (dir_cluster, file) = self.parent_and_file(dev, path)?;
        let mut raw_name = [0u8; 11];
        encode_name_83(file, &mut raw_name)?;
        let mut sector_buf = [0u8; 512];
        let mut done = false;
        let mut found = false;
        walk_chain(self, dev, dir_cluster, |cluster, dev| {
            if done {
                return Ok(());
            }
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for e in 0..(n / 32) {
                    if &sector_buf[e * 32..e * 32 + 11] == raw_name {
                        sector_buf[e * 32 + 22..e * 32 + 24]
                            .copy_from_slice(&dos_time.to_le_bytes());
                        sector_buf[e * 32 + 24..e * 32 + 26]
                            .copy_from_slice(&dos_date.to_le_bytes());
                        dev.write_sectors(lba + s as u64, &sector_buf[..n])?;
                        done = true;
                        found = true;
                        return Ok(());
                    }
                }
            }
            Ok(())
        })?;
        if found {
            Ok(())
        } else {
            Err(NtStatus::OBJECT_NAME_NOT_FOUND)
        }
    }

    fn mark_deleted(
        &self,
        dev: &mut dyn BlockDevice,
        dir_cluster: u32,
        raw_name: &[u8; 11],
    ) -> KernelResult<()> {
        let mut sector_buf = [0u8; 512];
        let mut done = false;
        walk_chain(self, dev, dir_cluster, |cluster, dev| {
            if done {
                return Ok(());
            }
            let lba = self.cluster_lba(cluster)?;
            for s in 0..self.sectors_per_cluster {
                let n = (self.bytes_per_sector as usize).min(sector_buf.len());
                dev.read_sectors(lba + s as u64, &mut sector_buf[..n])?;
                for e in 0..(n / 32) {
                    if &sector_buf[e * 32..e * 32 + 11] == raw_name {
                        sector_buf[e * 32] = 0xE5;
                        dev.write_sectors(lba + s as u64, &sector_buf[..n])?;
                        done = true;
                        return Ok(());
                    }
                }
            }
            Ok(())
        })
    }

    fn refresh_fsinfo_free(&self, dev: &mut dyn BlockDevice) -> KernelResult<()> {
        let mut free = 0u32;
        let mut cached_sec = u64::MAX;
        let mut fat_buf = [0u8; 512];
        for c in 2..self.total_clusters() + 2 {
            if fat_entry_cached(self, dev, c, &mut cached_sec, &mut fat_buf)? == 0 {
                free += 1;
            }
        }
        let mut buf = [0u8; 512];
        let n = (self.bytes_per_sector as usize).min(buf.len());
        dev.read_sectors(self.partition_lba + 1, &mut buf[..n])?;
        if u32::from_le_bytes(buf[0..4].try_into().unwrap()) != 0x4161_5252 {
            return Err(err());
        }
        buf[488..492].copy_from_slice(&free.to_le_bytes());
        dev.write_sectors(self.partition_lba + 1, &buf[..n])
    }
}

/// Format a fresh FAT32 volume on `dev` (whole device). Deterministic
/// geometry: 512-byte sectors assumed from the device.
pub fn format_fat32(dev: &mut dyn BlockDevice, total_sectors: u32) -> KernelResult<Fat32Volume> {
    let bps = dev.sector_size();
    if bps != 512 || total_sectors < 64 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let spc: u32 = 1;
    let reserved: u32 = 32;
    let nfats: u32 = 2;
    // Iterate FAT size to a fixed point.
    let mut fat_size: u32 = 1;
    loop {
        let data_sectors = total_sectors.saturating_sub(reserved + nfats * fat_size);
        let clusters = data_sectors / spc;
        let need = ((clusters + 2) * 4).div_ceil(bps);
        if need == fat_size {
            break;
        }
        fat_size = need;
    }
    let vol = Fat32Volume {
        bytes_per_sector: bps,
        sectors_per_cluster: spc,
        reserved_sectors: reserved,
        num_fats: nfats,
        fat_size_sectors: fat_size,
        total_sectors,
        root_cluster: 2,
        partition_lba: 0,
    };
    if vol.total_clusters() < 1 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut boot = [0u8; 512];
    boot[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    boot[3..11].copy_from_slice(b"NTOS    ");
    boot[11..13].copy_from_slice(&(bps as u16).to_le_bytes());
    boot[13] = spc as u8;
    boot[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    boot[16] = nfats as u8;
    boot[21] = 0xF8; // media
    boot[24..26].copy_from_slice(&63u16.to_le_bytes()); // spt (legacy fields)
    boot[26..28].copy_from_slice(&255u16.to_le_bytes()); // heads
    boot[32..36].copy_from_slice(&total_sectors.to_le_bytes());
    boot[36..40].copy_from_slice(&fat_size.to_le_bytes());
    boot[44..48].copy_from_slice(&2u32.to_le_bytes()); // root cluster
    boot[48..50].copy_from_slice(&1u16.to_le_bytes()); // FSInfo sector
    boot[50..52].copy_from_slice(&6u16.to_le_bytes()); // backup boot
    boot[66] = 0x29;
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xAA;
    dev.write_sectors(0, &boot)?;
    dev.write_sectors(6, &boot)?;
    // FSInfo (sector 1) + backup (sector 7).
    let mut fsinfo = [0u8; 512];
    fsinfo[0..4].copy_from_slice(&0x4161_5252u32.to_le_bytes());
    fsinfo[484..488].copy_from_slice(&0x6141_7272u32.to_le_bytes());
    fsinfo[488..492].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
    fsinfo[492..496].copy_from_slice(&3u32.to_le_bytes());
    fsinfo[508..512].copy_from_slice(&0xAA55_0000u32.to_le_bytes());
    dev.write_sectors(1, &fsinfo)?;
    dev.write_sectors(7, &fsinfo)?;
    // Zero both FATs, then install media entries + root EOC.
    let zero = [0u8; 512];
    for fat in 0..nfats {
        let start = reserved + fat * fat_size;
        for s in 0..fat_size {
            dev.write_sectors(start as u64 + s as u64, &zero)?;
        }
    }
    write_fat_entry(&vol, dev, 0, 0x0FFF_FFF8)?;
    write_fat_entry(&vol, dev, 1, 0x0FFF_FFFF)?;
    write_fat_entry(&vol, dev, vol.root_cluster, 0x0FFF_FFFF)?;
    // Zero the root cluster.
    let root_lba = vol.cluster_lba(vol.root_cluster)?;
    for s in 0..vol.sectors_per_cluster {
        dev.write_sectors(root_lba + s as u64, &zero)?;
    }
    let _ = vol.refresh_fsinfo_free(dev);
    Ok(vol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    struct MemDev {
        data: Vec<u8>,
    }
    impl MemDev {
        fn new(sectors: u32) -> Self {
            Self {
                data: {
                    let mut v = Vec::new();
                    v.resize(sectors as usize * 512, 0u8);
                    v
                },
            }
        }
        fn put32(&mut self, sector: u64, off: usize, v: u32) {
            let o = sector as usize * 512 + off;
            self.data[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
    }
    impl crate::blockdev::BlockDevice for MemDev {
        fn sector_size(&self) -> u32 {
            512
        }
        fn sector_count(&self) -> u64 {
            (self.data.len() / 512) as u64
        }
        fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> KernelResult<()> {
            let o = (lba * 512) as usize;
            buf.copy_from_slice(
                self.data
                    .get(o..o + buf.len())
                    .ok_or(NtStatus::END_OF_FILE)?,
            );
            Ok(())
        }
        fn write_sectors(&mut self, lba: u64, buf: &[u8]) -> KernelResult<()> {
            let o = (lba * 512) as usize;
            let slot = self
                .data
                .get_mut(o..o + buf.len())
                .ok_or(NtStatus::END_OF_FILE)?;
            slot.copy_from_slice(buf);
            Ok(())
        }
    }

    #[test]
    fn format_mount_create_read_roundtrip() {
        let mut dev = MemDev::new(8192);
        let vol = format_fat32(&mut dev, 8192).unwrap();
        // Remount from the written BPB (proves on-disk format parses).
        let vol = mount(&mut dev, 0).unwrap();
        assert_eq!(vol.root_cluster, 2);
        vol.create_root_file(&mut dev, "HELLO.TXT", b"hello fat32 world")
            .unwrap();
        let st = vol.stat(&mut dev, "HELLO.TXT").unwrap();
        assert_eq!(st.size, 17);
        assert!(!st.is_dir);
        let mut buf = [0u8; 64];
        let n = vol.read_file(&mut dev, "HELLO.TXT", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello fat32 world");
        // Missing file is OBJECT_NAME_NOT_FOUND, not a guess.
        assert_eq!(
            vol.stat(&mut dev, "NOPE.TXT").unwrap_err(),
            NtStatus::OBJECT_NAME_NOT_FOUND
        );
        // Multi-cluster file (600 bytes = 2 clusters at 512B/cluster).
        let big = [b'x'; 600];
        vol.create_root_file(&mut dev, "BIG.BIN", &big).unwrap();
        let mut buf2 = [0u8; 600];
        let n2 = vol.read_file(&mut dev, "BIG.BIN", &mut buf2).unwrap();
        assert_eq!(n2, 600);
        assert!(buf2.iter().all(|&b| b == b'x'));
        let _ = vol; // (format return retained for geometry asserts)
    }

    #[test]
    fn read_write_file_at_offset_roundtrip() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "DATA.BIN", b"0123456789")
            .unwrap();
        // Offset read window.
        let mut buf = [0u8; 4];
        let n = vol.read_file_at(&mut dev, "DATA.BIN", 3, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"3456");
        // At-EOF read is empty, not an error.
        assert_eq!(
            vol.read_file_at(&mut dev, "DATA.BIN", 10, &mut buf)
                .unwrap(),
            0
        );
        // Overwrite middle (no size change).
        assert_eq!(
            vol.write_file_at(&mut dev, "DATA.BIN", 4, b"ABCD").unwrap(),
            4
        );
        assert_eq!(vol.stat(&mut dev, "DATA.BIN").unwrap().size, 10);
        let mut all = [0u8; 32];
        let n = vol.read_file(&mut dev, "DATA.BIN", &mut all).unwrap();
        assert_eq!(&all[..n], b"0123ABCD89");
        // Append past EOF with a zero-filled gap (size 10 -> write
        // at 14: bytes 10..14 zero, "XYZ" at 14..17).
        assert_eq!(
            vol.write_file_at(&mut dev, "DATA.BIN", 14, b"XYZ").unwrap(),
            3
        );
        assert_eq!(vol.stat(&mut dev, "DATA.BIN").unwrap().size, 17);
        let n = vol.read_file(&mut dev, "DATA.BIN", &mut all).unwrap();
        assert_eq!(n, 17);
        assert_eq!(&all[..10], b"0123ABCD89");
        assert_eq!(&all[10..14], &[0, 0, 0, 0]);
        assert_eq!(&all[14..17], b"XYZ");
        // Grow across a cluster boundary (512 B clusters here):
        // write 600 bytes at offset 500 of a fresh file.
        vol.create_root_file(&mut dev, "SPAN.BIN", b"").unwrap();
        let payload = [b'q'; 600];
        assert_eq!(
            vol.write_file_at(&mut dev, "SPAN.BIN", 500, &payload)
                .unwrap(),
            600
        );
        assert_eq!(vol.stat(&mut dev, "SPAN.BIN").unwrap().size, 1100);
        let mut head = [0u8; 500];
        assert_eq!(
            vol.read_file_at(&mut dev, "SPAN.BIN", 0, &mut head)
                .unwrap(),
            500
        );
        assert!(head.iter().all(|&b| b == 0));
        let mut tail = [0u8; 600];
        assert_eq!(
            vol.read_file_at(&mut dev, "SPAN.BIN", 500, &mut tail)
                .unwrap(),
            600
        );
        assert!(tail.iter().all(|&b| b == b'q'));
        // Remount: directory patch (size + cluster) persisted.
        let vol2 = mount(&mut dev, 0).unwrap();
        assert_eq!(vol2.stat(&mut dev, "SPAN.BIN").unwrap().size, 1100);
        // Missing file fails closed.
        assert!(vol.write_file_at(&mut dev, "NOPE.BIN", 0, b"x").is_err());
    }

    #[test]
    fn create_remount_replace_and_reject() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        {
            let vol = mount(&mut dev, 0).unwrap();
            vol.create_root_file(&mut dev, "WRITTEN.TXT", b"written on disk 0123")
                .unwrap();
        } // volume dropped: only on-disk state survives
        let vol = mount(&mut dev, 0).unwrap();
        let mut buf = [0u8; 64];
        let n = vol.read_file(&mut dev, "WRITTEN.TXT", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"written on disk 0123");
        // Truncate-replace with shorter content.
        vol.create_root_file(&mut dev, "WRITTEN.TXT", b"v2")
            .unwrap();
        let n = vol.read_file(&mut dev, "WRITTEN.TXT", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"v2");
        assert_eq!(vol.stat(&mut dev, "WRITTEN.TXT").unwrap().size, 2);
        // Invalid names rejected before any write.
        assert!(vol
            .create_root_file(&mut dev, "BAD/NAME.TXT", b"x")
            .is_err());
        assert!(vol
            .create_root_file(&mut dev, "TOOLONGNAME.TXT", b"x")
            .is_err());
        assert!(vol.create_root_file(&mut dev, "", b"x").is_err());
        // Rejected creates left the existing file intact.
        let n = vol.read_file(&mut dev, "WRITTEN.TXT", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"v2");
    }

    #[test]
    fn stamp_root_file_datetime_roundtrip() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "HELLO.TXT", b"hi").unwrap();
        // Fresh create has no stamp.
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!((entries[0].dos_date, entries[0].dos_time), (0, 0));
        let (d, t) = dos_datetime_from_parts(2026, 12, 14, 9, 41, 12);
        vol.stamp_root_file_datetime(&mut dev, "HELLO.TXT", d, t)
            .unwrap();
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!((entries[0].dos_date, entries[0].dos_time), (d, t));
        assert_eq!(dos_date_parts(d), (2026, 12, 14));
        assert_eq!(dos_time_parts(t), (9, 41, 12));
        // Powers-of-two pack checks + clamping.
        assert_eq!(dos_datetime_from_parts(1980, 1, 1, 0, 0, 0), (0x21, 0));
        assert_eq!(
            dos_datetime_from_parts(1979, 99, 99, 99, 99, 99).0 & 0xFE00,
            0
        );
        // Missing file + bad name are honest errors.
        assert_eq!(
            vol.stamp_root_file_datetime(&mut dev, "NOPE.TXT", d, t)
                .unwrap_err(),
            NtStatus::OBJECT_NAME_NOT_FOUND
        );
        assert_eq!(
            vol.stamp_root_file_datetime(&mut dev, "BAD/NAME.TXT", d, t)
                .unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
    }

    #[test]
    fn list_root_shows_created_files() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 0);
        vol.create_root_file(&mut dev, "HELLO.TXT", b"hi").unwrap();
        vol.create_root_file(&mut dev, "BIG.BIN", &[b'x'; 600])
            .unwrap();
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 2);
        let names: Vec<&[u8]> = entries[..n].iter().map(|e| &e.name[..e.name_len]).collect();
        assert!(names.contains(&b"HELLO.TXT".as_slice()));
        assert!(names.contains(&b"BIG.BIN".as_slice()));
        let hello = entries
            .iter()
            .find(|e| &e.name[..e.name_len] == b"HELLO.TXT")
            .unwrap();
        assert_eq!(hello.size, 2);
        assert!(!hello.is_dir);
    }

    #[test]
    fn dos_parts_and_format_synthetic() {
        // 2026-12-13 10:11:12 packed per FAT layout.
        const DATE: u16 = ((2026u16 - 1980) << 9) | (12 << 5) | 13;
        const TIME: u16 = (10 << 11) | (11 << 5) | (12 / 2);
        const DATE_PARTS: (u16, u16, u16) = dos_date_parts(DATE);
        const TIME_PARTS: (u16, u16, u16) = dos_time_parts(TIME);
        assert_eq!(DATE_PARTS, (2026, 12, 13));
        assert_eq!(TIME_PARTS, (10, 11, 12));
        assert_eq!(dos_date_parts(DATE), (2026, 12, 13));
        assert_eq!(dos_time_parts(TIME), (10, 11, 12));
        // Zero words: year is 1980, month/day/time fields as-is (0).
        assert_eq!(dos_date_parts(0), (1980, 0, 0));
        assert_eq!(dos_time_parts(0), (0, 0, 0));
        let mut out = [0u8; 16];
        let n = format_dos_datetime(DATE, TIME, &mut out);
        assert_eq!(n, 16);
        assert_eq!(&out, b"2026-12-13 10:11");
        let n = format_dos_datetime(0, 0, &mut out);
        assert_eq!(n, 16);
        assert_eq!(&out, b"1980-00-00 00:00");
    }

    #[test]
    fn format_dos_datetime_truncates_safely() {
        let date: u16 = ((2026u16 - 1980) << 9) | (12 << 5) | 13;
        let time: u16 = (10 << 11) | (11 << 5) | (12 / 2);
        // Empty and tiny buffers truncate without panicking and
        // return the number of bytes actually written.
        let mut empty: [u8; 0] = [];
        assert_eq!(format_dos_datetime(date, time, &mut empty), 0);
        let mut tiny = [0u8; 5];
        assert_eq!(format_dos_datetime(date, time, &mut tiny), 5);
        assert_eq!(&tiny, b"2026-");
        let mut ten = [0u8; 10];
        assert_eq!(format_dos_datetime(date, time, &mut ten), 10);
        assert_eq!(&ten, b"2026-12-13");
        // Oversized buffers are fully filled (16 bytes, no more).
        let mut big = [0xFFu8; 32];
        assert_eq!(format_dos_datetime(date, time, &mut big), 16);
        assert_eq!(&big[..16], b"2026-12-13 10:11");
    }

    #[test]
    fn list_exposes_dos_datetime_from_dir_entry() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "HELLO.TXT", b"hi").unwrap();
        // Actual current behavior: create_root_file writes a zeroed
        // 32-byte entry and only sets name/attr/cluster/size, so
        // bytes 22..26 (dos_time/dos_date) stay zero on disk.
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!(entries[0].dos_date, 0);
        assert_eq!(entries[0].dos_time, 0);
        let mut out = [0u8; 16];
        let nbytes = format_dos_datetime(entries[0].dos_date, entries[0].dos_time, &mut out);
        assert_eq!(&out[..nbytes], b"1980-00-00 00:00");
        // Writing packed DOS words at the raw offsets (time at
        // bytes 22..24, date at 24..26) is what listings surface.
        let date: u16 = ((2026u16 - 1980) << 9) | (12 << 5) | 13;
        let time: u16 = (10 << 11) | (11 << 5) | (12 / 2);
        let base = vol.cluster_lba(vol.root_cluster).unwrap() as usize * 512;
        let mut at = None;
        for off in (0..512 - 32).step_by(32) {
            if &dev.data[base + off..base + off + 11] == b"HELLO   TXT" {
                at = Some(off);
                break;
            }
        }
        let off = at.expect("created entry in root cluster");
        dev.data[base + off + 22..base + off + 24].copy_from_slice(&time.to_le_bytes());
        dev.data[base + off + 24..base + off + 26].copy_from_slice(&date.to_le_bytes());
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!(entries[0].dos_date, date);
        assert_eq!(entries[0].dos_time, time);
        let nbytes = format_dos_datetime(entries[0].dos_date, entries[0].dos_time, &mut out);
        assert_eq!(&out[..nbytes], b"2026-12-13 10:11");
        // list_dir shares the same walker/population.
        let (entries, n) = vol.list_dir(&mut dev, "").unwrap();
        assert_eq!(n, 1);
        assert_eq!(entries[0].dos_date, date);
        assert_eq!(entries[0].dos_time, time);
    }

    #[test]
    fn delete_root_file_roundtrip() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "GONE.TXT", b"bye").unwrap();
        assert!(vol.stat(&mut dev, "GONE.TXT").is_ok());
        vol.delete_root_file(&mut dev, "GONE.TXT").unwrap();
        assert_eq!(
            vol.stat(&mut dev, "GONE.TXT").unwrap_err(),
            NtStatus::OBJECT_NAME_NOT_FOUND
        );
        let (_entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 0);
        // Second delete + bad names are honest errors.
        assert_eq!(
            vol.delete_root_file(&mut dev, "GONE.TXT").unwrap_err(),
            NtStatus::OBJECT_NAME_NOT_FOUND
        );
        assert_eq!(
            vol.delete_root_file(&mut dev, "A/B.TXT").unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
    }

    #[test]
    fn list_dir_paths_and_errors() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "HELLO.TXT", b"hi").unwrap();
        // Root forms all list the same entries.
        for root in ["", "/", "\\"] {
            let (entries, n) = vol.list_dir(&mut dev, root).unwrap();
            assert_eq!(n, 1, "root form {root:?}");
            assert_eq!(&entries[0].name[..entries[0].name_len], b"HELLO.TXT");
            assert_eq!(entries[0].size, 2);
            assert!(!entries[0].is_dir);
        }
        // A file is not a directory; missing/parent-escape paths are
        // honest errors (never a panic).
        assert_eq!(
            vol.list_dir(&mut dev, "HELLO.TXT").unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
        assert_eq!(
            vol.list_dir(&mut dev, "MISSING").unwrap_err(),
            NtStatus::OBJECT_NAME_NOT_FOUND
        );
        assert!(vol.list_dir(&mut dev, "..").is_err());
        assert!(vol.list_dir(&mut dev, "HELLO.TXT/SUB").is_err());
        // Failed listings left the volume readable.
        let (entries, n) = vol.list_root(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!(&entries[0].name[..entries[0].name_len], b"HELLO.TXT");
    }

    #[test]
    fn corrupt_fat_loop_is_detected() {
        let mut dev = MemDev::new(8192);
        format_fat32(&mut dev, 8192).unwrap();
        let vol = mount(&mut dev, 0).unwrap();
        vol.create_root_file(&mut dev, "LOOP.TXT", b"0123456789")
            .unwrap();
        let st = vol.stat(&mut dev, "LOOP.TXT").unwrap();
        // Corrupt: point the file's cluster back at itself.
        dev.put32(
            vol.fat_start(),
            (st.first_cluster * 4) as usize,
            st.first_cluster,
        );
        let mut buf = [0u8; 64];
        assert_eq!(
            vol.read_file(&mut dev, "LOOP.TXT", &mut buf).unwrap_err(),
            NtStatus::INVALID_IMAGE_FORMAT
        );
    }

    #[test]
    fn mount_rejects_non_fat() {
        let mut dev = MemDev::new(1024);
        assert!(mount(&mut dev, 0).is_err());
        // BPB present but root_entries nonzero (FAT12/16 shape) rejected.
        format_fat32(&mut dev, 1024).unwrap();
        dev.data[17] = 1;
        assert!(mount(&mut dev, 0).is_err());
    }
}
