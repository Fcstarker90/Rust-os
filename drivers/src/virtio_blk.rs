//! VirtIO-Blk modern transport (S11, landed M13.6+): PCI discovery,
//! VERSION_1 feature negotiation, single-queue request chains
//! (header → data → status) over volatile DMA rings, and an
//! `fs::BlockDevice` implementation. Patterns (caps walk, volatile
//! ring discipline, stride-4 notify, EOI-free polling) mirror the
//! proven VirtIO-Net transport in `virtio_net.rs`.
//!
//! Wire format: request header `{type u32, ioprio u32, sector u64}`
//! (16 B), data buffer (device-read for OUT, device-written for IN),
//! 1-byte status (0 OK / 1 IOERR / 2 UNSUPP) written by the device.
//! Single outstanding request; ≤16 sectors per request (8 KiB
//! bounce buffer in the device struct).

use crate::virtio_net::{parse_caps, used_pending, Desc, VirtQueue, QUEUE_N};
use ntabi::{KernelResult, NtStatus};

/// Legacy block device id.
pub const VIRTIO_BLK_LEGACY: u16 = 0x1001;
/// Transitional block device id.
pub const VIRTIO_BLK_TRANSITIONAL: u16 = 0x1042;

/// Find the first VirtIO-Blk device on bus 0 via config reader.
pub fn find_virtio_blk<F: FnMut(u8, u8, u8, u16) -> u32>(
    mut read: F,
) -> Option<crate::virtio_net::PciAddressAlias> {
    for dev in 0..32u8 {
        let id = read(0, dev, 0, 0);
        let vendor = (id & 0xFFFF) as u16;
        let device = (id >> 16) as u16;
        if vendor == crate::virtio_net::VIRTIO_VENDOR
            && (device == VIRTIO_BLK_LEGACY || device == VIRTIO_BLK_TRANSITIONAL)
        {
            return Some(crate::virtio_net::PciAddressAlias {
                segment: 0,
                bus: 0,
                device: dev,
                function: 0,
            });
        }
    }
    None
}

/// Feature acceptance for blk: VERSION_1 (bit 32, required) + FLUSH (bit 9).
pub const fn accept_blk_features(offered: u64) -> Option<u64> {
    let want = (1u64 << 32) | (1u64 << 9);
    let accepted = offered & want;
    if accepted & (1u64 << 32) == 0 {
        return None;
    }
    Some(accepted)
}

/// Request types.
pub const REQ_IN: u32 = 0;
pub const REQ_OUT: u32 = 1;
pub const REQ_FLUSH: u32 = 4;

/// Device status byte → NTSTATUS mapping (pure; host-tested).
pub const fn status_to_nt(status: u8) -> KernelResult<()> {
    match status {
        0 => Ok(()),                       // VIRTIO_BLK_S_OK
        1 => Err(NtStatus::UNSUCCESSFUL),  // VIRTIO_BLK_S_IOERR
        2 => Err(NtStatus::NOT_SUPPORTED), // VIRTIO_BLK_S_UNSUPP
        _ => Err(NtStatus::UNSUCCESSFUL),  // unknown: treat as I/O error
    }
}

/// Pure bounds gate for one host buffer transfer: returns sector count.
pub fn check_io(capacity: u64, lba: u64, buf_len: usize) -> KernelResult<u64> {
    if buf_len % 512 != 0 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let sectors = (buf_len / 512) as u64;
    fs::blockdev::validate_sector_range(lba, sectors, capacity)?;
    Ok(sectors)
}

/// Serialize a request header (pure; host-tested).
pub fn build_request_header(ty: u32, sector: u64) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[0..4].copy_from_slice(&ty.to_le_bytes());
    // ioprio @4..8 = 0
    h[8..16].copy_from_slice(&sector.to_le_bytes());
    h
}

/// Max sectors per single device request (bounce buffer bound).
/// Maximum sectors per single VirtIO-blk request (64 KiB bounce buffer).
/// Coalescing contiguous reads cuts Hyper-V WHPX VM-exits by 8x vs 8 KiB
/// and 128x vs single-sector 512 B reads.
pub const MAX_SECTORS_PER_REQ: u64 = 128;
const SECTOR_SIZE: usize = 512;
const BOUNCE: usize = (MAX_SECTORS_PER_REQ as usize) * SECTOR_SIZE;

