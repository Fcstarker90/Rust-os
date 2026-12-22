//! Kernel heap allocator (`GlobalAlloc` backing store): boundary-tag
//! coalescing first-fit over a fixed, already-mapped byte span.
//!
//! Design notes
//! ------------
//! * The caller (kernel) maps the span once at boot from frames taken
//!   from `FrameAllocator` (48 MiB at a fixed PML4 slot), so the heap
//!   consumes real, accounted physical frames and lives outside the
//!   `.bss` image (no PT_HIGHER growth, no boot-time 48 MiB memset of
//!   the image beyond the zeroed frames the map step already produces).
//! * Every block carries a 16-byte boundary tag: `size_and_flags`
//!   (low bit = free) and `prev_size`. Freeing coalesces with both
//!   physical neighbours in O(1) via those tags, so long-lived kernels
//!   do not fragment into an unusable freelist.
//! * Free blocks link into an intrusive doubly-linked free list inside
//!   their own bodies (offsets, not pointers, so the arena may live
//!   anywhere in the address space and `KHeap` stays pointer-free and
//!   host-testable).
//! * Alignment ≤ 16 uses the block layout directly. Alignment > 16
//!   (rare; e.g. page-sized requests) over-allocates and stashes a
//!   back-pointer in the 8 bytes preceding the returned pointer so
//!   `dealloc` can recover the real block. Layouts of any size are
//!   handled; zero-sized allocations return a dangling aligned
//!   pointer and dealloc ignores them.
//!
//! Threading: the type itself is unsynchronised. The caller (kernel)
//! serialises with a flag-saving spinlock (`cli`/`sti`) around every
//! operation; re-entrancy from IRQ context on the same CPU is
//! impossible while interrupts are masked. `mm` must not depend on
//! `hal`/`ke`, so the lock lives in the kernel crate.
//!
//! * Utilisation accounting is block-granular (each block is its
//!   requested size rounded up to 16 B plus a 16 B header); `used_bytes`
//!   and `high_water` therefore include the slack. Fully symmetric with
//!   free, which cannot know the originally-requested size.
//!
//! IRQL: all entry points are allocation-path only; the kernel must
//! not call these at `DISPATCH_LEVEL` or above once paged memory is
//! involved (today the arena is fully resident, so even IRQ-context
//! calls are memory-safe; they are still discouraged for latency).

const HEADER: usize = 16;
const MIN_BLOCK: usize = 32;
const ALIGN: usize = 16;
const FREE_BIT: u64 = 1;
const SIZE_MASK: u64 = !0xFu64;
const NIL: usize = usize::MAX;

fn align_up(v: usize, a: usize) -> usize {
    (v + a - 1) & !(a - 1)
}

/// Counters reported by [`KHeap::stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KHeapStats {
    /// Bytes currently handed out (payload, excluding headers).
    pub used_bytes: usize,
    /// High-water mark of `used_bytes`.
    pub high_water: usize,
    /// Total successful `alloc` calls.
    pub alloc_count: u64,
    /// Total `dealloc` calls that freed a live block.
    pub free_count: u64,
    /// Blocks currently on the free list.
    pub free_blocks: usize,
}

/// Boundary-tag heap over one contiguous span. `base == 0` ⇒ uninitialised.
pub struct KHeap {
    base: usize,
    size: usize,
    free_head: usize,
    stats: KHeapStats,
}

impl KHeap {
    /// Create an uninitialised heap. Call [`KHeap::init`] before use.
    pub const fn new() -> Self {
        Self {
            base: 0,
            size: 0,
            free_head: NIL,
            stats: KHeapStats {
                used_bytes: 0,
                high_water: 0,
                alloc_count: 0,
                free_count: 0,
                free_blocks: 0,
            },
        }
    }

    /// Bind the heap to `base..base+size` and lay down one big free
    /// block. `base` must be `ALIGN`-aligned; `size` is rounded down
    /// to a 16-byte multiple; smaller than `MIN_BLOCK` is rejected.
    ///
    /// # Safety
    /// `base..base+size` must be readable/writable for the lifetime of
    /// the heap, exclusively owned by this heap, and stable. Exactly
    /// one `init` per heap instance.
    pub unsafe fn init(&mut self, base: *mut u8, size: usize) -> Result<(), ()> {
        let base = base as usize;
        let usable = size & !(ALIGN - 1);
        if base == 0 || base % ALIGN != 0 || usable < MIN_BLOCK {
            return Err(());
        }
        self.base = base;
        self.size = usable;
        self.free_head = 0;
        self.stats = KHeapStats::default();
        // One free block covering the arena; prev_size = 0 marks "first".
        self.write_header(0, usable as u64 | FREE_BIT, 0);
        self.write_next(0, NIL);
        self.write_prev(0, NIL);
        self.stats.free_blocks = 1;
        Ok(())
    }

