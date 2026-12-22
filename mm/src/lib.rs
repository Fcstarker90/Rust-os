//! Memory Manager (M3): physical frame allocator, 4-level W^X
//! page-table mapper, VAD tree, tagged pools, page-fault decoding,
//! kernel heap ([`kheap`]).
//!
//! Everything here is host-tested pure logic over caller-supplied
//! memory; the kernel binds `PhysMem` to identity volatile accesses
//! and owns the global instances. Privileged CR3/CR2 operations live
//! in `hal::cpu` / `kernel` with `// SAFETY:` invariants — this crate
//! performs no raw pointer dereferences except documented pool
//! payload returns. See `ROADMAP.md` M3, `ABI_MAP.md` §3.9.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod fault;
pub mod frame;
pub mod kheap;
pub mod paging;
pub mod pool;
pub mod vad;

pub use frame::FrameAllocator;
pub use kheap::KHeap;
pub use paging::{Mapper, PageFlags, PhysMem};
pub use pool::{Pool, PoolType};
pub use vad::{Vad, VadTree};

/// System page size (x86_64 4 KiB pages).
pub const PAGE_SIZE: u64 = 4096;

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "mm";
