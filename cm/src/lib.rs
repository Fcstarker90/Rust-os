//! Configuration Manager (M9): binary hive (`regf`) parsing into an
//! in-memory key/value tree, with strict bounds/corruption checks.
//!
//! The parser validates: regf signature + primary/secondary sequence
//! match + header XOR checksum, `hbin` block chain, every cell offset
//! and size against the buffer, cell alignment, allocation sign,
//! LF/VK/SK record shapes, and import recursion cycles/depth. Any
//! violation is `STATUS_REGISTRY_CORRUPT` (or
//! `STATUS_INVALID_PARAMETER` for API misuse) — never a panic, never
//! an out-of-bounds read. SetValue mutates the in-memory tree only;
//! serializing back to hive bytes is tracked (S12).

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod hive;
pub mod synthetic;
pub mod tree;

pub use hive::parse_hive;
pub use tree::{KeyNode, RegistryTree, ValueEntry};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "cm";
