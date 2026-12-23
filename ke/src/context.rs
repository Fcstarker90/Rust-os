//! Kernel thread context + asm context switch (M4).
//!
//! `KernelContext` is host-testable data (layout asserts + initial
//! stack preparation). The switch itself is `#[cfg(target_os =
//! "none")]`-only assembly with the invariants documented at the
//! function — it is `BUILT_UNBOOTED` until the first QEMU run.

use core::sync::atomic::{AtomicU64, Ordering};
use ntabi::{KernelResult, NtStatus};

/// Kernel physical load base (set once at boot by the kernel).
/// Used to normalize identity-form context pointers to kernel VAs
/// before a switch into a process CR3 (where identity phys is
/// unmapped). 0 = not set (normalization is a no-op).
static KERNEL_LOAD_BASE: AtomicU64 = AtomicU64::new(0);
static KERNEL_IMAGE_SPAN: AtomicU64 = AtomicU64::new(0);

pub fn set_kernel_bounds(base: u64, span: u64) {
    KERNEL_LOAD_BASE.store(base, Ordering::Release);
    KERNEL_IMAGE_SPAN.store(span, Ordering::Release);
}

const KERNEL_VADDR_BASE: u64 = 0xFFFF_FFFF_8000_0000;

fn to_kernel_va(runtime: u64) -> u64 {
    let load = KERNEL_LOAD_BASE.load(Ordering::Acquire);
    let span = KERNEL_IMAGE_SPAN.load(Ordering::Acquire);
    // Only convert pointers that lie inside the kernel image:
    // identity stack pointers (UEFI stack) must stay as-is.
    if runtime == 0
        || runtime >= KERNEL_VADDR_BASE
        || load == 0
        || span == 0
        || runtime < load
        || runtime >= load.wrapping_add(span)
    {
        runtime
    } else {
        KERNEL_VADDR_BASE.wrapping_add(runtime.wrapping_sub(load))
    }
}

/// Saved context for a kernel thread switch.
///
/// Only `rsp` + `fp_state` + `cr3` are machine-consumed by the switch
/// asm (callee-saved GPRs ride on the thread's own stack, pushed by
/// the switch stub); the remaining fields mirror the saved-register
/// frame for debug/inspection and future unwinding.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KernelContext {
    /// Stack pointer at switch-out (points at saved r15…rbp + retaddr).
    pub rsp: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rsi: u64,
    pub rdi: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    /// Resume RIP recorded by cooperating callers (diagnostic; the
    /// stack `ret` is authoritative in the asm path).
    pub rip: u64,
    /// Optional 512-byte FXSAVE area (16-byte aligned, owned by the
    /// pinned thread object); null = skip FPU save/restore.
    pub fp_state: *mut u8,
    /// CR3 to load on switch-in; 0 = keep current (kernel thread).
    pub cr3: u64,
    /// IA32_GS_BASE at switch-out (ring-3 threads run with GS_BASE
    /// = 0 after the trampoline's swapgs; kernel threads with the
    /// CpuArea). Restored on switch-in so a thread preempted in
    /// kernel mode never resumes in ring 3 with a kernel GS_BASE
    /// (the next syscall's `mov rsp, gs:0x10` would fault at 0x10).
    pub gs_base: u64,
    /// User RSP last saved into the per-CPU area (`gs:[16]`) by
    /// this thread's syscall entry. The CpuArea slot is shared, so
    /// a cooperative switch from syscall context must stash/restore
    /// it per thread or the resumed thread would `sysretq` onto the
    /// peer's user stack (M2: user threads wait/switch from syscalls).
    pub user_rsp: u64,
    /// Top of this thread's *dedicated* syscall stack (the value
    /// loaded into `gs:[0]` on switch-in). 0 = keep the current
    /// `gs:[0]` (kernel threads share the global SYSCALL_STACK).
    /// User threads get private stacks so a cooperative switch
    /// from syscall context never lets a peer overwrite the saved
    /// syscall frame on a shared stack.
    pub syscall_stack_top: u64,
    /// IA32_FS_BASE at switch-in (TEB VA for ring-3 threads, 0 for
    /// kernel threads). Restoring FS_BASE per thread keeps the
    /// TEB reachable after preemption; the old asm mistakenly
    /// wrote this MSR with the GS base value.
    pub fs_base: u64,
    /// IA32_KERNEL_GS_BASE at switch-in (CpuArea for ring-3
    /// threads, 0 for kernel threads). The syscall stub swaps
    /// GS_BASE with this MSR, so a cooperative switch from
    /// syscall context (which never sysret's) must restore it
    /// or the next syscall's swapgs lands on a stale TEB.
    pub kernel_gs_base: u64,
    /// True when this thread was last saved from *inside* a syscall
    /// (cooperative switch). On switch-in, such a thread resumes
    /// in the syscall stub's exit path, which expects
    /// GS_BASE=CpuArea; a ring-3-saved thread resumes via iretq
    /// and expects GS_BASE=TEB.
    pub in_syscall: bool,
}

