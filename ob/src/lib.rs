//! Object Manager (M5): unified refcounted object headers, the
//! `\Device` / `\DosDevices` / `\BaseNamedObjects` namespace, and
//! per-process handle tables.
//!
//! Safety/lifetime invariants (enforced + tested):
//! - Reference counts are atomic; releasing below zero is rejected
//!   (no double-free), and a slot is only torn down when both the
//!   pointer count and handle count reach zero (permanent objects
//!   excepted — they survive with a zero count and re-reference).
//! - Handle close decrements the handle count exactly once; closing
//!   an invalid/double-closed handle is `STATUS_INVALID_HANDLE`.
//! - Namespace paths are normalized/validated before any mutation
//!   (see `path.rs`); duplicates collide instead of overwriting.
//! - No access check lives here: callers pass a `se` security
//!   evaluation result (granted mask) into handle creation — the
//!   manager never invents a grant (see `handle.rs`).

#![no_std]

#[cfg(test)]
extern crate std;

pub mod handle;
pub mod object;
pub mod path;

pub use handle::HandleTable;
pub use object::{LookupResult, ObjectBody, ObjectHeader, ObjectManager, ObjectTypeId};
pub use path::{normalize_object_path, ObjectPathBuf};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "ob";