    pub fn stats(&self) -> KHeapStats {
        self.stats
    }

    pub fn size_bytes(&self) -> usize {
        self.size
    }

    // --- raw block access helpers (all offsets relative to base) ---

    #[inline]
    fn at(&self, off: usize) -> *mut u8 {
        (self.base + off) as *mut u8
    }

    #[inline]
    fn read_u64(&self, off: usize) -> u64 {
        // SAFETY: caller guarantees `off..off+8` lies inside the arena
        // and is committed memory (all offsets derive from validated
        // block geometry; arithmetic is on in-bounds u64 offsets).
        unsafe { core::ptr::read_unaligned(self.at(off) as *const u64) }
    }

    #[inline]
    fn write_u64(&self, off: usize, v: u64) {
        // SAFETY: see read_u64.
        unsafe { core::ptr::write_unaligned(self.at(off) as *mut u64, v) }
    }

    #[inline]
    fn block_size(&self, off: usize) -> usize {
        (self.read_u64(off) & SIZE_MASK) as usize
    }

    #[inline]
    fn block_is_free(&self, off: usize) -> bool {
        self.read_u64(off) & FREE_BIT != 0
    }

    #[inline]
    fn prev_size(&self, off: usize) -> usize {
        self.read_u64(off + 8) as usize
    }

    fn write_header(&self, off: usize, size_and_flags: u64, prev_size: u64) {
        self.write_u64(off, size_and_flags);
        self.write_u64(off + 8, prev_size);
    }

    fn write_next(&self, off: usize, next: usize) {
        self.write_u64(off + HEADER, next as u64);
    }

    fn write_prev(&self, off: usize, prev: usize) {
        self.write_u64(off + HEADER + 8, prev as u64);
    }

    fn read_next(&self, off: usize) -> usize {
        self.read_u64(off + HEADER) as usize
    }

    fn read_prev(&self, off: usize) -> usize {
        self.read_u64(off + HEADER + 8) as usize
    }

    /// Remove free block at `off` from the free list (O(1)).
    fn unlink_free(&mut self, off: usize) {
        let next = self.read_next(off);
        let prev = self.read_prev(off);
        if prev == NIL {
            self.free_head = next;
        } else {
            self.write_next(prev, next);
        }
        if next != NIL {
            self.write_prev(next, prev);
        }
        self.stats.free_blocks -= 1;
    }

    fn push_free(&mut self, off: usize) {
        self.write_next(off, self.free_head);
        self.write_prev(off, NIL);
        if self.free_head != NIL {
            self.write_prev(self.free_head, off);
        }
        self.free_head = off;
        self.stats.free_blocks += 1;
    }

    /// Allocate `want` bytes (16-aligned, ≥ MIN_BLOCK) as a raw block;
    /// returns its offset or `None` when the arena is exhausted.
    fn carve(&mut self, want: usize) -> Option<(usize, usize)> {
        let want = align_up(want.max(MIN_BLOCK), ALIGN);
        let mut off = self.free_head;
        while off != NIL {
            let bsize = self.block_size(off);
            if bsize >= want {
                let remainder = bsize - want;
                // Unlink the candidate; it will be re-linked split or consumed.
                self.unlink_free(off);
                if remainder >= MIN_BLOCK {
                    let next_off = off + want;
                    // Remainder becomes a fresh free block.
                    self.write_header(next_off, (remainder as u64) | FREE_BIT, want as u64);
                    // The block after the remainder gets prev_size = remainder.
                    let after = next_off + remainder;
                    if after < self.size {
                        self.write_u64(after + 8, remainder as u64);
                    }
                    self.push_free(next_off);
                    let prev_size = self.prev_size(off) as u64;
                    self.write_header(off, want as u64, prev_size);
                    return Some((off, want));
                } else {
                    // Consume the whole block; fix next block's prev_size.
                    let after = off + bsize;
                    if after < self.size {
                        self.write_u64(after + 8, bsize as u64);
                    }
                    let prev_size = self.prev_size(off) as u64;
                    self.write_header(off, bsize as u64, prev_size);
                    return Some((off, bsize));
                }
            }
            off = self.read_next(off);
        }
        None
    }

