//! Hardware Abstraction Layer (M2): CPU tables, IRQL, interrupts
//! plumbing, ACPI parsers, APIC/PCIe helpers, COM1, BugCheck.
//!
//! Pure logic (descriptor encoding, parsers, IRQL machine, ECAM math)
//! is host-tested; privileged loads and MMIO dereferences are confined
//! to `#[cfg(target_os = "none")]` code in `cpu.rs`/`apic.rs` with
//! `// SAFETY:` invariants. See `ROADMAP.md` M2 and `ABI_MAP.md`.

#![no_std]

pub mod acpi;
pub mod apic;
pub mod bugcheck;
pub mod interrupt;
pub mod irq;
pub mod msr;
pub mod pci;
pub mod serial;
pub mod tables;

/// Privileged CPU-table installation; bare-metal targets only.
#[cfg(target_os = "none")]
pub mod cpu;

/// Subsystem name; also the marker that this scaffold compiled.
pub const NAME: &str = "hal";
