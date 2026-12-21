//! Block-device trait (M8): sector-addressed storage under the
//! filesystem and partition layers.

use ntabi::{KernelResult, NtStatus};

/// A sector-addressed block device.
pub trait BlockDevice {
    /// Sector size in bytes (power of two, ≥ 512 in practice).
    fn sector_size(&self) -> u32;
    /// Total addressable sectors.
    fn sector_count(&self) -> u64;
    /// Read `buf.len()/sector_size` sectors starting at `lba`.
    /// `buf` length must be a sector multiple.
    fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> KernelResult<()>;
    /// Write sectors (default: read-only device).
    fn write_sectors(&mut self, _lba: u64, _buf: &[u8]) -> KernelResult<()> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
}

/// Validate a sector range against device capacity + arithmetic
/// overflow. Shared bounds gate for drivers/filesystems.
pub fn validate_sector_range(lba: u64, sectors: u64, total_sectors: u64) -> KernelResult<()> {
    let end = lba
        .checked_add(sectors)
        .ok_or(NtStatus::INVALID_PARAMETER)?;
    if end > total_sectors {
        return Err(NtStatus::END_OF_FILE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_validation() {
        assert!(validate_sector_range(0, 10, 100).is_ok());
        assert!(validate_sector_range(99, 1, 100).is_ok());
        assert_eq!(
            validate_sector_range(100, 1, 100),
            Err(NtStatus::END_OF_FILE)
        );
        assert!(validate_sector_range(u64::MAX - 1, 4, u64::MAX).is_err()); // overflow
        assert!(validate_sector_range(0, 0, 0).is_ok());
    }
}