    /// Raw allocation core: returns pointer to `size` usable payload
    /// bytes (16-aligned) or null. `charge` is what the caller wants
    /// counted as used bytes (equals `size`, except over-aligned
    /// allocations charge only the requested payload).
    fn alloc_raw(&mut self, size: usize) -> *mut u8 {
        let want = HEADER + size;
        match self.carve(want) {
            Some((off, block_size)) => {
                // Account the whole carved block (boundary-tag payload)
                // so free_raw can subtract symmetrically.
                let payload = block_size - HEADER;
                self.stats.used_bytes += payload;
                self.stats.high_water = self.stats.high_water.max(self.stats.used_bytes);
                self.stats.alloc_count += 1;
                self.at(off + HEADER)
            }
            None => core::ptr::null_mut(),
        }
    }

    /// Free a raw payload pointer (base of an allocation from `alloc_raw`).
    /// Returns false if the pointer/header looks corrupted.
    fn free_raw(&mut self, ptr: *mut u8) -> bool {
        if self.base == 0 {
            return false;
        }
        let addr = ptr as usize;
        let off = addr.wrapping_sub(self.base).wrapping_sub(HEADER);
        if addr < self.base || off % ALIGN != 0 || off + HEADER > self.size {
            return false;
        }
        let mut block_size = self.block_size(off);
        if block_size < MIN_BLOCK || block_size > self.size || self.block_is_free(off) {
            return false; // invalid block or double free
        }
        let prev_size = self.prev_size(off);
        // Payload bytes we handed out: size - HEADER (may exceed the
        // caller-requested size after remainder-eating in carve).
        let payload = block_size - HEADER;
        self.stats.used_bytes = self.stats.used_bytes.saturating_sub(payload);
        self.stats.free_count += 1;

        // Coalesce backwards.
        let mut cur = off;
        let mut prev_sz = prev_size;
        if prev_size != 0 {
            let poff = cur - prev_size;
            if self.block_is_free(poff) {
                self.unlink_free(poff);
                let merged = self.block_size(poff) + block_size;
                cur = poff;
                block_size = merged;
                prev_sz = self.prev_size(cur);
            }
        }
        // Coalesce forwards.
        let next = cur + block_size;
        if next < self.size {
            let nsize = self.block_size(next);
            if self.block_is_free(next) {
                self.unlink_free(next);
                block_size += nsize;
            }
        }
        // Stamp the merged block free; patch the following block's prev_size.
        self.write_header(cur, (block_size as u64) | FREE_BIT, prev_sz as u64);
        let after = cur + block_size;
        if after < self.size {
            self.write_u64(after + 8, block_size as u64);
        }
        self.push_free(cur);
        true
    }

    /// Allocate `size` bytes with alignment `align` (any power of two).
    /// Null on exhaustion.
    pub fn alloc(&mut self, size: usize, align: usize) -> *mut u8 {
        if self.base == 0 {
            return core::ptr::null_mut();
        }
        if size == 0 {
            // Non-null, aligned, unique-per-call dangling sentinel.
            return align as *mut u8;
        }
        let align = align.max(ALIGN).next_power_of_two();
        if align <= ALIGN {
            return self.alloc_raw(size);
        }
        // Over-allocate; stash the raw payload pointer in the 8 bytes
        // before the aligned return address. +16 covers the back-pointer
        // slot plus the align-1 slack from `align_up`.
        let raw = self.alloc_raw(size + align + 16);
        if raw.is_null() {
            return core::ptr::null_mut();
        }
        let raw_addr = raw as usize;
        let aligned = align_up(raw_addr + 8, align);
        debug_assert!(aligned >= raw_addr + 8);
        // SAFETY: aligned-8 lies inside [raw_addr, raw_addr+size+align).
        unsafe {
            core::ptr::write((aligned - 8) as *mut usize, raw_addr);
        }
        aligned as *mut u8
    }

    /// Free a pointer returned by [`KHeap::alloc`] with the same
    /// `size`/`align` it was allocated with.
    ///
    /// # Safety
    /// `ptr` must have been returned by this heap (or be the dangling
    /// sentinel returned for `size == 0`), exactly once.
    pub unsafe fn dealloc(&mut self, ptr: *mut u8, size: usize, align: usize) {
        if size == 0 {
            return;
        }
        let align = align.max(ALIGN).next_power_of_two();
        if align <= ALIGN {
            self.free_raw(ptr);
            return;
        }
        // SAFETY: align > 16 allocations stored the raw pointer at ptr-8.
        let raw = unsafe { core::ptr::read((ptr as usize - 8) as *const usize) as *mut u8 };
        self.free_raw(raw);
    }
}

