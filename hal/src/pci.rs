//! PCIe ECAM enumeration (M2), pure over a config-read closure so the
//! scanning logic is host-testable; the target binds the closure to
//! MMIO reads from MCFG apertures.
//!
//! ECAM offset (PCI FW spec §3): per segment group with base B,
//! `B + (bus << 20) | (device << 15) | (function << 12) | reg` where
//! `reg` is the byte offset in the 4 KiB function config space.

/// A PCI device location.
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

    /// Byte offset of `reg` (0..4095) within this segment's ECAM window
    /// (add the segment's MCFG base separately).
    pub const fn ecam_offset(&self, reg: u16) -> u64 {
        ((self.bus as u64) << 20)
            | ((self.device as u64) << 15)
            | ((self.function as u64) << 12)
            | ((reg & 0xFFF) as u64)
    }
}

/// One discovered PCI function (subset of config header type 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PciDevice {
    pub address: PciAddress,
    pub vendor_id: u16,
    pub device_id: u16,
    /// Class code dword shifted so class=bits31:24 of the raw dword:
    /// stored here as (class<<8 | subclass) for compact comparison.
    pub class_subclass: u16,
    pub header_type: u8,
}

/// Enumerate functions in `[bus_start, bus_end]` on one segment using a
/// config-read closure `read(addr, byte_reg) -> u32` (register-aligned
/// dword reads). Multi-function devices: functions 1..=7 are probed only
/// when function 0 advertises them (header-type bit 7). Absent devices
/// read vendor `0xFFFF`. Returns up to 64 devices; further devices are
/// counted but not stored (boot-time list for early drivers).
pub fn enumerate<F: FnMut(PciAddress, u16) -> u32>(
    segment: u16,
    bus_start: u8,
    bus_end: u8,
    mut read: F,
) -> ([PciDevice; 64], usize) {
    let mut devices = [PciDevice {
        address: PciAddress::new(0, 0, 0, 0),
        vendor_id: 0,
        device_id: 0,
        class_subclass: 0,
        header_type: 0,
    }; 64];
    let mut stored = 0usize;
    let mut found = 0usize;
    let mut bus = bus_start;
    loop {
        for device in 0..32u8 {
            let addr0 = PciAddress::new(segment, bus, device, 0);
            let id0 = read(addr0, 0);
            let vendor0 = (id0 & 0xFFFF) as u16;
            if vendor0 == 0xFFFF {
                continue;
            }
            let max_fn: u8 = if (read(addr0, 0x0C) >> 16) & 0x80 != 0 {
                7
            } else {
                0
            };
            let mut function = 0u8;
            loop {
                let addr = PciAddress::new(segment, bus, device, function);
                let id = if function == 0 { id0 } else { read(addr, 0) };
                let vendor = (id & 0xFFFF) as u16;
                if vendor != 0xFFFF {
                    let class_dword = read(addr, 0x08);
                    let dev = PciDevice {
                        address: addr,
                        vendor_id: vendor,
                        device_id: (id >> 16) as u16,
                        class_subclass: (class_dword >> 16) as u16,
                        header_type: ((read(addr, 0x0C) >> 16) & 0xFF) as u8,
                    };
                    if stored < devices.len() {
                        devices[stored] = dev;
                        stored += 1;
                    }
                    found += 1;
                }
                if function == max_fn {
                    break;
                }
                function += 1;
            }
        }
        if bus == bus_end {
            break;
        }
        bus += 1;
    }
    (devices, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecam_offset_formula() {
        let a = PciAddress::new(0, 2, 3, 1);
        assert_eq!(a.ecam_offset(0x08), (2 << 20) | (3 << 15) | (1 << 12) | 8);
        let b = PciAddress::new(1, 0, 0, 0);
        assert_eq!(b.ecam_offset(0), 0);
        assert_eq!(b.segment, 1); // segment selects the MCFG base, not offset
    }

    #[test]
    fn enumerate_fake_bus() {
        // Fake config space: dev 0 fn0 (host bridge, single fn),
        // dev 1 fn0+fn1 (multi-function), everything else absent.
        fn fake(addr: PciAddress, reg: u16) -> u32 {
            match (addr.device, addr.function, reg) {
                (0, 0, 0x00) => 0x1234_8086, // vendor 8086 dev 1234
                (0, 0, 0x08) => 0x0600_0002, // host bridge class 06/00
                (0, 0, 0x0C) => 0x0000_0000, // header 0, single fn
                (1, 0, 0x00) => 0x100E_8086,
                (1, 0, 0x08) => 0x0200_0000, // network class 02/00
                (1, 0, 0x0C) => 0x0080_0000, // multi-function bit
                (1, 1, 0x00) => 0x100F_8086,
                (1, 1, 0x08) => 0x0C03_0000, // USB class 0C/03
                (1, 1, 0x0C) => 0x0000_0000,
                _ => 0xFFFF_FFFF,
            }
        }
        let (devices, found) = enumerate(0, 0, 0, fake);
        assert_eq!(found, 3);
        assert_eq!(devices[0].vendor_id, 0x8086);
        assert_eq!(devices[0].class_subclass, 0x0600);
        assert_eq!(devices[1].address.function, 0);
        assert_eq!(devices[2].address.function, 1);
        assert_eq!(devices[2].device_id, 0x100F);
        assert_eq!(devices[2].class_subclass, 0x0C03);
    }
}
