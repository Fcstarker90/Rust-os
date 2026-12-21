//! Unified object header, bodies, and the namespace manager (M5).
//!
//! One header shape for every kernel object (NT OBJECT_HEADER model):
//! atomic pointer/handle counts, type id, flags. The manager owns a
//! fixed slot table + path table; mutations take `&mut self` (callers
//! serialize with a spinlock — M6 wires the global manager behind
//! one), while counts move atomically through shared references.

use crate::path::{normalize_object_path, ObjectPathBuf};
use core::sync::atomic::{AtomicI32, Ordering};
use ntabi::{KernelResult, NtStatus};

/// Object type ids (NT object-type allocation order subset).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectTypeId {
    Directory = 1,
    Device = 2,
    Event = 3,
    Process = 4,
    Token = 5,
    SymbolicLink = 6,
    Key = 7,
    File = 8,
}

/// Object header flags.
pub mod flags {
    pub const PERMANENT: u32 = 0x0000_0010;
    pub const EXCLUSIVE: u32 = 0x0000_0020;
}

/// The unified object header (prepended to every body in NT; embedded
/// in our slots). Counts are signed to detect underflow as a bug.
#[repr(C)]
#[derive(Debug)]
pub struct ObjectHeader {
    pub pointer_count: AtomicI32,
    pub handle_count: AtomicI32,
    pub type_id: ObjectTypeId,
    pub flags: u32,
}

impl ObjectHeader {
    pub const EMPTY: Self = Self {
        pointer_count: AtomicI32::new(0),
        handle_count: AtomicI32::new(0),
        type_id: ObjectTypeId::Directory,
        flags: 0,
    };

    pub fn new(type_id: ObjectTypeId, flags: u32) -> Self {
        Self {
            pointer_count: AtomicI32::new(1), // creator/namespace reference
            handle_count: AtomicI32::new(0),
            type_id,
            flags,
        }
    }

    pub fn pointer_count(&self) -> i32 {
        self.pointer_count.load(Ordering::Acquire)
    }

    pub fn handle_count(&self) -> i32 {
        self.handle_count.load(Ordering::Acquire)
    }

    /// Increment pointer count; returns previous count.
    pub fn add_ref(&self) -> i32 {
        self.pointer_count.fetch_add(1, Ordering::AcqRel)
    }

