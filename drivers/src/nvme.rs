//! NVMe controller probe helpers (probe-only, host-testable pure logic).
//!
//! Status: probe and capability parsing only. There is no BAR mapping,
//! no MMIO access, no controller reset/enable sequence, no admin-queue
//! creation, and no I/O submission yet — nothing here touches hardware.
//!
//! Pattern adopted from the LiberNT/ReactOS NVMe bring-up: identify a
//! controller by its PCI class code, then parse the CAP register before
//! any queue setup. Paths consulted via the GitHub API (semantics only,
//! no code copied): `drivers/storage` and `drivers/storage/port`
//! listings, `drivers/storage/port/stornvme/` (`nvme.h`, plus `pci.c` /
//! `core.c` / `queue.c` in that listing) in LiberNT/LiberNT.
//!
//! Register offsets and CAP bit positions follow the NVM Express base
//! specification as cross-checked against LiberNT's
//! `drivers/storage/port/stornvme/nvme.h` (ASQ 0x28, ACQ 0x30;
//! CAP.TO at bits 31:24, CAP.DSTRD at bits 35:32, CAP.NSS at 47:36).
//! Reconciled 2026-12-13 before any BAR/MMIO use.
//!
//! Next steps: BAR0 map; CC reset (clear EN, poll CSTS.RDY == 0, check
//! CSTS.CFS); program AQA/ASQ/ACQ; CC enable (CSS=NVM, MPS, entry
//! sizes) and poll CSTS.RDY == 1; then admin Identify / queue creation.

/// CAP (Controller Capabilities), 64-bit.
pub const REG_CAP: u32 = 0x00;
/// VS (Version).
pub const REG_VS: u32 = 0x08;
/// CC (Controller Configuration).
pub const REG_CC: u32 = 0x14;
/// CSTS (Controller Status).
pub const REG_CSTS: u32 = 0x1C;
/// AQA (Admin Queue Attributes).
pub const REG_AQA: u32 = 0x24;
/// ASQ (Admin Submission Queue base address).
pub const REG_ASQ: u32 = 0x28;
/// ACQ (Admin Completion Queue base address).
pub const REG_ACQ: u32 = 0x30;
/// SQ0TDBL: Submission Queue 0 Tail Doorbell.
pub const SQ0TDBL: u32 = 0x1000;
/// CQ0HDBL: Completion Queue 0 Head Doorbell.
pub const CQ0HDBL: u32 = 0x1004;

/// PCI base class: mass storage.
pub const PCI_CLASS_MASS_STORAGE: u32 = 0x01;
/// PCI subclass: NVM controller.
pub const PCI_SUBCLASS_NVM: u32 = 0x08;
/// PCI programming interface: NVMHCI.
pub const PCI_PROG_IF_NVMHCI: u32 = 0x02;
/// `(mass_storage << 8) | nvm`, matching `hal`'s `class_subclass` form.
pub const NVME_CLASS_SUBCLASS: u32 = (PCI_CLASS_MASS_STORAGE << 8) | PCI_SUBCLASS_NVM;

/// True if a PCI device is an NVMe (NVMHCI) controller: base class
/// 0x01 (mass storage), subclass 0x08, programming interface 0x02.
///
/// `class_code` is `(base_class << 8) | subclass` (the HAL
/// `PciDevice::class_subclass` encoding, e.g. `0x0108`); a raw PCI
/// class dword (base at bits 31:24, subclass at 23:16) is also
/// accepted. `prog_if` is the separate programming-interface byte.
pub fn is_nvme_pci(class_code: u32, prog_if: u32) -> bool {
    let (base_class, subclass) = if class_code > 0xFFFF {
        ((class_code >> 24) & 0xFF, (class_code >> 16) & 0xFF)
    } else {
        ((class_code >> 8) & 0xFF, class_code & 0xFF)
    };
    base_class == PCI_CLASS_MASS_STORAGE
        && subclass == PCI_SUBCLASS_NVM
        && prog_if == PCI_PROG_IF_NVMHCI
}

/// Capabilities parsed from the 64-bit CAP register (pure decode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NvmeCaps {
    /// MQES (bits 15:0) + 1, saturated at `u16::MAX`.
    pub max_queue_entries: u16,
    /// Doorbell stride in bytes: `4 << DSTRD` (DSTRD at bits 35:32).
    pub doorbell_stride: u32,
    /// Timeout: TO (bits 31:24) x 500 ms.
    pub timeout_ms: u32,
    /// NSS field (bits 47:36) + 1.
    pub num_io_queues_max: u16,
}

