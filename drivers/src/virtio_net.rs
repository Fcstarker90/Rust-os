//! VirtIO-Net PCI discovery (M12): config-space scan logic over a
//! config-read closure (host-tested); the PCI transport itself
//! (virtqueue setup, DMA buffers) is deferred post-QEMU (S15) —
//! `probe` reports discovery only, never a working driver.

use hal_pci_addr::PciAddress;
pub use hal_pci_addr::PciAddress as PciAddressAlias;

/// VirtIO PCI vendor id.
pub const VIRTIO_VENDOR: u16 = 0x1AF4;
/// Legacy net device id.
pub const VIRTIO_NET_LEGACY: u16 = 0x1000;
/// Transitional net device id.
pub const VIRTIO_NET_TRANSITIONAL: u16 = 0x1041;

/// Find the first VirtIO-Net device on bus 0 via `read(bus,dev,fn,reg)`.
pub fn find_virtio_net<F: FnMut(u8, u8, u8, u16) -> u32>(mut read: F) -> Option<PciAddress> {
    for dev in 0..32u8 {
        let id = read(0, dev, 0, 0);
        let vendor = (id & 0xFFFF) as u16;
        let device = (id >> 16) as u16;
        if vendor == VIRTIO_VENDOR
            && (device == VIRTIO_NET_LEGACY || device == VIRTIO_NET_TRANSITIONAL)
        {
            return Some(PciAddress::new(0, 0, dev, 0));
        }
    }
    None
}

/// Read a PCI config dword via legacy CF8/CFC port I/O (target only).
///
/// # Safety invariants
/// Port I/O side effects only; the address encoding is the standard
/// PCI config mechanism #1 (0xCF8 address port, 0xCFC data port),
/// `reg` must be dword-aligned (bits 1:0 ignored by hardware).
/// Ring 0 only; no memory touched.
#[cfg(target_os = "none")]
pub fn read_config_io(bus: u8, dev: u8, func: u8, reg: u16) -> u32 {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((reg & 0xFC) as u32);
    let value: u32;
    // SAFETY: per fn contract. outl to 0xCF8, inl from 0xCFC.
    unsafe {
        core::arch::asm!(
            "out dx, eax",
            in("dx") 0xCF8u16,
            in("rax") addr,
            options(nomem, nostack, preserves_flags),
        );
        core::arch::asm!(
            "in eax, dx",
            in("dx") 0xCFCu16,
            out("rax") value,
            options(nomem, nostack, preserves_flags),
        );
    }
    value
}

// --- Modern VirtIO transport (S15, QEMU-verified layout) ---
//
// Common-config offsets below were pinned empirically under QEMU
// (device_feature_select@0x00 confirmed by select readback,
// queue_msix_vector@0x10=0xFFFF, num_queues@0x12=3,
// device_status byte@0x14 (write sticks), queue_select@0x16,
// queue_size@0x18=256 after select). queue_enable/queue_notify_off
// use the Linux struct layout (0x1C/0x1E) with readback probing.

use ntabi::{KernelResult, NtStatus};

/// Parsed modern-VirtIO capabilities (bar index, offset[, multiplier]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioCaps {
    pub common: (u8, u64),
    pub notify: (u8, u64, u32),
    pub isr: (u8, u64),
    pub device: (u8, u64),
}

/// Walk the PCI capability chain (vendor caps, type byte distinguishes
/// common=1/notify=2/isr=3/device=4) over a config-dword reader.
pub fn parse_caps<F: FnMut(u16) -> u32>(mut read: F) -> Option<VirtioCaps> {
    let mut common = None;
    let mut notify = None;
    let mut isr = None;
    let mut device = None;
    let mut cap = (read(0x34) & 0xFF) as u16;
    for _ in 0..32 {
        if cap == 0 {
            break;
        }
        let d0 = read(cap);
        let id = d0 & 0xFF;
        let next = ((d0 >> 8) & 0xFF) as u16;
        let typ = (d0 >> 24) & 0xFF;
        if id == 9 {
            let bar = (read(cap + 4) & 0xFF) as u8;
            let off = read(cap + 8) as u64;
            match typ {
                1 => common = Some((bar, off)),
                2 => notify = Some((bar, off, read(cap + 12))),
                3 => isr = Some((bar, off)),
                4 => device = Some((bar, off)),
                _ => {}
            }
        }
        cap = next;
    }
    Some(VirtioCaps {
        common: common?,
        notify: notify?,
        isr: isr?,
        device: device?,
    })
}

