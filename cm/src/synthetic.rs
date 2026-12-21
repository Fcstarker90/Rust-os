//! Synthetic `regf` hive builder (M9 test/boot harness): one hbin
//! block containing root `nk` → `Machine` nk (with `InstallPath`
//! REG_SZ value) sharing one `sk` security cell that grants SYSTEM
//! full access. Used by host tests and the kernel M9 smoke.

use ntabi::{KernelResult, NtStatus};
use se::Sid;

const FILE_SIZE: usize = 0x2000;

fn put16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

/// Allocate a cell of `payload` bytes at bump offset `*next`
/// (relative to hbin data); returns its relative offset and writes
/// the negative size field. Caller fills payload at 0x1000+rel+4.
fn alloc_cell(b: &mut [u8], next: &mut u32, payload: usize) -> KernelResult<u32> {
    let total = (4 + payload + 7) & !7;
    let rel = *next;
    let file_off = 0x1000 + rel as usize;
    if file_off + total > b.len() {
        return Err(NtStatus::BUFFER_TOO_SMALL);
    }
    put32(b, file_off, (total as i32).wrapping_neg() as u32);
    *next += total as u32;
    Ok(rel)
}

/// Write an `nk` header (signature/parent/counts) at payload `at`.
fn nk_header(out: &mut [u8], at: usize, parent: u32, subkeys: u32, values: u32) {
    out[at..at + 2].copy_from_slice(b"nk");
    put32(out, at + 20, parent);
    put32(out, at + 24, subkeys);
    put32(out, at + 40, values);
    if values == 0 {
        put32(out, at + 44, u32::MAX);
    }
}

/// Write the UTF-16LE key name at `at + 80`.
fn nk_name(out: &mut [u8], at: usize, name: &str) {
    let bytes = name.as_bytes();
    put16(out, at + 76, (bytes.len() * 2) as u16);
    for (i, &b) in bytes.iter().enumerate() {
        put16(out, at + 80 + i * 2, b as u16);
    }
}

/// Write an `lf` header at payload `at`.
fn lf_header(out: &mut [u8], at: usize, count: u16) {
    out[at..at + 2].copy_from_slice(b"lf");
    put16(out, at + 2, count);
}

/// Write LF entry `idx` (offset + 4-char hash).
fn lf_entry(out: &mut [u8], at: usize, idx: usize, rel: u32, hash: &[u8; 4]) {
    put32(out, at + 4 + idx * 8, rel);
    out[at + 8 + idx * 8..at + 12 + idx * 8].copy_from_slice(hash);
}

/// Write a `vk` value cell header (ASCII name at +20).
fn vk_header(out: &mut [u8], at: usize, name: &str, ty: u32, data_len: u32, data_rel: u32) {
    out[at..at + 2].copy_from_slice(b"vk");
    put16(out, at + 2, name.len() as u16);
    put32(out, at + 4, data_len);
    put32(out, at + 8, data_rel);
    put32(out, at + 12, ty);
    put16(out, at + 16, 1); // Flags: ASCII name
    out[at + 20..at + 20 + name.len()].copy_from_slice(name.as_bytes());
}

