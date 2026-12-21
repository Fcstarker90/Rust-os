//! Physical frame allocator (PFN database equivalent, M3).
//!
//! Built from the bootloader's normalized memory map: only `Usable`
//! regions are allocatable (BootServices/Loader regions contain the
//! kernel and bootloader images and are never handed out here; ACPI
//! reclaimable joins after ACPI teardown in a later milestone).
//! Frames below 1 MiB are excluded (BIOS/real-mode residue).
//!
//! Allocation is bump-per-range plus a freed-frame stack — deliberately
//! simple and deterministic for early boot; the PFN database with
//! per-frame state arrives with demand paging (M6).

use crate::PAGE_SIZE;
use bootinfo::{MemoryRegion, MemoryRegionKind};
use ntabi::{KernelResult, NtStatus};

/// Physical pages are never handed out below this address.
const LOW_MEMORY_FLOOR: u64 = 0x10_0000; // 1 MiB

#[derive(Clone, Copy, Debug)]
struct FrameRange {
    start: u64,
    end: u64, // exclusive
    next: u64,
}

const EMPTY_RANGE: FrameRange = FrameRange {
    start: 0,
    end: 0,
    next: 0,
};

/// Snapshot of allocator accounting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameStats {
    pub total_frames: u64,
    pub allocated_frames: u64,
    pub free_frames: u64,
    pub usable_ranges: usize,
}

/// Range-bump + free-list physical frame allocator (no allocation,
/// fixed capacity: 32 ranges, 4096 remembered freed frames).
pub struct FrameAllocator {
    ranges: [FrameRange; 32],
    range_count: usize,
    current: usize,
    freed: [u64; 4096],
    freed_count: usize,
    allocated_count: u64,
    total_frames: u64,
}

impl FrameAllocator {
    pub const fn new_empty() -> Self {
        Self {
            ranges: [EMPTY_RANGE; 32],
            range_count: 0,
            current: 0,
            freed: [0; 4096],
            freed_count: 0,
            allocated_count: 0,
            total_frames: 0,
        }
    }

    /// (Re)initialize from a normalized BootInfo memory map (must be
    /// sorted by start, as `validate_boot_info` guarantees).
    /// `STATUS_BUFFER_TOO_SMALL` if more than 32 usable ranges appear.
    pub fn init(&mut self, regions: &[MemoryRegion]) -> KernelResult<()> {
        *self = Self::new_empty();
        for region in regions {
            if region.kind != MemoryRegionKind::Usable {
                continue;
            }
            let start = align_up(region.start.max(LOW_MEMORY_FLOOR), PAGE_SIZE);
            let end = align_down(region.end, PAGE_SIZE);
            if end <= start {
                continue;
            }
            if self.range_count >= self.ranges.len() {
                return Err(NtStatus::BUFFER_TOO_SMALL);
            }
            self.ranges[self.range_count] = FrameRange {
                start,
                end,
                next: start,
            };
            self.range_count += 1;
            self.total_frames += (end - start) / PAGE_SIZE;
        }
        Ok(())
    }

    /// Allocate one 4 KiB frame; returns its physical address.
    /// Freed frames are reused first (LIFO).
    pub fn alloc_frame(&mut self) -> KernelResult<u64> {
        if self.freed_count > 0 {
            self.freed_count -= 1;
            self.allocated_count += 1;
            return Ok(self.freed[self.freed_count]);
        }
        while self.current < self.range_count {
            let range = &mut self.ranges[self.current];
            if range.next < range.end {
                let phys = range.next;
                range.next += PAGE_SIZE;
                self.allocated_count += 1;
                return Ok(phys);
            }
            self.current += 1;
        }
        Err(NtStatus::NO_MEMORY)
    }

    /// Allocate `count` physically contiguous frames (bump only; freed
    /// frames are not coalesced into runs in this early allocator).
    pub fn alloc_frames(&mut self, count: u64) -> KernelResult<u64> {
        if count == 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let bytes = count
            .checked_mul(PAGE_SIZE)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        for i in self.current..self.range_count {
            let range = &mut self.ranges[i];
            if range.next + bytes <= range.end && range.next + bytes >= range.next {
                let phys = range.next;
                range.next += bytes;
                self.allocated_count += count;
                self.current = i;
                return Ok(phys);
            }
        }
        Err(NtStatus::NO_MEMORY)
    }

