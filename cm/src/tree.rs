//! In-memory registry tree (M9): key nodes, values, path lookup with
//! case-insensitive ASCII name matching (NT registry semantics for
//! the ASCII subset; non-ASCII folds via lossy decode — see `name`).

use ntabi::{KernelResult, NtStatus};
use se::SecurityDescriptor;

/// Maximum tree nodes (early kernel; struct is a few hundred KiB —
/// sized so by-value returns stay stack-safe).
pub const MAX_NODES: usize = 64;
/// Maximum values per key.
pub const MAX_VALUES: usize = 8;
/// Maximum value data bytes kept in-memory (larger imports fail
/// closed with `STATUS_BUFFER_TOO_SMALL`, S12).
pub const MAX_VALUE_DATA: usize = 128;
/// Maximum key/value name bytes (UTF-8 lossy form).
pub const MAX_NAME_BYTES: usize = 128;

/// Fixed name buffer (UTF-8 lossy, no allocation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameBuf {
    buf: [u8; MAX_NAME_BYTES],
    len: usize,
}

impl NameBuf {
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_NAME_BYTES],
            len: 0,
        }
    }

    pub fn from_str(s: &str) -> KernelResult<Self> {
        let mut out = Self::new();
        out.push_str(s)?;
        Ok(out)
    }

    pub fn push_str(&mut self, s: &str) -> KernelResult<()> {
        if self.len + s.len() > MAX_NAME_BYTES {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.buf[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }

    pub fn push(&mut self, b: u8) -> KernelResult<()> {
        if self.len >= MAX_NAME_BYTES {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.buf[self.len] = b;
        self.len += 1;
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// ASCII case-insensitive comparison (registry name semantics).
    pub fn eq_ignore_ascii_case(&self, other: &NameBuf) -> bool {
        self.len == other.len
            && self
                .as_bytes()
                .iter()
                .zip(other.as_bytes().iter())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }
}

impl Default for NameBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Decode UTF-16LE units lossily into a NameBuf: BMP scalar values
/// encode as UTF-8; lone surrogates → U+FFFD. Deterministic and
/// allocation-free (names compare through this same fold on both
/// import and query paths, so equality is consistent).
pub fn decode_utf16_lossy(units: &[u16]) -> KernelResult<NameBuf> {
    let mut out = NameBuf::new();
    let mut i = 0usize;
    while i < units.len() {
        let u = units[i];
        i += 1;
        let scalar: u32 = if (0xD800..0xDC00).contains(&u) {
            // High surrogate: try pair.
            if i < units.len() && (0xDC00..0xE000).contains(&units[i]) {
                let lo = units[i] as u32;
                i += 1;
                0x1_0000 + (((u as u32) - 0xD800) << 10) + (lo - 0xDC00)
            } else {
                0xFFFD
            }
        } else if (0xDC00..0xE000).contains(&u) {
            0xFFFD
        } else {
            u as u32
        };
        let ch = char::from_u32(scalar).unwrap_or('\u{FFFD}');
        let mut tmp = [0u8; 4];
        out.push_str(ch.encode_utf8(&mut tmp))?;
    }
    Ok(out)
}

/// REG_* value types (winnt.h values).
pub mod reg_type {
    pub const REG_SZ: u32 = 1;
    pub const REG_EXPAND_SZ: u32 = 2;
    pub const REG_BINARY: u32 = 3;
    pub const REG_DWORD: u32 = 4;
    pub const REG_MULTI_SZ: u32 = 7;
}

/// One registry value.
#[derive(Clone, Copy, Debug)]
pub struct ValueEntry {
    pub name: NameBuf,
    /// `REG_*` type.
    pub ty: u32,
    pub data: [u8; MAX_VALUE_DATA],
    pub data_len: usize,
}

impl ValueEntry {
    pub const fn new() -> Self {
        Self {
            name: NameBuf::new(),
            ty: 0,
            data: [0; MAX_VALUE_DATA],
            data_len: 0,
        }
    }
}

/// One key node in the in-memory tree.
#[derive(Clone, Copy, Debug)]
pub struct KeyNode {
    pub name: NameBuf,
    pub parent: Option<usize>,
    pub first_child: Option<usize>,
    pub next_sibling: Option<usize>,
    pub values: [ValueEntry; MAX_VALUES],
    pub value_count: usize,
    /// Parsed security descriptor (None = no sk record → fail-closed
    /// access; see hive import notes).
    pub security: Option<SecurityDescriptor>,
}

impl KeyNode {
    pub const fn new() -> Self {
        Self {
            name: NameBuf::new(),
            parent: None,
            first_child: None,
            next_sibling: None,
            values: [ValueEntry::new(); MAX_VALUES],
            value_count: 0,
            security: None,
        }
    }

    pub fn get_value(&self, name: &NameBuf) -> Option<&ValueEntry> {
        self.values[..self.value_count]
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(name))
    }

    pub fn set_value(&mut self, name: NameBuf, ty: u32, data: &[u8]) -> KernelResult<()> {
        if data.len() > MAX_VALUE_DATA {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        if let Some(existing) = self.values[..self.value_count]
            .iter_mut()
            .find(|v| v.name.eq_ignore_ascii_case(&name))
        {
            existing.ty = ty;
            existing.data[..data.len()].copy_from_slice(data);
            existing.data_len = data.len();
            return Ok(());
        }
        if self.value_count >= MAX_VALUES {
            return Err(NtStatus::NO_MEMORY);
        }
        let slot = &mut self.values[self.value_count];
        *slot = ValueEntry {
            name,
            ty,
            data: [0; MAX_VALUE_DATA],
            data_len: data.len(),
        };
        slot.data[..data.len()].copy_from_slice(data);
        self.value_count += 1;
        Ok(())
    }
}

/// The in-memory registry tree (single hive in M9.1).
pub struct RegistryTree {
    pub nodes: [KeyNode; MAX_NODES],
    pub node_count: usize,
    pub root: usize,
}

impl RegistryTree {
    /// Empty tree with just the root node (name "", null-DACL SYSTEM
    /// descriptor — deliberately grant-all *for trees we created*;
    /// imported roots keep their parsed descriptor instead).
    pub fn new_system() -> Self {
        let mut tree = Self {
            nodes: [KeyNode::new(); MAX_NODES],
            node_count: 1,
            root: 0,
        };
        tree.nodes[0].security = Some(SecurityDescriptor::null_dacl(se::Sid::local_system()));
        tree
    }

    /// Empty tree shell for hive import (root overwritten by import).
    pub const fn empty() -> Self {
        Self {
            nodes: [KeyNode::new(); MAX_NODES],
            node_count: 0,
            root: 0,
        }
    }

    /// Reset to an empty tree without copying the whole arena
    /// (stale nodes beyond `node_count` are unreachable).
    pub fn reset(&mut self) {
        self.node_count = 0;
        self.root = 0;
    }

    pub fn alloc_node(&mut self, name: NameBuf) -> KernelResult<usize> {
        if self.node_count >= MAX_NODES {
            return Err(NtStatus::NO_MEMORY);
        }
        let idx = self.node_count;
        self.nodes[idx] = KeyNode {
            name,
            ..KeyNode::new()
        };
        self.node_count += 1;
        Ok(idx)
    }

    /// Link `child` under `parent` (appended as last child).
    pub fn link_child(&mut self, parent: usize, child: usize) {
        self.nodes[child].parent = Some(parent);
        match self.nodes[parent].first_child {
            None => self.nodes[parent].first_child = Some(child),
            Some(first) => {
                let mut cur = first;
                while let Some(next) = self.nodes[cur].next_sibling {
                    cur = next;
                }
                self.nodes[cur].next_sibling = Some(child);
            }
        }
    }

    pub fn child_named(&self, parent: usize, name: &NameBuf) -> Option<usize> {
        let mut cur = self.nodes[parent].first_child;
        while let Some(idx) = cur {
            if self.nodes[idx].name.eq_ignore_ascii_case(name) {
                return Some(idx);
            }
            cur = self.nodes[idx].next_sibling;
        }
        None
    }

    /// Resolve `\A\B\C` (leading slash optional) to a node index.
    pub fn find_key(&self, path: &str) -> Option<usize> {
        let mut current = self.root;
        for component in path.split('\\').filter(|c| !c.is_empty()) {
            let name = NameBuf::from_str(component).ok()?;
            current = self.child_named(current, &name)?;
        }
        Some(current)
    }

    /// Create `path` (all components) under the root; returns the
    /// leaf index. Existing components are reused.
    pub fn create_key_path(&mut self, path: &str) -> KernelResult<usize> {
        let mut current = self.root;
        for component in path.split('\\').filter(|c| !c.is_empty()) {
            let name = NameBuf::from_str(component)?;
            match self.child_named(current, &name) {
                Some(existing) => current = existing,
                None => {
                    let idx = self.alloc_node(name)?;
                    self.link_child(current, idx);
                    current = idx;
                }
            }
        }
        Ok(current)
    }

    pub fn node(&self, idx: usize) -> KernelResult<&KeyNode> {
        if idx >= self.node_count {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(&self.nodes[idx])
    }

    pub fn node_mut(&mut self, idx: usize) -> KernelResult<&mut KeyNode> {
        if idx >= self.node_count {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(&mut self.nodes[idx])
    }
}

impl Default for RegistryTree {
    fn default() -> Self {
        Self::new_system()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_lossy_decode() {
        let n = decode_utf16_lossy(&[0x48, 0x69]).unwrap();
        assert_eq!(n.as_str(), "Hi");
        // Surrogate pair U+1F600.
        let n = decode_utf16_lossy(&[0xD83D, 0xDE00]).unwrap();
        assert_eq!(n.as_str(), "\u{1F600}");
        // Lone surrogate → replacement.
        let n = decode_utf16_lossy(&[0xD83D, 0x41]).unwrap();
        assert!(n.as_str().starts_with('\u{FFFD}'));
    }

    #[test]
    fn tree_create_find_set_get() {
        let mut tree = RegistryTree::new_system();
        let idx = tree.create_key_path("\\Machine\\SOFTWARE\\NTOS").unwrap();
        assert_eq!(tree.find_key("\\Machine\\SOFTWARE\\NTOS"), Some(idx));
        assert_eq!(tree.find_key("\\machine\\software\\ntos"), Some(idx)); // case-insensitive
        assert_eq!(tree.find_key("\\Machine\\Nope"), None);
        let name = NameBuf::from_str("InstallPath").unwrap();
        tree.node_mut(idx)
            .unwrap()
            .set_value(name.clone(), reg_type::REG_SZ, b"C:\\NTOS\0")
            .unwrap();
        let v = tree.node(idx).unwrap().get_value(&name).unwrap();
        assert_eq!(v.ty, reg_type::REG_SZ);
        assert_eq!(&v.data[..v.data_len], b"C:\\NTOS\0");
        // Replace existing (case-insensitive name match).
        let alt = NameBuf::from_str("installpath").unwrap();
        tree.node_mut(idx)
            .unwrap()
            .set_value(alt, reg_type::REG_DWORD, &7u32.to_le_bytes())
            .unwrap();
        let v = tree.node(idx).unwrap().get_value(&name).unwrap();
        assert_eq!(v.ty, reg_type::REG_DWORD);
        assert_eq!(tree.node(idx).unwrap().value_count, 1);
    }
}
