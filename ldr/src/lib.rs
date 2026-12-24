//! PE32+ loader (M7): header validation, W^X load plan, base
//! relocations, import/export resolution, TLS callback listing.
//!
//! All parsing operates over byte slices / a [`VaMem`] trait and is
//! host-tested with synthetic images. Reference for every struct
//! offset: `Win11Src-main/NT/public/sdk/inc/winnt.h` (IMAGE_* types,
//! verified present in-tree) cross-checked with the PE/COFF spec.
//! Malformed input fails closed (`STATUS_INVALID_IMAGE_FORMAT`);
//! section protections go through `mm`'s W^X policy — a
//! read-write-execute section is rejected, never mapped.

#![no_std]
extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod pe;
pub mod loader;
pub mod synthetic;
pub mod synthetic32;
pub mod shim;

/// Memory access over a *loaded* image by VA (kernel: page-table
/// walk + identity phys; tests: flat buffer).
pub trait VaMem {
    fn read(&mut self, va: u64, buf: &mut [u8]) -> ntabi::KernelResult<()>;
    fn write(&mut self, va: u64, data: &[u8]) -> ntabi::KernelResult<()>;
}

pub use pe::{
    apply_relocations, build_call_trampoline, find_export, find_export_ordinal, load_plan,
    load_plan_ex, parse_pe, parse_pe_streaming, resolve_imports, resolve_imports_ex, rva_to_offset,
    section_protection, section_protection_ex, tls_callbacks, tls_callbacks_ex, tls_info_ex,
    DataDirectory, ImportRef, LoadPlan, LoadSegment, PeInfo, TlsInfo,
};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "ldr";