    /// Free one frame previously returned by alloc. Unaligned,
    /// out-of-range, and double frees are rejected (double-free
    /// detection is O(freed) — fine at boot scale, documented).
    pub fn free_frame(&mut self, phys: u64) -> KernelResult<()> {
        if phys % PAGE_SIZE != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let in_range = self.ranges[..self.range_count]
            .iter()
            .any(|r| phys >= r.start && phys < r.end);
        if !in_range {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if self.freed[..self.freed_count].contains(&phys) {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        if self.freed_count >= self.freed.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        self.freed[self.freed_count] = phys;
        self.freed_count += 1;
        self.allocated_count = self.allocated_count.saturating_sub(1);
        Ok(())
    }

    /// Free a contiguous run allocated by [`Self::alloc_frames`]
    /// (each frame returns to the free stack individually).
    pub fn free_frames(&mut self, phys: u64, count: u64) -> KernelResult<()> {
        for i in 0..count {
            self.free_frame(phys + i * PAGE_SIZE)?;
        }
        Ok(())
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats {
            total_frames: self.total_frames,
            allocated_frames: self.allocated_count,
            free_frames: self.total_frames.saturating_sub(self.allocated_count),
            usable_ranges: self.range_count,
        }
    }
}

pub const fn align_up(value: u64, alignment: u64) -> u64 {
    (value + alignment - 1) & !(alignment - 1)
}

pub const fn align_down(value: u64, alignment: u64) -> u64 {
    value & !(alignment - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(start: u64, pages: u64, kind: MemoryRegionKind) -> MemoryRegion {
        MemoryRegion {
            start,
            end: start + pages * PAGE_SIZE,
            kind,
            reserved: 0,
        }
    }

    fn two_region_allocator() -> FrameAllocator {
        let map = [
            region(0x0, 0x100, MemoryRegionKind::Usable), // 0..1MiB: excluded (floor)
            region(0x10_0000, 4, MemoryRegionKind::Usable), // 1MiB..+16KiB
            region(0x20_0000, 8, MemoryRegionKind::Reserved), // ignored
            region(0x30_0000, 2, MemoryRegionKind::Usable),
        ];
        let mut a = FrameAllocator::new_empty();
        a.init(&map).unwrap();
        a
    }

    #[test]
    fn init_skips_low_and_nonusable() {
        let a = two_region_allocator();
        let s = a.stats();
        assert_eq!(s.usable_ranges, 2);
        assert_eq!(s.total_frames, 6); // 4 + 2, low region excluded
        assert_eq!(s.free_frames, 6);
    }

    #[test]
    fn alloc_free_reuse_and_double_free() {
        let mut a = two_region_allocator();
        let f1 = a.alloc_frame().unwrap();
        let f2 = a.alloc_frame().unwrap();
        assert_eq!(f1, 0x10_0000);
        assert_eq!(f2, 0x10_1000);
        assert_eq!(a.stats().allocated_frames, 2);
        a.free_frame(f1).unwrap();
        assert_eq!(a.stats().allocated_frames, 1);
        assert!(a.free_frame(f1).is_err()); // double free rejected
        let f3 = a.alloc_frame().unwrap();
        assert_eq!(f3, f1); // LIFO reuse
        assert!(a.free_frame(0x20_0000).is_err()); // reserved region
        assert!(a.free_frame(0x10_0800).is_err()); // unaligned
    }

    #[test]
    fn contiguous_and_exhaustion() {
        let mut a = two_region_allocator();
        let run = a.alloc_frames(3).unwrap();
        assert_eq!(run, 0x10_0000);
        let tail = a.alloc_frames(1).unwrap();
        assert_eq!(tail, 0x10_3000);
        // First range exhausted: next alloc crosses to second range.
        assert_eq!(a.alloc_frame().unwrap(), 0x30_0000);
        assert_eq!(a.alloc_frame().unwrap(), 0x30_1000);
        assert!(a.alloc_frame().is_err()); // exhausted
        assert_eq!(a.alloc_frame().unwrap_err(), NtStatus::NO_MEMORY);
        a.free_frames(run, 3).unwrap();
        assert_eq!(a.alloc_frame().unwrap(), run + 2 * PAGE_SIZE); // LIFO top
        assert!(a.alloc_frames(0).is_err());
    }
}
