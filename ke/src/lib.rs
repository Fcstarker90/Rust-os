//! Kernel core (M4): synchronization primitives with IRQL discipline,
//! DPC/APC queues, 32-level priority scheduler, asm context switch.
//!
//! The state machines (locks' IRQL rules, wait outcomes, queues,
//! scheduler policy) are pure and host-tested; the only target-only
//! code is the context-switch `asm!` in `context.rs`
//! (`#[cfg(target_os = "none")]`) with documented `// SAFETY:`
//! invariants. See `ROADMAP.md` M4 and `ABI_MAP.md` §3.10.

#![no_std]

pub mod context;
pub mod queue;
pub mod scheduler;
pub mod sync;

pub use scheduler::{Scheduler, ThreadId, ThreadState};
pub use sync::{Event, FastMutex, SpinLock, WaitOutcome, WaitQueue};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "ke";
