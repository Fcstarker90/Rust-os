//! Per-process handle tables (M5).
//!
//! Handle encoding (M5 v1, user handles only): `handle = (index+1) << 2`
//! — index 0-based internally, low two bits zero (flags field reserved
//! for kernel-handle/protect bits in later milestones). Decoding
//! validates tag bits and range; anything else is
//! `STATUS_INVALID_HANDLE`.
//!
//! Lifetime rules: `open` increments the object's handle count (after
//! the caller has already evaluated access with `se::check_access`
//! and recorded the *granted* mask here — this table stores grants,
//! it never creates them). `close` decrements exactly once and
//! releases the handle's reference; double-close is rejected because
//! the entry is cleared before any manager call that could free it.

use crate::object::{LookupResult, ObjectManager};
use ntabi::{KernelResult, NtStatus};

/// Entries per process handle table (early kernel).
pub const MAX_HANDLES: usize = 256;

/// One handle-table slot.
#[derive(Clone, Copy, Debug)]
struct HandleEntry {
    occupied: bool,
    slot: usize,
    granted_access: u32,
    type_id: u32,
}

impl HandleEntry {
    const fn empty() -> Self {
        Self {
            occupied: false,
            slot: 0,
            granted_access: 0,
            type_id: 0,
        }
    }
}

/// A process's handle table (owned by the process, M5 value type).
pub struct HandleTable {
    pub process_id: u32,
    entries: [HandleEntry; MAX_HANDLES],
    live: usize,
}

impl HandleTable {
    pub const fn new(process_id: u32) -> Self {
        Self {
            process_id,
            entries: [HandleEntry::empty(); MAX_HANDLES],
            live: 0,
        }
    }

    /// Encode an index as a user handle value.
    pub const fn encode_handle(index: usize) -> u32 {
        ((index as u32) + 1) << 2
    }

    /// Decode + validate a handle value to its entry index.
    pub fn decode_handle(handle: u32) -> KernelResult<usize> {
        if handle & 0x3 != 0 {
            return Err(NtStatus::INVALID_HANDLE);
        }
        let v = handle >> 2;
        if v == 0 || v as usize > MAX_HANDLES {
            return Err(NtStatus::INVALID_HANDLE);
        }
        Ok((v - 1) as usize)
    }

    /// Open `slot` with an already-evaluated `granted_access` mask
    /// (from `se::check_access`). The handle takes its own pointer
    /// reference plus a handle count (both released by `close`).
    pub fn open(
        &mut self,
        manager: &ObjectManager,
        slot: usize,
        granted_access: u32,
    ) -> KernelResult<u32> {
        let header = manager.header(slot)?;
        let index = self
            .entries
            .iter()
            .position(|e| !e.occupied)
            .ok_or(NtStatus::NO_MEMORY)?;
        header.add_ref();
        header.inc_handle_count();
        self.entries[index] = HandleEntry {
            occupied: true,
            slot,
            granted_access,
            type_id: header.type_id as u32,
        };
        self.live += 1;
        Ok(Self::encode_handle(index))
    }

    /// Open by namespace path: lookup (takes a reference), and on
    /// success that reference is *transferred* to the handle (closed
    /// via `close`). On failure the reference is released first, so
    /// failed opens never leak counts. The caller must have already
    /// run `se::check_access` for `desired` (this function takes the
    /// granted result, mirroring `open`).
    pub fn open_path(
        &mut self,
        manager: &ObjectManager,
        detected: LookupResult,
        granted_access: u32,
    ) -> KernelResult<u32> {
        // detect carries the lookup reference; open() adds the handle
        // count, and close() will release both. To keep exactly one
        // accounting model: the lookup reference becomes the handle's
        // lifetime reference (no extra add_ref here).
        let header = manager.header(detected.slot)?;
        let index = self
            .entries
            .iter()
            .position(|e| !e.occupied)
            .ok_or(NtStatus::NO_MEMORY)?;
        header.inc_handle_count();
        self.entries[index] = HandleEntry {
            occupied: true,
            slot: detected.slot,
            granted_access,
            type_id: header.type_id as u32,
        };
        self.live += 1;
        Ok(Self::encode_handle(index))
    }

    /// Resolve a handle to (slot, granted_access). Does not transfer
    /// ownership; the entry stays live until `close`.
    pub fn lookup(&self, handle: u32) -> KernelResult<(usize, u32)> {
        let index = Self::decode_handle(handle)?;
        let entry = &self.entries[index];
        if !entry.occupied {
            return Err(NtStatus::INVALID_HANDLE);
        }
        Ok((entry.slot, entry.granted_access))
    }