/// Feature negotiation mask: require VERSION_1, accept MAC if offered.
pub const fn accept_features(offered: u64) -> Option<u64> {
    let want = (1u64 << 32) | 1u64; // F_VERSION_1 | F_MAC
    let accepted = offered & want;
    if accepted & (1u64 << 32) == 0 {
        return None;
    }
    Some(accepted)
}

/// Pending used-ring entries (wrapping u16 arithmetic).
pub const fn used_pending(used_idx: u16, consumed: u16) -> u16 {
    used_idx.wrapping_sub(consumed)
}

/// Write a PCI config dword via CF8/CFC (target only).
///
/// # Safety invariants
/// Standard mechanism #1 port I/O; `reg` dword-aligned; ring 0.
#[cfg(target_os = "none")]
pub fn write_config_io(bus: u8, dev: u8, func: u8, reg: u16, value: u32) {
    let addr: u32 = 0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32) << 11)
        | ((func as u32) << 8)
        | ((reg & 0xFC) as u32);
    // SAFETY: per fn contract.
    unsafe {
        core::arch::asm!("out dx, eax", in("dx") 0xCF8u16, in("rax") addr as u64, options(nomem, nostack, preserves_flags));
        core::arch::asm!("out dx, eax", in("dx") 0xCFCu16, in("rax") value as u64, options(nomem, nostack, preserves_flags));
    }
}

/// Physical base of the modern-config BAR (target only; None when no
/// modern caps). The kernel maps this window before init_transport.
#[cfg(target_os = "none")]
pub fn modern_bar_phys(addr: &PciAddress) -> Option<u64> {
    let caps = parse_caps(|reg| read_config_io(addr.bus, addr.device, addr.function, reg))?;
    let bar = caps.common.0 as usize;
    if bar >= 5 {
        return None;
    }
    let lo = read_config_io(addr.bus, addr.device, addr.function, 0x10 + 4 * bar as u16) as u64;
    let hi = read_config_io(
        addr.bus,
        addr.device,
        addr.function,
        0x10 + 4 * (bar as u16 + 1),
    ) as u64;
    let phys = (lo | (hi << 32)) & !0xFFF;
    if phys == 0 {
        None
    } else {
        Some(phys)
    }
}

#[cfg(not(target_os = "none"))]
pub fn modern_bar_phys(_addr: &PciAddress) -> Option<u64> {
    None
}

/// Number of descriptors per queue used by this driver.
pub const QUEUE_N: usize = 16;
/// RX buffer size (max Ethernet frame + slack).
pub const RX_BUF: usize = 2048;

/// Virtqueue descriptor (16 bytes, spec §2.6).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Desc {
    pub addr: u64,
    pub len: u32,
    pub flags: u16,
    pub next: u16,
}
const _: () = assert!(core::mem::size_of::<Desc>() == 16);

/// Available ring header+entries.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AvailRing {
    pub flags: u16,
    pub idx: u16,
    pub ring: [u16; QUEUE_N],
    pub used_event: u16,
}

/// Used ring element.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UsedElem {
    pub id: u32,
    pub len: u32,
}

/// Used ring header+entries.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UsedRing {
    pub flags: u16,
    pub idx: u16,
    pub ring: [UsedElem; QUEUE_N],
    pub avail_event: u16,
}

const DESC_F_WRITE: u16 = 2;

/// One virtqueue's DMA structures (16-byte aligned base).
#[repr(C, align(16))]
pub struct VirtQueue {
    pub desc: [Desc; QUEUE_N],
    pub avail: AvailRing,
    pub used: UsedRing,
}

impl VirtQueue {
    pub const fn new() -> Self {
        Self {
            desc: [Desc {
                addr: 0,
                len: 0,
                flags: 0,
                next: 0,
            }; QUEUE_N],
            avail: AvailRing {
                flags: 0,
                idx: 0,
                ring: [0; QUEUE_N],
                used_event: 0,
            },
            used: UsedRing {
                flags: 0,
                idx: 0,
                ring: [UsedElem { id: 0, len: 0 }; QUEUE_N],
                avail_event: 0,
            },
        }
    }
}

