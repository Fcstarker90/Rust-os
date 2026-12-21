//! Object namespace path normalization (M5).
//!
//! NT object names are absolute (`\...`) or relative to a current
//! directory. This module normalizes into a fixed 256-byte buffer
//! (no allocation): duplicate separators collapse, `.` components
//! vanish, `..` pops one component (pinned at root), and each
//! component must be 1..=64 printable ASCII bytes (non-ASCII object
//! names are a tracked M5 limitation — see STATE.md; NT accepts
//! UTF-16 names, we reject rather than mojibake).

use ntabi::{KernelResult, NtStatus};

/// Maximum normalized path length in bytes.
pub const MAX_PATH_BYTES: usize = 256;
/// Maximum single component length.
pub const MAX_COMPONENT_BYTES: usize = 64;

/// Fixed-buffer object path (ASCII subset, see module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectPathBuf {
    buf: [u8; MAX_PATH_BYTES],
    len: usize,
}

impl ObjectPathBuf {
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_PATH_BYTES],
            len: 0,
        }
    }

    pub const fn root() -> Self {
        let mut p = Self::new();
        p.buf[0] = b'\\';
        p.len = 1;
        p
    }

    pub fn as_str(&self) -> &str {
        // SAFETY (internal invariant): contents are only ever written
        // by validated ASCII pushes in this module.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_root(&self) -> bool {
        self.len == 1 && self.buf[0] == b'\\'
    }

    fn push_byte(&mut self, b: u8) -> KernelResult<()> {
        if self.len >= MAX_PATH_BYTES {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.buf[self.len] = b;
        self.len += 1;
        Ok(())
    }

    /// Pop the last component (keeping a lone root backslash).
    fn pop_component(&mut self) {
        if self.is_root() {
            return;
        }
        while self.len > 1 && self.buf[self.len - 1] != b'\\' {
            self.len -= 1;
        }
        // Drop the separator too, unless that would empty the path.
        if self.len > 1 {
            self.len -= 1;
        }
    }

    fn push_component(&mut self, component: &[u8]) -> KernelResult<()> {
        if component.is_empty() || component.len() > MAX_COMPONENT_BYTES {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        for &b in component {
            if !(0x21..=0x7E).contains(&b) {
                // Printable ASCII only in M5 (space and controls rejected;
                // space is legal in NT names — tracked limitation).
                return Err(NtStatus::INVALID_PARAMETER);
            }
        }
        if !self.is_root() {
            self.push_byte(b'\\')?;
        } else if self.len == 0 {
            self.push_byte(b'\\')?;
        }
        for &b in component {
            self.push_byte(b)?;
        }
        Ok(())
    }
}

impl Default for ObjectPathBuf {
    fn default() -> Self {
        Self::new()
    }
}

/// Normalize `input` against `current_dir` (itself normalized, or
/// `None` for root). See module docs for the rules.
pub fn normalize_object_path(
    input: &str,
    current_dir: Option<&ObjectPathBuf>,
) -> KernelResult<ObjectPathBuf> {
    if input.is_empty() {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let mut out = if let Some(first) = input.bytes().next() {
        if first == b'\\' {
            ObjectPathBuf::root()
        } else {
            current_dir.copied().unwrap_or_else(ObjectPathBuf::root)
        }
    } else {
        ObjectPathBuf::root()
    };
    if input == "\\" {
        return Ok(ObjectPathBuf::root());
    }
    for component in input.split('\\') {
        if component.is_empty() || component == "." {
            continue;
        }
        if component == ".." {
            out.pop_component();
            continue;
        }
        out.push_component(component.as_bytes())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(input: &str, current: Option<&ObjectPathBuf>) -> String {
        normalize_object_path(input, current)
            .unwrap()
            .as_str()
            .to_owned()
    }
    // to_owned/format need std in tests only; std is linked by the harness.
    use std::borrow::ToOwned;
    use std::format;
    use std::string::String;

    #[test]
    fn absolute_and_relative() {
        assert_eq!(norm("\\Device\\Serial0", None), "\\Device\\Serial0");
        assert_eq!(norm("\\", None), "\\");
        let dev = normalize_object_path("\\Device", None).unwrap();
        assert_eq!(norm("Serial0", Some(&dev)), "\\Device\\Serial0");
        assert_eq!(norm("Sub\\Thing", Some(&dev)), "\\Device\\Sub\\Thing");
    }

    #[test]
    fn collapse_dots_and_separators() {
        assert_eq!(norm("\\\\Device\\\\Serial0", None), "\\Device\\Serial0");
        assert_eq!(norm("\\Device\\.\\Serial0", None), "\\Device\\Serial0");
        assert_eq!(
            norm("\\Device\\Foo\\..\\Serial0", None),
            "\\Device\\Serial0"
        );
        assert_eq!(norm("\\..\\Device", None), "\\Device"); // pinned at root
        assert_eq!(norm("\\Device\\", None), "\\Device"); // trailing sep dropped
    }

    #[test]
    fn rejects_bad_components() {
        assert!(normalize_object_path("", None).is_err());
        let long = format!("\\{}", "x".repeat(65));
        assert!(normalize_object_path(&long, None).is_err());
        assert!(normalize_object_path("\\Bad Name", None).is_err()); // space (M5 limitation)
        assert!(normalize_object_path("\\Bad\x01Name", None).is_err());
        assert!(normalize_object_path("\\café", None).is_err()); // non-ASCII (M5 limitation)
        let huge = format!("\\{}", "a\\".repeat(200));
        assert!(normalize_object_path(&huge, None).is_err()); // > 256 bytes total
    }
}