// Common-config offsets (shared layout with virtio_net; see there).
mod coff {
    pub const DEVICE_FEATURE_SELECT: u64 = 0x00;
    pub const DEVICE_FEATURE: u64 = 0x04;
    pub const DRIVER_FEATURE_SELECT: u64 = 0x08;
    pub const DRIVER_FEATURE: u64 = 0x0C;
    pub const DEVICE_STATUS: u64 = 0x14;
    pub const QUEUE_SELECT: u64 = 0x16;
    pub const QUEUE_SIZE: u64 = 0x18;
    pub const QUEUE_ENABLE: u64 = 0x1C;
    pub const QUEUE_NOTIFY_OFF: u64 = 0x1E;
    pub const QUEUE_DESC: u64 = 0x20;
    pub const QUEUE_AVAIL: u64 = 0x28;
    pub const QUEUE_USED: u64 = 0x30;
}

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;

const DESC_F_NEXT: u16 = 1;
const DESC_F_WRITE: u16 = 2;

/// VirtIO-Blk transport state (kernel static; DMA storage embedded).
pub struct VirtioBlkDev {
    pub common_va: u64,
    pub notify_va: u64,
    pub device_va: u64,
    pub load_base: u64,
    pub capacity: u64,
    pub queue_size: u16,
    queue: VirtQueue,
    header: [u8; 16],
    status: u8,
    bounce: [u8; BOUNCE],
    avail_idx: u16,
    used_consummed: u16,
    notify_off: u16,
    flush_negotiated: bool,
    ready: bool,
}

impl VirtioBlkDev {
    pub const fn const_new() -> Self {
        Self {
            common_va: 0,
            notify_va: 0,
            device_va: 0,
            load_base: 0,
            capacity: 0,
            queue_size: 0,
            queue: VirtQueue::new(),
            header: [0; 16],
            status: 0,
            bounce: [0; BOUNCE],
            avail_idx: 0,
            used_consummed: 0,
            notify_off: 0,
            flush_negotiated: false,
            ready: false,
        }
    }

    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    fn phys_of(&self, va: u64) -> u64 {
        va.wrapping_sub(0xFFFF_FFFF_8000_0000)
            .wrapping_add(self.load_base)
    }

    /// One device request (header+data+status chain) over the
    /// internal bounce buffer (`len` ≤ BOUNCE), bounded wait.
    /// `spin_budget` is in pause iterations (device completion is
    /// normally synchronous on notify; FLUSH host fsync can lag).
    #[cfg(target_os = "none")]
    fn do_request(&mut self, ty: u32, sector: u64, len: usize) -> KernelResult<()> {
        self.do_request_budget(ty, sector, len, 200_000)
    }