/// VirtIO-Net modern transport state (kernel static; all ring/buffer
/// storage embedded so DMA addresses derive from the static's VA).
pub struct VirtioNetDev {
    pub common_va: u64,
    pub notify_va: u64,
    pub device_va: u64,
    pub notify_mult: u32,
    pub load_base: u64,
    pub mac: [u8; 6],
    pub rxq: VirtQueue,
    pub txq: VirtQueue,
    pub rx_bufs: [[u8; RX_BUF]; QUEUE_N],
    pub tx_buf: [u8; RX_BUF],
    rx_avail_idx: u16,
    rx_used_consummed: u16,
    tx_avail_idx: u16,
    tx_used_consummed: u16,
    rx_notify_off: u16,
    tx_notify_off: u16,
    ready: bool,
    enable_off: u64,
}

impl VirtioNetDev {
    pub const fn const_new() -> Self {
        Self {
            common_va: 0,
            notify_va: 0,
            device_va: 0,
            notify_mult: 0,
            load_base: 0,
            mac: [0; 6],
            rxq: VirtQueue::new(),
            txq: VirtQueue::new(),
            rx_bufs: [[0; RX_BUF]; QUEUE_N],
            tx_buf: [0; RX_BUF],
            rx_avail_idx: 0,
            rx_used_consummed: 0,
            tx_avail_idx: 0,
            tx_used_consummed: 0,
            rx_notify_off: 0,
            tx_notify_off: 0,
            ready: false,
            enable_off: 0,
        }
    }

    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    /// (rx_used_consummed, device rx used.idx volatile) — diagnostics.
    #[cfg(target_os = "none")]
    pub fn rx_counters(&self) -> (u16, u16) {
        // SAFETY: volatile read of device-written used.idx.
        let u = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.rxq.used.idx)) };
        (self.rx_used_consummed, u)
    }

    fn phys_of(&self, va: u64) -> u64 {
        va.wrapping_sub(0xFFFF_FFFF_8000_0000)
            .wrapping_add(self.load_base)
    }
}

/// The single transport instance (kernel static).
static mut VIRTIO_NET_DEV: VirtioNetDev = VirtioNetDev::const_new();

/// Access the transport (kernel init owns the single borrow).
///
/// # Safety invariants
/// Call only from the kernel init path / LinkLayer adapter (single
/// CPU, no concurrent access while initialized).
pub fn dev_mut() -> &'static mut VirtioNetDev {
    // SAFETY: single-CPU boot use; see fn docs.
    unsafe { &mut *core::ptr::addr_of_mut!(VIRTIO_NET_DEV) }
}

// Common-config register offsets (pinned under QEMU, see module docs).
mod coff {
    pub const DEVICE_FEATURE_SELECT: u64 = 0x00;
    pub const DEVICE_FEATURE: u64 = 0x04;
    pub const DRIVER_FEATURE_SELECT: u64 = 0x08;
    pub const DRIVER_FEATURE: u64 = 0x0C;
    pub const DEVICE_STATUS: u64 = 0x14;
    pub const QUEUE_SELECT: u64 = 0x16;
    pub const QUEUE_SIZE: u64 = 0x18;
    pub const QUEUE_ENABLE_CANDIDATES: [u64; 3] = [0x1C, 0x1A, 0x1E];
    pub const QUEUE_NOTIFY_OFF: u64 = 0x1E;
    pub const QUEUE_DESC: u64 = 0x20;
    pub const QUEUE_AVAIL: u64 = 0x28;
    pub const QUEUE_USED: u64 = 0x30;
}

const STATUS_ACKNOWLEDGE: u8 = 1;
const STATUS_DRIVER: u8 = 2;
const STATUS_DRIVER_OK: u8 = 4;
const STATUS_FEATURES_OK: u8 = 8;

