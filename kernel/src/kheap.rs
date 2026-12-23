//! Global kernel heap (`#[global_allocator]` backing).
//!
//! Phase 2 (2026-12-22): the kernel links `alloc` and this heap backs it.
//! The arena is a 48 MiB VA window at [`HEAP_VA_BASE`] mapped at boot from
//! `HEAP_PAGES` real frames taken from [`mm::FrameAllocator`] (plus a few
//! frames for page tables) — not a `.bss` array — so the accounting in
//! `MM: frames total=` honestly reflects the reservation.
//!
//! The allocator itself is [`mm::kheap::KHeap`] (boundary-tag coalescing
//! first-fit, host-tested). Synchronization is a local-IRQ-save spinlock:
//! `pushfq`+`cli` on entry, `sti` on release only if IF was set. A
//! single-CPU kernel can therefore never self-deadlock from IRQ context.
//!
//! Rules: allocation from IRQ/DPC context is legal here (spin) but
//! discouraged — prefer preallocated pools on hot paths. All sizes are
//! in bytes; zero-sized allocations return a dangling aligned pointer and
//! are no-ops on free (Rust's `GlobalAlloc` contract).

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// Kernel heap window. Chosen in the high half, above the 4 GiB direct
/// map (`0xFFFF_A000_0000_0000..0xFFFF_A100_0000_0000`), below the image
/// (`PML4[511]`) — PML4[324], unused by any other mapping.
pub const HEAP_VA_BASE: u64 = 0xFFFF_A200_0000_0000;
/// 96 MiB: fits 1920x1080 double buffers + wallpaper cache + Slint scene
/// + staging reads for large ring-3 PE32+ apps (e.g. TASKMON.EXE).
pub const HEAP_SIZE: usize = 96 * 1024 * 1024;
/// 4 KiB pages backing the heap.
pub const HEAP_PAGES: u64 = (HEAP_SIZE / 4096) as u64;

struct KernelHeap {
    inner: UnsafeCell<mm::kheap::KHeap>,
    lock: AtomicBool,
}

// SAFETY: all access is serialized through `lock` with local IRQs saved;
// the payload is plain memory with no internal thread-affinity.
unsafe impl Sync for KernelHeap {}

static KERNEL_HEAP: KernelHeap = KernelHeap {
    inner: UnsafeCell::new(mm::kheap::KHeap::new()),
    lock: AtomicBool::new(false),
};

/// Saved RFLAGS while the heap lock is held (per-CPU; single CPU today).
struct IrqSave {
    flags: u64,
}

impl IrqSave {
    #[inline]
    fn new() -> Self {
        // SAFETY: pushfq/pop into a GPR is always safe; cli only masks
        // local interrupts (restored by `drop` when IF was set).
        let flags: u64;
        unsafe {
            core::arch::asm!(
                "pushfq",
                "pop {}",
                "cli",
                out(reg) flags,
                options(nostack),
            );
        }
        Self { flags }
    }
}

impl Drop for IrqSave {
    fn drop(&mut self) {
        if self.flags & 0x200 != 0 {
            // SAFETY: restoring IF is always safe; pairing the cli above.
            unsafe {
                core::arch::asm!("sti", options(nomem, nostack));
            }
        }
    }
}

fn lock() -> (IrqSave, *mut mm::kheap::KHeap) {
    let irq = IrqSave::new();
    while KERNEL_HEAP
        .lock
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held; sole reference for the guard's lifetime.
    (irq, KERNEL_HEAP.inner.get())
}

fn unlock(_irq: IrqSave) {
    KERNEL_HEAP.lock.store(false, Ordering::Release);
    // IrqSave::drop re-enables interrupts if IF was set.
}

/// The global allocator. All methods take the same IRQ-saving lock;
/// allocation never sleeps, and failure returns null (Rust turns it
/// into `alloc::alloc::handle_alloc_error`, which this kernel defines
/// as a logged bugcheck in `main.rs`).
pub struct KernelAlloc;

unsafe impl GlobalAlloc for KernelAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let (_irq, heap) = lock();
        // SAFETY: lock held; heap valid for the kernel's lifetime.
        let ptr = unsafe { (*heap).alloc(layout.size(), layout.align()) };
        unlock(_irq);
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let (_irq, heap) = lock();
        // SAFETY: lock held; `ptr` per the GlobalAlloc contract came
        // from `alloc` with the same layout.
        unsafe { (*heap).dealloc(ptr, layout.size(), layout.align()) };
        unlock(_irq);
    }
}

/// Bind the heap to its backing window. Called once, from `init_mm`,
/// after the page tables are in place.
///
/// # Safety
/// Must be called exactly once, after the frames backing
/// [`HEAP_VA_BASE`] are mapped and zeroed, from a single-threaded
/// context (boot) with no allocations outstanding.
pub unsafe fn init(base: *mut u8, size: usize) -> Result<(), ()> {
    let lock = &KERNEL_HEAP.lock;
    lock.store(true, Ordering::Relaxed);
    // SAFETY: boot-time, single-threaded; no other user exists yet.
    let heap = unsafe { &mut *KERNEL_HEAP.inner.get() };
    let r = heap.init(base, size);
    lock.store(false, Ordering::Release);
    r
}

/// Snapshot of allocator counters for telemetry (serial/Event Viewer).
pub fn stats() -> mm::kheap::KHeapStats {
    let (_irq, heap) = lock();
    // SAFETY: lock held; heap valid.
    let s = unsafe { &*heap }.stats();
    unlock(_irq);
    s
}