    #[cfg(target_os = "none")]
    fn do_request_budget(
        &mut self,
        ty: u32,
        sector: u64,
        len: usize,
        spin_budget: u32,
    ) -> KernelResult<()> {
        if !self.ready {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        if len > BOUNCE {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        // Drain any stale completions from a previously timed-out
        // request so used-count accounting stays in sync (single
        // outstanding model: at most the one stale entry can pend).
        {
            let used_now =
                unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.queue.used.idx)) };
            while used_pending(used_now, self.used_consummed) > 0 {
                self.used_consummed = self.used_consummed.wrapping_add(1);
            }
        }
        self.header = build_request_header(ty, sector);
        self.status = 0xFF; // poison: device must overwrite
        let hdr_va = self.header.as_ptr() as u64;
        let data_va = self.bounce.as_ptr() as u64;
        let status_va = core::ptr::addr_of_mut!(self.status) as u64;
        let data_flags = if ty == REQ_IN {
            DESC_F_NEXT | DESC_F_WRITE
        } else {
            DESC_F_NEXT
        };
        // SAFETY: queue/bounce/status are ours (static); all ring and
        // descriptor writes volatile ahead of the mfence + idx write.
        unsafe {
            let d = core::ptr::addr_of_mut!(self.queue.desc);
            macro_rules! wv {
                ($slot:expr, $addr:expr, $len:expr, $flags:expr, $next:expr) => {{
                    core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[$slot].addr), $addr);
                    core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[$slot].len), $len);
                    core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[$slot].flags), $flags);
                    core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[$slot].next), $next);
                }};
            }
            wv!(0, self.phys_of(hdr_va), 16, DESC_F_NEXT, 1);
            wv!(1, self.phys_of(data_va), len as u32, data_flags, 2);
            wv!(2, self.phys_of(status_va), 1, DESC_F_WRITE, 0);
            let slot = (self.avail_idx as usize) % QUEUE_N;
            core::ptr::write_volatile(core::ptr::addr_of_mut!(self.queue.avail.ring[slot]), 0);
            self.avail_idx = self.avail_idx.wrapping_add(1);
            fence();
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(self.queue.avail.idx),
                self.avail_idx,
            );
        }
        self.notify(0);
        // Bounded completion wait (volatile used.idx read).
        let mut spins = 0u32;
        loop {
            // SAFETY: volatile read of device-written used.idx.
            let used_idx =
                unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.queue.used.idx)) };
            if used_pending(used_idx, self.used_consummed) > 0 {
                break;
            }
            if spins >= spin_budget {
                return Err(NtStatus::UNSUCCESSFUL);
            }
            spins += 1;
            core::hint::spin_loop();
        }
        self.used_consummed = self.used_consummed.wrapping_add(1);
        let st = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.status)) };
        status_to_nt(st)
    }

    #[cfg(target_os = "none")]
    fn notify(&self, queue: u16) {
        // Stride-4 addressing (see virtio_net bring-up notes).
        let addr = self.notify_va + self.notify_off as u64 * 4 + queue as u64 * 4;
        // SAFETY: notify register write (u16 queue index).
        unsafe { core::ptr::write_volatile(addr as *mut u16, queue) };
    }

    /// Flush outstanding writes (no-op success when FLUSH unnegotiated
    /// is *not* faked: returns NOT_SUPPORTED then). FLUSH chains are
    /// header+status only (no data descriptor, per spec).
    pub fn flush(&mut self) -> KernelResult<()> {
        if !self.flush_negotiated {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        #[cfg(target_os = "none")]
        {
            if !self.ready {
                return Err(NtStatus::NOT_SUPPORTED);
            }
            self.header = build_request_header(REQ_FLUSH, 0);
            self.status = 0xFF;
            let hdr_va = self.header.as_ptr() as u64;
            let status_va = core::ptr::addr_of_mut!(self.status) as u64;
            // SAFETY: queue/status are ours; volatile writes + fence.
            unsafe {
                let d = core::ptr::addr_of_mut!(self.queue.desc);
                core::ptr::write_volatile(
                    core::ptr::addr_of_mut!((*d)[0].addr),
                    self.phys_of(hdr_va),
                );
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[0].len), 16u32);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[0].flags), DESC_F_NEXT);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[0].next), 1);
                core::ptr::write_volatile(
                    core::ptr::addr_of_mut!((*d)[1].addr),
                    self.phys_of(status_va),
                );
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[1].len), 1u32);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[1].flags), DESC_F_WRITE);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d)[1].next), 0);
                let slot = (self.avail_idx as usize) % QUEUE_N;
                core::ptr::write_volatile(core::ptr::addr_of_mut!(self.queue.avail.ring[slot]), 0);
                self.avail_idx = self.avail_idx.wrapping_add(1);
                fence();
                core::ptr::write_volatile(
                    core::ptr::addr_of_mut!(self.queue.avail.idx),
                    self.avail_idx,
                );
            }
            self.notify(0);
            let mut spins = 0u32;
            loop {
                let used_idx =
                    unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.queue.used.idx)) };
                if used_pending(used_idx, self.used_consummed) > 0 {
                    break;
                }
                if spins >= 5_000_000 {
                    // host fsync can lag
                    return Err(NtStatus::UNSUCCESSFUL);
                }
                spins += 1;
                core::hint::spin_loop();
            }
            self.used_consummed = self.used_consummed.wrapping_add(1);
            let st = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.status)) };
            status_to_nt(st)
        }
        #[cfg(not(target_os = "none"))]
        {
            Err(NtStatus::NOT_SUPPORTED)
        }
    }
}

