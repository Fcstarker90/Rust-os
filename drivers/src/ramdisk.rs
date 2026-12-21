//! RAM-disk block device + IRP driver adapter (M8).

use fs::blockdev::{validate_sector_range, BlockDevice};
use io::irp::{IoDriver, IoManager, IrpParameters};
use ntabi::{KernelResult, NtStatus};

/// Block device over a byte arena (sector = 512 bytes).
pub struct RamDisk<'a> {
    data: &'a mut [u8],
}

impl<'a> RamDisk<'a> {
    pub fn new(data: &'a mut [u8]) -> KernelResult<Self> {
        if data.is_empty() || data.len() % 512 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(Self { data })
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.data
    }
}

impl BlockDevice for RamDisk<'_> {
    fn sector_size(&self) -> u32 {
        512
    }
    fn sector_count(&self) -> u64 {
        (self.data.len() / 512) as u64
    }
    fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> KernelResult<()> {
        if buf.len() % 512 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        validate_sector_range(lba, (buf.len() / 512) as u64, self.sector_count())?;
        let off = (lba * 512) as usize;
        buf.copy_from_slice(&self.data[off..off + buf.len()]);
        Ok(())
    }
    fn write_sectors(&mut self, lba: u64, buf: &[u8]) -> KernelResult<()> {
        if buf.len() % 512 != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        validate_sector_range(lba, (buf.len() / 512) as u64, self.sector_count())?;
        let off = (lba * 512) as usize;
        self.data[off..off + buf.len()].copy_from_slice(buf);
        Ok(())
    }
}

/// IRP driver over a `RamDisk` (reads/writes at byte offsets in the
/// IRP parameters; buffer is the raw user/kernel VA in `stack.buffer`
/// filled via identity-window copies in the kernel binding — the
/// driver itself works on `&mut [u8]`-equivalent slices supplied by
/// its `io_buffer` callback... M8.1 simplification: the driver holds
/// the disk and a scratch sector buffer; the *kernel* binding copies
/// user↔scratch around dispatch (documented in kernel init_m8).
pub struct RamDiskDriver<'a> {
    pub disk: &'a mut RamDisk<'a>,
    /// Scratch for one sector transfer (kernel binding stitches
    /// multi-sector IRPs through repeated dispatch or this buffer
    /// is sized by the caller for small transfers).
    pub scratch: &'a mut [u8],
}