impl NvmeCaps {
    /// Parse a raw CAP register value.
    pub const fn from_cap(cap: u64) -> Self {
        let mqes = (cap & 0xFFFF) as u32;
        let max_queue_entries = {
            let entries = mqes + 1;
            if entries > u16::MAX as u32 {
                u16::MAX
            } else {
                entries as u16
            }
        };
        let dstrd = ((cap >> 32) & 0xF) as u32;
        let to = ((cap >> 24) & 0xFF) as u32;
        Self {
            max_queue_entries,
            doorbell_stride: 4u32 << dstrd,
            timeout_ms: to * 500,
            num_io_queues_max: (((cap >> 36) & 0xFFF) as u32 + 1) as u16,
        }
    }

    /// Doorbell byte offset for `queue`: SQ at
    /// `SQ0TDBL + queue * 2 * stride`; the CQ doorbell for the same
    /// queue sits one stride past its SQ doorbell.
    pub fn queue_doorbell_offset(&self, queue: u32, is_completion: bool) -> u32 {
        let sq = SQ0TDBL + queue * 2 * self.doorbell_stride;
        if is_completion {
            sq + self.doorbell_stride
        } else {
            sq
        }
    }
}

/// CC.EN: controller enable (bit 0).
pub const CC_EN: u32 = 1 << 0;
/// CSTS.RDY: controller ready (bit 0).
pub const CSTS_RDY: u32 = 1 << 0;
/// CSTS.CFS: controller fatal status (bit 1).
pub const CSTS_CFS: u32 = 1 << 1;

/// CC register bitfield view (raw value wrapper).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CcRegister(pub u32);

impl CcRegister {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Enable bit (bit 0).
    pub const fn enable(self) -> bool {
        cc_enable(self.0)
    }

    /// Command-set selector, bits 7:4 (0 = NVM command set).
    pub const fn css(self) -> u32 {
        (self.0 >> 4) & 0xF
    }

    /// Memory page size, bits 10:7 (log2 of page size in bytes, - 12).
    pub const fn mps(self) -> u32 {
        (self.0 >> 7) & 0xF
    }
}

/// CC.EN (bit 0): controller enabled.
pub const fn cc_enable(cc: u32) -> bool {
    cc & CC_EN != 0
}

/// CSTS.RDY (bit 0): controller ready.
pub const fn csts_ready(csts: u32) -> bool {
    csts & CSTS_RDY != 0
}