    /// Decrement pointer count; returns previous count.
    /// Rejects (restoring the count) when it would go below zero —
    /// a double-release is a caller bug, never silent corruption.
    pub fn release_ref(&self) -> KernelResult<i32> {
        let prev = self.pointer_count.fetch_sub(1, Ordering::AcqRel);
        if prev <= 0 {
            self.pointer_count.fetch_add(1, Ordering::AcqRel);
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(prev)
    }

    pub fn inc_handle_count(&self) -> i32 {
        self.handle_count.fetch_add(1, Ordering::AcqRel)
    }

    pub fn dec_handle_count(&self) -> KernelResult<i32> {
        let prev = self.handle_count.fetch_sub(1, Ordering::AcqRel);
        if prev <= 0 {
            self.handle_count.fetch_add(1, Ordering::AcqRel);
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(prev)
    }

    pub const fn is_permanent(&self) -> bool {
        self.flags & flags::PERMANENT != 0
    }
}

/// Object bodies known at M5 (closed set; drivers add variants with
/// the I/O manager in M8 behind this same header).
#[derive(Clone, Copy, Debug)]
pub enum ObjectBody {
    Directory,
    /// A device object: `device_kind` is a driver-defined class id.
    Device {
        device_kind: u32,
    },
    Event(ke::sync::Event),
    /// Reference to a ps::Process by id (full EPROCESS linkage in M6).
    ProcessRef {
        process_id: u32,
    },
    /// Symbolic link to an absolute object path (`\DosDevices\...`).
    SymbolicLink {
        target: crate::path::ObjectPathBuf,
    },
    /// Open registry key (M9): hive id + tree node index in `cm`.
    KeyRef {
        hive_id: u32,
        node_index: u32,
    },
    /// Open FAT32 file (2026-12-15, full-path 2026-12-16): normalized
    /// display path (`/`-joined uppercase 8.3 components, NUL-padded,
    /// e.g. `DESKTOP/GTA3/GTA3.EXE`). File offset lives in the kernel
    /// services table keyed by object slot.
    File {
        name: [u8; 96],
    },
}

impl ObjectBody {
    pub const fn directory() -> Self {
        Self::Directory
    }
}

/// One slot in the manager's object table.
#[derive(Debug)]
pub struct ObjectSlot {
    pub occupied: bool,
    pub header: ObjectHeader,
    pub body: ObjectBody,
}

impl ObjectSlot {
    pub const fn empty() -> Self {
        Self {
            occupied: false,
            header: ObjectHeader::EMPTY,
            body: ObjectBody::Directory,
        }
    }
}

/// Namespace directory entry: normalized absolute path → slot.
#[derive(Clone, Copy, Debug)]
struct PathEntry {
    occupied: bool,
    path: ObjectPathBuf,
    slot: usize,
}

impl PathEntry {
    const fn empty() -> Self {
        Self {
            occupied: false,
            path: ObjectPathBuf::new(),
            slot: 0,
        }
    }
}

/// Result of a namespace lookup (reference already incremented —
/// caller must pair with `ObjectManager::release_ref`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookupResult {
    pub slot: usize,
    pub type_id: ObjectTypeId,
    /// Pointer count after this lookup's reference.
    pub pointer_count: i32,
}

/// Capacity limits (early kernel; dynamic growth with pools in M6+).
pub const MAX_OBJECTS: usize = 128;
pub const MAX_PATHS: usize = 128;

/// The object manager: slot table + namespace. Seeded with the root
/// and the three standard directories.
pub struct ObjectManager {
    slots: [ObjectSlot; MAX_OBJECTS],
    paths: [PathEntry; MAX_PATHS],
    object_count: usize,
    path_count: usize,
}

impl ObjectManager {
    pub const fn new() -> Self {
        Self {
            slots: [const { ObjectSlot::empty() }; MAX_OBJECTS],
            paths: [const { PathEntry::empty() }; MAX_PATHS],
            object_count: 0,
            path_count: 0,
        }
    }

    /// Seed `\`, `\Device`, `\DosDevices`, `\BaseNamedObjects`
    /// (permanent directories). Call once after `new`.
    pub fn init(&mut self) -> KernelResult<()> {
        if self.object_count != 0 {
            return Ok(()); // already seeded (idempotent)
        }
        self.create_absolute(
            "\\",
            ObjectTypeId::Directory,
            ObjectBody::Directory,
            flags::PERMANENT,
        )?;
        self.create_absolute(
            "\\Device",
            ObjectTypeId::Directory,
            ObjectBody::Directory,
            flags::PERMANENT,
        )?;
        self.create_absolute(
            "\\DosDevices",
            ObjectTypeId::Directory,
            ObjectBody::Directory,
            flags::PERMANENT,
        )?;
        self.create_absolute(
            "\\BaseNamedObjects",
            ObjectTypeId::Directory,
            ObjectBody::Directory,
            flags::PERMANENT,
        )?;
        Ok(())
    }

    fn create_absolute(
        &mut self,
        path: &str,
        type_id: ObjectTypeId,
        body: ObjectBody,
        object_flags: u32,
    ) -> KernelResult<usize> {
        let normalized = normalize_object_path(path, None)?;
        self.insert_normalized(normalized, type_id, body, object_flags)
    }

    /// Create an object at an absolute or current-dir-relative path.
    /// Parent must exist as a Directory (`STATUS_OBJECT_PATH_NOT_FOUND`
    /// otherwise); duplicates are `STATUS_OBJECT_NAME_COLLISION`.
    /// Returns the slot index (stable while the object lives).
    pub fn create_object(
        &mut self,
        path: &str,
        type_id: ObjectTypeId,
        body: ObjectBody,
        object_flags: u32,
        current_dir: Option<&ObjectPathBuf>,
    ) -> KernelResult<usize> {
        let normalized = normalize_object_path(path, current_dir)?;
        self.insert_normalized(normalized, type_id, body, object_flags)
    }

