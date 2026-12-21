//! Tagged kernel pools over a fixed arena (M3 v1): `NonPagedPool` and
//! `PagedPool` with NT 4-byte pool tags and IRQL enforcement.
//!
//! Block layout (16-byte header, M3-canonical for this OS):
//! - `@0` tag `u32` (4-byte NT pool tag, e.g. `*b"NTOS"`)
//! - `@4` total block size `u32` (header included, 16-byte multiple)
//! - `@8` state magic `u32` (`POOL` allocated / `FREE` on free list)
//! - `@12` aux `u32`: requested payload size when allocated;
//!   next-free-block offset (`u32::MAX` = end) when free.
//!
//! Allocation is first-fit over the free list with splitting (min
//! remainder 32 bytes); frees do not coalesce in v1 (documented in
//! STATE.md — a buddy allocator replaces this arena behaviour when
//! demand paging owns pool growth in M6). The arena is supplied by the
//! caller (kernel: a static BSS arena for now), keeping every
//! operation here host-testable over a byte slice.

use crate::paging::PageFlags;
use ntabi::{KernelResult, NtStatus};

/// `DISPATCH_LEVEL` as a raw IRQL value. Pools take the raw level
/// (`hal::Irql::to_u8()` at call sites) rather than the HAL type:
/// `mm` must not depend on `hal` (hal's exception path uses this
/// crate's fault classification — a cycle). The numeric levels are
/// the contract (see `hal/src/irq.rs` and `ABI_MAP.md` §3.8).
pub const DISPATCH_LEVEL: u8 = 2;

/// NT `POOL_TYPE` subset (values match winnt.h `POOL_TYPE`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolType {
    NonPagedPool = 0,
    PagedPool = 1,
}

/// Per-tag accounting row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TagStat {
    pub tag: u32,
    pub live_count: usize,
    pub live_bytes: usize, // requested payload bytes
}

/// Pool-wide accounting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    pub live_count: usize,
    pub live_bytes: usize,
    pub high_water_bytes: usize,
    pub total_allocs: usize,
    pub total_frees: usize,
    pub tags: [TagStat; 16],
    pub tag_rows: usize,
}

const HEADER_SIZE: usize = 16;
const MIN_BLOCK: usize = 32;
const STATE_ALLOC: u32 = u32::from_le_bytes(*b"POOL");
const STATE_FREE: u32 = u32::from_le_bytes(*b"FREE");
const NO_NEXT: u32 = u32::MAX;

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}
fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

/// A tagged pool over a caller-supplied arena.
pub struct Pool<'a> {
    memory: &'a mut [u8],
    pool_type: PoolType,
    free_head: u32,
    stats: PoolStats,
}