impl KernelContext {
    pub const fn empty() -> Self {
        Self {
            rsp: 0,
            rbp: 0,
            rbx: 0,
            rsi: 0,
            rdi: 0,
            r12: 0,
            r13: 0,
            r14: 0,
            r15: 0,
            rip: 0,
            fp_state: core::ptr::null_mut(),
            cr3: 0,
            gs_base: 0,
            user_rsp: 0,
            syscall_stack_top: 0,
            fs_base: 0,
            kernel_gs_base: 0,
            in_syscall: false,
        }
    }

    /// Context whose first switch-in "returns" into `entry(arg)`.
    /// `stack_top` must be the 16-byte-aligned top of a stack slice
    /// prepared by [`prepare_initial_stack`] (rsp already written
    /// into the stack memory by that helper — see its docs).
    pub const fn for_entry(rsp: u64, entry: u64) -> Self {
        let mut ctx = Self::empty();
        ctx.rsp = rsp;
        ctx.rip = entry;
        ctx
    }
}

/// Aspect ratio of the initial stack frame, in qwords:
/// r15,r14,r13,r12,rdi,rsi,rbx,rbp pops (8) + ret-trampoline RIP (1).
pub const INITIAL_FRAME_QWORDS: usize = 9;

/// Prepare a thread's initial stack in a caller-owned slice:
/// writes the switch-in frame so that the first `context_switch`
/// into this stack pops the saved-register image (zeros except
/// `rdi = arg`) and `ret`s into `entry`.
///
/// `stack` is the full stack backing (low address first); the usable
/// top must be 16-byte aligned by the caller (kernel stacks are).
/// Returns the initial RSP value to store in `KernelContext::rsp`.
pub fn prepare_initial_stack(stack: &mut [u8], entry: u64, arg: u64) -> KernelResult<u64> {
    let top = stack.as_ptr() as u64 + stack.len() as u64;
    if top % 16 != 0 || stack.len() < INITIAL_FRAME_QWORDS * 8 + 8 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    // 9 qwords = 72 bytes ≡ 8 (mod 16): align the frame start down so
    // rsp itself is 16-byte aligned; after 8 pops + ret (72 bytes),
    // the entry sees rsp ≡ 8 (mod 16) per the SysV entry convention.
    let rsp = (top - (INITIAL_FRAME_QWORDS as u64) * 8) & !0xF;
    let offset = (rsp - stack.as_ptr() as u64) as usize;
    // Frame ascending from rsp must be: r15,r14,r13,r12,rdi,rsi,rbx,rbp,rip
    let frame: [u64; INITIAL_FRAME_QWORDS] = [0, 0, 0, 0, arg, 0, 0, 0, entry];
    for (i, value) in frame.iter().enumerate() {
        let o = offset + i * 8;
        stack[o..o + 8].copy_from_slice(&value.to_le_bytes());
    }
    Ok(rsp)
}

