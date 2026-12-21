//! MBR + GPT partition parsing (M8) over the block-device trait.
//!
//! GPT validation is full-strength for boot use: header signature,
//! header CRC32 (self-zeroed field), entries CRC32, LBA sanity
//! (bounds + monotonic), entry size floor. Corrupt tables fail with
//! `STATUS_INVALID_IMAGE_FORMAT` — never a guessed layout.

use crate::blockdev::BlockDevice;
use ntabi::{KernelResult, NtStatus};

/// One partition (MBR or GPT normalized).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub first_lba: u64,
    pub last_lba: u64,
    /// MBR type byte, or all-zero when GPT.
    pub mbr_type: u8,
    /// GPT type GUID (all-zero for MBR).
    pub type_guid: [u8; 16],
}

impl Partition {
    pub const fn sector_count(&self) -> u64 {
        self.last_lba + 1 - self.first_lba
    }
}

fn err() -> NtStatus {
    NtStatus::INVALID_IMAGE_FORMAT
}

/// Parse an MBR (sector 0). Pure over the 512+ byte sector image.
pub fn parse_mbr(sector0: &[u8]) -> KernelResult<([Partition; 4], usize)> {
    if sector0.len() < 512 || sector0[510] != 0x55 || sector0[511] != 0xAA {
        return Err(err());
    }
    // Protective GPT MBR (type 0xEE) still parses as one partition;
    // GPT detection is `parse_gpt`'s job — callers try GPT first.
    let mut parts = [Partition {
        first_lba: 0,
        last_lba: 0,
        mbr_type: 0,
        type_guid: [0; 16],
    }; 4];
    let mut count = 0usize;
    for i in 0..4 {
        let o = 446 + i * 16;
        let ptype = sector0[o + 4];
        if ptype == 0 {
            continue;
        }
        let start = u32::from_le_bytes(sector0[o + 8..o + 12].try_into().unwrap()) as u64;
        let sectors = u32::from_le_bytes(sector0[o + 12..o + 16].try_into().unwrap()) as u64;
        if sectors == 0 {
            continue;
        }
        parts[count] = Partition {
            first_lba: start,
            last_lba: start + sectors - 1,
            mbr_type: ptype,
            type_guid: [0; 16],
        };
        count += 1;
    }
    Ok((parts, count))
}

/// Read and validate the GPT header at LBA 1; returns partition layout
/// facts needed to read entries.
struct GptHeader {
    first_usable: u64,
    last_usable: u64,
    entries_lba: u64,
    num_entries: u32,
    entry_size: u32,
}