#[cfg(target_os = "none")]
impl VirtioNetDev {
    fn rd8(&self, off: u64) -> u8 {
        // SAFETY: MMIO window mapped by kernel before init.
        unsafe { core::ptr::read_volatile((self.common_va + off) as *const u8) }
    }
    fn wr8(&self, off: u64, v: u8) {
        // SAFETY: as rd8.
        unsafe { core::ptr::write_volatile((self.common_va + off) as *mut u8, v) }
    }
    fn rd16(&self, off: u64) -> u16 {
        // SAFETY: as rd8.
        unsafe { core::ptr::read_volatile((self.common_va + off) as *const u16) }
    }
    fn wr16(&self, off: u64, v: u16) {
        // SAFETY: as rd8.
        unsafe { core::ptr::write_volatile((self.common_va + off) as *mut u16, v) }
    }
    fn rd32(&self, off: u64) -> u32 {
        // SAFETY: as rd8.
        unsafe { core::ptr::read_volatile((self.common_va + off) as *const u32) }
    }
    fn wr32(&self, off: u64, v: u32) {
        // SAFETY: as rd8.
        unsafe { core::ptr::write_volatile((self.common_va + off) as *mut u32, v) }
    }
    fn wr64(&self, off: u64, v: u64) {
        self.wr32(off, v as u32);
        self.wr32(off + 4, (v >> 32) as u32);
    }
    fn status_or(&self, bit: u8) {
        let v = self.rd8(coff::DEVICE_STATUS) | bit;
        self.wr8(coff::DEVICE_STATUS, v);
    }
    fn notify(&self, queue: u16) {
        let off = if queue == 0 {
            self.rx_notify_off as u64
        } else {
            self.tx_notify_off as u64
        };
        // Device notify address: notify_base + queue_notify_off * 4.
        // (The cap's +12 field reads 0x1000 on this QEMU — the notify
        // region length, not the stride; queue_notify_off returns
        // 0/1 for q0/q1 and stride-4 addressing is boot-proven by
        // TX completion + RX delivery.)
        let addr = self.notify_va + off * 4;
        // SAFETY: notify register write (u16 queue index per spec).
        unsafe { core::ptr::write_volatile(addr as *mut u16, queue) }
    }
    fn fence(&self) {
        // SAFETY: mfence + memory clobber (no `nomem`): orders both
        // hardware visibility and compiler scheduling of descriptor/
        // ring writes before the volatile idx/notify writes (plain
        // stores may otherwise sink below them — boot-proven wedge).
        unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) };
    }

    fn setup_queue(&mut self, qidx: u16, q: *mut VirtQueue) -> KernelResult<u16> {
        self.wr16(coff::QUEUE_SELECT, qidx);
        let size = self.rd16(coff::QUEUE_SIZE);
        if size == 0 {
            return Err(NtStatus::UNSUCCESSFUL);
        }
        let n = size.min(QUEUE_N as u16);
        self.wr16(coff::QUEUE_SIZE, n);
        // SAFETY: q points at this dev's own queue structs (static).
        let (desc_va, avail_va, used_va) = unsafe {
            (
                core::ptr::addr_of_mut!((*q).desc) as u64,
                core::ptr::addr_of_mut!((*q).avail) as u64,
                core::ptr::addr_of_mut!((*q).used) as u64,
            )
        };
        self.wr64(coff::QUEUE_DESC, self.phys_of(desc_va));
        self.wr64(coff::QUEUE_AVAIL, self.phys_of(avail_va));
        self.wr64(coff::QUEUE_USED, self.phys_of(used_va));
        // Read queue_notify_off BEFORE any enable probing writes
        // (writing candidates could corrupt it if it is writable).
        let noff = self.rd16(coff::QUEUE_NOTIFY_OFF);
        // Enable with readback probing (offset pinned by behavior):
        // first candidate that reads back 1 wins (0x1C on QEMU).
        let mut enabled = false;
        for cand in coff::QUEUE_ENABLE_CANDIDATES {
            self.wr16(cand, 1);
            if self.rd16(cand) == 1 {
                enabled = true;
                self.enable_off = cand;
                break;
            }
        }
        if !enabled {
            return Err(NtStatus::UNSUCCESSFUL);
        }
        if qidx == 0 {
            self.rx_notify_off = noff;
        } else {
            self.tx_notify_off = noff;
        }
        Ok(n)
    }

    fn rx_post_all(&mut self) {
        // SAFETY: queue structs are ours (static); phys via phys_of.
        // All descriptor/ring writes volatile (DMA-visible ordering).
        unsafe {
            for i in 0..QUEUE_N {
                let buf_va = self.rx_bufs[i].as_ptr() as u64;
                let d = core::ptr::addr_of_mut!(self.rxq.desc[i]);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).addr), self.phys_of(buf_va));
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).len), RX_BUF as u32);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).flags), DESC_F_WRITE);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).next), 0);
                let slot = (self.rx_avail_idx as usize) % QUEUE_N;
                core::ptr::write_volatile(
                    core::ptr::addr_of_mut!(self.rxq.avail.ring[slot]),
                    i as u16,
                );
                self.rx_avail_idx = self.rx_avail_idx.wrapping_add(1);
            }
            self.fence();
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(self.rxq.avail.idx),
                self.rx_avail_idx,
            );
        }
        self.notify(0);
    }

    /// Transmit one frame (single outstanding descriptor, bounded wait).
    pub fn tx(&mut self, frame: &[u8]) -> KernelResult<()> {
        if !self.ready {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        if frame.len() > RX_BUF {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        // Reap previous completion first (single-outstanding model;
        // non-blocking: nothing outstanding is not an error).
        // SAFETY: volatile read of device-written used.idx.
        let used_now = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.txq.used.idx)) };
        if used_pending(used_now, self.tx_used_consummed) > 0 {
            self.tx_used_consummed = self.tx_used_consummed.wrapping_add(1);
        }
        self.tx_buf[..frame.len()].copy_from_slice(frame);
        let buf_va = self.tx_buf.as_ptr() as u64;
        // SAFETY: queue structs are ours; volatile writes (see fence).
        unsafe {
            let d = core::ptr::addr_of_mut!(self.txq.desc[0]);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).addr), self.phys_of(buf_va));
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).len), frame.len() as u32);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).flags), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*d).next), 0);
            let slot = (self.tx_avail_idx as usize) % QUEUE_N;
            core::ptr::write_volatile(core::ptr::addr_of_mut!(self.txq.avail.ring[slot]), 0);
            self.tx_avail_idx = self.tx_avail_idx.wrapping_add(1);
            self.fence();
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(self.txq.avail.idx),
                self.tx_avail_idx,
            );
        }
        self.notify(1);
        self.tx_reap_bounded()?;
        Ok(())
    }

    fn tx_reap_bounded(&mut self) -> KernelResult<()> {
        let mut spins = 0u32;
        loop {
            // SAFETY: used ring is DMA-written by the device; volatile
            // reads prevent the compiler hoisting the load out of the
            // spin (boot-proven stall: plain load cached forever).
            let used_idx =
                unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.txq.used.idx)) };
            if used_pending(used_idx, self.tx_used_consummed) > 0 {
                break;
            }
            if spins >= 200_000 {
                return Err(NtStatus::UNSUCCESSFUL);
            }
            spins += 1;
            core::hint::spin_loop();
        }
        self.tx_used_consummed = self.tx_used_consummed.wrapping_add(1);
        Ok(())
    }

    /// Poll one received frame (non-blocking).
    pub fn rx(&mut self, buf: &mut [u8]) -> KernelResult<Option<usize>> {
        if !self.ready {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        // SAFETY: volatile reads of the device-written used ring.
        let used_now = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.rxq.used.idx)) };
        if used_pending(used_now, self.rx_used_consummed) == 0 {
            return Ok(None);
        }
        let pos = (self.rx_used_consummed as usize) % QUEUE_N;
        let elem =
            unsafe { core::ptr::read_volatile(core::ptr::addr_of!(self.rxq.used.ring[pos])) };
        let id = (elem.id as usize) % QUEUE_N;
        let len = elem.len as usize;
        self.rx_used_consummed = self.rx_used_consummed.wrapping_add(1);
        // Repost the descriptor before copying out (device may reuse).
        // SAFETY: queue structs are ours; volatile slot write.
        unsafe {
            let slot = (self.rx_avail_idx as usize) % QUEUE_N;
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(self.rxq.avail.ring[slot]),
                id as u16,
            );
            self.rx_avail_idx = self.rx_avail_idx.wrapping_add(1);
            self.fence();
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!(self.rxq.avail.idx),
                self.rx_avail_idx,
            );
        }
        self.notify(0);
        if len > buf.len() {
            return Err(NtStatus::BUFFER_TOO_SMALL);
        }
        buf[..len].copy_from_slice(&self.rx_bufs[id][..len]);
        Ok(Some(len))
    }
}