impl IoDriver for RamDiskDriver<'_> {
    fn dispatch(&mut self, manager: &mut IoManager, slot: usize) -> KernelResult<()> {
        let (params, buffer_va) = {
            let irp = manager.get(slot)?;
            (irp.stack.params, irp.stack.buffer)
        };
        let _ = buffer_va; // kernel binding owns the actual copy (see docs)
        match params {
            IrpParameters::Read { length, offset } => {
                let device_bytes = self.disk.sector_count() * 512;
                let want = io::validate_io_range(offset, length, u32::MAX, device_bytes);
                if let Err(s) = want {
                    return manager.complete_irp(slot, s, 0);
                }
                // Transfer clamped to scratch capacity per sector steps.
                let mut done: u32 = 0;
                let mut sector_buf = [0u8; 512];
                while done < length {
                    let lba = (offset + done as u64) / 512;
                    let within = ((offset + done as u64) % 512) as usize;
                    let avail_in_sector = 512 - within;
                    let take = core::cmp::min(avail_in_sector as u32, length - done);
                    if let Err(s) = self.disk.read_sectors(lba, &mut sector_buf) {
                        return manager.complete_irp(slot, s, done as u64);
                    }
                    // Staging into scratch is the kernel binding's job;
                    // here we validate + count (see module docs). The
                    // kernel copies from `scratch` after dispatch in
                    // the M8 smoke (single-sector transfers there).
                    let cap = self.scratch.len();
                    let copy_n = core::cmp::min(take as usize, cap.saturating_sub(done as usize));
                    if copy_n > 0 {
                        self.scratch[done as usize..done as usize + copy_n]
                            .copy_from_slice(&sector_buf[within..within + copy_n]);
                    }
                    done += take;
                }
                manager.complete_irp(slot, NtStatus::SUCCESS, done as u64)
            }
            IrpParameters::Write { length, offset } => {
                let device_bytes = self.disk.sector_count() * 512;
                if let Err(s) = io::validate_io_range(offset, length, u32::MAX, device_bytes) {
                    return manager.complete_irp(slot, s, 0);
                }
                // v1 driver writes only whole sectors from scratch;
                // partial-sector tails are read-modify-write via the
                // scratch staging the kernel binding provides.
                let mut done: u32 = 0;
                let mut sector_buf = [0u8; 512];
                while done < length {
                    let off = offset + done as u64;
                    let lba = off / 512;
                    let within = (off % 512) as usize;
                    let take = core::cmp::min((512 - within) as u32, length - done);
                    if within != 0 || take != 512 {
                        if let Err(s) = self.disk.read_sectors(lba, &mut sector_buf) {
                            return manager.complete_irp(slot, s, done as u64);
                        }
                    }
                    let src = &self.scratch[done as usize..done as usize + take as usize];
                    sector_buf[within..within + take as usize].copy_from_slice(src);
                    if let Err(s) = self.disk.write_sectors(lba, &sector_buf) {
                        return manager.complete_irp(slot, s, done as u64);
                    }
                    done += take;
                }
                manager.complete_irp(slot, NtStatus::SUCCESS, done as u64)
            }
            _ => manager.complete_irp(slot, NtStatus::NOT_SUPPORTED, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::irp::{IoStackLocation, IrpMajor};
    use std::vec::Vec;

    #[test]
    fn ramdisk_sectors_and_bounds() {
        let mut arena = Vec::new();
        arena.resize(4096, 0u8);
        let mut disk = RamDisk::new(&mut arena).unwrap();
        assert_eq!(disk.sector_count(), 8);
        disk.write_sectors(2, &[7u8; 512]).unwrap();
        let mut buf = [0u8; 512];
        disk.read_sectors(2, &mut buf).unwrap();
        assert!(buf.iter().all(|&b| b == 7));
        assert_eq!(disk.read_sectors(8, &mut buf), Err(NtStatus::END_OF_FILE));
        assert!(disk.read_sectors(u64::MAX - 1, &mut buf).is_err());
        assert!(disk.write_sectors(0, &[1u8; 100]).is_err()); // unaligned len
    }

    #[test]
    fn irp_read_write_through_driver() {
        let mut arena = Vec::new();
        arena.resize(8192, 0u8);
        // Seed sector 1 with a pattern via the device itself.
        {
            let mut d = RamDisk::new(&mut arena).unwrap();
            d.write_sectors(1, &[b'Q'; 512]).unwrap();
        }
        let mut disk = RamDisk::new(&mut arena).unwrap();
        let mut scratch = [0u8; 64];
        let mut driver = RamDiskDriver {
            disk: &mut disk,
            scratch: &mut scratch,
        };
        let mut mgr = IoManager::new();
        // Read 16 bytes at offset 512 (sector 1).
        let slot = mgr
            .alloc_irp(IoStackLocation {
                major: IrpMajor::Read,
                params: IrpParameters::Read {
                    length: 16,
                    offset: 512,
                },
                device_index: 0,
                buffer: 0,
            })
            .unwrap();
        let status = io::irp::dispatch_irp(&mut mgr, slot, &mut driver).unwrap();
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(mgr.get(slot).unwrap().information, 16);
        assert!(driver.scratch[..16].iter().all(|&b| b == b'Q'));
        mgr.free_irp(slot).unwrap();
        // Read beyond EOF completes END_OF_FILE with info 0.
        let slot = mgr
            .alloc_irp(IoStackLocation {
                major: IrpMajor::Read,
                params: IrpParameters::Read {
                    length: 16,
                    offset: 8192,
                },
                device_index: 0,
                buffer: 0,
            })
            .unwrap();
        let status = io::irp::dispatch_irp(&mut mgr, slot, &mut driver).unwrap();
        assert_eq!(status, NtStatus::END_OF_FILE);
        assert_eq!(mgr.get(slot).unwrap().information, 0);
    }
}