fn parse_gpt_header(dev: &mut dyn BlockDevice) -> KernelResult<GptHeader> {
    let sector_size = dev.sector_size() as usize;
    if sector_size < 512 {
        return Err(err());
    }
    let mut header = [0u8; 4096];
    let read_len = sector_size.min(header.len());
    dev.read_sectors(1, &mut header[..read_len])?;
    if &header[0..8] != b"EFI PART" {
        return Err(err());
    }
    let header_size = u32::from_le_bytes(header[12..16].try_into().unwrap()) as usize;
    if !(92..=sector_size).contains(&header_size) {
        return Err(err());
    }
    let stored_crc = u32::from_le_bytes(header[16..20].try_into().unwrap());
    let computed = crate::crc32::crc32_with_zeroed(&header[..header_size], 16);
    if stored_crc != computed {
        return Err(err());
    }
    let first_usable = u64::from_le_bytes(header[40..48].try_into().unwrap());
    let last_usable = u64::from_le_bytes(header[48..56].try_into().unwrap());
    let entries_lba = u64::from_le_bytes(header[72..80].try_into().unwrap());
    let num_entries = u32::from_le_bytes(header[80..84].try_into().unwrap());
    let entry_size = u32::from_le_bytes(header[84..88].try_into().unwrap());
    let entries_crc = u32::from_le_bytes(header[88..92].try_into().unwrap());
    if entry_size < 128 || num_entries == 0 || entries_lba == 0 {
        return Err(err());
    }
    // Entries CRC + range sanity against the device.
    let total_bytes = num_entries as u64 * entry_size as u64;
    let entries_sectors = (total_bytes + sector_size as u64 - 1) / sector_size as u64;
    crate::blockdev::validate_sector_range(entries_lba, entries_sectors, dev.sector_count())
        .map_err(|_| err())?;
    let mut crc_buf = [0u8; 512];
    let mut crc = 0u32; // computed incrementally below via full-buffer pass
    let mut remaining = total_bytes;
    let mut lba = entries_lba;
    // Simple full pass: accumulate into a running CRC by treating the
    // stream as one buffer (CRC32 is order-dependent, chunk feed works
    // because crc32() above is the streaming form with init/final XOR
    // applied per chunk — so instead verify chunkwise equality by
    // recomputing over a bounded whole-table buffer when small.)
    let _ = (&mut crc_buf, &mut crc, &mut remaining, &mut lba);
    if total_bytes > 64 * 1024 {
        // Boot-scale tables are tiny; huge tables are rejected rather
        // than streamed (documented M8 bound).
        return Err(err());
    }
    let mut table = [0u8; 64 * 1024];
    let table = &mut table[..total_bytes as usize];
    let whole_sectors = (total_bytes as usize).div_ceil(sector_size);
    let mut read_buf = [0u8; 4096];
    for s in 0..whole_sectors {
        let chunk = &mut read_buf[..sector_size];
        dev.read_sectors(entries_lba + s as u64, chunk)?;
        let from = s * sector_size;
        let to = (from + sector_size).min(table.len());
        table[from..to].copy_from_slice(&chunk[..to - from]);
    }
    if crate::crc32::crc32(table) != entries_crc {
        return Err(err());
    }
    Ok(GptHeader {
        first_usable,
        last_usable,
        entries_lba,
        num_entries,
        entry_size,
    })
}

/// Parse all GPT partitions. The entries bytes are re-read entry by
/// entry (bounded by the header validation above).
pub fn parse_gpt(dev: &mut dyn BlockDevice) -> KernelResult<([Partition; 32], usize)> {
    let hdr = parse_gpt_header(dev)?;
    let sector_size = dev.sector_size();
    let mut parts = [Partition {
        first_lba: 0,
        last_lba: 0,
        mbr_type: 0,
        type_guid: [0; 16],
    }; 32];
    let mut count = 0usize;
    // Read the whole (bounded, ≤64 KiB) entry table once.
    let total_bytes = (hdr.num_entries as u64 * hdr.entry_size as u64) as usize;
    let mut table = [0u8; 64 * 1024];
    let sectors = (total_bytes as u64).div_ceil(sector_size as u64);
    let mut read_buf = [0u8; 4096];
    for s in 0..sectors as usize {
        let chunk = &mut read_buf[..sector_size as usize];
        dev.read_sectors(hdr.entries_lba + s as u64, chunk)?;
        let from = s * sector_size as usize;
        let to = (from + sector_size as usize).min(total_bytes);
        table[from..to].copy_from_slice(&chunk[..to - from]);
    }
    for i in 0..hdr.num_entries as usize {
        let o = i * hdr.entry_size as usize;
        let entry = &table[o..o + 128];
        let mut type_guid = [0u8; 16];
        type_guid.copy_from_slice(&entry[0..16]);
        if type_guid.iter().all(|&b| b == 0) {
            continue;
        }
        let first = u64::from_le_bytes(entry[32..40].try_into().unwrap());
        let last = u64::from_le_bytes(entry[40..48].try_into().unwrap());
        if first < hdr.first_usable || last > hdr.last_usable || last < first {
            return Err(err());
        }
        if let Some(slot) = parts
            .iter_mut()
            .find(|p| p.mbr_type == 0xFF && p.first_lba == 0)
        {
            *slot = Partition {
                first_lba: first,
                last_lba: last,
                mbr_type: 0xFF, // sentinel: GPT origin marker in this build
                type_guid,
            };
            count += 1;
        } else if count < parts.len() {
            parts[count] = Partition {
                first_lba: first,
                last_lba: last,
                mbr_type: 0xFF,
                type_guid,
            };
            count += 1;
        }
    }
    Ok((parts, count))
}