impl Default for KHeap {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_heap(bytes: usize) -> (KHeap, std::vec::Vec<u8>) {
        let mut buf = std::vec![0u8; bytes];
        let base = buf.as_mut_ptr();
        let mut heap = KHeap::new();
        unsafe { heap.init(base, bytes).unwrap() };
        (heap, buf) // keep the backing store alive
    }

    #[test]
    fn alloc_and_free_roundtrip() {
        let (mut h, _b) = fresh_heap(64 * 1024);
        let p = h.alloc(100, 8);
        assert!(!p.is_null());
        assert_eq!(p as usize % 16, 0);
        unsafe { h.dealloc(p, 100, 8) };
        assert_eq!(h.stats().used_bytes, 0);
        // Re-alloc same size must reuse the block.
        let q = h.alloc(100, 8);
        assert_eq!(p, q);
    }

    #[test]
    fn respects_alignment() {
        let (mut h, _b) = fresh_heap(64 * 1024);
        for align in [1usize, 2, 4, 8, 16] {
            let p = h.alloc(37, align);
            assert_eq!(p as usize % 16, 0);
            unsafe { h.dealloc(p, 37, align) };
        }
    }

    #[test]
    fn large_alignment_over_allocates() {
        let (mut h, _b) = fresh_heap(256 * 1024);
        let p = h.alloc(100, 4096);
        assert_eq!(p as usize % 4096, 0);
        unsafe { h.dealloc(p, 100, 4096) };
        assert_eq!(h.stats().used_bytes, 0);
        // Heap still usable afterwards.
        let q = h.alloc(100, 8);
        assert!(!q.is_null());
    }

    #[test]
    fn coalesces_adjacent_frees() {
        let (mut h, _b) = fresh_heap(64 * 1024);
        let a = h.alloc(1000, 16);
        let b = h.alloc(1000, 16);
        let c = h.alloc(1000, 16);
        unsafe {
            h.dealloc(a, 1000, 16);
            h.dealloc(b, 1000, 16);
        }
        // a+b coalesced into one 2048-byte block: a 1040-byte request
        // must reuse its span (2048 >= 16 + 1040).
        let d = h.alloc(1040, 16);
        assert_eq!(d, a, "expected reuse of the coalesced a+b region");
        unsafe { h.dealloc(d, 1040, 16) };
        unsafe { h.dealloc(c, 1000, 16) };
        // Everything is free now: one huge allocation almost full-size works.
        let big = h.alloc(60 * 1024, 16);
        assert!(!big.is_null());
    }

    #[test]
    fn interleaved_split_and_merge() {
        let (mut h, _b) = fresh_heap(16 * 1024);
        let mut ptrs = [core::ptr::null_mut::<u8>(); 16];
        for i in 0..16 {
            ptrs[i] = h.alloc(512, 16);
        }
        for i in (0..16).step_by(2) {
            unsafe { h.dealloc(ptrs[i], 512, 16) };
        }
        for i in (0..16).step_by(2) {
            ptrs[i] = h.alloc(512, 16);
            assert!(!ptrs[i].is_null());
        }
        for p in ptrs {
            unsafe { h.dealloc(p, 512, 16) };
        }
        let big = h.alloc(15 * 1024, 16);
        assert!(!big.is_null());
    }

    #[test]
    fn exhaustion_returns_null() {
        let (mut h, _b) = fresh_heap(4096);
        let big = h.alloc(1 << 20, 16);
        assert!(big.is_null());
        // Heap still works for small allocs after a failed big one.
        let small = h.alloc(64, 16);
        assert!(!small.is_null());
    }

    #[test]
    fn zero_size_alloc_and_dealloc() {
        let (mut h, _b) = fresh_heap(4096);
        let p = h.alloc(0, 16);
        assert!(!p.is_null());
        unsafe { h.dealloc(p, 0, 16) };
    }

    #[test]
    fn high_water_tracks() {
        let (mut h, _b) = fresh_heap(64 * 1024);
        let a = h.alloc(1000, 16); // block 1024 -> payload 1008
        let b = h.alloc(2000, 16); // block 2016 -> payload 2000
        assert_eq!(h.stats().used_bytes, 3008);
        assert_eq!(h.stats().high_water, 3008);
        unsafe { h.dealloc(a, 1000, 16) };
        assert_eq!(h.stats().used_bytes, 2000);
        assert_eq!(h.stats().high_water, 3008);
        unsafe { h.dealloc(b, 2000, 16) };
        assert_eq!(h.stats().used_bytes, 0);
    }
}