    /// Create an object with no namespace path (e.g. an open registry
    /// key handle target). Its single reference is owned by the
    /// creator (typically transferred to a handle via
    /// `HandleTable::open`, which takes its own additional reference).
    pub fn create_unlinked(
        &mut self,
        type_id: ObjectTypeId,
        body: ObjectBody,
    ) -> KernelResult<usize> {
        let slot = self
            .slots
            .iter()
            .position(|s| !s.occupied)
            .ok_or(NtStatus::NO_MEMORY)?;
        self.slots[slot] = ObjectSlot {
            occupied: true,
            header: ObjectHeader::new(type_id, 0),
            body,
        };
        self.object_count += 1;
        Ok(slot)
    }

    fn insert_normalized(
        &mut self,
        normalized: ObjectPathBuf,
        type_id: ObjectTypeId,
        body: ObjectBody,
        object_flags: u32,
    ) -> KernelResult<usize> {
        // Duplicate path?
        if self.find_path(&normalized).is_some() {
            return Err(NtStatus::OBJECT_NAME_COLLISION);
        }
        // Parent must be an existing Directory (root always is).
        if !normalized.is_root() {
            let parent = parent_path(&normalized);
            let parent_ok = match self.find_path(&parent) {
                Some(slot) => self.slots[slot].header.type_id == ObjectTypeId::Directory,
                None => false,
            };
            if !parent_ok {
                return Err(NtStatus::OBJECT_PATH_NOT_FOUND);
            }
        }
        let slot = self
            .slots
            .iter()
            .position(|s| !s.occupied)
            .ok_or(NtStatus::NO_MEMORY)?;
        let path_slot = self
            .paths
            .iter()
            .position(|p| !p.occupied)
            .ok_or(NtStatus::NO_MEMORY)?;
        self.slots[slot] = ObjectSlot {
            occupied: true,
            header: ObjectHeader::new(type_id, object_flags),
            body,
        };
        self.paths[path_slot] = PathEntry {
            occupied: true,
            path: normalized,
            slot,
        };
        self.object_count += 1;
        self.path_count += 1;
        Ok(slot)
    }

    fn find_path(&self, path: &ObjectPathBuf) -> Option<usize> {
        self.paths
            .iter()
            .filter(|p| p.occupied)
            .find(|p| &p.path == path)
            .map(|p| p.slot)
    }

    /// Resolve a normalized path following symbolic links (max 8 hops;
    /// cycles are `STATUS_OBJECT_NAME_COLLISION`-class loops → treated
    /// as `STATUS_INVALID_PARAMETER` to fail closed).
    fn resolve_slot(&self, normalized: &ObjectPathBuf) -> KernelResult<usize> {
        let mut current = self
            .find_path(normalized)
            .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
        for _ in 0..8 {
            match &self.slots[current].body {
                ObjectBody::SymbolicLink { target } => {
                    current = self
                        .find_path(target)
                        .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
                }
                _ => return Ok(current),
            }
        }
        Err(NtStatus::INVALID_PARAMETER) // link loop
    }

