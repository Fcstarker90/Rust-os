//! Filesystem layer (M8): block-device abstraction, MBR/GPT partition
//! parsing, FAT32 read/write.
//!
//! Bounds discipline: every sector/cluster computation is checked
//! (overflow, device size, FAT chain loops and corrupt links are
//! `STATUS_INVALID_IMAGE_FORMAT`, never hangs or wild accesses).
//! Directory support is 8.3 names + subdirectories; LFN entries are
//! skipped (tracked S11).

#![no_std]

#[cfg(test)]
extern crate std;

pub mod blockdev;
pub mod crc32;
pub mod fat32;
pub mod partition;

pub use blockdev::BlockDevice;
pub use fat32::{Fat32Volume, FileHint, FileInfo, RootEntry};
pub use partition::{parse_gpt, parse_mbr, Partition};

/// Subsystem name (scaffold marker kept from Phase 0).
pub const NAME: &str = "fs";
