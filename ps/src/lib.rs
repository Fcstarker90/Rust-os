//! Process/thread management (M4): our control blocks plus the
//! user-mode TEB/PEB views a future process image will see.
//!
//! These are *our* structures modeled on NT concepts (`EPROCESS` /
//! `ETHREAD` / `KTHREAD`, PEB/TEB). Full NT field-for-field layouts
//! are version-specific and large; M4 defines the fields the kernel
//! actually uses, with the well-known x64 PEB/TEB offsets that are
//! asserted at compile time. Growth path: more fields behind the
//! same types as M6/M7 need them. See `ABI_MAP.md` §3.10.

#![no_std]

pub mod process;
pub mod thread;

pub use process::{Peb, Process, ProcessState};
pub use thread::{Teb, Thread};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "ps";
