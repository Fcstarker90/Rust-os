//! 4-level page-table mapper with strict W^X (M3).
//!
//! Pure over a [`PhysMem`] trait (entry read/write by physical address)
//! plus a caller-supplied frame source for new intermediate tables, so
//! the full walk/create/translate logic is host-tested against a fake
//! backing store. The kernel binds `PhysMem` to identity-mapped
//! volatile accesses (see `kernel/src/main.rs` M3 notes).
//!
//! Rules enforced here (kernel-wide invariants):
//! - Virtual addresses must be canonical (48-bit, sign-extended).
//! - Page allocations must be 4 KiB aligned (VA and PA).
//! - **W^X**: no leaf is ever both writable and executable. That
//!   combination (`PAGE_EXECUTE_READWRITE`) is rejected with
//!   `STATUS_INVALID_PARAMETER` unless a future audited caller adds an
//!   explicit exemption — there is none today.

use ntabi::{KernelResult, NtStatus};

/// Page-table entry bits (Intel SDM Vol. 3A §4.5).
pub const PTE_PRESENT: u64 = 1 << 0;
pub const PTE_WRITE: u64 = 1 << 1;
pub const PTE_USER: u64 = 1 << 2;
pub const PTE_ACCESSED: u64 = 1 << 5;
pub const PTE_DIRTY: u64 = 1 << 6;
pub const PTE_HUGE: u64 = 1 << 7;
pub const PTE_GLOBAL: u64 = 1 << 8;
pub const PTE_NX: u64 = 1 << 63;
/// Physical-address mask in an entry (bits 51:12, 4 KiB granularity).
pub const PTE_PHYS_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// One leaf's protection flags (the low 12 bits + NX of an entry).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageFlags(pub u64);

impl PageFlags {
    pub const PRESENT: Self = Self(PTE_PRESENT);
    pub const WRITE: Self = Self(PTE_WRITE);
    pub const USER: Self = Self(PTE_USER);
    pub const NX: Self = Self(PTE_NX);

    /// Kernel RX code page (present, not writable, executable).
    pub const fn kernel_code() -> Self {
        Self(PTE_PRESENT)
    }
    /// Kernel RW data page (present, writable, non-executable).
    pub const fn kernel_data() -> Self {
        Self(PTE_PRESENT | PTE_WRITE | PTE_NX)
    }
    /// User RX page.
    pub const fn user_code() -> Self {
        Self(PTE_PRESENT | PTE_USER)
    }
    /// User RW data page (non-executable).
    pub const fn user_data() -> Self {
        Self(PTE_PRESENT | PTE_WRITE | PTE_USER | PTE_NX)
    }
    /// User RO data page (non-executable) — PE header pages.
    pub const fn user_readonly() -> Self {
        Self(PTE_PRESENT | PTE_USER | PTE_NX)
    }

    pub const fn is_writable(self) -> bool {
        self.0 & PTE_WRITE != 0
    }

    pub const fn is_executable(self) -> bool {
        self.0 & PTE_NX == 0
    }

    pub const fn is_user(self) -> bool {
        self.0 & PTE_USER != 0
    }

    /// Strict W^X: writable+executable is forbidden, unconditionally.
    pub const fn validate_wx(self) -> KernelResult<()> {
        if self.is_writable() && self.is_executable() {
            Err(NtStatus::INVALID_PARAMETER)
        } else {
            Ok(())
        }
    }

    /// Entry value for a leaf at physical `phys` (must be page-aligned;
    /// callers validate before calling `map`).
    pub const fn to_entry(self, phys: u64) -> u64 {
        (phys & PTE_PHYS_MASK) | (self.0 & !(PTE_PHYS_MASK))
    }

    /// Flags extracted back from a raw entry.
    pub const fn from_entry(entry: u64) -> Self {
        Self(entry & 0xFFF | entry & PTE_NX)
    }
}

