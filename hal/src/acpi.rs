//! ACPI table parsers over raw bytes: RSDP, XSDT table lookup, MADT,
//! MCFG, FADT (subset) — M2.
//!
//! Layouts are the canonical ACPI specification structures. The
//! reference trees on this host contain no ACPI table headers (verified
//! by scan: `public/internal` has none, `sdk/inc` has only `acpiioct.h`
//! IOCTLs), so offsets here are spec values recorded in `ABI_MAP.md` and
//! will be cross-checked at first boot. All parsers are pure and
//! bounds-checked: malformed/truncated tables yield
//! `STATUS_INVALID_PARAMETER`, never a panic or OOB read.

use ntabi::{KernelResult, NtStatus};

fn u8_at(bytes: &[u8], offset: usize) -> KernelResult<u8> {
    bytes
        .get(offset)
        .copied()
        .ok_or(NtStatus::INVALID_PARAMETER)
}

fn u16_at(bytes: &[u8], offset: usize) -> KernelResult<u16> {
    let b = bytes
        .get(offset..offset + 2)
        .ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], offset: usize) -> KernelResult<u32> {
    let b = bytes
        .get(offset..offset + 4)
        .ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(bytes: &[u8], offset: usize) -> KernelResult<u64> {
    let b = bytes
        .get(offset..offset + 8)
        .ok_or(NtStatus::INVALID_PARAMETER)?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

/// Optional-field read: `None` (→ 0) when the table is shorter than the
/// field end (older ACPI revisions).
fn u32_opt(bytes: &[u8], offset: usize) -> u32 {
    u32_at(bytes, offset).unwrap_or(0)
}

fn u64_opt(bytes: &[u8], offset: usize) -> u64 {
    u64_at(bytes, offset).unwrap_or(0)
}

/// Parsed RSDP (ACPI spec §5.2.5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RsdpInfo {
    pub revision: u8,
    /// RSDT physical address (ACPI 1.0 path).
    pub rsdt_address: u32,
    /// XSDT physical address (ACPI 2.0+; 0 on revision 0).
    pub xsdt_address: u64,
    /// Table length in bytes (20 on rev 0, ≥ 36 on rev ≥ 2).
    pub length: u32,
}

/// Parse and checksum-verify an RSDP located by signature scan.
pub fn parse_rsdp(bytes: &[u8]) -> KernelResult<RsdpInfo> {
    if bytes.len() < 20 || &bytes[0..8] != b"RSD PTR " {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    // Header checksum: sum of first 20 bytes ≡ 0 (mod 256).
    let sum: u32 = bytes[..20].iter().map(|&b| b as u32).sum();
    if sum % 256 != 0 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let revision = u8_at(bytes, 15)?;
    let rsdt_address = u32_at(bytes, 16)?;
    let (length, xsdt_address) = if revision >= 2 {
        let length = u32_at(bytes, 20)?;
        if (length as usize) < 36 || (length as usize) > bytes.len() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        // Extended checksum over the whole structure.
        let ext_sum: u32 = bytes[..length as usize].iter().map(|&b| b as u32).sum();
        if ext_sum % 256 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        (length, u64_at(bytes, 24)?)
    } else {
        (20, 0)
    };
    Ok(RsdpInfo {
        revision,
        rsdt_address,
        xsdt_address,
        length,
    })
}

/// Validate a standard SDT header (36 bytes) and return its signature
/// and total length. `bytes` must cover at least the declared length.
pub fn sdt_header(bytes: &[u8]) -> KernelResult<([u8; 4], u32)> {
    if bytes.len() < 36 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut sig = [0u8; 4];
    sig.copy_from_slice(&bytes[0..4]);
    let length = u32_at(bytes, 4)?;
    if length < 36 || (length as usize) > bytes.len() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    // Whole-table checksum.
    let sum: u32 = bytes[..length as usize].iter().map(|&b| b as u32).sum();
    if sum % 256 != 0 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    Ok((sig, length))
}

/// Find a table by signature among XSDT entries (u64 physical addresses
/// after the 36-byte header). Returns the physical address, or
/// `Ok(None)` when absent. Signature matching itself happens in the
/// caller (needs a memory read per candidate) — this helper returns the
/// candidate list bounds; see `xsdt_entries`.
pub fn xsdt_entries(xsdt: &[u8]) -> KernelResult<([u64; 64], usize)> {
    let (sig, length) = sdt_header(xsdt)?;
    if sig != *b"XSDT" {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut entries = [0u64; 64];
    let mut count = 0usize;
    let mut offset = 36usize;
    while offset + 8 <= length as usize {
        if count >= entries.len() {
            break;
        }
        entries[count] = u64_at(xsdt, offset)?;
        count += 1;
        offset += 8;
    }
    Ok((entries, count))
}

/// One MADT Local APIC entry (type 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LapicEntry {
    pub processor_id: u8,
    pub apic_id: u8,
    pub flags: u32,
}

impl LapicEntry {
    pub const fn is_enabled(&self) -> bool {
        self.flags & 1 == 1
    }
}

/// One MADT I/O APIC entry (type 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoApicEntry {
    pub ioapic_id: u8,
    pub base_address: u64,
    pub gsi_base: u32,
}

/// Parsed MADT subset.
#[derive(Clone, Copy, Debug)]
pub struct MadtInfo {
    pub local_apic_address: u32,
    pub flags: u32,
    pub lapics: [LapicEntry; 64],
    pub lapic_count: usize,
    pub ioapics: [IoApicEntry; 16],
    pub ioapic_count: usize,
}

/// Parse a MADT (`APIC` signature) already located in memory.
pub fn parse_madt(bytes: &[u8]) -> KernelResult<MadtInfo> {
    let (sig, length) = sdt_header(bytes)?;
    if sig != *b"APIC" {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut info = MadtInfo {
        local_apic_address: u32_at(bytes, 36)?,
        flags: u32_at(bytes, 40)?,
        lapics: [LapicEntry::default(); 64],
        lapic_count: 0,
        ioapics: [IoApicEntry::default(); 16],
        ioapic_count: 0,
    };
    let mut offset = 44usize;
    let end = length as usize;
    while offset + 2 <= end {
        let entry_type = u8_at(bytes, offset)?;
        let entry_len = u8_at(bytes, offset + 1)? as usize;
        if entry_len < 2 || offset + entry_len > end {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        match entry_type {
            0 if entry_len >= 8 => {
                if info.lapic_count < info.lapics.len() {
                    info.lapics[info.lapic_count] = LapicEntry {
                        processor_id: u8_at(bytes, offset + 2)?,
                        apic_id: u8_at(bytes, offset + 3)?,
                        flags: u32_at(bytes, offset + 4)?,
                    };
                    info.lapic_count += 1;
                }
            }
            1 if entry_len >= 16 => {
                if info.ioapic_count < info.ioapics.len() {
                    info.ioapics[info.ioapic_count] = IoApicEntry {
                        ioapic_id: u8_at(bytes, offset + 2)?,
                        base_address: u64_at(bytes, offset + 4)?,
                        gsi_base: u32_at(bytes, offset + 12)?,
                    };
                    info.ioapic_count += 1;
                }
            }
            _ => {}
        }
        offset += entry_len;
    }
    Ok(info)
}

/// One MCFG host-bridge aperture (PCIe ECAM window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct McfgEntry {
    pub base_address: u64,
    pub segment_group: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// Parsed MCFG.
#[derive(Clone, Copy, Debug)]
pub struct McfgInfo {
    pub entries: [McfgEntry; 16],
    pub count: usize,
}

/// Parse an MCFG table already located in memory.
pub fn parse_mcfg(bytes: &[u8]) -> KernelResult<McfgInfo> {
    let (sig, length) = sdt_header(bytes)?;
    if sig != *b"MCFG" {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut info = McfgInfo {
        entries: [McfgEntry::default(); 16],
        count: 0,
    };
    let mut offset = 44usize; // 36 header + 8 reserved
    while offset + 16 <= length as usize {
        if info.count >= info.entries.len() {
            break;
        }
        info.entries[info.count] = McfgEntry {
            base_address: u64_at(bytes, offset)?,
            segment_group: u16_at(bytes, offset + 8)?,
            start_bus: u8_at(bytes, offset + 10)?,
            end_bus: u8_at(bytes, offset + 11)?,
        };
        info.count += 1;
        offset += 16;
    }
    Ok(info)
}

/// FADT subset used by HAL early init (ACPI spec §5.2.9).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FadtInfo {
    pub revision: u8,
    pub firmware_ctrl: u32,
    pub dsdt: u32,
    pub x_firmware_ctrl: u64,
    pub x_dsdt: u64,
    pub pm1a_control_block: u32,
    pub pm_tmr_block: u32,
    pub length: u32,
}

/// Parse the FADT fields HAL needs; fields past the declared table
/// length (old revisions) read as 0.
pub fn parse_fadt(bytes: &[u8]) -> KernelResult<FadtInfo> {
    let (sig, length) = sdt_header(bytes)?;
    if sig != *b"FACP" {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    Ok(FadtInfo {
        revision: u8_at(bytes, 8)?,
        firmware_ctrl: u32_opt(bytes, 36),
        dsdt: u32_opt(bytes, 40),
        pm1a_control_block: u32_opt(bytes, 64),
        pm_tmr_block: u32_opt(bytes, 76),
        // PROVISIONAL offsets (120/128): unverified against the ACPI
        // spec (no FADT header exists in the reference trees); the
        // only consumer today is a debug print, which uses `dsdt`.
        x_firmware_ctrl: u64_opt(bytes, 120),
        x_dsdt: u64_opt(bytes, 128),
        length,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(bytes: &mut [u8], offset: usize, data: &[u8]) {
        bytes[offset..offset + data.len()].copy_from_slice(data);
    }
    fn put_u32(bytes: &mut [u8], offset: usize, v: u32) {
        put(bytes, offset, &v.to_le_bytes());
    }
    fn put_u64(bytes: &mut [u8], offset: usize, v: u64) {
        put(bytes, offset, &v.to_le_bytes());
    }
    /// Fix the SDT checksum so the table validates.
    fn fix_checksum(bytes: &mut [u8], length: usize) {
        let sum: u32 = bytes[..length].iter().map(|&b| b as u32).sum();
        bytes[9] = bytes[9].wrapping_sub((sum % 256) as u8);
    }
    fn sdt(bytes: &mut [u8], sig: &[u8; 4], length: u32) {
        put(bytes, 0, sig);
        put_u32(bytes, 4, length);
        fix_checksum(bytes, length as usize);
    }

    fn synthetic_rsdp() -> [u8; 36] {
        let mut b = [0u8; 36];
        put(&mut b, 0, b"RSD PTR ");
        b[15] = 2; // revision
        put_u32(&mut b, 16, 0x1000); // RSDT
        put_u32(&mut b, 20, 36); // length
        put_u64(&mut b, 24, 0x2000); // XSDT
        let sum: u32 = b[..20].iter().map(|&x| x as u32).sum();
        b[8] = b[8].wrapping_sub((sum % 256) as u8);
        let total: u32 = b.iter().map(|&x| x as u32).sum();
        b[32] = b[32].wrapping_sub((total % 256) as u8);
        b
    }

    #[test]
    fn rsdp_parse_and_checksum() {
        let b = synthetic_rsdp();
        let info = parse_rsdp(&b).unwrap();
        assert_eq!(info.revision, 2);
        assert_eq!(info.rsdt_address, 0x1000);
        assert_eq!(info.xsdt_address, 0x2000);
        assert_eq!(info.length, 36);
        let mut bad = b;
        bad[16] ^= 0xFF;
        assert!(parse_rsdp(&bad).is_err());
        assert!(parse_rsdp(&b[..10]).is_err());
    }

    #[test]
    fn rsdp_rejects_display_order_signature() {
        // Regression lock (boot triage): the signature is "RSD PTR ",
        // not "RSDP    ". Even with both checksums re-fixed, the
        // display-order signature must be rejected.
        let mut b = synthetic_rsdp();
        put(&mut b, 0, b"RSDP    ");
        let sum: u32 = b[..20].iter().map(|&x| x as u32).sum();
        b[8] = b[8].wrapping_sub((sum % 256) as u8);
        let total: u32 = b.iter().map(|&x| x as u32).sum();
        b[32] = b[32].wrapping_sub((total % 256) as u8);
        assert!(parse_rsdp(&b).is_err());
    }

    #[test]
    fn rsdp_ovmf_real_vector() {
        // Independent byte vector shaped like the OVMF/QEMU RSDP rev 2
        // found at boot (hardcoded bytes + checksums — deliberately
        // NOT built via synthetic_rsdp(), so a shared wrong constant
        // cannot make this pass).
        let b: [u8; 36] = [
            0x52, 0x53, 0x44, 0x20, 0x50, 0x54, 0x52, 0x20, 0x21, 0x51, 0x45, 0x4D, 0x55, 0x20,
            0x20, 0x02, 0x00, 0xC0, 0x77, 0x0F, 0x24, 0x00, 0x00, 0x00, 0xE8, 0xD0, 0x77, 0x0F,
            0x00, 0x00, 0x00, 0x00, 0x9E, 0x00, 0x00, 0x00,
        ];
        let info = parse_rsdp(&b).unwrap();
        assert_eq!(info.revision, 2);
        assert_eq!(info.rsdt_address, 0x0F77_C000);
        assert_eq!(info.xsdt_address, 0x0F77_D0E8);
        assert_eq!(info.length, 36);
    }

    #[test]
    fn madt_parse_lapic_and_ioapic() {
        // 44 header + 8 LAPIC + 16 IOAPIC = 68 bytes.
        let mut b = [0u8; 68];
        sdt(&mut b, b"APIC", 68);
        put_u32(&mut b, 36, 0xFEE0_0000);
        put_u32(&mut b, 40, 1);
        b[44] = 0;
        b[45] = 8;
        b[46] = 1;
        b[47] = 2; // LAPIC proc1 apic2
        put_u32(&mut b, 48, 1); // enabled
        b[52] = 1;
        b[53] = 16;
        b[54] = 3; // IOAPIC id3 len16
        put_u64(&mut b, 56, 0xFEC0_0000);
        put_u32(&mut b, 64, 0); // gsi base 0
        sdt(&mut b, b"APIC", 68); // re-fix after field writes
        let info = parse_madt(&b).unwrap();
        assert_eq!(info.local_apic_address, 0xFEE0_0000);
        assert_eq!(info.lapic_count, 1);
        assert_eq!(info.lapics[0].apic_id, 2);
        assert!(info.lapics[0].is_enabled());
        assert_eq!(info.ioapic_count, 1);
        assert_eq!(info.ioapics[0].base_address, 0xFEC0_0000);
        assert_eq!(info.ioapics[0].ioapic_id, 3);
    }

    #[test]
    fn mcfg_and_fadt_parse() {
        let mut mcfg = [0u8; 60];
        sdt(&mut mcfg, b"MCFG", 60);
        put_u64(&mut mcfg, 44, 0xE000_0000);
        put(&mut mcfg, 52, &0u16.to_le_bytes());
        mcfg[54] = 0; // start bus
        mcfg[55] = 63; // end bus
        sdt(&mut mcfg, b"MCFG", 60);
        let info = parse_mcfg(&mcfg).unwrap();
        assert_eq!(info.count, 1);
        assert_eq!(info.entries[0].base_address, 0xE000_0000);
        assert_eq!(info.entries[0].end_bus, 63);

        let mut fadt = [0u8; 136];
        sdt(&mut fadt, b"FACP", 136);
        fadt[8] = 6;
        put_u32(&mut fadt, 40, 0x3000); // DSDT
        put_u32(&mut fadt, 64, 0x400); // PM1a CNT
        put_u32(&mut fadt, 76, 0x408); // PM TMR
        put_u64(&mut fadt, 128, 0x5000); // X_DSDT
        sdt(&mut fadt, b"FACP", 136);
        let f = parse_fadt(&fadt).unwrap();
        assert_eq!(f.dsdt, 0x3000);
        assert_eq!(f.x_dsdt, 0x5000);
        assert_eq!(f.pm_tmr_block, 0x408);
        assert_eq!(f.pm1a_control_block, 0x400);
    }

    #[test]
    fn xsdt_entries_walk() {
        let mut b = [0u8; 52]; // 36 + 2 entries
        sdt(&mut b, b"XSDT", 52);
        put_u64(&mut b, 36, 0xAAAA_0000);
        put_u64(&mut b, 44, 0xBBBB_0000);
        sdt(&mut b, b"XSDT", 52);
        let (entries, count) = xsdt_entries(&b).unwrap();
        assert_eq!(count, 2);
        assert_eq!(entries[0], 0xAAAA_0000);
        assert_eq!(entries[1], 0xBBBB_0000);
    }
}
