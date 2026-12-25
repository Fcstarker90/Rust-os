//! Native API (M6): probe/copy helpers, SSDT, VM regions, entry stub.
//!
//! Trust boundary rules enforced here:
//! - User addresses must be canonical *and* below the user-space
//!   limit; kernel-half addresses are never dereferenced as user
//!   memory (probe rejects before any copy call).
//! - User structs/values are copied into kernel-owned buffers **once**
//!   and validated/used from the copy (no re-reading mutable user
//!   memory mid-check — TOCTOU hygiene).
//! - Unknown/empty SSDT slots return `STATUS_INVALID_SYSTEM_SERVICE`.
//! - `NtAllocateVirtualMemory` with `MEM_COMMIT` against unmapped
//!   pages returns `STATUS_NOT_IMPLEMENTED` (tracked S9) instead of
//!   fake success; reserve-only is fully implemented.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod probe;
pub mod ssdt;
pub mod vm;

/// Syscall entry stub + MSR setup (bare-metal target only).
#[cfg(target_os = "none")]
pub mod entry;

pub use probe::{copy_from_user, copy_to_user, probe_range, UserMemory};
pub use ssdt::{dispatch, Ssdt, SysRequest, SysServices, SYSCALLS};
pub use vm::VmRegionTable;

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "nt";
