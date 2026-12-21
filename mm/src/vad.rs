//! Virtual Address Descriptor tree (M3) — sorted interval list.
//!
//! A full balanced VAD tree (AVL, as in NT) is overkill at boot scale;
//! this fixed-capacity sorted array preserves the VAD *semantics*
//! (non-overlapping committed ranges with protection + owner tag,
//! split/merge on partial operations) behind the same operations the
//! later AVL implementation will expose. All ranges are page-aligned
//! and canonical.

use crate::paging::{is_canonical, PageFlags};
use crate::PAGE_SIZE;
use ntabi::{KernelResult, NtStatus};

/// One committed virtual range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vad {
    pub start: u64,
    /// Exclusive.
    pub end: u64,
    pub flags: PageFlags,
    /// Owner tag (e.g. pool tag / subsystem id) for accounting/debug.
    pub tag: u32,
}

impl Vad {
    pub const fn contains(&self, addr: u64) -> bool {
        addr >= self.start && addr < self.end
    }
    pub const fn len(&self) -> u64 {
        self.end - self.start
    }
}

const EMPTY_VAD: Vad = Vad {
    start: 0,
    end: 0,
    flags: PageFlags(0),
    tag: 0,
};

/// Sorted, non-overlapping VAD list (capacity 128 ranges).
pub struct VadTree {
    vads: [Vad; 128],
    count: usize,
}

impl VadTree {
    pub const fn new() -> Self {
        Self {
            vads: [EMPTY_VAD; 128],
            count: 0,
        }
    }

    pub fn ranges(&self) -> &[Vad] {
        &self.vads[..self.count]
    }

