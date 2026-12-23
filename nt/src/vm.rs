//! Virtual-memory region service for `NtAllocateVirtualMemory` (M6).
//!
//! Reservation state machine (host-tested): first-fit over a user VA
//! window, page-rounded sizes, `MEM_RESERVE` creates a reservation,
//! `MEM_RESERVE|MEM_COMMIT` creates a committed reservation (the
//! kernel service maps the pages — see `alloc_vm` in kernel/), and
//! bare `MEM_COMMIT` against a fresh range is
//! **`STATUS_NOT_IMPLEMENTED`** (no reservation exists to commit).
//! `MEM_RELEASE` frees whole reservations (size must be 0, per NT).
//! Protection validation enforces W^X: `PAGE_EXECUTE_READWRITE` and
//! friends are rejected.

use ntabi::{KernelResult, NtStatus};

/// Allocation types (NT `MEM_*` values).
pub mod alloc_type {
    pub const MEM_COMMIT: u32 = 0x1000;
    pub const MEM_RESERVE: u32 = 0x2000;
    pub const MEM_RELEASE: u32 = 0x8000;
    pub const MEM_DECOMMIT: u32 = 0x4000;
}

/// Page protections (NT `PAGE_*` values; only the M6 subset).
pub mod protect {
    use ntabi::{KernelResult, NtStatus};

    pub const PAGE_NOACCESS: u32 = 0x01;
    pub const PAGE_READONLY: u32 = 0x02;
    pub const PAGE_READWRITE: u32 = 0x04;
    pub const PAGE_EXECUTE: u32 = 0x10;
    pub const PAGE_EXECUTE_READ: u32 = 0x20;
    pub const PAGE_EXECUTE_READWRITE: u32 = 0x40;

    /// Map a protection to page flags (mm::PageFlags bits are
    /// redeclared here as raw values to keep `nt` dependency-light;
    /// the kernel converts via the same constants — see ABI_MAP §3.12).
    /// `PAGE_NOACCESS` has no x86 paging equivalent (present pages are
    /// always readable on x86) → `Err(STATUS_NOT_IMPLEMENTED)` for
    /// commit (reserve-only is fine and handled by the allocator).
    pub fn to_page_flags(p: u32) -> Result<u64, NtStatus> {
        const P: u64 = 0x1;
        const W: u64 = 0x2;
        const U: u64 = 0x4;
        const NX: u64 = 1 << 63;
        match p {
            PAGE_READONLY => Ok(P | U | NX),
            PAGE_READWRITE => Ok(P | W | U | NX),
            PAGE_EXECUTE => Ok(P | U), // RX superset (x86 cannot split fetch/read)
            PAGE_EXECUTE_READ => Ok(P | U),
            PAGE_NOACCESS => Err(NtStatus::NOT_IMPLEMENTED),
            _ => Err(NtStatus::INVALID_PARAMETER),
        }
    }

    /// W^X validation: execute+write in one protection is forbidden,
    /// as are unknown protection bits (fail-closed allowlist).
    pub fn validate(p: u32) -> KernelResult<()> {
        const KNOWN: u32 =
            PAGE_NOACCESS | PAGE_READONLY | PAGE_READWRITE | PAGE_EXECUTE | PAGE_EXECUTE_READ;
        if p == 0 || p & !KNOWN != 0 {
            // Covers PAGE_EXECUTE_READWRITE (0x40) and garbage bits.
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Ok(())
    }
}

const PAGE: u64 = 4096;
const MAX_REGIONS: usize = 32768;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VmRegion {
    base: u64,
    size: u64, // page-rounded
    protect: u32,
    committed: bool,
}

impl VmRegion {
    const EMPTY: Self = Self {
        base: 0,
        size: 0,
        protect: 0,
        committed: false,
    };
}

/// User VA region allocator over `[window_base, window_top)`.
/// Regions in `regions[..len]` are kept sorted by `base` and non-overlapping,
/// so lookups/demand-faults are O(log N) and `first_fit` is a single O(N) pass.
pub struct VmRegionTable {
    window_base: u64,
    window_top: u64,
    len: usize,
    regions: [VmRegion; MAX_REGIONS],
}

impl VmRegionTable {
    /// Production window: canonical low user half, page aligned in/out.
    /// M6 v1 caps the *top* well below kernel half; the loader (M7)
    /// narrows per-process layouts.
    pub const fn new(window_base: u64, window_top: u64) -> Self {
        Self {
            window_base,
            window_top,
            len: 0,
            regions: [VmRegion::EMPTY; MAX_REGIONS],
        }
    }