/// mfence with memory clobber (compiler + hardware ordering, as in
/// the net transport).
#[cfg(target_os = "none")]
fn fence() {
    // SAFETY: mfence is ring-0 harmless; no `nomem` so the compiler
    // also treats it as a memory barrier for descriptor stores.
    unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) };
}

impl fs::BlockDevice for VirtioBlkDev {
    fn sector_size(&self) -> u32 {
        SECTOR_SIZE as u32
    }
    fn sector_count(&self) -> u64 {
        self.capacity
    }
    fn read_sectors(&mut self, lba: u64, buf: &mut [u8]) -> KernelResult<()> {
        let total = check_io(self.capacity, lba, buf.len())?;
        #[cfg(target_os = "none")]
        {
            let mut done = 0u64;
            while done < total {
                let n = core::cmp::min(MAX_SECTORS_PER_REQ, total - done);
                let chunk = (n as usize) * SECTOR_SIZE;
                self.do_request(REQ_IN, lba + done, chunk)?;
                buf[(done as usize) * SECTOR_SIZE..(done as usize) * SECTOR_SIZE + chunk]
                    .copy_from_slice(&self.bounce[..chunk]);
                done += n;
            }
            Ok(())
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = total;
            Err(NtStatus::NOT_SUPPORTED)
        }
    }
    fn write_sectors(&mut self, lba: u64, buf: &[u8]) -> KernelResult<()> {
        let total = check_io(self.capacity, lba, buf.len())?;
        #[cfg(target_os = "none")]
        {
            let mut done = 0u64;
            while done < total {
                let n = core::cmp::min(MAX_SECTORS_PER_REQ, total - done);
                let chunk = (n as usize) * SECTOR_SIZE;
                self.bounce[..chunk].copy_from_slice(
                    &buf[(done as usize) * SECTOR_SIZE..(done as usize) * SECTOR_SIZE + chunk],
                );
                self.do_request(REQ_OUT, lba + done, chunk)?;
                done += n;
            }
            Ok(())
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = total;
            Err(NtStatus::NOT_SUPPORTED)
        }
    }
}

/// The single transport instance (kernel static).
static mut VIRTIO_BLK_DEV: VirtioBlkDev = VirtioBlkDev::const_new();

/// Access the transport (kernel init owns the single borrow).
///
/// # Safety invariants
/// Call only from the kernel init path (single CPU, no concurrency).
pub fn dev_mut() -> &'static mut VirtioBlkDev {
    // SAFETY: single-CPU boot use; see fn docs.
    unsafe { &mut *core::ptr::addr_of_mut!(VIRTIO_BLK_DEV) }
}