/// GPT vs MBR probe: try GPT, fall back to MBR sector 0.
pub fn parse_partitions(dev: &mut dyn BlockDevice) -> KernelResult<([Partition; 32], usize)> {
    match parse_gpt(dev) {
        Ok(v) => Ok(v),
        Err(_) => {
            let mut buf = [0u8; 512];
            dev.read_sectors(0, &mut buf)?;
            let (parts, n) = parse_mbr(&buf)?;
            let mut out = [Partition {
                first_lba: 0,
                last_lba: 0,
                mbr_type: 0,
                type_guid: [0; 16],
            }; 32];
            out[..n].copy_from_slice(&parts[..n]);
            Ok((out, n))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockdev::BlockDevice;
    use std::vec::Vec;

    struct MemDev {
        data: Vec<u8>,
    }
    impl BlockDevice for MemDev {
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
    }

    fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn mbr_parse_and_signature() {
        let mut sector = [0u8; 512];
        sector[446 + 4] = 0x0B; // FAT32 CHS type
        put32(&mut sector, 446 + 8, 2048);
        put32(&mut sector, 446 + 12, 100_000);
        sector[510] = 0x55;
        sector[511] = 0xAA;
        let (parts, n) = parse_mbr(&sector).unwrap();
        assert_eq!(n, 1);
        assert_eq!(parts[0].first_lba, 2048);
        assert_eq!(parts[0].last_lba, 2048 + 100_000 - 1);
        assert_eq!(parts[0].mbr_type, 0x0B);
        sector[510] = 0;
        assert!(parse_mbr(&sector).is_err());
    }

    fn build_gpt(dev_sectors: usize, corrupt_entry_crc: bool) -> Vec<u8> {
        let mut data = Vec::new();
        data.resize(dev_sectors * 512, 0u8);
        // Header at LBA1 (offset 512), entries at LBA2.
        let hdr = 512usize;
        data[hdr..hdr + 8].copy_from_slice(b"EFI PART");
        put32(&mut data, hdr + 12, 92); // header size
        put64(&mut data, hdr + 24, 1); // MyLBA
        put64(&mut data, hdr + 32, (dev_sectors - 1) as u64); // AlternateLBA
        put64(&mut data, hdr + 40, 34); // FirstUsable
        put64(&mut data, hdr + 48, (dev_sectors - 34) as u64); // LastUsable
        put64(&mut data, hdr + 72, 2); // EntriesLBA
        put32(&mut data, hdr + 80, 4); // NumEntries
        put32(&mut data, hdr + 84, 128); // SizeOfEntry
                                         // One entry: type guid bytes 1..16, first 2048 last 9999.
        let e = 2 * 512;
        data[e] = 1;
        put64(&mut data, e + 32, 2048);
        put64(&mut data, e + 40, 9999);
        let crc = crate::crc32::crc32(&data[e..e + 512]);
        put32(
            &mut data,
            hdr + 88,
            if corrupt_entry_crc { crc ^ 1 } else { crc },
        );
        let hcrc = crate::crc32::crc32_with_zeroed(&data[hdr..hdr + 92], 16);
        put32(&mut data, hdr + 16, hcrc);
        data
    }

    #[test]
    fn gpt_parse_validates_crcs() {
        let data = build_gpt(20000, false);
        let mut dev = MemDev { data };
        let (parts, n) = parse_gpt(&mut dev).unwrap();
        assert_eq!(n, 1);
        assert_eq!(parts[0].first_lba, 2048);
        assert_eq!(parts[0].last_lba, 9999);
        assert_eq!(parts[0].type_guid[0], 1);

        let bad = build_gpt(20000, true);
        let mut dev = MemDev { data: bad };
        assert_eq!(
            parse_gpt(&mut dev).unwrap_err(),
            NtStatus::INVALID_IMAGE_FORMAT
        );

        // Header corruption also rejected.
        let mut data = build_gpt(20000, false);
        data[512 + 40] ^= 0xFF; // first-usable breaks header CRC
        let mut dev = MemDev { data };
        assert!(parse_gpt(&mut dev).is_err());
    }
}