impl<'a> Pool<'a> {
    /// Initialize `memory` as a single free block. Arena length is
    /// rounded down to a 16-byte multiple; < 32 bytes is rejected.
    pub fn new(memory: &'a mut [u8], pool_type: PoolType) -> KernelResult<Self> {
        let usable = memory.len() & !0xF;
        if usable < MIN_BLOCK {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        write_u32(memory, 0, 0); // tag (meaningless when free)
        write_u32(memory, 4, usable as u32);
        write_u32(memory, 8, STATE_FREE);
        write_u32(memory, 12, NO_NEXT);
        Ok(Self {
            memory: &mut memory[..usable],
            pool_type,
            free_head: 0,
            stats: PoolStats::default(),
        })
    }

    pub const fn pool_type(&self) -> PoolType {
        self.pool_type
    }

    pub fn stats(&self) -> &PoolStats {
        &self.stats
    }

    /// Accounting row for `tag` if ever tracked (row persists at
    /// zero after the last free — callers distinguish "never seen"
    /// from "seen, currently empty").
    pub fn stats_for_tag(&self, tag: u32) -> Option<TagStat> {
        self.stats
            .tags
            .iter()
            .take(self.stats.tag_rows)
            .find(|t| t.tag == tag)
            .copied()
    }

    fn tag_add(&mut self, tag: u32, payload: i64) {
        for row in self.stats.tags.iter_mut().take(self.stats.tag_rows) {
            if row.tag == tag {
                if payload >= 0 {
                    row.live_count += 1;
                    row.live_bytes += payload as usize;
                } else {
                    row.live_count = row.live_count.saturating_sub(1);
                    row.live_bytes = row.live_bytes.saturating_sub((-payload) as usize);
                }
                return;
            }
        }
        if payload >= 0 && self.stats.tag_rows < self.stats.tags.len() {
            self.stats.tags[self.stats.tag_rows] = TagStat {
                tag,
                live_count: 1,
                live_bytes: payload as usize,
            };
            self.stats.tag_rows += 1;
        }
    }

    /// Allocate `size` payload bytes tagged `tag`.
    ///
    /// IRQL rule: `PagedPool` at `IRQL >= DISPATCH_LEVEL` is rejected
    /// (`STATUS_INVALID_PARAMETER`) — paged memory may not be touched
    /// there. `NonPagedPool` is legal at every IRQL.
    ///
    /// # Safety invariants (returned pointer)
    /// The pointer is 16-byte aligned, valid for `size` bytes, and
    /// exclusively owned by the caller until `free`. It aliases the
    /// arena slice given at `new`; the caller must not hold it across
    /// a `free` of the same pointer or retain it past the pool's life.
    pub fn alloc(&mut self, size: usize, tag: u32, irql_level: u8) -> KernelResult<*mut u8> {
        if self.pool_type == PoolType::PagedPool && irql_level >= DISPATCH_LEVEL {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if size == 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let want_total = align16(HEADER_SIZE + size).max(MIN_BLOCK);
        // First-fit scan with predecessor tracking for list surgery.
        let mut prev: u32 = NO_NEXT;
        let mut cur = self.free_head;
        while cur != NO_NEXT {
            let off = cur as usize;
            let block_size = read_u32(self.memory, off + 4) as usize;
            if block_size >= want_total {
                let remainder = block_size - want_total;
                let alloc_size = if remainder >= MIN_BLOCK {
                    // Split: carve remainder as a new free block after us.
                    let rem_off = off + want_total;
                    write_u32(self.memory, rem_off, 0);
                    write_u32(self.memory, rem_off + 4, remainder as u32);
                    write_u32(self.memory, rem_off + 8, STATE_FREE);
                    let next = read_u32(self.memory, off + 12);
                    write_u32(self.memory, rem_off + 12, next);
                    // Link: replace cur with rem in the list.
                    if prev == NO_NEXT {
                        self.free_head = rem_off as u32;
                    } else {
                        write_u32(self.memory, prev as usize + 12, rem_off as u32);
                    }
                    want_total
                } else {
                    // Consume whole block.
                    let next = read_u32(self.memory, off + 12);
                    if prev == NO_NEXT {
                        self.free_head = next;
                    } else {
                        write_u32(self.memory, prev as usize + 12, next);
                    }
                    block_size
                };
                write_u32(self.memory, off, tag);
                write_u32(self.memory, off + 4, alloc_size as u32);
                write_u32(self.memory, off + 8, STATE_ALLOC);
                write_u32(self.memory, off + 12, size as u32);
                self.stats.live_count += 1;
                self.stats.live_bytes += size;
                self.stats.high_water_bytes =
                    self.stats.high_water_bytes.max(self.stats.live_bytes);
                self.stats.total_allocs += 1;
                self.tag_add(tag, size as i64);
                let base = self.memory.as_mut_ptr();
                // SAFETY: off+HEADER_SIZE is inside the arena (block fit
                // was just verified); pointer arithmetic on a valid
                // allocation, exclusivity per fn docs.
                return Ok(unsafe { base.add(off + HEADER_SIZE) });
            }
            prev = cur;
            cur = read_u32(self.memory, off + 12);
        }
        Err(NtStatus::NO_MEMORY)
    }

    /// Free a pointer from `alloc`, verifying the 4-byte tag first
    /// (mismatch, double-free, or foreign pointer →
    /// `STATUS_INVALID_PARAMETER`, block left untouched).
    ///
    /// # Safety invariants
    /// `ptr` must be a live return value of this pool's `alloc`
    /// (same invariants as `alloc`); violating this is a caller bug
    /// the checks above are designed to catch, not UB — all reads are
    /// bounds-checked against the arena before dereferencing headers.
    pub fn free(&mut self, ptr: *mut u8, expected_tag: u32) -> KernelResult<()> {
        let base = self.memory.as_mut_ptr() as usize;
        let addr = ptr as usize;
        if addr < base + HEADER_SIZE || addr >= base + self.memory.len() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let off = addr - base - HEADER_SIZE;
        if off % 16 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if read_u32(self.memory, off + 8) != STATE_ALLOC {
            return Err(NtStatus::INVALID_PARAMETER); // double/wild free
        }
        let tag = read_u32(self.memory, off);
        if tag != expected_tag {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let requested = read_u32(self.memory, off + 12) as usize;
        write_u32(self.memory, off, 0);
        write_u32(self.memory, off + 8, STATE_FREE);
        write_u32(self.memory, off + 12, self.free_head);
        self.free_head = off as u32;
        self.stats.live_count = self.stats.live_count.saturating_sub(1);
        self.stats.live_bytes = self.stats.live_bytes.saturating_sub(requested);
        self.stats.total_frees += 1;
        self.tag_add(tag, -(requested as i64));
        Ok(())
    }
}

const fn align16(v: usize) -> usize {
    (v + 15) & !15
}

/// Small helper used by pool clients to sanity-check a mapping's
/// protection before installing it (the W^X gate for pool pages):
/// pool memory is `kernel_data` (RW, NX) — never executable.
pub const fn pool_page_flags() -> PageFlags {
    PageFlags::kernel_data()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool_on(arena: &mut [u8], ty: PoolType) -> Pool<'_> {
        Pool::new(arena, ty).unwrap()
    }

    #[test]
    fn alloc_free_tag_accounting() {
        let mut arena = [0u8; 4096];
        let mut pool = pool_on(&mut arena, PoolType::NonPagedPool);
        let tag_a = u32::from_le_bytes(*b"AAAA");
        let tag_b = u32::from_le_bytes(*b"NTOS");
        let p1 = pool.alloc(24, tag_a, 0u8).unwrap();
        let p2 = pool.alloc(100, tag_b, 0u8).unwrap();
        // Returned payloads are writable and disjoint.
        // SAFETY: test-owned allocations; sizes match alloc requests.
        unsafe {
            core::ptr::write_bytes(p1, 0xAA, 24);
            core::ptr::write_bytes(p2, 0xBB, 100);
            assert_eq!(*p1, 0xAA);
            assert_eq!(*p2.add(99), 0xBB);
        }
        let s = pool.stats();
        assert_eq!(s.live_count, 2);
        assert_eq!(s.live_bytes, 124);
        assert_eq!(s.high_water_bytes, 124);
        assert_eq!(pool.stats_for_tag(tag_a).unwrap().live_bytes, 24);
        assert_eq!(pool.stats_for_tag(tag_b).unwrap().live_count, 1);

        pool.free(p1, tag_a).unwrap();
        let s = pool.stats();
        assert_eq!(s.live_count, 1);
        assert_eq!(s.live_bytes, 100);
        assert_eq!(s.total_frees, 1);
        assert_eq!(pool.stats_for_tag(tag_a).unwrap().live_count, 0);
        // Double free and wrong tag are rejected without corrupting stats.
        assert!(pool.free(p1, tag_a).is_err());
        assert!(pool.free(p2, tag_a).is_err());
        assert_eq!(pool.stats().live_count, 1);
        pool.free(p2, tag_b).unwrap();
        assert_eq!(pool.stats().live_count, 0);
        assert_eq!(pool.stats().live_bytes, 0);
    }

    #[test]
    fn paged_pool_irql_gate() {
        let mut arena = [0u8; 1024];
        let mut pool = pool_on(&mut arena, PoolType::PagedPool);
        let tag = u32::from_le_bytes(*b"PGED");
        assert!(pool.alloc(32, tag, 0u8).is_ok());
        assert!(pool.alloc(32, tag, 1u8).is_ok());
        // DISPATCH and above must reject paged allocation.
        assert_eq!(
            pool.alloc(32, tag, DISPATCH_LEVEL).unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
        assert!(pool.alloc(32, tag, 31u8).is_err());
        // NonPagedPool has no such restriction.
        let mut arena2 = [0u8; 1024];
        let mut np = pool_on(&mut arena2, PoolType::NonPagedPool);
        assert!(np.alloc(32, tag, 31u8).is_ok());
    }

    #[test]
    fn exhaustion_and_reuse() {
        let mut arena = [0u8; 256];
        let mut pool = pool_on(&mut arena, PoolType::NonPagedPool);
        let tag = u32::from_le_bytes(*b"FULL");
        // 256-byte arena: header 16 + payloads; a 4096 request cannot fit.
        assert_eq!(pool.alloc(4096, tag, 0u8).unwrap_err(), NtStatus::NO_MEMORY);
        assert!(pool.alloc(0, tag, 0u8).is_err());
        let p = pool.alloc(64, tag, 0u8).unwrap();
        pool.free(p, tag).unwrap();
        // Freed space is reusable (no coalescing needed for same size).
        assert!(pool.alloc(64, tag, 0u8).is_ok());
        assert_eq!(pool.stats().total_allocs, 2);
    }

    #[test]
    fn pool_pages_are_never_executable() {
        assert!(pool_page_flags().validate_wx().is_ok());
        assert!(!pool_page_flags().is_executable());
        assert!(pool_page_flags().is_writable());
    }
}
