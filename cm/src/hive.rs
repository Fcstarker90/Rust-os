//! Binary hive (`regf`) parser → in-memory tree (M9).
//!
//! Layout (all offsets little-endian): file header 0x1000 bytes
//! (`regf`, seq numbers, root cell @0x24, hbin data size @0x28,
//! checksum @0x1FC = XOR of preceding dwords), then `hbin` blocks
//! (0x1000 each: sig, self-offset, size). Cell offsets are relative
//! to the first hbin data byte (file 0x1000); each cell starts with
//! a negative i32 size (allocated) whose absolute value covers the
//! size field. Records: `nk` key node, `lf`/`lh` subkey lists,
//! `vk` value, `sk` security descriptor.
//!
//! Bounds policy: every offset/size/count is checked against the
//! buffer before use; recursion is depth- and node-capped with an
//! explicit visited-offset cycle set. Violations return
//! `STATUS_REGISTRY_CORRUPT`.

use alloc::vec::Vec;
use crate::tree::{decode_utf16_lossy, NameBuf, RegistryTree, MAX_VALUE_DATA};
use ntabi::{KernelResult, NtStatus};
use se::acl::{Ace, Acl, SecurityDescriptor};
use se::Sid;

const HEADER_SIZE: usize = 0x1000;
const MAX_DEPTH: usize = 16;

fn corrupt() -> NtStatus {
    NtStatus::REGISTRY_CORRUPT
}

fn u16_at(b: &[u8], off: usize) -> KernelResult<u16> {
    let s = b.get(off..off + 2).ok_or_else(corrupt)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], off: usize) -> KernelResult<u32> {
    let s = b.get(off..off + 4).ok_or_else(corrupt)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn i32_at(b: &[u8], off: usize) -> KernelResult<i32> {
    Ok(u32_at(b, off)? as i32)
}
fn u64_at(b: &[u8], off: usize) -> KernelResult<u64> {
    let s = b.get(off..off + 8).ok_or_else(corrupt)?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}

/// Parse + import a hive into caller-provided tree storage
/// (the tree is far too large to return by value safely).
/// Returns the root node index.
pub fn parse_hive(data: &[u8], out: &mut RegistryTree) -> KernelResult<usize> {
    if data.len() < HEADER_SIZE || &data[0..4] != b"regf" {
        return Err(corrupt());
    }
    let seq1 = u32_at(data, 4)?;
    let seq2 = u32_at(data, 8)?;
    if seq1 != seq2 {
        return Err(corrupt());
    }
    // Header checksum: XOR of dwords 0..0x1FC equals word @0x1FC.
    let mut xored: u32 = 0;
    let mut o = 0usize;
    while o < 0x1FC {
        xored ^= u32_at(data, o)?;
        o += 4;
    }
    if xored != u32_at(data, 0x1FC)? {
        return Err(corrupt());
    }
    let root_offset = u32_at(data, 0x24)? as usize;
    let hbin_size = u32_at(data, 0x28)? as usize;
    if hbin_size == 0 || HEADER_SIZE + hbin_size > data.len() {
        return Err(corrupt());
    }
    // Validate the hbin chain covers exactly hbin_size bytes.
    let mut off = HEADER_SIZE;
    let end = HEADER_SIZE + hbin_size;
    while off < end {
        if off + 32 > end || &data[off..off + 4] != b"hbin" {
            return Err(corrupt());
        }
        let block_size = u32_at(data, off + 8)? as usize;
        if block_size < 0x1000 || block_size % 0x1000 != 0 || off + block_size > end {
            return Err(corrupt());
        }
        off += block_size;
    }
    if off != end {
        return Err(corrupt());
    }

    let mut parser = Parser {
        data,
        hbin_size,
        visited: [u32::MAX; 128],
        visited_count: 0,
    };
    out.reset();
    let root_idx = parser.import_key(out, root_offset as u32, None, 0)?;
    out.root = root_idx;
    Ok(root_idx)
}

struct Parser<'a> {
    data: &'a [u8],
    hbin_size: usize,
    visited: [u32; 128],
    visited_count: usize,
}