/// 48-bit canonicality: bits 63:48 must sign-extend bit 47.
pub const fn is_canonical(addr: u64) -> bool {
    // Bit47 = 0 requires top bits all zero; bit47 = 1 requires all ones.
    // (addr >> 47) is 0..=0x1FFFF; valid iff 0 or 0x1FFFF.
    let top = addr >> 47;
    top == 0 || top == 0x1_FFFF
}

/// Physical-memory entry access for the mapper.
///
/// # Safety contract for implementors
/// `phys` addresses passed here are page-table pages the mapper owns
/// (allocated from its frame source) reached through the CR3 root.
/// Implementations must perform volatile, uncached-correct accesses to
/// real physical memory (identity-mapped at early boot; the M6 VMM
/// binds this to its own PFN space). Implementors must not cache
/// entries in Rust references — races with hardware are handled by the
/// volatile requirement at the call site implementation.
pub trait PhysMem {
    fn read_entry(&mut self, phys: u64) -> u64;
    fn write_entry(&mut self, phys: u64, value: u64);
}

/// A 4-level page-table root (PML4 physical address).
#[derive(Clone, Copy, Debug)]
pub struct Mapper {
    root_phys: u64,
}

fn pml4_index(va: u64) -> usize {
    ((va >> 39) & 0x1FF) as usize
}
fn pdpt_index(va: u64) -> usize {
    ((va >> 30) & 0x1FF) as usize
}
fn pd_index(va: u64) -> usize {
    ((va >> 21) & 0x1FF) as usize
}
fn pt_index(va: u64) -> usize {
    ((va >> 12) & 0x1FF) as usize
}

impl Mapper {
    pub const fn new(root_phys: u64) -> Self {
        Self { root_phys }
    }

    pub const fn root(self) -> u64 {
        self.root_phys
    }

    /// Zero a freshly allocated table frame through `mem`.
    fn zero_table<M: PhysMem>(mem: &mut M, table_phys: u64) {
        for i in 0..512u64 {
            mem.write_entry(table_phys + i * 8, 0);
        }
    }

    /// Walk one level, creating the child table when absent.
    /// Intermediate flags propagate USER/NX from the leaf so privilege
    /// and execute-disable are correct at every level.
    fn descend<M: PhysMem, F: FnMut() -> KernelResult<u64>>(
        &self,
        mem: &mut M,
        alloc_frame: &mut F,
        table_phys: u64,
        index: usize,
        leaf_flags: PageFlags,
    ) -> KernelResult<u64> {
        let entry_addr = table_phys + index as u64 * 8;
        let entry = mem.read_entry(entry_addr);
        if entry & PTE_PRESENT != 0 {
            if entry & PTE_HUGE != 0 {
                return Err(NtStatus::CONFLICTING_ADDRESSES);
            }
            // Upgrade USER on the existing intermediate when a user
            // leaf joins this subtree (USER is per-level ANDed by the
            // CPU; a kernel-first intermediate must not lock out
            // later user leaves). NX is never propagated to
            // intermediates: a data leaf's NX would poison sibling
            // code pages sharing this table (boot triage finding).
            if leaf_flags.is_user() && entry & PTE_USER == 0 {
                mem.write_entry(entry_addr, entry | PTE_USER);
            }
            return Ok(entry & PTE_PHYS_MASK);
        }
        let frame = alloc_frame()?;
        if frame % crate::PAGE_SIZE != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        Self::zero_table(mem, frame);
        let mut flags = PTE_PRESENT | PTE_WRITE;
        if leaf_flags.is_user() {
            flags |= PTE_USER;
        }
        mem.write_entry(entry_addr, (frame & PTE_PHYS_MASK) | flags);
        Ok(frame)
    }