/// Initialize the blk transport: `window_va` is the kernel VA mapping
/// of the modern BAR (see `virtio_net::modern_bar_phys` — reuse via
/// the kernel's mapper), `load_base` for DMA translation. Returns
/// capacity in sectors.
#[cfg(target_os = "none")]
pub fn init_transport_blk(
    addr: &crate::virtio_net::PciAddressAlias,
    window_va: u64,
    load_base: u64,
) -> KernelResult<u64> {
    use crate::virtio_net::read_config_io;
    let caps = parse_caps(|reg| read_config_io(addr.bus, addr.device, addr.function, reg))
        .ok_or(NtStatus::NOT_SUPPORTED)?;
    if caps.common.0 != caps.notify.0 || caps.common.0 != caps.device.0 {
        return Err(NtStatus::NOT_SUPPORTED);
    }
    let dev = dev_mut();
    dev.common_va = window_va + caps.common.1;
    dev.notify_va = window_va + caps.notify.1;
    dev.device_va = window_va + caps.device.1;
    dev.load_base = load_base;
    let rd8 = |d: &VirtioBlkDev, o: u64| unsafe {
        core::ptr::read_volatile((d.common_va + o) as *const u8)
    };
    let wr8 = |d: &VirtioBlkDev, o: u64, v: u8| unsafe {
        core::ptr::write_volatile((d.common_va + o) as *mut u8, v)
    };
    let rd16 = |d: &VirtioBlkDev, o: u64| unsafe {
        core::ptr::read_volatile((d.common_va + o) as *const u16)
    };
    let wr16 = |d: &VirtioBlkDev, o: u64, v: u16| unsafe {
        core::ptr::write_volatile((d.common_va + o) as *mut u16, v)
    };
    let rd32 = |d: &VirtioBlkDev, o: u64| unsafe {
        core::ptr::read_volatile((d.common_va + o) as *const u32)
    };
    let wr32 = |d: &VirtioBlkDev, o: u64, v: u32| unsafe {
        core::ptr::write_volatile((d.common_va + o) as *mut u32, v)
    };
    // Reset (also stops the device if firmware left it running).
    wr8(dev, coff::DEVICE_STATUS, 0);
    let mut spins = 0u32;
    while rd8(dev, coff::DEVICE_STATUS) != 0 {
        if spins >= 1_000_000 {
            return Err(NtStatus::UNSUCCESSFUL);
        }
        spins += 1;
        core::hint::spin_loop();
    }
    wr8(dev, coff::DEVICE_STATUS, STATUS_ACKNOWLEDGE);
    wr8(dev, coff::DEVICE_STATUS, STATUS_ACKNOWLEDGE | STATUS_DRIVER);
    wr32(dev, coff::DEVICE_FEATURE_SELECT, 0);
    let lo = rd32(dev, coff::DEVICE_FEATURE) as u64;
    wr32(dev, coff::DEVICE_FEATURE_SELECT, 1);
    let hi = rd32(dev, coff::DEVICE_FEATURE) as u64;
    let accepted = accept_blk_features(lo | (hi << 32)).ok_or(NtStatus::NOT_SUPPORTED)?;
    dev.flush_negotiated = accepted & (1u64 << 9) != 0;
    wr32(dev, coff::DRIVER_FEATURE_SELECT, 0);
    wr32(dev, coff::DRIVER_FEATURE, accepted as u32);
    wr32(dev, coff::DRIVER_FEATURE_SELECT, 1);
    wr32(dev, coff::DRIVER_FEATURE, (accepted >> 32) as u32);
    wr8(
        dev,
        coff::DEVICE_STATUS,
        STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK,
    );
    if rd8(dev, coff::DEVICE_STATUS) & STATUS_FEATURES_OK == 0 {
        return Err(NtStatus::UNSUCCESSFUL);
    }
    // Queue 0 setup (single queue for blk).
    wr16(dev, coff::QUEUE_SELECT, 0);
    // Read notify_off before any enable-probe writes (see net notes).
    dev.notify_off = rd16(dev, coff::QUEUE_NOTIFY_OFF);
    let size = rd16(dev, coff::QUEUE_SIZE);
    if size == 0 {
        return Err(NtStatus::UNSUCCESSFUL);
    }
    let n = size.min(QUEUE_N as u16);
    wr16(dev, coff::QUEUE_SIZE, n);
    dev.queue_size = n;
    let desc_va = dev.queue.desc.as_ptr() as u64;
    let avail_va = core::ptr::addr_of!(dev.queue.avail) as u64;
    let used_va = core::ptr::addr_of!(dev.queue.used) as u64;
    let wr64 = |d: &VirtioBlkDev, o: u64, v: u64| {
        wr32(d, o, v as u32);
        wr32(d, o + 4, (v >> 32) as u32);
    };
    wr64(dev, coff::QUEUE_DESC, dev.phys_of(desc_va));
    wr64(dev, coff::QUEUE_AVAIL, dev.phys_of(avail_va));
    wr64(dev, coff::QUEUE_USED, dev.phys_of(used_va));
    let mut enabled = false;
    for cand in [coff::QUEUE_ENABLE, 0x1A, 0x1E] {
        wr16(dev, cand, 1);
        if rd16(dev, cand) == 1 {
            enabled = true;
            break;
        }
    }
    if !enabled {
        return Err(NtStatus::UNSUCCESSFUL);
    }
    // Capacity from device config (@0, u64 sectors).
    let devcfg = dev.device_va;
    let cap_lo = unsafe { core::ptr::read_volatile(devcfg as *const u32) } as u64;
    let cap_hi = unsafe { core::ptr::read_volatile((devcfg + 4) as *const u32) } as u64;
    dev.capacity = cap_lo | (cap_hi << 32);
    if dev.capacity == 0 {
        return Err(NtStatus::UNSUCCESSFUL);
    }
    wr8(
        dev,
        coff::DEVICE_STATUS,
        STATUS_ACKNOWLEDGE | STATUS_DRIVER | STATUS_FEATURES_OK | STATUS_DRIVER_OK,
    );
    dev.ready = true;
    Ok(dev.capacity)
}