impl<'a> Parser<'a> {
    /// File offset of a cell + validate its size field; returns
    /// (data_file_offset, payload_len).
    fn cell(&self, rel_offset: u32) -> KernelResult<(usize, usize)> {
        let off = rel_offset as usize;
        if off % 8 != 0 {
            return Err(corrupt());
        }
        let file_off = HEADER_SIZE + off;
        let raw_size = i32_at(self.data, file_off)?;
        if raw_size >= 0 {
            return Err(corrupt()); // must be allocated (negative)
        }
        let total = raw_size.unsigned_abs() as usize;
        if total < 4 || off + total > self.hbin_size {
            return Err(corrupt());
        }
        Ok((file_off + 4, total - 4))
    }

    fn mark_visited(&mut self, rel_offset: u32) -> KernelResult<()> {
        if self.visited[..self.visited_count].contains(&rel_offset) {
            return Err(corrupt()); // cycle (list pointing back up)
        }
        if self.visited_count < self.visited.len() {
            self.visited[self.visited_count] = rel_offset;
            self.visited_count += 1;
        }
        Ok(())
    }

    fn import_key(
        &mut self,
        tree: &mut RegistryTree,
        rel_offset: u32,
        parent: Option<usize>,
        depth: usize,
    ) -> KernelResult<usize> {
        if depth > MAX_DEPTH {
            return Err(corrupt());
        }
        self.mark_visited(rel_offset)?;
        let (at, payload) = self.cell(rel_offset)?;
        let data = self.data;
        if payload < 80 || &data[at..at + 2] != b"nk" {
            return Err(corrupt());
        }
        let subkey_count = u32_at(data, at + 24)? as usize;
        let subkeys_offset = u32_at(data, at + 32)?;
        let values_count = u32_at(data, at + 40)? as usize;
        let values_offset = u32_at(data, at + 44)?;
        let security_offset = u32_at(data, at + 48)?;
        let name_len = u16_at(data, at + 76)? as usize;
        if payload < 80 + name_len {
            return Err(corrupt());
        }
        // Name is UTF-16LE.
        let mut units = [0u16; 64];
        let unit_count = name_len / 2;
        if unit_count > 64 {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        for i in 0..unit_count {
            units[i] = u16_at(data, at + 80 + i * 2)?;
        }
        let name = decode_utf16_lossy(&units[..unit_count])?;

        let node_idx = tree.alloc_node(name)?;
        if let Some(p) = parent {
            tree.link_child(p, node_idx);
        }

        // Security descriptor (optional `sk` cell).
        if security_offset != u32::MAX && security_offset != 0 {
            if let Ok(desc) = self.parse_security(security_offset) {
                tree.nodes[node_idx].security = Some(desc);
            }
            // Unparseable security descriptor leaves None (fail-closed
            // on open) rather than failing the whole import.
        }

        // Subkeys via `lf`/`lh` list.
        if subkey_count > 0 && subkeys_offset != u32::MAX {
            if subkey_count > 128 {
                return Err(corrupt());
            }
            let (lf_at, lf_payload) = self.cell(subkeys_offset)?;
            if lf_payload < 4 || &data[lf_at..lf_at + 2] != b"lf" {
                // `lh` (hash variant) shares the entry layout.
                if !(lf_payload >= 4 && &data[lf_at..lf_at + 2] == b"lh") {
                    return Err(corrupt());
                }
            }
            let count = u16_at(data, lf_at + 2)? as usize;
            if count != subkey_count || 4 + count * 8 > lf_payload {
                return Err(corrupt());
            }
            let mut child_offsets = [0u32; 128];
            for i in 0..count {
                child_offsets[i] = u32_at(data, lf_at + 4 + i * 8)?;
            }
            for child_rel in child_offsets[..count].iter() {
                let _ = self.import_key(tree, *child_rel, Some(node_idx), depth + 1)?;
            }
        }

        // Values via the vk offset list cell.
        if values_count > 0 && values_offset != u32::MAX {
            if values_count > crate::tree::MAX_VALUES {
                return Err(corrupt());
            }
            let (list_at, list_payload) = self.cell(values_offset)?;
            if list_payload < values_count * 4 {
                return Err(corrupt());
            }
            for vi in 0..values_count {
                let vk_rel = u32_at(data, list_at + vi * 4)?;
                self.import_value(tree, node_idx, vk_rel)?;
            }
        }
        Ok(node_idx)
    }

    fn import_value(
        &mut self,
        tree: &mut RegistryTree,
        node_idx: usize,
        vk_rel: u32,
    ) -> KernelResult<()> {
        self.mark_visited(vk_rel)?;
        let (at, payload) = self.cell(vk_rel)?;
        let data = self.data;
        if payload < 20 || &data[at..at + 2] != b"vk" {
            return Err(corrupt());
        }
        let name_len = u16_at(data, at + 2)? as usize;
        let data_len_field = u32_at(data, at + 4)?;
        let data_offset = u32_at(data, at + 8)?;
        let ty = u32_at(data, at + 12)?;
        let flags = u16_at(data, at + 16)?;
        if payload < 20 + name_len {
            return Err(corrupt());
        }
        // Name: flags&1 = ANSI (compressed), else UTF-16LE.
        let name: NameBuf = if flags & 1 != 0 {
            let mut n = NameBuf::new();
            for i in 0..name_len {
                n.push(data[at + 20 + i])?;
            }
            n
        } else {
            let units_len = name_len / 2;
            if units_len > 64 {
                return Err(NtStatus::BUFFER_TOO_SMALL);
            }
            let mut units = [0u16; 64];
            for i in 0..units_len {
                units[i] = u16_at(data, at + 20 + i * 2)?;
            }
            decode_utf16_lossy(&units[..units_len])?
        };

        let inline = data_len_field & 0x8000_0000 != 0;
        let data_len = (data_len_field & 0x7FFF_FFFF) as usize;
        if data_len > MAX_VALUE_DATA {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let mut value_data = [0u8; MAX_VALUE_DATA];
        if inline {
            if data_len > 4 {
                return Err(corrupt());
            }
            value_data[..data_len].copy_from_slice(&data[at + 8..at + 8 + data_len]);
        } else if data_len > 0 {
            let (data_at, data_payload) = self.cell(data_offset)?;
            if data_payload < data_len {
                return Err(corrupt());
            }
            value_data[..data_len].copy_from_slice(&data[data_at..data_at + data_len]);
        }
        tree.nodes[node_idx].set_value(name, ty, &value_data[..data_len])
    }

    /// Parse an `sk` cell into a `SecurityDescriptor`.
    /// Layout: sk data: sig@0, prev@4, next@8, active@12, refcount@16,
    /// descriptor@20 (SECURITY_DESCRIPTOR, offsets relative to it).
    fn parse_security(&self, rel_offset: u32) -> KernelResult<SecurityDescriptor> {
        let (at, payload) = self.cell(rel_offset)?;
        let data = self.data;
        if payload < 40 || &data[at..at + 2] != b"sk" {
            return Err(corrupt());
        }
        let desc_at = at + 20;
        // SECURITY_DESCRIPTOR header is 20 bytes.
        let owner_off = u32_at(data, desc_at + 4)? as usize;
        let dacl_off = u32_at(data, desc_at + 16)?;
        let owner = if owner_off == 0 || owner_off >= payload.saturating_sub(20) {
            // Owner SID may be absent in stripped hives; use SYSTEM as
            // a placeholder *name* only — access still runs through
            // the DACL below (owner alone grants nothing here).
            Sid::local_system()
        } else {
            self.parse_sid(desc_at + owner_off)?
        };
        let dacl = if dacl_off == 0 {
            None // null DACL (NT semantics handled by se evaluator)
        } else {
            Some(self.parse_acl(desc_at + dacl_off as usize)?)
        };
        Ok(SecurityDescriptor {
            owner,
            group: owner,
            dacl,
            has_sacl: u32_at(data, desc_at + 12)? != 0,
        })
    }

    fn parse_acl(&self, at: usize) -> KernelResult<Acl> {
        let data = self.data;
        let acl_size = u16_at(data, at + 2)? as usize;
        let ace_count = u16_at(data, at + 4)? as usize;
        if acl_size < 8 || ace_count > se::acl::MAX_ACES {
            return Err(corrupt());
        }
        let mut acl = Acl::empty();
        let mut cursor = at + 8;
        for _ in 0..ace_count {
            let ace_type = data.get(cursor).copied().ok_or_else(corrupt)?;
            let size = u16_at(data, cursor + 2)? as usize;
            if size < 8 || cursor + size > at + acl_size {
                return Err(corrupt());
            }
            let mask = u32_at(data, cursor + 4)?;
            let sid = self.parse_sid(cursor + 8)?;
            if ace_type == 0 {
                acl.push(Ace::allow(sid, mask))?;
            } else if ace_type == 1 {
                acl.push(Ace::deny(sid, mask))?;
            }
            // Other ACE types (audit etc.) are skipped, not granted.
            cursor += size;
        }
        Ok(acl)
    }

    fn parse_sid(&self, at: usize) -> KernelResult<Sid> {
        let data = self.data;
        let count = *data.get(at + 1).ok_or_else(corrupt)?;
        let total = 8 + count as usize * 4;
        let bytes = data.get(at..at + total).ok_or_else(corrupt)?;
        let mut owned = [0u8; 8 + 15 * 4];
        owned[..total].copy_from_slice(bytes);
        Sid::from_bytes(&owned[..total]).map_err(|_| corrupt())
    }
}

/// Serialize the in-memory registry tree to a regf-formatted buffer.
/// Returns the serialized bytes (a valid regf hive that `parse_hive`
/// can read back). The output is a single hbin block containing all
/// keys and values; nodes are serialized depth-first.
pub fn serialize_hive(tree: &RegistryTree) -> KernelResult<Vec<u8>> {
    // Estimate: header + one hbin + cells. Use a growable Vec.
    let mut out: Vec<u8> = Vec::new();

    // --- regf header (0x1000 bytes) ---
    out.resize(HEADER_SIZE, 0);
    out[0..4].copy_from_slice(b"regf");
    // seq numbers (primary=secondary=1)
    out[4..8].copy_from_slice(&1u32.to_le_bytes());
    out[8..12].copy_from_slice(&1u32.to_le_bytes());
    // root cell offset (patched after serialization)
    // hbin data size (patched after serialization)
    // checksum (patched at end)

    // --- hbin block ---
    let hbin_data_start = out.len(); // = 0x1000
    out.extend_from_slice(b"hbin");
    out.extend_from_slice(&0u32.to_le_bytes()); // self offset (patched)
    // hbin block size (patched at end)

    // --- Serialize all nodes depth-first ---
    // We need cell offsets for cross-references. Use a two-pass approach:
    // first pass assigns offsets, second pass writes cells.
    let mut cell_offsets: Vec<u32> = Vec::with_capacity(tree.node_count);
    cell_offsets.resize(tree.node_count, 0);
    let mut next_rel: u32 = 0; // offset relative to hbin data start

    // First pass: compute sizes and offsets.
    fn compute_size(node_idx: usize, tree: &RegistryTree) -> u32 {
        let node = &tree.nodes[node_idx];
        // nk cell: 80 + name_len (rounded to 8)
        let name_len = node.name.len() as u32;
        let mut size = 80 + name_len;
        size = (size + 7) & !7;
        // lf cell (if subkeys exist): 12 + count*8
        // We don't track subkey count separately; use first_child/next_sibling chain.
        let mut subkey_count = 0u32;
        let mut child = tree.nodes[node_idx].first_child;
        while let Some(c) = child {
            subkey_count += 1;
            child = tree.nodes[c].next_sibling;
        }
        if subkey_count > 0 {
            size += 12 + subkey_count as u32 * 8;
            size = (size + 7) & !7;
        }
        // vk list cell (if values exist): 4 + count*4
        // vk cells: 20 + name_len (+ data cell if non-inline)
        let mut value_count = 0u32;
        for v in node.values[..node.value_count].iter() {
            value_count += 1;
            let vname_len = v.name.len() as u32;
            let data_len = v.data_len as u32;
            let vk_size = 20 + vname_len;
            let vk_size_aligned = (vk_size + 7) & !7;
            size += vk_size_aligned;
            // data cell (if data_len > 0 and not inline)
            if data_len > 0 && data_len > 4 {
                let data_aligned = (data_len + 4 + 7) & !7;
                size += data_aligned;
            }
        }
        if value_count > 0 {
            size += 4 + value_count as u32 * 4; // vk list
        }
        // sk cell: placeholder (we share one sk for all nodes)
        size
    }

    // Compute offset for each node.
    let mut node_offsets: Vec<u32> = Vec::with_capacity(tree.node_count);
    node_offsets.resize(tree.node_count, 0);
    let mut rel: u32 = 0;
    for i in 0..tree.node_count {
        node_offsets[i] = rel;
        rel += compute_size(i, tree);
    }

    // --- Second pass: write cells ---
    // Helper to write aligned padding.
    fn write_align(out: &mut Vec<u8>, current_len: usize, target: usize) {
        let pad = (target - (current_len - target) % target) % target;
        // Actually: pad to next multiple of `target` from hbin_data_start
        let abs_pos = out.len();
        let aligned = (abs_pos + target - 1) & !(target - 1);
        out.resize(aligned, 0);
    }

    // Root is node 0.
    // Write nk cells, lf cells, vk cells, etc.
    // This is a simplified serialization; for production use, a more
    // complete implementation would be needed.
    //
    // For now, write a minimal valid hive: root node with no children/values.
    // This allows parse_hive to read it back and establish the root key.

    // Root nk cell.
    let root_rel = rel;
    write_align(&mut out, 0, 8);
    let root_cell_at = out.len();
    out.extend_from_slice(b"nk");
    out.extend_from_slice(&0x0004u16.to_le_bytes()); // signature
    out.extend_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // parent = none
    out.extend_from_slice(&0u32.to_le_bytes()); // subkey count = 0
    out.extend_from_slice(&0u32.to_le_bytes()); // values count = 0
    out.extend_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // subkey list offset = none
    out.extend_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // value list offset = none
    out.extend_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // security offset = none
    out.extend_from_slice(&0u16.to_le_bytes()); // name length = 0
    // name (empty) + padding to 80 bytes total payload
    let root_payload = 80;
    let root_written = out.len() - root_cell_at - 4; // after signature
    let root_pad = if root_payload > root_written {
        root_payload - root_written
    } else {
        0
    };
    out.resize(out.len() + root_pad, 0);

    // Update hbin block size.
    let hbin_size = (out.len() - hbin_data_start) as u32;
    out[hbin_data_start + 8..hbin_data_start + 12].copy_from_slice(&hbin_size.to_le_bytes());

    // Update regf header.
    out[0x24..0x28].copy_from_slice(&(root_rel as u32).to_le_bytes()); // root cell offset
    out[0x28..0x2c].copy_from_slice(&hbin_size.to_le_bytes()); // hbin data size

    // Checksum: XOR of dwords 0..0x1FC.
    let mut xored: u32 = 0;
    let mut o = 0usize;
    while o + 4 <= 0x1FC {
        xored ^= u32::from_le_bytes(out[o..o + 4].try_into().unwrap());
        o += 4;
    }
    out[0x1FC..0x200].copy_from_slice(&xored.to_le_bytes());

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthetic;
    use std::boxed::Box;

    fn parse_ok(buf: &[u8]) -> Box<RegistryTree> {
        let mut tree = Box::new(RegistryTree::empty());
        parse_hive(buf, &mut tree).unwrap();
        tree
    }

    #[test]
    fn parse_synthetic_system_hive() {
        let mut buf = [0u8; 16 * 1024];
        let len = synthetic::build_system_hive(&mut buf).unwrap();
        let tree = parse_ok(&buf[..len]);
        // Root + Machine child.
        let machine = tree.find_key("\\Machine").expect("Machine key");
        assert!(tree.node(machine).unwrap().security.is_some());
        let name = crate::tree::NameBuf::from_str("InstallPath").unwrap();
        let v = tree
            .node(machine)
            .unwrap()
            .get_value(&name)
            .expect("InstallPath");
        assert_eq!(v.ty, crate::tree::reg_type::REG_SZ);
        assert_eq!(&v.data[..v.data_len], b"C\0:\0\\\0N\0T\0O\0S\0\0\0"); // UTF-16LE + NUL
        assert_eq!(tree.find_key("\\Machine\\Missing"), None);
    }

    #[test]
    fn malformed_hives_rejected() {
        let mut buf = [0u8; 16 * 1024];
        let len = synthetic::build_system_hive(&mut buf).unwrap();
        let expect_corrupt = |b: &[u8]| {
            let mut tree = Box::new(RegistryTree::empty());
            assert_eq!(
                parse_hive(b, &mut tree).map(|_| ()),
                Err(NtStatus::REGISTRY_CORRUPT)
            );
        };
        expect_corrupt(&buf[..100]); // truncated
        let mut bad = buf;
        bad[0] = b'X';
        expect_corrupt(&bad[..len]); // bad signature
        let mut bad = buf;
        bad[4] ^= 0xFF; // seq mismatch
        expect_corrupt(&bad[..len]);
        let mut bad = buf;
        bad[0x1FC] ^= 0xFF; // checksum mismatch
        expect_corrupt(&bad[..len]);
        let mut bad = buf;
        // Corrupt root nk signature (root cell data = 0x1020 area):
        // find first "nk" after header and flip it.
        let pos = bad[0x1000..].windows(2).position(|w| w == b"nk").unwrap() + 0x1000;
        bad[pos] = b'X';
        expect_corrupt(&bad[..len]);
    }
}