/// Build the synthetic system hive into `out` (≥ 0x2000 bytes)
/// and return the file length written (0x2000).
pub fn build_system_hive(out: &mut [u8]) -> KernelResult<usize> {
    if out.len() < FILE_SIZE {
        return Err(NtStatus::BUFFER_TOO_SMALL);
    }
    for x in out[..FILE_SIZE].iter_mut() {
        *x = 0;
    }
    let mut next: u32 = 0x20; // first cell after the 32-byte hbin header

    // --- Cells in allocation order; offsets patched afterwards. ---
    // Root nk (empty name, payload 80).
    let root_rel = alloc_cell(out, &mut next, 80)?;
    let root_at = 0x1000 + root_rel as usize + 4;
    out[root_at..root_at + 2].copy_from_slice(b"nk");
    put16(out, root_at + 2, 0x0004); // KEY_HIVE_ENTRY
    put32(out, root_at + 20, u32::MAX); // parent = none
    put32(out, root_at + 24, 1); // SubKeyCount (LF)
    put32(out, root_at + 40, 0); // ValuesCount
    put32(out, root_at + 44, u32::MAX); // Values = none

    // LF list for root (1 entry: Machine).
    let lf_rel = alloc_cell(out, &mut next, 12)?;
    let lf_at = 0x1000 + lf_rel as usize + 4;
    out[lf_at..lf_at + 2].copy_from_slice(b"lf");
    put16(out, lf_at + 2, 1);
    // Entry offset patched once Machine nk is allocated; hash now.
    out[lf_at + 8..lf_at + 12].copy_from_slice(b"MACH");

    // Machine nk (name "Machine", 1 value, shared sk).
    let machine_rel = alloc_cell(out, &mut next, 80 + 14)?;
    let m_at = 0x1000 + machine_rel as usize + 4;
    out[m_at..m_at + 2].copy_from_slice(b"nk");
    put32(out, m_at + 20, root_rel); // parent
    put32(out, m_at + 24, 0); // no subkeys
    put32(out, m_at + 40, 1); // ValuesCount
    put16(out, m_at + 76, 14); // NameLength (UTF-16 bytes)
    for (i, u) in [b'M', b'a', b'c', b'h', b'i', b'n', b'e']
        .iter()
        .enumerate()
    {
        put16(out, m_at + 80 + i * 2, *u as u16);
    }
    // LF entry → Machine nk offset.
    put32(out, lf_at + 4, machine_rel);
    // Root links.
    put32(out, root_at + 32, lf_rel);

    // VK list cell (one u32).
    let list_rel = alloc_cell(out, &mut next, 4)?;
    let list_at = 0x1000 + list_rel as usize + 4;
    put32(out, m_at + 44, list_rel);

    // VK cell: name "InstallPath" ANSI (flags=1).
    let vk_rel = alloc_cell(out, &mut next, 20 + 11)?;
    let vk_at = 0x1000 + vk_rel as usize + 4;
    out[vk_at..vk_at + 2].copy_from_slice(b"vk");
    put16(out, vk_at + 2, 11); // NameLength
    put32(out, vk_at + 12, 1); // Type REG_SZ
    put16(out, vk_at + 16, 1); // Flags: ASCII name
    out[vk_at + 20..vk_at + 31].copy_from_slice(b"InstallPath");
    put32(out, list_at, vk_rel);

    // Data cell: UTF-16LE "C:\NTOS\0".
    let text: [u16; 8] = [
        b'C' as u16,
        b':' as u16,
        b'\\' as u16,
        b'N' as u16,
        b'T' as u16,
        b'O' as u16,
        b'S' as u16,
        0,
    ];
    let data_rel = alloc_cell(out, &mut next, 16)?;
    let data_at = 0x1000 + data_rel as usize + 4;
    for (i, u) in text.iter().enumerate() {
        put16(out, data_at + i * 2, *u);
    }
    put32(out, vk_at + 4, 16); // DataLength
    put32(out, vk_at + 8, data_rel); // DataOffset

    // --- SYSTEM subtree (LiberNT/ReactOS convention): -------------
    // Machine\SYSTEM\Select (Current/Default/LastKnownGood/AutoSelect
    // REG_DWORD = 1) + Machine\SYSTEM\ControlSet001\{Control,Services}.
    // Machine gains one subkey (SYSTEM) with its own LF list.
    let system_rel = alloc_cell(out, &mut next, 80 + 12)?;
    let system_at = 0x1000 + system_rel as usize + 4;
    nk_header(out, system_at, machine_rel, 2, 0);
    nk_name(out, system_at, "SYSTEM");

    let machine_lf_rel = alloc_cell(out, &mut next, 12)?;
    let machine_lf_at = 0x1000 + machine_lf_rel as usize + 4;
    lf_header(out, machine_lf_at, 1);
    lf_entry(out, machine_lf_at, 0, system_rel, b"SYST");
    put32(out, m_at + 24, 1); // Machine SubKeyCount
    put32(out, m_at + 32, machine_lf_rel); // Machine SubKeyList

    let system_lf_rel = alloc_cell(out, &mut next, 20)?;
    let system_lf_at = 0x1000 + system_lf_rel as usize + 4;
    lf_header(out, system_lf_at, 2);
    put32(out, system_at + 32, system_lf_rel);

    // Select key with its four DWORD values (all 1).
    let select_rel = alloc_cell(out, &mut next, 80 + 12)?;
    let select_at = 0x1000 + select_rel as usize + 4;
    nk_header(out, select_at, system_rel, 0, 4);
    nk_name(out, select_at, "Select");
    lf_entry(out, system_lf_at, 0, select_rel, b"SELE");

    let sel_list_rel = alloc_cell(out, &mut next, 16)?;
    let sel_list_at = 0x1000 + sel_list_rel as usize + 4;
    put32(out, select_at + 44, sel_list_rel);
    for (idx, vname) in ["Current", "Default", "LastKnownGood", "AutoSelect"]
        .iter()
        .enumerate()
    {
        let vk_rel = alloc_cell(out, &mut next, 20 + vname.len())?;
        let vk_at = 0x1000 + vk_rel as usize + 4;
        let vdata_rel = alloc_cell(out, &mut next, 4)?;
        let vdata_at = 0x1000 + vdata_rel as usize + 4;
        vk_header(out, vk_at, vname, 4, 4, vdata_rel); // REG_DWORD
        put32(out, vdata_at, 1);
        put32(out, sel_list_at + idx * 4, vk_rel);
    }

    // ControlSet001 with Control + Services stubs.
    let cs_rel = alloc_cell(out, &mut next, 80 + 26)?;
    let cs_at = 0x1000 + cs_rel as usize + 4;
    nk_header(out, cs_at, system_rel, 2, 0);
    nk_name(out, cs_at, "ControlSet001");
    lf_entry(out, system_lf_at, 1, cs_rel, b"CONT");

    let cs_lf_rel = alloc_cell(out, &mut next, 20)?;
    let cs_lf_at = 0x1000 + cs_lf_rel as usize + 4;
    lf_header(out, cs_lf_at, 2);
    put32(out, cs_at + 32, cs_lf_rel);

    let control_rel = alloc_cell(out, &mut next, 80 + 14)?;
    let control_at = 0x1000 + control_rel as usize + 4;
    nk_header(out, control_at, cs_rel, 0, 0);
    nk_name(out, control_at, "Control");
    lf_entry(out, cs_lf_at, 0, control_rel, b"CONT");

    let services_rel = alloc_cell(out, &mut next, 80 + 16)?;
    let services_at = 0x1000 + services_rel as usize + 4;
    nk_header(out, services_at, cs_rel, 0, 0);
    nk_name(out, services_at, "Services");
    lf_entry(out, cs_lf_at, 1, services_rel, b"SERV");

    // SK cell shared by root + Machine.
    // Payload: 20 (sk hdr) + 20 (descriptor) + ACL(8 + ACE 20) + 2×SID(12) = 92.
    let sk_rel = alloc_cell(out, &mut next, 92)?;
    let sk_at = 0x1000 + sk_rel as usize + 4;
    out[sk_at..sk_at + 2].copy_from_slice(b"sk");
    put32(out, sk_at + 4, u32::MAX); // prev
    put32(out, sk_at + 8, u32::MAX); // next
    put32(out, sk_at + 12, 1); // active count
    put32(out, sk_at + 16, 2); // refcount
    let desc = sk_at + 20;
    out[desc] = 1; // descriptor revision
    put16(out, desc + 2, 0x8004); // SELF_RELATIVE | DACL_PRESENT
    put32(out, desc + 4, 48); // owner offset (rel. descriptor)
    put32(out, desc + 8, 60); // group offset
    put32(out, desc + 12, 0); // sacl absent
    put32(out, desc + 16, 20); // dacl offset
    let acl = desc + 20;
    out[acl] = 2; // ACL revision
    let ace_total: u16 = 20;
    put16(out, acl + 2, 8 + ace_total);
    put16(out, acl + 4, 1); // ace count
    let ace = acl + 8;
    out[ace] = 0; // ACCESS_ALLOWED
    put16(out, ace + 2, ace_total);
    // Mask: GENERIC_READ|WRITE|EXECUTE|ALL + DELETE/READ_CONTROL/WRITE_DAC/WRITE_OWNER/SYNCHRONIZE
    put32(out, ace + 4, 0xFFFF_FFFF);
    let mut sid_bytes = [0u8; 12];
    Sid::local_system().to_bytes(&mut sid_bytes)?;
    out[ace + 8..ace + 8 + 12].copy_from_slice(&sid_bytes);
    out[desc + 48..desc + 48 + 12].copy_from_slice(&sid_bytes); // owner
    out[desc + 60..desc + 60 + 12].copy_from_slice(&sid_bytes); // group
                                                                // All nks reference the sk cell.
    put32(out, root_at + 48, sk_rel);
    put32(out, m_at + 48, sk_rel);
    put32(out, system_at + 48, sk_rel);
    put32(out, select_at + 48, sk_rel);
    put32(out, cs_at + 48, sk_rel);
    put32(out, control_at + 48, sk_rel);
    put32(out, services_at + 48, sk_rel);

    // --- hbin header + regf header (fields, then checksum). ---
    out[0x1000..0x1004].copy_from_slice(b"hbin");
    put32(out, 0x1004, 0);
    put32(out, 0x1008, 0x1000);
    out[0..4].copy_from_slice(b"regf");
    put32(out, 4, 1);
    put32(out, 8, 1);
    put64(out, 12, 0); // timestamp (deterministic)
    put32(out, 0x14, 1); // major
    put32(out, 0x18, 3); // minor
    put32(out, 0x20, 1); // file format (1 = direct)
    put32(out, 0x24, root_rel);
    put32(out, 0x28, 0x1000); // HiveBinDataSize
                              // Checksum last.
    let mut xored: u32 = 0;
    let mut o = 0usize;
    while o < 0x1FC {
        xored ^= u32::from_le_bytes(out[o..o + 4].try_into().unwrap());
        o += 4;
    }
    put32(out, 0x1FC, xored);
    Ok(FILE_SIZE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_has_system_select_and_controlset() {
        let mut buf = [0u8; 0x2000];
        build_system_hive(&mut buf).unwrap();
        let mut tree = crate::RegistryTree::empty();
        // parse_hive returns the root node index (0).
        assert_eq!(crate::hive::parse_hive(&buf, &mut tree).unwrap(), 0);
        assert!(tree.find_key("\\Machine").is_some());
        assert!(tree.find_key("\\Machine\\SYSTEM\\Select").is_some());
        assert!(tree.find_key("\\Machine\\SYSTEM\\ControlSet001").is_some());
        assert!(tree
            .find_key("\\Machine\\SYSTEM\\ControlSet001\\Control")
            .is_some());
        assert!(tree
            .find_key("\\Machine\\SYSTEM\\ControlSet001\\Services")
            .is_some());
        assert!(tree.find_key("\\Machine\\SYSTEM\\Missing").is_none());
    }

    #[test]
    fn builder_output_shape() {
        let mut buf = [0u8; 0x2000];
        let len = build_system_hive(&mut buf).unwrap();
        assert_eq!(len, 0x2000);
        assert_eq!(&buf[0..4], b"regf");
        assert_eq!(&buf[0x1000..0x1004], b"hbin");
        assert!(build_system_hive(&mut [0u8; 16]).is_err());
    }
}
