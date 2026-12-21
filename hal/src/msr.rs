//! MSR access + syscall MSR setup (M4/M6).
//!
//! Constants are pure (host-tested where arithmetic); PMU/MSR writes
//! are `#[cfg(target_os = "none")]` ring-0 operations. Syscall MSR
//! programming follows Intel SDM Vol. 3A §5.8: on `syscall`, CS/SS are
//! loaded from `IA32_STAR` fields, IF/DF/TF/AC are cleared per
//! `IA32_FMASK`; on `sysretq` CS = STAR[63:48]+16|3 and
//! SS = STAR[63:48]+8|3 (hence our GDT order in `tables.rs`:
/// kernel code(0x08) → SS slot user-data@0x10, CS slot user-code@0x18).

/// MSR indices.
pub mod msr_index {
    pub const IA32_EFER: u32 = 0xC000_0080;
    pub const IA32_STAR: u32 = 0xC000_0081;
    pub const IA32_LSTAR: u32 = 0xC000_0082;
    pub const IA32_FMASK: u32 = 0xC000_0084;
    pub const IA32_FS_BASE: u32 = 0xC000_0100;
    pub const IA32_GS_BASE: u32 = 0xC000_0101;
    pub const IA32_KERNEL_GS_BASE: u32 = 0xC000_0102;
}

/// FMASK value: clear TF(8), IF(9), DF(10), AC(18) on syscall entry.
pub const FMASK_SYSCALL: u32 = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 18);

/// Build the `IA32_STAR` value from selector *values*:
/// `[63:48]` sysret base selector, `[47:32]` syscall CS selector
/// (Intel SDM §5.8 — *not* an SS selector; SYSCALL loads
/// SS = `[63:48] + 8`. Boot triage: programming `[47:32]` with the
/// kernel-data selector (0x20) left CS=0x20 after the terminate
/// switch-back, and the next timer `iretq` #GP'd on it).
pub const fn syscall_star(sysret_base_selector: u16, syscall_cs_selector: u16) -> u64 {
    ((sysret_base_selector as u64) << 48) | ((syscall_cs_selector as u64) << 32)
}

/// Write an MSR (target only).
///
/// # Safety invariants
/// Ring 0; `msr` must be a valid writable MSR for this CPU and
/// `value` a legal setting (illegal values can #GP or lock the CPU —
/// callers here only write the documented syscall/GS registers).
#[cfg(target_os = "none")]
pub unsafe fn wrmsr(msr: u32, value: u64) {
    // SAFETY: per fn contract. wrmsr encoding: ecx=msr, eax=lo, edx=hi.
    unsafe {
        core::arch::asm!(
            "wrmsr",
            in("ecx") msr,
            in("eax") (value & 0xFFFF_FFFF) as u32,
            in("edx") (value >> 32) as u32,
            options(nomem, nostack, preserves_flags),
        );
    }
}

/// Read an MSR (target only). Same invariants as [`wrmsr`].
#[cfg(target_os = "none")]
pub unsafe fn rdmsr(msr: u32) -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: per fn contract. rdmsr: ecx=msr → eax:edx.
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags),
        );
    }
    ((hi as u64) << 32) | lo as u64
}

/// Program STAR/LSTAR/FMASK for `entry` (kernel syscall entry VA).
///
/// # Safety invariants
/// Single-CPU boot context, called once before any user transition;
/// selectors must index the installed GDT (kernel code 0x08 for both
/// the syscall CS field and the sysret derivation base — see
/// `tables.rs` selector layout). FMASK clears IF so the entry stub
/// runs interrupt-masked until it deliberately re-enables.
#[cfg(target_os = "none")]
pub fn setup_syscall_msrs(entry: u64) {
    use crate::tables::SELECTOR_KERNEL_CODE;
    // SAFETY: per fn contract; constants above are the GDT selectors.
    unsafe {
        // EFER.SCE (bit 0) must be set or `syscall` raises #UD.
        let efer = rdmsr(msr_index::IA32_EFER);
        wrmsr(msr_index::IA32_EFER, efer | 1);
        wrmsr(
            msr_index::IA32_STAR,
            syscall_star(SELECTOR_KERNEL_CODE, SELECTOR_KERNEL_CODE),
        );
        wrmsr(msr_index::IA32_LSTAR, entry);
        wrmsr(msr_index::IA32_FMASK, FMASK_SYSCALL as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_and_fmask_encoding() {
        // sysret base 0x08, syscall CS 0x08 (kernel code slot, M6 GDT).
        let star = syscall_star(0x08, 0x08);
        assert_eq!(star, 0x0008_0008_0000_0000);
        assert_eq!((star >> 48) as u16, 0x08);
        assert_eq!((star >> 32) as u16, 0x08); // SYSCALL CS field (kernel code)
                                               // Derived sysret selectors: SS = base+8|3, CS = base+16|3.
        assert_eq!(((star >> 48) as u16) + 8 | 3, 0x13); // user data idx2 RPL3
        assert_eq!(((star >> 48) as u16) + 16 | 3, 0x1B); // user code idx3 RPL3
                                                          // Regression lock (boot triage): [47:32] is the SYSCALL CS
                                                          // field and must be the kernel-code selector, never the
                                                          // kernel-data selector (0x20 left CS=0x20 after terminate).
        use crate::tables::{SELECTOR_KERNEL_CODE, SELECTOR_KERNEL_DATA, SELECTOR_USER_CODE_R3};
        let star = syscall_star(SELECTOR_KERNEL_CODE, SELECTOR_KERNEL_CODE);
        assert_eq!((star >> 32) as u16, SELECTOR_KERNEL_CODE);
        assert_ne!((star >> 32) as u16, SELECTOR_KERNEL_DATA);
        assert_eq!(((star >> 48) as u16) + 16 | 3, SELECTOR_USER_CODE_R3);
        // FMASK clears TF/IF/DF/AC and nothing else in low bits.
        assert_eq!(FMASK_SYSCALL, 0x0004_0700);
    }
}