/// Write an avail-ring slot (pure; factored for host tests).
pub fn choose_avail_slot(slot: &mut u16, desc_idx: u16) {
    *slot = desc_idx;
}

#[cfg(not(target_os = "none"))]
impl VirtioNetDev {
    pub fn tx(&mut self, _frame: &[u8]) -> KernelResult<()> {
        Err(NtStatus::NOT_SUPPORTED)
    }
    pub fn rx(&mut self, _buf: &mut [u8]) -> KernelResult<Option<usize>> {
        Err(NtStatus::NOT_SUPPORTED)
    }
}

/// Initialize the transport: `window_va` is the kernel VA mapping of
/// the modern BAR (see `modern_bar_phys`), `load_base` the kernel
/// physical load base for DMA address translation. Returns the MAC.
/// Promotion sequence per spec §2.1/§5.1 with bounded status polls.
#[cfg(target_os = "none")]
pub fn init_transport(addr: &PciAddress, window_va: u64, load_base: u64) -> KernelResult<[u8; 6]> {
    let caps = parse_caps(|reg| read_config_io(addr.bus, addr.device, addr.function, reg))
        .ok_or(NtStatus::NOT_SUPPORTED)?;
    if caps.common.0 != caps.notify.0 || caps.common.0 != caps.device.0 {
        return Err(NtStatus::NOT_SUPPORTED); // single-window assumption
    }
    let dev = dev_mut();
    dev.common_va = window_va + caps.common.1;
    dev.notify_va = window_va + caps.notify.1;
    dev.device_va = window_va + caps.device.1;
    dev.notify_mult = caps.notify.2;
    dev.load_base = load_base;
    // Reset + acknowledge + driver.
    dev.wr8(coff::DEVICE_STATUS, 0);
    let mut spins = 0u32;
    while dev.rd8(coff::DEVICE_STATUS) != 0 {
        if spins >= 1_000_000 {
            return Err(NtStatus::UNSUCCESSFUL);
        }
        spins += 1;
        core::hint::spin_loop();
    }
    dev.status_or(STATUS_ACKNOWLEDGE);
    dev.status_or(STATUS_DRIVER);
    // Features (two selects).
    dev.wr32(coff::DEVICE_FEATURE_SELECT, 0);
    let lo = dev.rd32(coff::DEVICE_FEATURE) as u64;
    dev.wr32(coff::DEVICE_FEATURE_SELECT, 1);
    let hi = dev.rd32(coff::DEVICE_FEATURE) as u64;
    let offered = lo | (hi << 32);
    let accepted = accept_features(offered).ok_or(NtStatus::NOT_SUPPORTED)?;
    dev.wr32(coff::DRIVER_FEATURE_SELECT, 0);
    dev.wr32(coff::DRIVER_FEATURE, accepted as u32);
    dev.wr32(coff::DRIVER_FEATURE_SELECT, 1);
    dev.wr32(coff::DRIVER_FEATURE, (accepted >> 32) as u32);
    dev.status_or(STATUS_FEATURES_OK);
    if dev.rd8(coff::DEVICE_STATUS) & STATUS_FEATURES_OK == 0 {
        return Err(NtStatus::UNSUCCESSFUL);
    }
    // SAFETY: raw queue pointers into the static dev (single CPU,
    // init path only); setup_queue only reads field addresses.
    let rxq_ptr = core::ptr::addr_of_mut!(dev.rxq);
    let txq_ptr = core::ptr::addr_of_mut!(dev.txq);
    dev.setup_queue(0, rxq_ptr)?;
    dev.setup_queue(1, txq_ptr)?;
    dev.rx_post_all();
    dev.status_or(STATUS_DRIVER_OK);
    for i in 0..6 {
        // SAFETY: device config window mapped by the kernel.
        dev.mac[i] = unsafe { core::ptr::read_volatile((dev.device_va + i as u64) as *const u8) };
    }
    dev.ready = true;
    Ok(dev.mac)
}