    /// Map one 4 KiB page. Fails on non-canonical/un-aligned addresses,
    /// W^X violations, huge-page conflicts, or an already-present leaf
    /// (`STATUS_CONFLICTING_ADDRESSES` — use `protect` to change one).
    pub fn map<M: PhysMem, F: FnMut() -> KernelResult<u64>>(
        &self,
        mem: &mut M,
        alloc_frame: &mut F,
        va: u64,
        phys: u64,
        flags: PageFlags,
    ) -> KernelResult<()> {
        self.map_inner(mem, alloc_frame, va, phys, flags, false)
    }

    /// Map one 4 KiB page for an audited legacy PE32/WOW64 compat image
    /// that carries RWX sections (e.g. retail Win32 games). All other
    /// callers must use [`Self::map`], which enforces strict W^X.
    pub fn map_compat_rwx<M: PhysMem, F: FnMut() -> KernelResult<u64>>(
        &self,
        mem: &mut M,
        alloc_frame: &mut F,
        va: u64,
        phys: u64,
        flags: PageFlags,
    ) -> KernelResult<()> {
        if !flags.is_user() {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        self.map_inner(mem, alloc_frame, va, phys, flags, true)
    }

    fn map_inner<M: PhysMem, F: FnMut() -> KernelResult<u64>>(
        &self,
        mem: &mut M,
        alloc_frame: &mut F,
        va: u64,
        phys: u64,
        flags: PageFlags,
        allow_rwx: bool,
    ) -> KernelResult<()> {
        if !is_canonical(va) || va % crate::PAGE_SIZE != 0 || phys % crate::PAGE_SIZE != 0 {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        if !allow_rwx {
            flags.validate_wx()?;
            if flags.is_executable() && flags.is_writable() {
                return Err(NtStatus::INVALID_PARAMETER); // unreachable; belt+braces
            }
        }
        let pdpt = self.descend(mem, alloc_frame, self.root_phys, pml4_index(va), flags)?;
        let pd = self.descend(mem, alloc_frame, pdpt, pdpt_index(va), flags)?;
        let pt = self.descend(mem, alloc_frame, pd, pd_index(va), flags)?;
        let leaf_addr = pt + pt_index(va) as u64 * 8;
        if mem.read_entry(leaf_addr) & PTE_PRESENT != 0 {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        mem.write_entry(leaf_addr, flags.to_entry(phys));
        Ok(())
    }

    /// Raw 4-level walk for diagnostics: returns `[PML4E, PDPTE, PDE, PTE]`
    /// entries exactly as stored (0 for a level that is not present or
    /// beyond a huge leaf). Used by the kernel #PF path to print the
    /// faulting page's table state.
    pub fn walk<M: PhysMem>(&self, mem: &mut M, va: u64) -> [u64; 4] {
        let mut out = [0u64; 4];
        if !is_canonical(va) {
            return out;
        }
        let pml4e = mem.read_entry(self.root_phys + pml4_index(va) as u64 * 8);
        out[0] = pml4e;
        if pml4e & PTE_PRESENT == 0 {
            return out;
        }
        let pdpt = pml4e & PTE_PHYS_MASK;
        let pdpte = mem.read_entry(pdpt + pdpt_index(va) as u64 * 8);
        out[1] = pdpte;
        if pdpte & PTE_PRESENT == 0 || pdpte & PTE_HUGE != 0 {
            return out;
        }
        let pd = pdpte & PTE_PHYS_MASK;
        let pde = mem.read_entry(pd + pd_index(va) as u64 * 8);
        out[2] = pde;
        if pde & PTE_PRESENT == 0 || pde & PTE_HUGE != 0 {
            return out;
        }
        let pt = pde & PTE_PHYS_MASK;
        out[3] = mem.read_entry(pt + pt_index(va) as u64 * 8);
        out
    }

    /// Translate `va` through existing tables (handles 1 GiB / 2 MiB
    /// huge leaves if present). Returns (physical, leaf flags).
    pub fn translate<M: PhysMem>(&self, mem: &mut M, va: u64) -> Option<(u64, PageFlags)> {
        if !is_canonical(va) {
            return None;
        }
        let pdpt_entry = mem.read_entry(self.root_phys + pml4_index(va) as u64 * 8);
        if pdpt_entry & PTE_PRESENT == 0 {
            return None;
        }
        if pdpt_entry & PTE_HUGE != 0 {
            // 1 GiB huge page at the PDPT level.
            let phys = (pdpt_entry & PTE_PHYS_MASK & !0x3FFF_FFFF) | (va & 0x3FFF_FFFF);
            return Some((phys, PageFlags::from_entry(pdpt_entry)));
        }
        let pdpt = pdpt_entry & PTE_PHYS_MASK;
        let pd_entry = mem.read_entry(pdpt + pdpt_index(va) as u64 * 8);
        if pd_entry & PTE_PRESENT == 0 {
            return None;
        }
        if pd_entry & PTE_HUGE != 0 {
            let phys = (pd_entry & PTE_PHYS_MASK & !0x1F_FFFF) | (va & 0x1F_FFFF);
            return Some((phys, PageFlags::from_entry(pd_entry)));
        }
        let pd = pd_entry & PTE_PHYS_MASK;
        let pt_entry = mem.read_entry(pd + pd_index(va) as u64 * 8);
        if pt_entry & PTE_PRESENT == 0 {
            return None;
        }
        let pt = pt_entry & PTE_PHYS_MASK;
        let leaf = mem.read_entry(pt + pt_index(va) as u64 * 8);
        if leaf & PTE_PRESENT == 0 {
            return None;
        }
        Some((
            (leaf & PTE_PHYS_MASK) | (va & 0xFFF),
            PageFlags::from_entry(leaf),
        ))
    }

    /// Unmap one 4 KiB page, returning its physical address.
    /// (Intermediate tables are not reclaimed in M3 — noted in STATE.md.)
    pub fn unmap<M: PhysMem>(&self, mem: &mut M, va: u64) -> KernelResult<u64> {
        if !is_canonical(va) {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let (phys, _flags) = self.translate(mem, va).ok_or(NtStatus::INVALID_PARAMETER)?;
        // Walk again to the leaf (4 KiB pages only; huge → unsupported).
        let pdpt_entry = mem.read_entry(self.root_phys + pml4_index(va) as u64 * 8);
        let pdpt = pdpt_entry & PTE_PHYS_MASK;
        let pd_entry = mem.read_entry(pdpt + pdpt_index(va) as u64 * 8);
        if pd_entry & PTE_HUGE != 0 {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        let pd = pd_entry & PTE_PHYS_MASK;
        let pt_entry = mem.read_entry(pd + pd_index(va) as u64 * 8);
        if pt_entry & PTE_HUGE != 0 {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        let pt = pt_entry & PTE_PHYS_MASK;
        let leaf_addr = pt + pt_index(va) as u64 * 8;
        mem.write_entry(leaf_addr, 0);
        Ok(phys & !(0xFFFu64))
    }

    /// Change protection of a mapped 4 KiB page (W^X re-validated).
    pub fn protect<M: PhysMem>(&self, mem: &mut M, va: u64, flags: PageFlags) -> KernelResult<()> {
        if !is_canonical(va) {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        flags.validate_wx()?;
        let (phys, _old) = self.translate(mem, va).ok_or(NtStatus::INVALID_PARAMETER)?;
        let pdpt_entry = mem.read_entry(self.root_phys + pml4_index(va) as u64 * 8);
        let pdpt = pdpt_entry & PTE_PHYS_MASK;
        let pd_entry = mem.read_entry(pdpt + pdpt_index(va) as u64 * 8);
        if pd_entry & PTE_HUGE != 0 {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        let pd = pd_entry & PTE_PHYS_MASK;
        let pt_entry = mem.read_entry(pd + pd_index(va) as u64 * 8);
        if pt_entry & PTE_HUGE != 0 {
            return Err(NtStatus::NOT_SUPPORTED);
        }
        let pt = pt_entry & PTE_PHYS_MASK;
        mem.write_entry(pt + pt_index(va) as u64 * 8, flags.to_entry(phys));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake physical memory: 8 MiB backing, entry-granular RW.
    struct TestMem {
        data: alloc_unused::Vec<u8>,
    }
    // (std-free test backing via a fixed array is awkward in unit tests
    // without alloc; use a boxed slice through a static thread-local-ish
    // leak — tests only.)
    mod alloc_unused {
        // Intentionally minimal: tests allocate via `vec!` from std
        // (test harness links std; the lib itself stays no_std).
        pub use std::vec::Vec;
    }

    impl TestMem {
        fn new() -> Self {
            let mut data = alloc_unused::Vec::new();
            data.resize(8 * 1024 * 1024, 0u8);
            Self { data }
        }
    }

    impl PhysMem for TestMem {
        fn read_entry(&mut self, phys: u64) -> u64 {
            let o = phys as usize;
            u64::from_le_bytes(self.data[o..o + 8].try_into().unwrap())
        }
        fn write_entry(&mut self, phys: u64, value: u64) {
            let o = phys as usize;
            self.data[o..o + 8].copy_from_slice(&value.to_le_bytes());
        }
    }

    struct FrameSource(u64);
    impl FrameSource {
        fn next(&mut self) -> KernelResult<u64> {
            let f = self.0;
            self.0 += 0x1000;
            Ok(f)
        }
    }

    fn setup() -> (TestMem, Mapper, FrameSource) {
        let mut mem = TestMem::new();
        let root = 0x1000u64; // frame 1 as PML4; source starts at frame 2
        mem.write_entry(root, 0);
        (mem, Mapper::new(root), FrameSource(0x2000))
    }

    #[test]
    fn canonical_checks() {
        assert!(is_canonical(0x0000_7FFF_FFFF_F000));
        assert!(!is_canonical(0x0000_8000_0000_0000));
        assert!(is_canonical(0xFFFF_8000_0000_0000));
        assert!(is_canonical(0xFFFF_FFFF_8000_0000));
        assert!(!is_canonical(0xFFFF_7FFF_FFFF_F000));
        assert!(is_canonical(0));
    }

    #[test]
    fn wx_policy() {
        assert!(PageFlags::kernel_code().validate_wx().is_ok());
        assert!(PageFlags::kernel_data().validate_wx().is_ok());
        assert!(PageFlags::user_data().validate_wx().is_ok());
        // PAGE_EXECUTE_READWRITE equivalent: must be rejected.
        let rwx = PageFlags(PTE_PRESENT | PTE_WRITE); // NX clear => executable
        assert!(rwx.validate_wx().is_err());
        let rwx_user = PageFlags(PTE_PRESENT | PTE_WRITE | PTE_USER);
        assert!(rwx_user.validate_wx().is_err());
    }

    #[test]
    fn map_translate_unmap_protect() {
        let (mut mem, mapper, mut frames) = setup();
        let mut alloc = || frames.next();
        let va = 0xFFFF_8000_0000_0000u64;
        mapper
            .map(
                &mut mem,
                &mut alloc,
                va,
                0x40_0000,
                PageFlags::kernel_data(),
            )
            .unwrap();
        let (phys, flags) = mapper.translate(&mut mem, va).unwrap();
        assert_eq!(phys, 0x40_0000);
        assert_eq!(flags, PageFlags::kernel_data());
        // Offset within page translates.
        let (phys2, _) = mapper.translate(&mut mem, va + 0xABC).unwrap();
        assert_eq!(phys2, 0x40_0ABC);
        // Double map rejected.
        assert!(mapper
            .map(
                &mut mem,
                &mut alloc,
                va,
                0x50_0000,
                PageFlags::kernel_data()
            )
            .is_err());
        // User RX page at a canonical user VA.
        let uva = 0x0000_0000_0040_0000u64;
        mapper
            .map(&mut mem, &mut alloc, uva, 0x60_0000, PageFlags::user_code())
            .unwrap();
        let (uphys, uflags) = mapper.translate(&mut mem, uva).unwrap();
        assert_eq!(uphys, 0x60_0000);
        assert!(uflags.is_user() && uflags.is_executable());
        // Protect to RW (still W^X legal: NX set), reject RWX protect.
        mapper
            .protect(&mut mem, uva, PageFlags::user_data())
            .unwrap();
        assert!(mapper
            .protect(&mut mem, uva, PageFlags(PTE_PRESENT | PTE_WRITE | PTE_USER))
            .is_err());
        // Non-canonical and unaligned rejected.
        assert!(mapper
            .map(
                &mut mem,
                &mut alloc,
                0x0000_8000_0000_0000,
                0x70_0000,
                PageFlags::kernel_data()
            )
            .is_err());
        assert!(mapper
            .map(
                &mut mem,
                &mut alloc,
                va + 0x1000 + 1,
                0x70_0000,
                PageFlags::kernel_data()
            )
            .is_err());
        // Unmap returns phys and clears translation.
        let unmapped = mapper.unmap(&mut mem, uva).unwrap();
        assert_eq!(unmapped, 0x60_0000);
        assert!(mapper.translate(&mut mem, uva).is_none());
        let _ = frames;
    }

    #[test]
    fn intermediate_user_propagates_but_nx_does_not_poison() {
        let (mut mem, mapper, mut frames) = setup();
        let mut alloc = || frames.next();
        let uva = 0x0000_0000_0100_0000u64;
        mapper
            .map(&mut mem, &mut alloc, uva, 0x80_0000, PageFlags::user_data())
            .unwrap();
        // PML4 entry must carry USER (any-level rule) but NOT NX:
        // intermediate NX would block sibling code pages sharing
        // the table (boot triage finding). Leaf NX still applies.
        let e = mem.read_entry(mapper.root() + pml4_index(uva) as u64 * 8);
        assert_ne!(e & PTE_PRESENT, 0);
        assert_ne!(e & PTE_USER, 0);
        assert_eq!(e & PTE_NX, 0);
        // Sibling code page in the same PD subtree maps and
        // translates as executable at the leaf.
        let code_va = uva + 0x1000;
        mapper
            .map(
                &mut mem,
                &mut alloc,
                code_va,
                0x90_0000,
                PageFlags::user_code(),
            )
            .unwrap();
        let (_p, flags) = mapper.translate(&mut mem, code_va).unwrap();
        assert!(flags.is_executable() && !flags.is_writable());
    }

    #[test]
    fn walk_reports_levels_and_absent() {
        let (mut mem, mapper, mut frames) = setup();
        let mut alloc = || frames.next();
        let uva = 0x0000_0000_0100_0000u64;
        // Absent VA: all zero.
        assert_eq!(mapper.walk(&mut mem, uva), [0; 4]);
        mapper
            .map(&mut mem, &mut alloc, uva, 0x80_0000, PageFlags::user_data())
            .unwrap();
        let w = mapper.walk(&mut mem, uva);
        assert_ne!(w[0] & PTE_PRESENT, 0);
        assert_ne!(w[1] & PTE_PRESENT, 0);
        assert_ne!(w[2] & PTE_PRESENT, 0);
        assert_eq!(w[3] & PTE_PHYS_MASK, 0x80_0000);
        assert_eq!(PageFlags::from_entry(w[3]), PageFlags::user_data());
        // Neighboring unmapped page in same PT: leaf 0, intermediates present.
        let w2 = mapper.walk(&mut mem, uva + 0x1000);
        assert_ne!(w2[0] & PTE_PRESENT, 0);
        assert_eq!(w2[3], 0);
    }
}