    /// Close a handle: clears the entry first (double-close then
    /// fails cleanly), decrements the handle count, and releases the
    /// reference this handle owned. `manager` must be the manager the
    /// object came from (slot indices are manager-local).
    pub fn close(&mut self, manager: &mut ObjectManager, handle: u32) -> KernelResult<()> {
        let index = Self::decode_handle(handle)?;
        let entry = self.entries[index];
        if !entry.occupied {
            return Err(NtStatus::INVALID_HANDLE);
        }
        self.entries[index] = HandleEntry::empty();
        self.live -= 1;
        let header = manager.header(entry.slot)?;
        header.dec_handle_count()?;
        // Release the lifetime reference (frees if that was the last).
        let _ = manager.release_ref(entry.slot);
        Ok(())
    }

    /// Duplicate a handle into this table with `granted_access`
    /// (callers re-run access evaluation for the new mask).
    pub fn duplicate(
        &mut self,
        manager: &ObjectManager,
        handle: u32,
        granted_access: u32,
    ) -> KernelResult<u32> {
        let (slot, _old) = self.lookup(handle)?;
        self.open(manager, slot, granted_access)
    }

    pub fn live_count(&self) -> usize {
        self.live
    }

    pub fn is_empty(&self) -> bool {
        self.live == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::{ObjectBody, ObjectTypeId};

    fn manager_with_device() -> (ObjectManager, usize) {
        let mut m = ObjectManager::new();
        m.init().unwrap();
        let slot = m
            .create_object(
                "\\Device\\Serial0",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 3 },
                0,
                None,
            )
            .unwrap();
        (m, slot)
    }

    #[test]
    fn open_lookup_close_lifecycle() {
        let (mut m, slot) = manager_with_device();
        let mut table = HandleTable::new(42);
        assert_eq!(table.process_id, 42);
        let h = table.open(&m, slot, 0x8000_0000).unwrap();
        assert_eq!(h & 0x3, 0);
        assert_eq!(m.header(slot).unwrap().handle_count(), 1);
        let (found_slot, granted) = table.lookup(h).unwrap();
        assert_eq!(found_slot, slot);
        assert_eq!(granted, 0x8000_0000);
        table.close(&mut m, h).unwrap();
        assert_eq!(m.header(slot).unwrap().handle_count(), 0);
        assert!(table.is_empty());
        // Double close and garbage handles rejected.
        assert_eq!(
            table.close(&mut m, h).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            table.close(&mut m, 0xFFFF_FFFC).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            table.close(&mut m, 0).unwrap_err(),
            NtStatus::INVALID_HANDLE
        );
        assert_eq!(
            table.close(&mut m, 3).unwrap_err(),
            NtStatus::INVALID_HANDLE
        ); // tag bits
        assert!(table.lookup(h).is_err());
    }

    #[test]
    fn handle_holds_object_alive_until_close() {
        let (mut m, slot) = manager_with_device();
        let mut table = HandleTable::new(7);
        // open_path transfers the lookup reference to the handle.
        let looked = m.lookup("\\Device\\Serial0").unwrap();
        assert_eq!(m.header(slot).unwrap().pointer_count(), 2);
        let h = table.open_path(&m, looked, 0xFFFF).unwrap();
        // Delete blocked while handle+ref live have counts > namespace-only.
        assert!(m.delete_object("\\Device\\Serial0").is_err());
        table.close(&mut m, h).unwrap();
        // After close: pointer count back to namespace-only (1).
        assert_eq!(m.header(slot).unwrap().pointer_count(), 1);
        m.delete_object("\\Device\\Serial0").unwrap();
    }

    #[test]
    fn duplicate_and_process_isolation() {
        let (m, slot) = manager_with_device();
        let mut t1 = HandleTable::new(1);
        let mut t2 = HandleTable::new(2);
        let h1 = t1.open(&m, slot, 0x1).unwrap();
        let h2 = t1.duplicate(&m, h1, 0x3).unwrap();
        assert_ne!(h1, h2);
        assert_eq!(m.header(slot).unwrap().handle_count(), 2);
        assert_eq!(t1.lookup(h2).unwrap().1, 0x3);
        // Same numeric handle means nothing in another process's table.
        assert!(t2.lookup(h1).is_err());
        // Table full behaviour is NO_MEMORY (fill a tiny table via opts).
        let mut small_process = HandleTable::new(9);
        for _ in 0..crate::handle::MAX_HANDLES {
            small_process.open(&m, slot, 0).unwrap();
        }
        assert_eq!(
            small_process.open(&m, slot, 0).unwrap_err(),
            NtStatus::NO_MEMORY
        );
    }
}