    /// Create a symbolic link at `path` → absolute `target`.
    pub fn create_symlink(&mut self, path: &str, target: &str) -> KernelResult<usize> {
        if !target.starts_with('\\') {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let target_path = normalize_object_path(target, None)?;
        self.create_object(
            path,
            ObjectTypeId::SymbolicLink,
            ObjectBody::SymbolicLink {
                target: target_path,
            },
            0,
            None,
        )
    }

    /// Look up by path and take a reference (pair with `release_ref`).
    pub fn lookup(&self, path: &str) -> KernelResult<LookupResult> {
        let normalized = normalize_object_path(path, None)?;
        let slot = self.resolve_slot(&normalized)?;
        let header = &self.slots[slot].header;
        let prev = header.add_ref();
        Ok(LookupResult {
            slot,
            type_id: header.type_id,
            pointer_count: prev + 1,
        })
    }

    /// Look up without taking a reference (race-prone by design for
    /// existence checks only; never use the result to dereference).
    pub fn lookup_peek(
        &self,
        path: &str,
        current_dir: Option<&ObjectPathBuf>,
    ) -> KernelResult<usize> {
        let normalized = normalize_object_path(path, current_dir)?;
        self.resolve_slot(&normalized)
    }

    /// Shared header access for handle-table bookkeeping.
    pub fn header(&self, slot: usize) -> KernelResult<&ObjectHeader> {
        let s = self.slots.get(slot).ok_or(NtStatus::INVALID_PARAMETER)?;
        if !s.occupied {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(&s.header)
    }

    /// Shared body access (valid while the caller holds a reference
    /// or the namespace lock — lifetime contract documented in lib.rs).
    pub fn body(&self, slot: usize) -> KernelResult<&ObjectBody> {
        self.header(slot)?;
        Ok(&self.slots[slot].body)
    }

    /// Release one reference; frees the slot when pointer+handle
    /// counts both reach zero (permanent objects are retained).
    /// Returns true when the slot was freed.
    pub fn release_ref(&mut self, slot: usize) -> KernelResult<bool> {
        let (prev, permanent, handles) = {
            let header = self.header(slot)?;
            let prev = header.release_ref()?;
            (prev, header.is_permanent(), header.handle_count())
        };
        if prev == 1 && handles == 0 && !permanent {
            self.free_slot(slot);
            return Ok(true);
        }
        Ok(false)
    }

    /// Delete an object by path: only when solely namespace-referenced
    /// (pointer count 1, no handles), not permanent, and childless.
    pub fn delete_object(&mut self, path: &str) -> KernelResult<()> {
        let normalized = normalize_object_path(path, None)?;
        let slot = self
            .find_path(&normalized)
            .ok_or(NtStatus::OBJECT_NAME_NOT_FOUND)?;
        let header = &self.slots[slot].header;
        if header.is_permanent() || header.pointer_count() != 1 || header.handle_count() != 0 {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        // Childless check: no other path starts with "<path>\".
        let prefix_len = normalized.len();
        for entry in self.paths.iter().filter(|p| p.occupied) {
            if entry.path.len() > prefix_len
                && entry.path.as_str().starts_with(normalized.as_str())
                && entry.path.as_str().as_bytes().get(prefix_len) == Some(&b'\\')
            {
                return Err(NtStatus::CONFLICTING_ADDRESSES);
            }
        }
        self.free_slot(slot);
        Ok(())
    }

    fn free_slot(&mut self, slot: usize) {
        self.slots[slot] = ObjectSlot::empty();
        self.object_count = self.object_count.saturating_sub(1);
        if let Some(entry) = self.paths.iter_mut().find(|p| p.occupied && p.slot == slot) {
            *entry = PathEntry::empty();
            self.path_count = self.path_count.saturating_sub(1);
        }
    }

    pub fn object_count(&self) -> usize {
        self.object_count
    }

    /// Iterate occupied paths (debug/diagnostics).
    pub fn paths(&self) -> impl Iterator<Item = (&ObjectPathBuf, usize)> {
        self.paths
            .iter()
            .filter(|p| p.occupied)
            .map(|p| (&p.path, p.slot))
    }
}

impl Default for ObjectManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Parent path of a normalized path (`\A\B` → `\A`; `\A` → `\`).
fn parent_path(path: &ObjectPathBuf) -> ObjectPathBuf {
    let s = path.as_str();
    match s.rfind('\\') {
        Some(0) | None => ObjectPathBuf::root(),
        Some(idx) => {
            let mut parent = ObjectPathBuf::new();
            // Rebuild via normalization of the prefix (validated input).
            let prefix = &s[..idx];
            parent = normalize_object_path(prefix, None).unwrap_or(parent);
            parent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> ObjectManager {
        let mut m = ObjectManager::new();
        m.init().unwrap();
        m
    }

    #[test]
    fn seeds_standard_directories() {
        let m = seeded();
        assert_eq!(m.object_count(), 4);
        assert!(m.lookup_peek("\\", None).is_ok());
        assert!(m.lookup_peek("\\Device", None).is_ok());
        assert!(m.lookup_peek("\\DosDevices", None).is_ok());
        assert!(m.lookup_peek("\\BaseNamedObjects", None).is_ok());
        assert!(m.lookup_peek("\\Nope", None).is_err());
    }

    #[test]
    fn create_lookup_release_lifecycle() {
        let mut m = seeded();
        let slot = m
            .create_object(
                "\\Device\\Serial0",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 1 },
                0,
                None,
            )
            .unwrap();
        // Duplicate collides; missing parent rejected distinctly.
        assert_eq!(
            m.create_object(
                "\\Device\\Serial0",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 1 },
                0,
                None,
            )
            .unwrap_err(),
            NtStatus::OBJECT_NAME_COLLISION
        );
        assert_eq!(
            m.create_object(
                "\\Missing\\Thing",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 1 },
                0,
                None,
            )
            .unwrap_err(),
            NtStatus::OBJECT_PATH_NOT_FOUND
        );
        // Lookup takes a reference (count 1 → 2).
        let found = m.lookup("\\Device\\Serial0").unwrap();
        assert_eq!(found.slot, slot);
        assert_eq!(found.pointer_count, 2);
        assert_eq!(found.type_id, ObjectTypeId::Device);
        // Release lookup ref: back to namespace-only (1), not freed.
        assert!(!m.release_ref(slot).unwrap());
        assert_eq!(m.header(slot).unwrap().pointer_count(), 1);
        // Delete requires namespace-only; now it succeeds and frees.
        m.delete_object("\\Device\\Serial0").unwrap();
        assert!(m.lookup_peek("\\Device\\Serial0", None).is_err());
        assert_eq!(m.object_count(), 4);
    }

    #[test]
    fn permanent_objects_survive_zero_refcount() {
        let mut m = seeded();
        let root = m.lookup_peek("\\Device", None).unwrap();
        assert!(m.release_ref(root).is_ok()); // count 1 → 0, not freed
        assert!(m.lookup_peek("\\Device", None).is_ok()); // still there
                                                          // Double release at zero is rejected (no underflow).
        assert!(m.release_ref(root).is_err());
        assert!(m.delete_object("\\Device").is_err()); // permanent
    }

    #[test]
    fn delete_blocked_by_children_and_handles() {
        let mut m = seeded();
        m.create_object(
            "\\BaseNamedObjects\\Sub",
            ObjectTypeId::Directory,
            ObjectBody::Directory,
            0,
            None,
        )
        .unwrap();
        m.create_object(
            "\\BaseNamedObjects\\Sub\\Evt",
            ObjectTypeId::Event,
            ObjectBody::Event(ke::sync::Event::new(true, false)),
            0,
            None,
        )
        .unwrap();
        // Parent with children cannot be deleted.
        assert!(m.delete_object("\\BaseNamedObjects\\Sub").is_err());
        m.delete_object("\\BaseNamedObjects\\Sub\\Evt").unwrap();
        m.delete_object("\\BaseNamedObjects\\Sub").unwrap();
        assert_eq!(m.object_count(), 4);
    }

    #[test]
    fn relative_paths_resolve_against_current() {
        let mut m = seeded();
        let dev = crate::path::normalize_object_path("\\Device", None).unwrap();
        let slot = m
            .create_object(
                "RelDev",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 9 },
                0,
                Some(&dev),
            )
            .unwrap();
        assert_eq!(m.lookup_peek("\\Device\\RelDev", None).unwrap(), slot);
    }

    #[test]
    fn symlink_resolves_and_loops_fail() {
        let mut m = seeded();
        let dev_slot = m
            .create_object(
                "\\Device\\Serial9",
                ObjectTypeId::Device,
                ObjectBody::Device { device_kind: 1 },
                0,
                None,
            )
            .unwrap();
        m.create_symlink("\\DosDevices\\COM9", "\\Device\\Serial9")
            .unwrap();
        assert_eq!(m.lookup_peek("\\DosDevices\\COM9", None).unwrap(), dev_slot);
        let found = m.lookup("\\DosDevices\\COM9").unwrap();
        assert_eq!(found.type_id, ObjectTypeId::Device); // resolved type
        assert!(!m.release_ref(found.slot).unwrap());
        // Dangling and cyclic links fail closed.
        m.create_symlink("\\DosDevices\\Dangling", "\\Device\\Nope")
            .unwrap();
        assert!(m.lookup_peek("\\DosDevices\\Dangling", None).is_err());
        m.create_symlink("\\DosDevices\\LoopA", "\\DosDevices\\LoopB")
            .unwrap();
        m.create_symlink("\\DosDevices\\LoopB", "\\DosDevices\\LoopA")
            .unwrap();
        assert!(m.lookup_peek("\\DosDevices\\LoopA", None).is_err());
        assert!(m.create_symlink("\\DosDevices\\Bad", "relative").is_err());
    }
}