mod hal_pci_addr {
    /// Local address type (mirrors hal::pci::PciAddress fields used
    /// here; avoiding a hal dependency cycle drivers→hal is fine but
    /// this crate stays dependency-light — see drivers/Cargo.toml).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct PciAddress {
        pub segment: u16,
        pub bus: u8,
        pub device: u8,
        pub function: u8,
    }
    impl PciAddress {
        pub const fn new(segment: u16, bus: u8, device: u8, function: u8) -> Self {
            Self {
                segment,
                bus,
                device,
                function,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_virtio_net_on_bus0() {
        let fake = |_bus: u8, dev: u8, _fn: u8, reg: u16| -> u32 {
            if reg == 0 && dev == 5 {
                0x1041_1AF4 // transitional net at dev 5
            } else {
                0xFFFF_FFFF
            }
        };
        let found = find_virtio_net(fake).unwrap();
        assert_eq!((found.device, found.bus), (5, 0));
        let none = find_virtio_net(|_, _, _, _| 0xFFFF_FFFF);
        assert!(none.is_none());
        // Wrong vendor ignored.
        let other = find_virtio_net(
            |_, dev, _, _| {
                if dev == 2 {
                    0x1000_8086
                } else {
                    0xFFFF_FFFF
                }
            },
        );
        assert!(other.is_none());
    }

    #[test]
    fn parse_caps_walks_vendor_chain() {
        // Synthetic config: MSIX(17) @0x40 → vendor common @0x50 →
        // vendor notify @0x64 → vendor device @0x78 → end.
        let mut cfg = [0u32; 64];
        let put = |cfg: &mut [u32; 64], byte_off: usize, v: u32| {
            cfg[byte_off / 4] = v;
        };
        put(&mut cfg, 0x34, 0x40); // capabilities pointer
                                   // MSIX cap @0x40: id17 next0x50 len3
        put(&mut cfg, 0x40, 17 | (0x50 << 8) | (3 << 16));
        // common @0x50: id9 next0x64 len20 type1, bar4 off0x1000
        put(&mut cfg, 0x50, 9 | (0x64 << 8) | (20 << 16) | (1 << 24));
        put(&mut cfg, 0x54, 4);
        put(&mut cfg, 0x58, 0x1000);
        // notify @0x64: id9 next0x78 len20? (16 in QEMU) type2 bar4 off0x3000 mult4
        put(&mut cfg, 0x64, 9 | (0x78 << 8) | (16 << 16) | (2 << 24));
        put(&mut cfg, 0x68, 4);
        put(&mut cfg, 0x6C, 0x3000);
        put(&mut cfg, 0x70, 4);
        // device @0x78: id9 next0x8C len16 type4 bar4 off0x2000
        put(&mut cfg, 0x78, 9 | (0x8C << 8) | (16 << 16) | (4 << 24));
        put(&mut cfg, 0x7C, 4);
        put(&mut cfg, 0x80, 0x2000);
        // isr @0x8C: id9 next0 len16 type3 bar4 off0x1800
        put(&mut cfg, 0x8C, 9 | (16 << 16) | (3 << 24));
        put(&mut cfg, 0x90, 4);
        put(&mut cfg, 0x94, 0x1800);
        let caps = parse_caps(|reg| cfg[(reg / 4) as usize]).unwrap();
        assert_eq!(caps.common, (4, 0x1000));
        assert_eq!(caps.notify, (4, 0x3000, 4));
        assert_eq!(caps.device, (4, 0x2000));
        assert_eq!(caps.isr, (4, 0x1800));
    }

    #[test]
    fn feature_acceptance_requires_version1() {
        // Offered: VERSION_1 (bit32) + MAC (bit0) + junk bits.
        assert_eq!(
            accept_features((1u64 << 32) | 1 | 0xDEAD_0000),
            Some((1u64 << 32) | 1)
        );
        assert_eq!(accept_features(1), None); // no VERSION_1
        assert_eq!(accept_features(1u64 << 32), Some(1u64 << 32));
        assert_eq!(accept_features(0), None);
    }

    #[test]
    fn used_pending_wraps() {
        assert_eq!(used_pending(5, 5), 0);
        assert_eq!(used_pending(7, 5), 2);
        assert_eq!(used_pending(0x0001, 0xFFFE), 3); // wrap across boundary
        assert_eq!(used_pending(0, 1), 0xFFFF);
    }
}