/// Switch from the current thread (`old`) to `new`.
///
/// # Safety invariants (caller contract)
/// - Both contexts belong to live kernel threads on this CPU; `old`
///   and `new` must not alias the same context, and neither stack may
///   be freed/reused while its context is switchable.
/// - Called with interrupts in a state the caller accepts for the
///   switch duration (the asm does not toggle IF; the M4 IRQ path
///   masks around the timer-driven switch once preemption lands).
/// - Callee-saved registers + RSP are preserved by construction;
///   caller-saved registers (rax,rcx,rdx,rsi… except as noted in the
///   asm) are NOT preserved across the switch — callers must treat
///   this like a function call return, volatile args included.
/// - If `new.fp_state` is non-null it must point at a 512-byte,
///   16-byte-aligned FXSAVE area owned by the target thread (pinned);
///   `old.fp_state` likewise for save. When null, FPU state is simply
///   not switched (kernel threads that use SSE must set it — tracked).
/// - If `new.cr3 != 0` it must be a valid PML4 physical root whose
///   mappings cover both stacks and the return path (M6 processes).
/// - `old`/`new` pointers must remain valid for the call duration.
#[cfg(target_os = "none")]
pub unsafe fn context_switch(old: *mut KernelContext, new: *const KernelContext) {
    // SAFETY: per fn contract; cooperative callers run with IF as
    // they choose — the wrapper restores interrupts on resume.
    unsafe { context_switch_inner(old, new, true, false) }
}

/// IRQ-context variant (S7 minimal preemption): called from a tick
/// hook with IF=0 (interrupt gate). Identical to [`context_switch`]
/// except resume does **not** execute `sti` — re-enabling interrupts
/// mid-dispatch would nest the same IRQ on this stack; the handler's
/// `iretq` restores the interrupted flags instead.
///
/// # Safety invariants
/// - Caller contract of [`context_switch`], plus: called at CPL0 with
///   IF=0 from interrupt context; `old`/`new` stacks are live kernel
///   stacks; no locks held that the target thread needs (the target
///   runs to its own switch-back point before this returns).
#[cfg(target_os = "none")]
pub unsafe fn context_switch_from_irq(old: *mut KernelContext, new: *const KernelContext) {
    // SAFETY: per fn contract above.
    unsafe { context_switch_inner(old, new, false, true) }
}

#[cfg(target_os = "none")]
unsafe fn context_switch_inner(
    old: *mut KernelContext,
    new: *const KernelContext,
    restore_if: bool,
    from_irq: bool,
) {
    // Normalize new.rsp/fp_state to kernel VAs (see to_kernel_va):
    // pointers captured while identity-executing are phys-form and
    // unreadable after the CR3 load below.
    // SAFETY: `new` is a pinned context readable under the *current*
    // CR3 (kernel CR3 for main→user; kernel-half VA form for the
    // terminate switch-back, normalized by the caller in nt::entry).
    unsafe {
        let n = new as *mut KernelContext;
        (*n).rsp = to_kernel_va((*n).rsp);
        if !(*n).fp_state.is_null() {
            (*n).fp_state = to_kernel_va((*n).fp_state as u64) as *mut u8;
        }
        // The outgoing thread is in syscall context exactly when
        // this is a cooperative switch (IRQ switches come from
        // ring 3). Record it so the asm restores the right
        // GS_BASE/KERNEL_GS_BASE pair on switch-in.
        (*old).in_syscall = !from_irq;
    }
    // SAFETY: per fn contract. The asm core is a naked function
    // (below): a Rust prologue here would desync the ret-slot stack
    // contract (boot triage finding — ret popped a local instead of
    // the caller's return address).
    // Interrupts are masked across the switch: a timer IRQ landing
    // between the CR3 load and the stack load would push its frame
    // onto the wrong address space's stack (observed triple fault).
    // SAFETY: cli/sti are ring-0; sti here is reached only when this
    // thread is resumed (the switch-away path never returns here).
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));
        context_switch_asm(old, new, from_irq as u64);
        // Reload kernel data segments BEFORE sti: after an excursion
        // to ring 3 the SS/DS/ES registers still hold user selectors
        // (the asm core only saves GPRs), and a timer IRQ's iretq back
        // to CPL0 with a DPL3 SS descriptor #GPs (boot triage finding).
        core::arch::asm!(
            "mov ax, {data_sel}",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            data_sel = const hal::tables::SELECTOR_KERNEL_DATA as u16,
            options(nomem, nostack, preserves_flags),
        );
        // `sti` only on the cooperative path: from IRQ context IF
        // must stay 0 until the handler's iretq (no nested IRQ on
        // this stack mid-dispatch). Reached only on resume — the
        // switch-away path never returns here.
        if restore_if {
            core::arch::asm!("sti", options(nomem, nostack, preserves_flags));
        }
    }
}