    pub const fn production() -> Self {
        // Top just under the user half limit (0x8000_0000_0000) so the
        // standard DLL area (0x7FF6_0000_0000) is inside the window.
        Self::new(0x0001_0000, 0x0000_7FFF_FFFF_0000)
    }

    fn align_up(v: u64) -> u64 {
        (v + PAGE - 1) & !(PAGE - 1)
    }

    /// Reserve (and optionally commit-state) a region.
    /// `base: Some(requested)` pins the address (must be free and
    /// page-aligned); `None` = first-fit. Returns (base, size).
    pub fn alloc(
        &mut self,
        base: Option<u64>,
        size: u64,
        alloc_type: u32,
        protection: u32,
    ) -> KernelResult<(u64, u64)> {
        protect::validate(protection)?;
        if size == 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let size = Self::align_up(size);
        let want_commit = alloc_type & alloc_type::MEM_COMMIT != 0;
        let want_reserve = alloc_type & alloc_type::MEM_RESERVE != 0;
        if !want_commit && !want_reserve {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let chosen = match base {
            Some(b) => {
                if b % PAGE != 0 {
                    return Err(NtStatus::INVALID_PARAMETER);
                }
                b
            }
            None => self.first_fit(size)?,
        };
        let end = chosen
            .checked_add(size)
            .ok_or(NtStatus::INVALID_PARAMETER)?;
        if chosen < self.window_base || end > self.window_top {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        // COMMIT-only against an existing reservation must be checked
        // BEFORE the overlap scan (it intentionally names that range).
        if want_commit && !want_reserve {
            // COMMIT against an existing reservation (the CRT heap's
            // reserve-then-commit pattern): succeeds iff `base` names
            // a reservation base and `size` fits inside it; the region
            // is marked committed for the kernel mapper. Against a
            // fresh range there is nothing to commit -> honest refusal.
            if let Some(b) = base {
                if let Ok(idx) = self.regions[..self.len].binary_search_by_key(&b, |r| r.base) {
                    if size <= self.regions[idx].size {
                        self.regions[idx].committed = true;
                        return Ok((b, size));
                    }
                }
            }
            return Err(NtStatus::NOT_IMPLEMENTED);
        }
        let ins = self.regions[..self.len].partition_point(|r| r.base < chosen);
        if ins > 0 && self.regions[ins - 1].base + self.regions[ins - 1].size > chosen {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        if ins < self.len && self.regions[ins].base < end {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        if self.len >= MAX_REGIONS {
            return Err(NtStatus::NO_MEMORY);
        }
        self.regions.copy_within(ins..self.len, ins + 1);
        self.regions[ins] = VmRegion {
            base: chosen,
            size,
            protect: protection,
            // RESERVE|COMMIT lands committed; the kernel service maps
            // the pages for exactly this case (alloc_vm).
            committed: want_commit && want_reserve,
        };
        self.len += 1;
        Ok((chosen, size))
    }

    fn first_fit(&self, size: u64) -> KernelResult<u64> {
        let mut candidate = self.window_base;
        for r in &self.regions[..self.len] {
            let end = candidate.checked_add(size).ok_or(NtStatus::NO_MEMORY)?;
            if end <= r.base {
                return Ok(candidate);
            }
            let r_end = r.base + r.size;
            if r_end > candidate {
                candidate = r_end;
            }
        }
        let end = candidate.checked_add(size).ok_or(NtStatus::NO_MEMORY)?;
        if end > self.window_top {
            return Err(NtStatus::NO_MEMORY);
        }
        Ok(candidate)
    }

    /// Release a whole reservation (`MEM_RELEASE` semantics: `size`
    /// must be 0; `base` must be a reservation base).
    pub fn free(&mut self, base: u64, size: u64, free_type: u32) -> KernelResult<()> {
        if free_type & alloc_type::MEM_RELEASE != 0 {
            if size != 0 {
                return Err(NtStatus::INVALID_PARAMETER);
            }
            let pos = self.regions[..self.len]
                .binary_search_by_key(&base, |r| r.base)
                .map_err(|_| NtStatus::INVALID_PARAMETER)?;
            self.regions.copy_within(pos + 1..self.len, pos);
            self.len -= 1;
            return Ok(());
        }
        // MEM_DECOMMIT partial semantics need mapped pages (S9).
        Err(NtStatus::NOT_IMPLEMENTED)
    }

    /// Mark an exactly-matching reservation committed (kernel maps
    /// the pages first, then records state here — the table is the
    /// commit ledger the fault path consults).
    pub fn commit_range(&mut self, base: u64, size: u64) -> KernelResult<()> {
        let size = Self::align_up(size);
        let pos = self.regions[..self.len]
            .binary_search_by_key(&base, |r| r.base)
            .map_err(|_| NtStatus::INVALID_PARAMETER)?;
        if self.regions[pos].size != size {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.regions[pos].committed = true;
        Ok(())
    }

    /// Find a reservation by exact base (commit/free paths).
    pub fn find_reservation(&self, base: u64) -> Option<(u64, u32, bool)> {
        let pos = self.regions[..self.len]
            .binary_search_by_key(&base, |r| r.base)
            .ok()?;
        let r = self.regions[pos];
        Some((r.size, r.protect, r.committed))
    }

    pub fn region_count(&self) -> usize {
        self.len
    }

    /// Lookup reserved region containing `addr` (for future fault path).
    pub fn find_containing(&self, addr: u64) -> Option<(u64, u64, u32, bool)> {
        let pos = self.regions[..self.len].partition_point(|r| r.base <= addr);
        if pos == 0 {
            return None;
        }
        let r = self.regions[pos - 1];
        if addr < r.base + r.size {
            Some((r.base, r.size, r.protect, r.committed))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> VmRegionTable {
        VmRegionTable::new(0x1_0000, 0x10_0000)
    }

    #[test]
    fn reserve_first_fit_and_pin() {
        let mut t = table();
        let (b1, s1) = t
            .alloc(
                None,
                0x1000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(b1, 0x1_0000);
        assert_eq!(s1, 0x1000);
        // Size rounds up to page granularity.
        let (b2, s2) = t
            .alloc(None, 0x123, alloc_type::MEM_RESERVE, protect::PAGE_NOACCESS)
            .unwrap();
        assert_eq!(b2, 0x1_1000);
        assert_eq!(s2, 0x1000);
        // Pinned allocation in a free gap works; overlapping pin fails.
        let (b3, _) = t
            .alloc(
                Some(0x1_8000),
                0x2000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READONLY,
            )
            .unwrap();
        assert_eq!(b3, 0x1_8000);
        assert_eq!(
            t.alloc(
                Some(0x1_8000),
                0x1000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READONLY
            )
            .unwrap_err(),
            NtStatus::CONFLICTING_ADDRESSES
        );
        // First-fit fills the gap before 0x18000 next.
        let (b4, _) = t
            .alloc(
                None,
                0x1000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(b4, 0x1_2000);
    }

    #[test]
    fn release_and_reuse() {
        let mut t = table();
        let (b, _) = t
            .alloc(
                None,
                0x3000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        // MEM_RELEASE requires size 0.
        assert!(t.free(b, 0x3000, alloc_type::MEM_RELEASE).is_err());
        t.free(b, 0, alloc_type::MEM_RELEASE).unwrap();
        assert_eq!(t.region_count(), 0);
        // Freed space is first-fit reusable.
        let (b2, _) = t
            .alloc(
                None,
                0x1000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(b2, b);
        assert!(t.free(0xDEAD_0000, 0, alloc_type::MEM_RELEASE).is_err());
        assert_eq!(
            t.free(b2, 0, alloc_type::MEM_DECOMMIT).unwrap_err(),
            NtStatus::NOT_IMPLEMENTED
        );
    }

    #[test]
    fn commit_alone_not_implemented_but_reserve_commit_lands_committed() {
        let mut t = table();
        // Bare COMMIT (no reservation to commit against): honest refusal.
        assert_eq!(
            t.alloc(
                None,
                0x1000,
                alloc_type::MEM_COMMIT,
                protect::PAGE_READWRITE
            )
            .unwrap_err(),
            NtStatus::NOT_IMPLEMENTED
        );
        assert_eq!(t.region_count(), 0); // nothing half-registered
                                         // COMMIT against an existing reservation (CRT heap pattern).
        let (rb, rs) = t
            .alloc(
                None,
                0x4000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(
            t.alloc(
                Some(rb),
                0x1000,
                alloc_type::MEM_COMMIT,
                protect::PAGE_READWRITE
            )
            .unwrap(),
            (rb, 0x1000)
        );
        assert_eq!(rs, 0x4000);
        // RESERVE|COMMIT (the VirtualAlloc/LocalAlloc fresh form):
        // lands as a committed reservation for the kernel mapper.
        let (b, s) = t
            .alloc(
                None,
                0x1000,
                alloc_type::MEM_RESERVE | alloc_type::MEM_COMMIT,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(s, 0x1000);
        assert_eq!(t.region_count(), 2);
        assert!(t.commit_range(b, s).is_ok());
    }

    #[test]
    fn protect_has_no_rwx() {
        assert!(protect::validate(protect::PAGE_READWRITE).is_ok());
        assert!(protect::validate(protect::PAGE_EXECUTE_READ).is_ok());
        assert_eq!(
            protect::validate(protect::PAGE_EXECUTE_READWRITE).unwrap_err(),
            NtStatus::INVALID_PARAMETER
        );
        assert!(protect::validate(0x200).is_err()); // unknown bits rejected
        assert!(protect::validate(0).is_err()); // 0 is not a protection
    }

    #[test]
    fn commit_state_and_flag_mapping() {
        assert_eq!(
            protect::to_page_flags(protect::PAGE_READWRITE).unwrap(),
            0x1 | 0x2 | 0x4 | (1 << 63)
        );
        assert_eq!(
            protect::to_page_flags(protect::PAGE_EXECUTE_READ).unwrap(),
            0x1 | 0x4
        );
        assert_eq!(
            protect::to_page_flags(protect::PAGE_NOACCESS).unwrap_err(),
            NtStatus::NOT_IMPLEMENTED
        );
        assert!(protect::to_page_flags(protect::PAGE_EXECUTE_READWRITE).is_err());
        let mut t = table();
        let (b, s) = t
            .alloc(
                None,
                0x2000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(
            t.find_reservation(b),
            Some((s, protect::PAGE_READWRITE, false))
        );
        t.commit_range(b, s).unwrap();
        assert_eq!(t.find_reservation(b).unwrap().2, true);
        assert!(t.commit_range(b + 0x1000, s).is_err()); // not a base
        assert!(t.commit_range(b, 0x1000).is_err()); // size must match
    }

    #[test]
    fn bounds_and_validation() {
        let mut t = table();
        assert!(t.alloc(None, 0, alloc_type::MEM_RESERVE, 0x04).is_err());
        assert!(t.alloc(None, 0x1000, 0, 0x04).is_err()); // no alloc type
        assert!(t
            .alloc(Some(0x123), 0x1000, alloc_type::MEM_RESERVE, 0x04)
            .is_err()); // unaligned pin
        assert!(t
            .alloc(Some(0x1000), 0x1000, alloc_type::MEM_RESERVE, 0x04)
            .is_err()); // below window
        assert!(t
            .alloc(None, 0x20_0000, alloc_type::MEM_RESERVE, 0x04)
            .is_err()); // > window
        let (b, s) = t
            .alloc(
                None,
                0x2000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(
            t.find_containing(b + 0x1FFF),
            Some((b, s, protect::PAGE_READWRITE, false))
        );
        assert_eq!(t.find_containing(b + s), None);
    }

    #[test]
    fn many_regions_and_gap_reuse() {
        let mut t = VmRegionTable::new(0x1_0000, 0x100_0000);
        let mut bases = [0u64; 300];
        for b in &mut bases {
            *b = t
                .alloc(
                    None,
                    0x1000,
                    alloc_type::MEM_RESERVE | alloc_type::MEM_COMMIT,
                    protect::PAGE_READWRITE,
                )
                .unwrap()
                .0;
        }
        assert_eq!(t.region_count(), 300);
        // Free one middle slot and ensure a 2-page request skips the 1-page gap.
        t.free(bases[10], 0, alloc_type::MEM_RELEASE).unwrap();
        let (two, _) = t
            .alloc(
                None,
                0x2000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(two, bases[299] + 0x1000);
        // A 1-page request reuses the freed hole.
        let (one, _) = t
            .alloc(
                None,
                0x1000,
                alloc_type::MEM_RESERVE,
                protect::PAGE_READWRITE,
            )
            .unwrap();
        assert_eq!(one, bases[10]);
    }
}
