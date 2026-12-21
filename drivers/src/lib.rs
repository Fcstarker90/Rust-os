//! In-tree drivers (M8).
//!
//! - `ramdisk`: a `fs::BlockDevice` over a caller-owned byte arena —
//!   the boot-test storage device (kernel FAT32 smoke) and the
//!   reference implementation the VirtIO/AHCI drivers will match.
//! - `RamDiskDriver`: `io::IoDriver` translating IRP read/write to
//!   sector ops with bounds validation (`STATUS_END_OF_FILE` past
//!   the end, information = bytes actually transferred).
//! - `virtio_blk`: modern VirtIO-Blk transport (S11 closed) —
//!   single-queue request chains over volatile DMA rings,
//!   `fs::BlockDevice` implementation (see module docs).

#![no_std]

#[cfg(test)]
extern crate std;

pub mod nvme;
pub mod ps2;
pub mod ramdisk;
pub mod virtio_blk;
pub mod virtio_net;

pub use ramdisk::{RamDisk, RamDiskDriver};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "drivers";