/// Naked asm core of `context_switch` (see its contract). SysV args:
/// rdi=old, rsi=new. Sequence: push callee-saved, fxsave old, store
/// rsp, cache new rsp/fp/cr3, load CR3, load rsp, fxrstor, pop in
/// reverse, `ret` into the saved continuation/entry. Field offsets:
/// rsp@0, fp_state@80, cr3@88, gs_base@96, user_rsp@104,
/// syscall_stack_top@112 (asserted below).
///
/// SAFETY: the whole body is the `naked_asm!` sequence (no Rust
/// prologue/epilogue by design — a prologue would desync the
/// ret-slot stack contract). Callers must uphold the
/// `context_switch` contract: both contexts pinned and live,
/// fp_state areas 512-byte 16-byte-aligned when non-null, and
/// new.cr3 a valid PML4 covering both stacks.
#[cfg(target_os = "none")]
#[unsafe(naked)]
pub extern "C" fn context_switch_asm(
    old: *mut KernelContext,
    new: *const KernelContext,
    from_irq: u64,
) {
    core::arch::naked_asm!(
        "push rbp",
        "push rbx",
        "push rsi",
        "push rdi",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov r11, rdx",
        "mov rax, [rdi + 80]",
        "test rax, rax",
        "jz 2f",
        "fxsave [rax]",
        "2:",
        // Stash this thread's saved user RSP (CpuArea+16) into old@104
        // before the CR3 load (via old.kernel_gs_base so we never
        // dereference GS_BASE=0 on kernel or int 0x2E contexts).
        "test r11, r11",
        "jnz 6f",
        "mov rcx, [rdi + 128]",
        "test rcx, rcx",
        "jz 6f",
        "mov rax, [rcx + 16]",
        "mov [rdi + 104], rax",
        "6:",
        "mov [rdi], rsp",
        // Cache new rsp + fp_state BEFORE the CR3 load: after the
        // switch, `new` may be an identity-form pointer that is
        // unmapped in the target address space (boot triage bug).
        "mov rax, [rsi + 88]",
        "mov rcx, [rsi]",
        "mov rdx, [rsi + 80]",
        "test rax, rax",
        "jz 3f",
        "mov cr3, rax",
        "3:",
        "mov rsp, rcx",
        "test rdx, rdx",
        "jz 4f",
        "fxrstor [rdx]",
        "4:",
        // Restore FS_BASE (new@120, TEB for user threads).
        // wrmsr consumes EDX:EAX, so split RAX explicitly (a
        // 32-bit shr by 32 would be a no-op).
        "mov rax, [rsi + 120]",
        "mov rdx, rax",
        "shr rdx, 32",
        "mov ecx, 0xC0000100",
        "wrmsr",
        // Restore GS_BASE / KERNEL_GS_BASE by the NEW thread's
        // saved state (new@136 in_syscall) when new is a user thread
        // (new.kernel_gs_base != 0). Kernel threads (kernel_gs_base==0)
        // keep the active kernel GS_BASE untouched.
        "cmp qword ptr [rsi + 128], 0",
        "je 9f",
        "cmp byte ptr [rsi + 136], 0",
        "je 8f",
        "mov rax, [rsi + 128]",
        "mov rdx, rax",
        "shr rdx, 32",
        "mov ecx, 0xC0000101",
        "wrmsr",
        "mov rax, [rsi + 96]",
        "mov rdx, rax",
        "shr rdx, 32",
        "mov ecx, 0xC0000102",
        "wrmsr",
        "jmp 9f",
        "8:",
        "mov rax, [rsi + 96]",
        "mov rdx, rax",
        "shr rdx, 32",
        "mov ecx, 0xC0000101",
        "wrmsr",
        "mov rax, [rsi + 128]",
        "mov rdx, rax",
        "shr rdx, 32",
        "mov ecx, 0xC0000102",
        "wrmsr",
        "9:",
        // Restore this thread's user RSP (CpuArea+16) and dedicated
        // syscall-stack top (CpuArea+0) directly via new.kernel_gs_base
        // (CpuArea VA for user threads; 0 for kernel threads). Using
        // the CpuArea pointer directly instead of `gs:` works even when
        // new.in_syscall == 0 (where GS_BASE was just loaded with the
        // user TEB, not CpuArea).
        "mov rcx, [rsi + 128]",
        "test rcx, rcx",
        "jz 5f",
        "mov rax, [rsi + 104]",
        "test rax, rax",
        "jz 7f",
        "mov [rcx + 16], rax",
        "7:",
        "mov rax, [rsi + 112]",
        "test rax, rax",
        "jz 5f",
        "mov [rcx + 0], rax",
        "5:",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rdi",
        "pop rsi",
        "pop rbx",
        "pop rbp",
        "ret",
    );
}

