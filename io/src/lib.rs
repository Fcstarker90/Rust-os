//! I/O Manager (M8): IRP pool + lifecycle, device registry, dispatch.
//!
//! IRP discipline (host-tested):
//! - IRPs are allocated from a fixed pool; only `Completed` IRPs can
//!   be freed (double-complete and use-after-free are rejected).
//! - Completion always carries an explicit `NTSTATUS` + information
//!   count; cancellation completes with `STATUS_CANCELLED`.
//! - Range validation for read/write helpers is overflow-checked
//!   and EOF-aware (`STATUS_END_OF_FILE` semantics documented at
//!   `validate_io_range`).

#![no_std]

pub mod device;
pub mod irp;

pub use device::{DeviceEntry, DeviceKind, DeviceRegistry};
pub use irp::{
    complete_irp_status, validate_io_range, IoDriver, IoManager, IoStackLocation, Irp, IrpMajor,
    IrpParameters, IrpState,
};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "io";