/// Generic block IRP driver (M8.2): mediates `IoManager` IRPs onto
/// any `fs::BlockDevice` (VirtIO-Blk in kernel, RamDisk in tests).
/// Semantics mirror `RamDiskDriver`: range-validated sector-stepped
/// transfers through a caller scratch buffer (kernel binding owns
/// final user copies in real use; here scratch *is* the staging
/// buffer, exactly as the M8 smoke treats it). Completion always
/// goes through `complete_irp` with the transferred byte count —
/// never a leaked IRP on error paths.
pub struct BlockIrpDriver<'a, D: fs::BlockDevice> {
    pub dev: &'a mut D,
    pub scratch: &'a mut [u8],
}

impl<D: fs::BlockDevice> io::irp::IoDriver for BlockIrpDriver<'_, D> {
    fn dispatch(&mut self, manager: &mut io::irp::IoManager, slot: usize) -> KernelResult<()> {
        use io::irp::IrpParameters;
        let params = manager.get(slot)?.stack.params;
        let sector = self.dev.sector_size() as u64;
        let device_bytes = self.dev.sector_count() * sector;
        match params {
            IrpParameters::Read { length, offset } => {
                if let Err(s) = io::validate_io_range(offset, length, u32::MAX, device_bytes) {
                    return manager.complete_irp(slot, s, 0);
                }
                let mut done: u32 = 0;
                let mut sector_buf = [0u8; 512];
                while done < length {
                    let lba = (offset + done as u64) / sector;
                    let within = ((offset + done as u64) % sector) as usize;
                    let avail = (sector as usize - within) as u32;
                    let take = core::cmp::min(avail, length - done);
                    // Read one sector (512B devices; larger sectors
                    // read fully into a bounded stack buffer is not
                    // possible in general — our devices are 512B).
                    let n = core::cmp::min(sector as usize, sector_buf.len());
                    if let Err(s) = self.dev.read_sectors(lba, &mut sector_buf[..n]) {
                        return manager.complete_irp(slot, s, done as u64);
                    }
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
                if let Err(s) = io::validate_io_range(offset, length, u32::MAX, device_bytes) {
                    return manager.complete_irp(slot, s, 0);
                }
                let mut done: u32 = 0;
                let mut sector_buf = [0u8; 512];
                while done < length {
                    let off = offset + done as u64;
                    let lba = off / sector;
                    let within = (off % sector) as usize;
                    let take = core::cmp::min((sector as usize - within) as u32, length - done);
                    let n = core::cmp::min(sector as usize, sector_buf.len());
                    if within != 0 || take as usize != n {
                        if let Err(s) = self.dev.read_sectors(lba, &mut sector_buf[..n]) {
                            return manager.complete_irp(slot, s, done as u64);
                        }
                    }
                    let src = &self.scratch[done as usize..done as usize + take as usize];
                    sector_buf[within..within + take as usize].copy_from_slice(src);
                    if let Err(s) = self.dev.write_sectors(lba, &sector_buf[..n]) {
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

    #[test]
    fn request_header_layout() {
        let h = build_request_header(0, 0x1122_3344_5566_7788);
        assert_eq!(&h[0..4], &0u32.to_le_bytes()); // IN
        assert_eq!(&h[4..8], &[0; 4]); // ioprio
        assert_eq!(&h[8..16], &0x1122_3344_5566_7788u64.to_le_bytes());
        let w = build_request_header(REQ_OUT, 7);
        assert_eq!(&w[0..4], &1u32.to_le_bytes());
        assert_eq!(&w[8..16], &7u64.to_le_bytes());
    }

    #[test]
    fn status_mapping() {
        assert!(status_to_nt(0).is_ok());
        assert_eq!(status_to_nt(1), Err(NtStatus::UNSUCCESSFUL));
        assert_eq!(status_to_nt(2), Err(NtStatus::NOT_SUPPORTED));
        assert_eq!(status_to_nt(0xFF), Err(NtStatus::UNSUCCESSFUL));
    }

    #[test]
    fn io_bounds() {
        assert_eq!(check_io(100, 0, 512).unwrap(), 1);
        assert_eq!(check_io(100, 99, 512).unwrap(), 1);
        assert!(check_io(100, 100, 512).is_err()); // past end
        assert!(check_io(100, 0, 513).is_err()); // not sector multiple
        assert!(check_io(100, u64::MAX - 1, 1024).is_err()); // overflow
        assert_eq!(check_io(0, 0, 0).unwrap(), 0); // zero-length no-op
        assert_eq!(check_io(100, 50, 0).unwrap(), 0);
    }

    #[test]
    fn blk_feature_acceptance() {
        // VERSION_1 (bit32) required; FLUSH (bit9) optional-accept.
        assert_eq!(
            accept_blk_features((1u64 << 32) | (1 << 9) | 0xFFFF),
            Some((1u64 << 32) | (1 << 9))
        );
        assert_eq!(accept_blk_features(1u64 << 32), Some(1u64 << 32));
        assert_eq!(accept_blk_features(1u64 << 9), None); // no VERSION_1
        assert_eq!(accept_blk_features(0), None);
    }

    #[test]
    fn block_irp_driver_read_write_eof() {
        use crate::ramdisk::RamDisk;
        use fs::BlockDevice as _;
        use io::irp::{dispatch_irp, IoStackLocation, IrpMajor};
        use std::vec::Vec;
        let mut arena = Vec::new();
        arena.resize(8192, 0u8);
        let mut disk = RamDisk::new(&mut arena).unwrap();
        disk.write_sectors(1, &[b'Q'; 512]).unwrap();
        let mut scratch = [0u8; 64];
        let mut driver = BlockIrpDriver {
            dev: &mut disk,
            scratch: &mut scratch,
        };
        let mut mgr = io::irp::IoManager::new();
        // Read 16B @512 (sector 1 pattern).
        let slot = mgr
            .alloc_irp(IoStackLocation {
                major: IrpMajor::Read,
                params: io::irp::IrpParameters::Read {
                    length: 16,
                    offset: 512,
                },
                device_index: 0,
                buffer: 0,
            })
            .unwrap();
        let st = dispatch_irp(&mut mgr, slot, &mut driver).unwrap();
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(mgr.get(slot).unwrap().information, 16);
        assert!(driver.scratch[..16].iter().all(|&b| b == b'Q'));
        mgr.free_irp(slot).unwrap();
        // Write 8B @1024 (sector 2) then read back via device.
        driver.scratch[..8].copy_from_slice(b"IRPWRIT!");
        let slot = mgr
            .alloc_irp(IoStackLocation {
                major: IrpMajor::Write,
                params: io::irp::IrpParameters::Write {
                    length: 8,
                    offset: 1024,
                },
                device_index: 0,
                buffer: 0,
            })
            .unwrap();
        let st = dispatch_irp(&mut mgr, slot, &mut driver).unwrap();
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(mgr.get(slot).unwrap().information, 8);
        let mut back = [0u8; 512];
        driver.dev.read_sectors(2, &mut back).unwrap();
        assert_eq!(&back[..8], b"IRPWRIT!");
        mgr.free_irp(slot).unwrap();
        // Past-end read completes END_OF_FILE with info 0 (no leak:
        // slot still completable/freeable exactly once).
        let slot = mgr
            .alloc_irp(IoStackLocation {
                major: IrpMajor::Read,
                params: io::irp::IrpParameters::Read {
                    length: 16,
                    offset: 8192,
                },
                device_index: 0,
                buffer: 0,
            })
            .unwrap();
        let st = dispatch_irp(&mut mgr, slot, &mut driver).unwrap();
        assert_eq!(st, NtStatus::END_OF_FILE);
        assert_eq!(mgr.get(slot).unwrap().information, 0);
        mgr.free_irp(slot).unwrap();
    }

    #[test]
    fn find_blk_scans_bus0() {
        let fake = |_b: u8, dev: u8, _f: u8, reg: u16| -> u32 {
            if reg == 0 && dev == 3 {
                0x1042_1AF4 // transitional blk
            } else {
                0xFFFF_FFFF
            }
        };
        let found = find_virtio_blk(fake).unwrap();
        assert_eq!(found.device, 3);
        let none = find_virtio_blk(|_, _, _, _| 0xFFFF_FFFF);
        assert!(none.is_none());
    }
}
