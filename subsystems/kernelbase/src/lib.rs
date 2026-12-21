//! `kernelbase.dll` layer (M10): the NT→Win32 translation surface.
//!
//! Everything here is a thin, honest wrapper over `ntdll` syscalls:
//! failures map NTSTATUS → Win32 error (`error::ntstatus_to_win32`),
//! are recorded via `SetLastError`, and surface as the Win32 API's
//! failure value (null/false/-1). No wrapper invents success.

#![no_std]

#[cfg(test)]
extern crate std;

use core::sync::atomic::{AtomicU32, Ordering};
use ntabi::NtStatus;

pub mod error;
pub mod memory;

pub use error::{ntstatus_to_win32, ERROR_INVALID_HANDLE, ERROR_NOT_SUPPORTED};
pub use memory::{virtual_alloc, virtual_free};

/// Win32 BOOL false/true as u32 for wrapper returns.
pub const FALSE: u32 = 0;
pub const TRUE: u32 = 1;

/// Globally-invalid handle sentinel (Win32 INVALID_HANDLE_VALUE).
pub const INVALID_HANDLE_VALUE: u64 = u64::MAX;

/// Process-wide last-error (per-thread TLS arrives with M7.2 threads;
/// single-threaded v1 — atomic so host tests can run parallel-safe-ish).
static LAST_ERROR: AtomicU32 = AtomicU32::new(0);

pub fn set_last_error(code: u32) {
    LAST_ERROR.store(code, Ordering::Relaxed);
}

pub fn get_last_error() -> u32 {
    LAST_ERROR.load(Ordering::Relaxed)
}

/// Record an NTSTATUS failure as last-error; returns the Win32 code.
pub fn fail_with(status: NtStatus) -> u32 {
    let code = ntstatus_to_win32(status);
    set_last_error(code);
    code
}

/// Subsystem name (scaffold marker kept from Phase 0 planning).
pub const NAME: &str = "kernelbase";