    fn validate_range(start: u64, end: u64) -> KernelResult<()> {
        if start >= end
            || start % PAGE_SIZE != 0
            || end % PAGE_SIZE != 0
            || !is_canonical(start)
            || !is_canonical(end.saturating_sub(1))
        {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(())
    }

    /// Insert a range; overlapping inserts are rejected with
    /// `STATUS_CONFLICTING_ADDRESSES`. Adjacent ranges with identical
    /// flags+tag coalesce.
    pub fn insert(&mut self, vad: Vad) -> KernelResult<()> {
        Self::validate_range(vad.start, vad.end)?;
        vad.flags.validate_wx()?;
        for other in &self.vads[..self.count] {
            if vad.start < other.end && other.start < vad.end {
                return Err(NtStatus::CONFLICTING_ADDRESSES);
            }
        }
        if self.count >= self.vads.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        // Sorted insertion position.
        let mut pos = self.count;
        while pos > 0 && self.vads[pos - 1].start > vad.start {
            self.vads[pos] = self.vads[pos - 1];
            pos -= 1;
        }
        self.vads[pos] = vad;
        self.count += 1;
        self.coalesce();
        Ok(())
    }

    /// Merge pass: fold adjacent same-flags+tag ranges.
    fn coalesce(&mut self) {
        let mut out = 0usize;
        for i in 0..self.count {
            let cur = self.vads[i];
            if out > 0 {
                let prev = &mut self.vads[out - 1];
                if prev.end == cur.start && prev.flags == cur.flags && prev.tag == cur.tag {
                    prev.end = cur.end;
                    continue;
                }
            }
            self.vads[out] = cur;
            out += 1;
        }
        self.count = out;
    }

    /// Find the VAD containing `addr`, if any.
    pub fn find(&self, addr: u64) -> Option<&Vad> {
        self.vads[..self.count].iter().find(|v| v.contains(addr))
    }

    /// Split the range containing `addr` at `addr` (no-op at edges).
    /// Used by partial protect/free.
    pub fn split(&mut self, addr: u64) -> KernelResult<()> {
        if addr % PAGE_SIZE != 0 || !is_canonical(addr) {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let idx = match self.vads[..self.count]
            .iter()
            .position(|v| v.start < addr && addr < v.end)
        {
            Some(i) => i,
            None => return Ok(()),
        };
        if self.count >= self.vads.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        let orig = self.vads[idx];
        self.vads[idx].end = addr;
        // Shift tail right and insert the second half.
        let mut i = self.count;
        while i > idx + 1 {
            self.vads[i] = self.vads[i - 1];
            i -= 1;
        }
        self.vads[idx + 1] = Vad {
            start: addr,
            ..orig
        };
        self.count += 1;
        Ok(())
    }

    /// Remove `[start, end)` from the tree, truncating or splitting
    /// overlapped ranges (implemented as split-at-edges + drop).
    pub fn remove_range(&mut self, start: u64, end: u64) -> KernelResult<()> {
        Self::validate_range(start, end)?;
        self.split(start)?;
        self.split(end)?;
        let mut out = 0usize;
        for i in 0..self.count {
            let v = self.vads[i];
            let overlaps = v.start < end && start < v.end;
            if !overlaps {
                self.vads[out] = v;
                out += 1;
            }
        }
        self.count = out;
        Ok(())
    }

    /// Total committed bytes.
    pub fn committed_bytes(&self) -> u64 {
        self.vads[..self.count].iter().map(|v| v.len()).sum()
    }
}

impl Default for VadTree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vad(start: u64, end: u64) -> Vad {
        Vad {
            start,
            end,
            flags: PageFlags::kernel_data(),
            tag: 7,
        }
    }

    #[test]
    fn insert_find_overlap() {
        let mut t = VadTree::new();
        t.insert(vad(0x4000, 0x6000)).unwrap();
        assert!(t.find(0x4000).is_some());
        assert!(t.find(0x5FFF).is_some());
        assert!(t.find(0x6000).is_none());
        assert!(t.find(0x3FFF).is_none());
        // Overlaps rejected (both directions).
        assert_eq!(
            t.insert(vad(0x5000, 0x7000)).unwrap_err(),
            NtStatus::CONFLICTING_ADDRESSES
        );
        assert_eq!(
            t.insert(vad(0x2000, 0x5000)).unwrap_err(),
            NtStatus::CONFLICTING_ADDRESSES
        );
        // Fully contained also rejected.
        assert!(t.insert(vad(0x4000, 0x5000)).is_err());
        assert_eq!(t.committed_bytes(), 0x2000);
    }

    #[test]
    fn adjacent_merge_same_flags_tag() {
        let mut t = VadTree::new();
        t.insert(vad(0x4000, 0x5000)).unwrap();
        t.insert(vad(0x5000, 0x6000)).unwrap(); // same flags+tag: coalesces
        assert_eq!(t.ranges().len(), 1);
        assert_eq!(t.ranges()[0].end, 0x6000);
        // Different tag does not merge.
        let other = Vad {
            tag: 9,
            ..vad(0x6000, 0x7000)
        };
        t.insert(other).unwrap();
        assert_eq!(t.ranges().len(), 2);
    }

    #[test]
    fn split_and_remove_partial() {
        let mut t = VadTree::new();
        t.insert(vad(0x4000, 0xA000)).unwrap();
        t.split(0x6000).unwrap();
        assert_eq!(t.ranges().len(), 2);
        assert_eq!(t.ranges()[0].end, 0x6000);
        assert_eq!(t.ranges()[1].start, 0x6000);
        // Split at an edge is a no-op.
        t.split(0x4000).unwrap();
        assert_eq!(t.ranges().len(), 2);
        // Remove the middle: splits into two survivors.
        t.remove_range(0x5000, 0x7000).unwrap();
        assert_eq!(t.ranges().len(), 2);
        assert!(t.find(0x4000).is_some());
        assert!(t.find(0x5FFF).is_none());
        assert!(t.find(0x7000).is_some());
        assert_eq!(t.committed_bytes(), 0x1000 + 0x3000);
        // Remove everything.
        t.remove_range(0x4000, 0xA000).unwrap();
        assert_eq!(t.ranges().len(), 0);
    }

    #[test]
    fn validation_rejects_bad_ranges() {
        let mut t = VadTree::new();
        assert!(t.insert(vad(0x4001, 0x6000)).is_err()); // unaligned
        assert!(t.insert(vad(0x6000, 0x6000)).is_err()); // empty
        assert!(t.insert(vad(0x6000, 0x4000)).is_err()); // reversed
        assert!(t
            .insert(vad(0x0000_8000_0000_0000, 0x0000_8000_0000_1000))
            .is_err()); // non-canonical
        let rwx = Vad {
            flags: PageFlags(0x3),
            ..vad(0x4000, 0x6000)
        };
        assert!(t.insert(rwx).is_err()); // W^X
    }
}