const _: () = assert!(core::mem::size_of::<KernelContext>() == 144);
const _: () = assert!(core::mem::offset_of!(KernelContext, rsp) == 0);
const _: () = assert!(core::mem::offset_of!(KernelContext, fp_state) == 80);
const _: () = assert!(core::mem::offset_of!(KernelContext, cr3) == 88);
const _: () = assert!(core::mem::offset_of!(KernelContext, gs_base) == 96);
const _: () = assert!(core::mem::offset_of!(KernelContext, user_rsp) == 104);
const _: () = assert!(core::mem::offset_of!(KernelContext, syscall_stack_top) == 112);
const _: () = assert!(core::mem::offset_of!(KernelContext, fs_base) == 120);
const _: () = assert!(core::mem::offset_of!(KernelContext, kernel_gs_base) == 128);
const _: () = assert!(core::mem::offset_of!(KernelContext, in_syscall) == 136);

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(16))]
    struct AlignedStack([u8; 4096]);

    #[test]
    fn initial_stack_frame_layout() {
        let mut aligned = AlignedStack([0u8; 4096]);
        let stack = &mut aligned.0;
        let base = stack.as_ptr() as u64;
        // Align the slice top to 16 bytes for the helper contract.
        let rsp = prepare_initial_stack(&mut *stack, 0xDEAD_0000, 0x1234).unwrap();
        assert_eq!(rsp % 16, 0);
        assert_eq!(rsp, base + 4096 - 80); // 72-byte frame + alignment slack
        let read_qword = |addr: u64| -> u64 {
            let off = (addr - base) as usize;
            u64::from_le_bytes(stack[off..off + 8].try_into().unwrap())
        };
        // r15..r12 zero, rdi=arg, rsi/rbx/rbp zero, RIP=entry on top.
        assert_eq!(read_qword(rsp), 0);
        assert_eq!(read_qword(rsp + 32), 0x1234); // rdi slot (5th qword)
        assert_eq!(read_qword(rsp + 64), 0xDEAD_0000); // ret target
    }

    #[test]
    fn initial_stack_rejects_bad_inputs() {
        let mut tiny = [0u8; 64];
        assert!(prepare_initial_stack(&mut tiny, 0x1000, 0).is_err());
    }

    #[test]
    fn context_for_entry_fields() {
        let ctx = KernelContext::for_entry(0x2000, 0xFFFF_8000_1000);
        assert_eq!(ctx.rsp, 0x2000);
        assert_eq!(ctx.rip, 0xFFFF_8000_1000);
        assert_eq!(ctx.cr3, 0);
        assert!(ctx.fp_state.is_null());
    }
}
