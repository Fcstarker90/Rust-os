//! Device registry (M8): io-level view of `ob` device objects.
//!
//! A `DeviceEntry` binds an object-manager slot (the `\Device\...`
//! object) to driver facts (kind, sector geometry). The registry
//! itself is plain data; handle creation against these devices goes
//! through the usual `ob` + `se` gate (M5), never around it.

/// Device classes known at M8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    /// Serial console device (`\Device\Serial0`, kind id 1 in ob body).
    Serial,
    /// Block device with sector geometry.
    Block,
}

/// One registered device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceEntry {
    pub ob_slot: usize,
    pub kind: DeviceKind,
    /// 0 for non-block devices.
    pub sector_size: u32,
    pub total_sectors: u64,
    /// Driver-supplied owner id (diagnostics).
    pub driver_id: u32,
}

/// Bounded device table (16 devices, early kernel).
pub struct DeviceRegistry {
    entries: [Option<DeviceEntry>; 16],
    count: usize,
}

impl DeviceRegistry {
    pub const fn new() -> Self {
        Self {
            entries: [None; 16],
            count: 0,
        }
    }

    pub fn register(&mut self, entry: DeviceEntry) -> ntabi::KernelResult<usize> {
        if self
            .entries
            .iter()
            .any(|e| e.map(|x| x.ob_slot) == Some(entry.ob_slot))
        {
            return Err(ntabi::NtStatus::CONFLICTING_ADDRESSES);
        }
        let idx = self
            .entries
            .iter()
            .position(|e| e.is_none())
            .ok_or(ntabi::NtStatus::NO_MEMORY)?;
        self.entries[idx] = Some(entry);
        self.count += 1;
        Ok(idx)
    }

    pub fn get(&self, index: usize) -> ntabi::KernelResult<&DeviceEntry> {
        self.entries
            .get(index)
            .and_then(|e| e.as_ref())
            .ok_or(ntabi::NtStatus::INVALID_PARAMETER)
    }

    pub fn count(&self) -> usize {
        self.count
    }
}

impl Default for DeviceRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_register_and_lookup() {
        let mut r = DeviceRegistry::new();
        let i = r
            .register(DeviceEntry {
                ob_slot: 5,
                kind: DeviceKind::Block,
                sector_size: 512,
                total_sectors: 8192,
                driver_id: 1,
            })
            .unwrap();
        assert_eq!(r.get(i).unwrap().total_sectors, 8192);
        assert!(r
            .register(DeviceEntry {
                ob_slot: 5,
                kind: DeviceKind::Serial,
                sector_size: 0,
                total_sectors: 0,
                driver_id: 2,
            })
            .is_err());
        assert!(r.get(99).is_err());
    }
}