/// CSTS.CFS (bit 1): controller fatal status.
pub const fn csts_fatal(csts: u32) -> bool {
    csts & CSTS_CFS != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_offsets() {
        assert_eq!(REG_CAP, 0x00);
        assert_eq!(REG_VS, 0x08);
        assert_eq!(REG_CC, 0x14);
        assert_eq!(REG_CSTS, 0x1C);
        assert_eq!(REG_AQA, 0x24);
        assert_eq!(REG_ASQ, 0x28);
        assert_eq!(REG_ACQ, 0x30);
        assert_eq!(SQ0TDBL, 0x1000);
        assert_eq!(CQ0HDBL, 0x1004);
    }

    #[test]
    fn pci_match_positive() {
        // (class 0x01 << 8) | subclass 0x08, prog-if 0x02 (NVMHCI).
        assert!(is_nvme_pci(0x0108, 0x02));
        assert!(is_nvme_pci(NVME_CLASS_SUBCLASS, PCI_PROG_IF_NVMHCI));
        // Raw PCI class dword: class<<24 | subclass<<16 | prog_if<<8 | rev.
        assert!(is_nvme_pci(0x0108_0200, 0x02));
    }

    #[test]
    fn pci_negative_cases() {
        // AHCI: class 01 / subclass 06 / prog-if 01.
        assert!(!is_nvme_pci(0x0106, 0x01));
        // AHCI subclass with the NVMe prog-if still is not NVMe.
        assert!(!is_nvme_pci(0x0106, 0x02));
        // Right class/subclass, wrong (or legacy) prog-if.
        assert!(!is_nvme_pci(0x0108, 0x01));
        assert!(!is_nvme_pci(0x0108, 0x00));
        // Wrong base class / subclass.
        assert!(!is_nvme_pci(0x0208, 0x02));
        assert!(!is_nvme_pci(0x0107, 0x02));
        assert!(!is_nvme_pci(0x0000, 0x02));
    }

    #[test]
    fn cap_parse_synthetic() {
        // Hand-built (spec layout): MQES raw 0x03FF -> 1024 entries;
        // NSS raw 7 -> 8; DSTRD 2 -> stride 4 << 2 = 16;
        // TO 4 -> 4 x 500 ms = 2000 ms.
        let cap = 0x03FFu64 | (7u64 << 36) | (2u64 << 32) | (4u64 << 24);
        let caps = NvmeCaps::from_cap(cap);
        assert_eq!(caps.max_queue_entries, 1024);
        assert_eq!(caps.doorbell_stride, 16);
        assert_eq!(caps.timeout_ms, 2000);
        assert_eq!(caps.num_io_queues_max, 8);
        assert_eq!(
            caps,
            NvmeCaps {
                max_queue_entries: 1024,
                doorbell_stride: 16,
                timeout_ms: 2000,
                num_io_queues_max: 8,
            }
        );

        // Field maxima (bit 63 set: outside every field, must be ignored):
        // MQES 0xFFFF saturates to u16::MAX; NSS 0xFFF -> 4096;
        // DSTRD 0xF -> 4 << 15 = 131072; TO 0xFF -> 255 x 500 ms.
        let cap_max =
            0xFFFFu64 | (0xFFFu64 << 36) | (0xFu64 << 32) | (0xFFu64 << 24) | (1u64 << 63);
        let caps = NvmeCaps::from_cap(cap_max);
        assert_eq!(caps.max_queue_entries, u16::MAX);
        assert_eq!(caps.doorbell_stride, 131_072);
        assert_eq!(caps.timeout_ms, 127_500);
        assert_eq!(caps.num_io_queues_max, 4_096);
    }

    #[test]
    fn cap_zero_edge() {
        let caps = NvmeCaps::from_cap(0);
        assert_eq!(caps.max_queue_entries, 1);
        assert_eq!(caps.doorbell_stride, 4);
        assert_eq!(caps.timeout_ms, 0);
        assert_eq!(caps.num_io_queues_max, 1);
    }

    #[test]
    fn doorbell_offsets_queues_0_to_3() {
        // Stride 16 (DSTRD 2): SQ steps 2*16 = 32, CQ is +stride.
        let caps = NvmeCaps::from_cap(2u64 << 32);
        assert_eq!(caps.doorbell_stride, 16);
        let expected = [
            (0u32, 0x1000u32, 0x1010u32),
            (1, 0x1020, 0x1030),
            (2, 0x1040, 0x1050),
            (3, 0x1060, 0x1070),
        ];
        for (queue, sq, cq) in expected {
            assert_eq!(caps.queue_doorbell_offset(queue, false), sq);
            assert_eq!(caps.queue_doorbell_offset(queue, true), cq);
        }

        // Default stride 4 (zero CAP): CQ0 is exactly CQ0HDBL.
        let caps = NvmeCaps::from_cap(0);
        assert_eq!(caps.queue_doorbell_offset(0, false), SQ0TDBL);
        assert_eq!(caps.queue_doorbell_offset(0, true), CQ0HDBL);
        assert_eq!(caps.queue_doorbell_offset(3, false), 0x1000 + 3 * 2 * 4);
        assert_eq!(caps.queue_doorbell_offset(3, true), 0x1000 + 3 * 2 * 4 + 4);
    }

    #[test]
    fn cc_and_csts_helpers() {
        // CC.EN is bit 0 regardless of CSS/MPS fields.
        assert!(cc_enable(1));
        assert!(!cc_enable(0));
        assert!(cc_enable(1 | (2 << 7))); // enable + MPS=2
        assert!(!cc_enable(2 << 7)); // MPS=2, still disabled
        assert!(!cc_enable(0xFFFF_FFFE));

        let cc = CcRegister::new(1 | (2 << 7));
        assert_eq!(cc.raw(), 1 | (2 << 7));
        assert!(cc.enable());
        assert_eq!(cc.css(), 0); // NVM command set
        assert_eq!(cc.mps(), 2);
        let cc = CcRegister(1 << 4);
        assert!(!cc.enable());
        assert_eq!(cc.css(), 1);
        assert_eq!(cc.mps(), 0);

        // CSTS: RDY = bit 0, CFS = bit 1, SHST = bits 3:2.
        assert!(csts_ready(1));
        assert!(!csts_ready(0));
        assert!(!csts_ready(2));
        assert!(csts_fatal(2));
        assert!(!csts_fatal(1));
        assert!(csts_ready(3) && csts_fatal(3));
        assert!(!csts_ready(0xC) && !csts_fatal(0xC));
    }
}
