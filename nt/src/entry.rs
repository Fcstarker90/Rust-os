//! Syscall entry stub + per-CPU area (target-only, M6).
//!
//! Transition contract (SDM §5.8 + our ntdll stub):
//! - User: `rax`=number, `r10/rdi` arg1 (ntdll moves rcx→r10), stack
//!   args 5..8 at user `[rsp+32..]` (win64 shadow space), `syscall`.
//! - CPU clears IF/DF/TF/AC (FMASK), loads CS/SS from STAR, RCX=user
//!   RIP, R11=user RFLAGS, **RSP unchanged (still user stack)**.
//! - Stub: `swapgs`, stash user RSP in the per-CPU area, switch to
//!   the kernel stack (16-aligned), save RCX/R11, materialize a
//!   `SysRequest` on the kernel stack, call `nt_dispatch_entry`.
//! - Return: status in `rax`, restore RCX/R11, restore user RSP,
//!   `swapgs`, `sysretq` (RCX/R11 canonicality is the caller's
//!   responsibility — the user RIP came from the CPU-saved RCX of a
//!   canonical user instruction pointer by construction).
//!
//! User GS base is 0 in M6 (no TLS yet — M7); `swapgs` therefore
//! toggles between our kernel CpuArea and 0. Tracked in STATE.md S9.

use crate::ssdt::{dispatch, SysRequest, SysServices, SYSCALLS};
use ke::context::{context_switch, KernelContext};
use ntabi::NtStatus;

/// Per-CPU syscall area (GS base while in kernel mode).
#[repr(C)]
pub struct CpuArea {
    /// Kernel stack top (16-byte aligned value; stub switches here).
    pub kernel_stack_top: u64,
    /// Kernel physical load base (for identity→VA normalization).
    pub kernel_load_base: u64,
    /// Saved user RSP during a syscall (offset 16 — asm hardcodes it).
    pub user_rsp: u64,
    /// Services fat-pointer data word.
    pub services_data: usize,
    /// Services fat-pointer vtable word.
    pub services_vtable: usize,
    /// Kernel image span (normalization bounds check; appended so
    /// user_rsp stays at offset 16).
    pub kernel_image_span: u64,
}

const _: () = assert!(core::mem::offset_of!(CpuArea, user_rsp) == 16);

/// Context abandoned by a terminating syscall (its stack frame is
/// discarded — M7.1 transitional teardown, STATE.md S10).
static mut ABANDONED_CTX: KernelContext = KernelContext::empty();
/// Resume target for successful `NtTerminateProcess` (kernel-published
/// before the user thread is first switched to; 0 = sysret normally).
static mut TERMINATE_RESUME_CTX: usize = 0;

/// Publish the kernel context a successful `NtTerminateProcess`
/// switches back to (instead of `sysretq`-ing into a dead process).
///
/// # Safety invariants
/// `ctx` must point at a pinned `KernelContext` whose stack is live
/// and resumable (the waiting kernel thread). Single-CPU boot
/// publication before the user thread runs.
pub unsafe fn set_terminate_resume(ctx: *mut KernelContext) {
    // SAFETY: per fn contract.
    unsafe {
        *core::ptr::addr_of_mut!(TERMINATE_RESUME_CTX) = ctx as usize;
    }
}

/// VA of the per-CPU area (IA32_GS_BASE in kernel mode). Used to
/// seed ring-3 thread contexts' gs_base so the switch core
/// restores the kernel GS base on first trampoline entry.
pub fn cpu_area_va() -> u64 {
    core::ptr::addr_of!(CPU_AREA) as u64
}

static mut CPU_AREA: CpuArea = CpuArea {
    kernel_stack_top: 0,
    kernel_load_base: 0,
    kernel_image_span: 0,
    user_rsp: 0,
    services_data: 0,
    services_vtable: 0,
};

/// Kernel link base (must match kernel/link.ld).
const KERNEL_VADDR_BASE: u64 = 0xFFFF_FFFF_8000_0000;

/// Record kernel load base + span (for VA normalization bounds).
pub fn set_kernel_bounds(load_base: u64, span: u64) {
    // SAFETY: single-CPU boot publication before entry install.
    unsafe {
        let area = &mut *core::ptr::addr_of_mut!(CPU_AREA);
        area.kernel_load_base = load_base;
        area.kernel_image_span = span;
    }
}

/// Normalize a kernel pointer that may be in identity (pre-CR3
/// runtime) form to its higher-half VA form, using the recorded
/// load base. Already-VA pointers pass through.
fn to_kernel_va(runtime: u64) -> u64 {
    if runtime >= KERNEL_VADDR_BASE {
        return runtime;
    }
    let (load_base, span) = unsafe {
        let area = &*core::ptr::addr_of!(CPU_AREA);
        (area.kernel_load_base, area.kernel_image_span)
    };
    if load_base == 0 || span == 0 || runtime < load_base || runtime >= load_base.wrapping_add(span)
    {
        return runtime;
    }
    KERNEL_VADDR_BASE.wrapping_add(runtime.wrapping_sub(load_base))
}

core::arch::global_asm!(
    ".global nt_syscall_entry",
    "nt_syscall_entry:",
    // Save user RIP (rcx) and RFLAGS (r11) on the kernel stack.
    // Ring-3 threads always run with GS_BASE=TEB and the kernel with
    // GS_BASE=CpuArea, so swapgs unconditionally (exchanges with
    // KERNEL_GS_BASE, set to CpuArea by the trampoline's seed /
    // init_syscall_entry). Pushing both rcx and r11 preserves callee-
    // saved rbx AND keeps rsp 16-byte aligned before `call`.
    "swapgs",
    "mov gs:[16], rsp",
    "mov rsp, gs:[0]",
    "push rcx",
    "push r11",
    // Preserve Win64 callee-saved rdi/rsi across the SysV Rust call!
    "push rdi",
    "push rsi",
    "sub rsp, 80",
    // SysRequest at [rsp]: number@0, args@8..72 (8 pad bytes at +72).
    "mov [rsp + 0], rax",
    "mov [rsp + 8], r10",
    "mov [rsp + 16], rdx",
    "mov [rsp + 24], r8",
    "mov [rsp + 32], r9",
    "mov rax, gs:[16]",
    "mov rcx, [rax + 32]",
    "mov [rsp + 40], rcx",
    "mov rcx, [rax + 40]",
    "mov [rsp + 48], rcx",
    "mov rcx, [rax + 48]",
    "mov [rsp + 56], rcx",
    "mov rcx, [rax + 56]",
    "mov [rsp + 64], rcx",
    "mov rdi, rsp",
    "call nt_dispatch_entry",
    "add rsp, 80",
    "pop rsi",
    "pop rdi",
    "pop r11",
    "pop rcx",
    "mov rsp, gs:[16]",
    // Swap back unconditionally (mirror of entry).
    "swapgs",
    "sysretq",
);

extern "C" {
    fn nt_syscall_entry();
    fn wow64_int2e_entry();
}

/// WoW64-spike `int 0x2E` gate entry (compatibility-mode caller).
///
/// Frame layout (measured on QEMU TCG, 2026-12-15): the CPU
/// delivers to the 64-bit gate segment pushing five
/// zero-extended qwords `[EIP, CS, EFLAGS, ESP, SS]` on the
/// TSS RSP0 kernel stack — exactly an `iretq` frame. The stub
/// pushes all GPRs (rax on top), calls
/// [`wow64_int2e_dispatch`], stores the returned status into
/// the saved-RAX slot, pops everything, and `iretq`s straight
/// off the CPU frame back into compatibility mode.
core::arch::global_asm!(
    ".global wow64_int2e_entry",
    "wow64_int2e_entry:",
    "push r15",
    "push r14",
    "push r13",
    "push r12",
    "push r11",
    "push r10",
    "push r9",
    "push r8",
    "push rdi",
    "push rsi",
    "push rbp",
    "push rbx",
    "push rdx",
    "push rcx",
    "push rax",
    "mov rbp, rsp",
    "mov rdi, rsp",
    "and rsp, -16",
    "call wow64_int2e_dispatch",
    "mov [rbp], rax",
    "mov rsp, rbp",
    // Restore flat ring-3 DS/ES (0x13 = SELECTOR_USER_DATA_R3) before iretq:
    // context_switch into a fresh compat thread loads SELECTOR_KERNEL_DATA
    // (0x20, DPL=0) into DS/ES, and iretq only restores CS/SS — leaving DS
    // invalid/zeroed on the very next compat-mode memory load (#GP(0)).
    // Do NOT touch FS here so IA32_FS_BASE (TEB) stays intact.
    "mov eax, 0x13",
    "mov ds, ax",
    "mov es, ax",
    "pop rax",
    "pop rcx",
    "pop rdx",
    "pop rbx",
    "pop rbp",
    "pop rsi",
    "pop rdi",
    "pop r8",
    "pop r9",
    "pop r10",
    "pop r11",
    "pop r12",
    "pop r13",
    "pop r14",
    "pop r15",
    "iretq",
);

/// Shared access to the published syscall services fat pointer.
///
/// # Safety invariants
/// Services were published by `init_syscall_entry` before STAR
/// was programmed (single init, pinned statics); callers run on
/// a kernel stack with the process CR3 active.
unsafe fn entry_services() -> *mut dyn SysServices {
    #[repr(C)]
    struct FatPtr {
        data: *mut core::ffi::c_void,
        vtable: *const core::ffi::c_void,
    }
    // SAFETY: per fn contract.
    unsafe {
        let area = &*core::ptr::addr_of!(CPU_AREA);
        let fat = FatPtr {
            data: area.services_data as *mut core::ffi::c_void,
            vtable: area.services_vtable as *const core::ffi::c_void,
        };
        core::mem::transmute::<FatPtr, *mut dyn SysServices>(fat)
    }
}

/// WoW64 dispatch for `int 0x2E` from compatibility mode.
///
/// Spike register convention (32-bit caller): EAX=SSDT number,
/// EBX/ECX/EDX/ESI/EDI/EBP = args 1..6, stack args 7..8 at
/// `[ESP]`, `[ESP+4]` (ESP from the CPU frame). All values are
/// zero-extended u32s, except arg1 of NtTerminateProcess (num 4)
/// which is sign-extended so `(HANDLE)-1` survives from EBX.
/// Stack args are probe-copied once (TOCTOU-safe, like the
/// 64-bit stub's materialization). Dispatch itself is the
/// shared [`nt_dispatch_entry`] (incl. terminate switch-back).
///
/// # Safety invariants
/// Caller is the asm stub above: `saved` points at 15 saved
/// GPRs (rax first) followed by the 5-qword CPU frame on a
/// valid kernel stack; user memory is probed before any read.
/// Compat-launch syscall budget: `u64::MAX` = unlimited (all boot
/// smoke launches). A bounded launch (GTA III bring-up) decrements
/// once per int 0x2E; exhaustion synthesizes NtTerminateProcess so
/// the launch always returns to the waiting kernel context instead
/// of spinning forever in a compat message loop (cooperative compat
/// threads cannot be preempted yet). Set/restored by the launcher.
static COMPAT_BUDGET: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(u64::MAX);

/// Arm/disarm the compat syscall budget (see [`COMPAT_BUDGET`]).
pub fn set_compat_budget(remaining: u64) {
    COMPAT_BUDGET.store(remaining, core::sync::atomic::Ordering::Relaxed);
}

/// Remaining compat syscall budget (`u64::MAX` = unlimited).
pub fn compat_budget_remaining() -> u64 {
    COMPAT_BUDGET.load(core::sync::atomic::Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn wow64_int2e_dispatch(saved: *const u64) -> u32 {
    // SAFETY: per caller contract.
    unsafe {
        // Budget gate (checked before probing/dispatch): on
        // exhaustion, synthesize NtTerminateProcess through the
        // shared dispatch so the terminate switch-back fires
        // exactly like a compat ExitProcess.
        let left = COMPAT_BUDGET.load(core::sync::atomic::Ordering::Relaxed);
        if left == 0 {
            let kill = SysRequest::new(
                crate::ssdt::number::TERMINATE_PROCESS,
                [u64::MAX, 0xDEAD_B0, 0, 0, 0, 0, 0, 0],
            );
            return nt_dispatch_entry(&kill);
        }
        if left != u64::MAX {
            COMPAT_BUDGET.store(left - 1, core::sync::atomic::Ordering::Relaxed);
        }
        let g = |i: usize| *saved.add(i);
        let (rax, rcx, rdx, rbx, rbp, rsi, rdi) = (g(0), g(1), g(2), g(3), g(4), g(5), g(6));
        let frame = saved.add(15);
        let user_esp = *frame.add(3);
        let services = entry_services();
        let (a7, a8) = match (
            crate::probe::read_user_value::<dyn crate::probe::UserMemory, u32>(
                &mut *(*services).user_mem(),
                user_esp,
            ),
            crate::probe::read_user_value::<dyn crate::probe::UserMemory, u32>(
                &mut *(*services).user_mem(),
                user_esp.wrapping_add(4),
            ),
        ) {
            (Ok(v7), Ok(v8)) => (v7 as u64, v8 as u64),
            _ => return NtStatus::ACCESS_VIOLATION.to_u32(),
        };
        let request = wow64_marshal([rax, rcx, rdx, rbx, rbp, rsi, rdi], a7, a8);
        nt_dispatch_entry(&request)
    }
}

/// Pure WoW64 register-convention marshalling: saved GPRs
/// `[rax, rcx, rdx, rbx, rbp, rsi, rdi]` + probe-copied stack
/// args `a7`/`a8` → `SysRequest`. All register args are
/// zero-extended u32s except NtTerminateProcess arg1
/// (sign-extended so `(HANDLE)-1` survives from EBX).
pub fn wow64_marshal(regs: [u64; 7], a7: u64, a8: u64) -> SysRequest {
    let number = regs[0] & 0xFFFF_FFFF;
    let arg1 = if number == crate::ssdt::number::TERMINATE_PROCESS {
        (regs[3] as u32 as i32 as i64) as u64
    } else {
        regs[3] & 0xFFFF_FFFF
    };
    let mut request = SysRequest::new(
        number,
        [
            arg1,
            regs[1] & 0xFFFF_FFFF,
            regs[2] & 0xFFFF_FFFF,
            regs[5] & 0xFFFF_FFFF,
            regs[6] & 0xFFFF_FFFF,
            regs[4] & 0xFFFF_FFFF,
            a7,
            a8,
        ],
    );
    request.wow64 = true;
    request
}

/// Install the WoW64-spike int-0x2E gate (DPL3 interrupt gate).
/// Called by the kernel at boot after `init_cpu_tables`.
///
/// # Safety invariants
/// Boot-time single install; handler is the static asm stub
/// above (never freed).
pub fn init_wow64_gate() {
    let entry = wow64_int2e_entry as *const core::ffi::c_void as u64;
    hal::cpu::install_user_gate(0x2E, entry);
}

/// Rust dispatch entry called by the asm stub with a kernel-stack
/// `SysRequest`. Returns the NTSTATUS (in rax for `sysretq` path).
///
/// # Safety invariants (caller = asm stub above)
/// `request` points at a fully materialized SysRequest on the
/// current (kernel) stack; services were published by
/// `init_syscall_entry` before STAR was programmed.
#[no_mangle]
pub extern "C" fn nt_dispatch_entry(request: *const SysRequest) -> u32 {
    // SAFETY: services fat pointer published at init_syscall_entry
    // (single init, before LSTAR programming); request validity per
    // caller contract above. This runs single-CPU, interrupts masked
    // by FMASK on entry.
    unsafe {
        let area = &*core::ptr::addr_of!(CPU_AREA);
        #[repr(C)]
        struct FatPtr {
            data: *mut core::ffi::c_void,
            vtable: *const core::ffi::c_void,
        }
        let fat = FatPtr {
            data: area.services_data as *mut core::ffi::c_void,
            vtable: area.services_vtable as *const core::ffi::c_void,
        };
        let services: *mut dyn SysServices =
            core::mem::transmute::<FatPtr, *mut dyn SysServices>(fat);
        let request_ref = &*request;
        if request_ref.number == 45 {
            // Debug trace (M1 set_event): COM1 port writes.
            core::arch::asm!(
                "out dx, al", in("dx") 0x3F8u16, in("al") b'5' as u8,
                options(nostack)
            );
        }
        let status = dispatch(&SYSCALLS, request_ref, &mut *services);
        // Transitional teardown (S10): a successful NtTerminateProcess
        // never returns to ring 3 — switch back to the waiting kernel
        // context, abandoning this syscall stack frame. M2: the same
        // rule for NtTerminateThread (SSDT 48) — the thread's service
        // has already terminated its scheduler slot and published the
        // next runnable peer (or the harness) as the resume target.
        let is_self_terminate = (request_ref.number == crate::ssdt::number::TERMINATE_PROCESS
            && (request_ref.arg(0) == u64::MAX || request_ref.arg(0) == 0xFFFF_FFFF))
            || request_ref.number == crate::ssdt::number::TERMINATE_THREAD;
        if is_self_terminate && status.is_success() {
            let target_raw = *core::ptr::addr_of!(TERMINATE_RESUME_CTX);
            if target_raw != 0 {
                let target = to_kernel_va(target_raw as u64) as *mut KernelContext;
                let abandoned =
                    to_kernel_va(core::ptr::addr_of!(ABANDONED_CTX) as u64) as *mut KernelContext;
                context_switch(abandoned, target);
                // Unreachable in M7.1 flow (target never switches back
                // here); fall through to a normal sysret if it ever did.
            }
        }
        status.to_u32()
    }
}

/// Install the syscall entry: publish services, set GS bases, program
/// STAR/LSTAR/FMASK. Call once at boot before any `syscall` can run.
///
/// # Safety invariants (function is safe; effects are CPU-global)
/// - `kernel_stack_top` must be the 16-byte-aligned top of a dedicated
///   kernel syscall stack that outlives the kernel (never freed).
/// - `services` must be a `'static mut` services object whose
///   vtable/data words stay valid forever (kernel statics qualify).
/// - Called once, single-CPU, before user mode exists.
pub fn init_syscall_entry(kernel_stack_top: u64, services: &'static mut dyn SysServices) {
    // SAFETY: per fn contract (single init, pinned statics).
    unsafe {
        let area = &mut *core::ptr::addr_of_mut!(CPU_AREA);
        area.kernel_stack_top = kernel_stack_top & !0xF;
        #[repr(C)]
        struct FatPtr {
            data: *mut core::ffi::c_void,
            vtable: *const core::ffi::c_void,
        }
        let fat = core::mem::transmute::<*mut dyn SysServices, FatPtr>(services);
        area.services_data = fat.data as usize;
        area.services_vtable = fat.vtable as usize;

        let entry = nt_syscall_entry as *const core::ffi::c_void as u64;
        hal::msr::setup_syscall_msrs(entry);
        hal::msr::wrmsr(
            hal::msr::msr_index::IA32_GS_BASE,
            core::ptr::addr_of!(CPU_AREA) as u64,
        );
        hal::msr::wrmsr(hal::msr::msr_index::IA32_KERNEL_GS_BASE, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wow64_marshal_maps_registers_and_sign_extends_terminate() {
        // NtWriteFile shape: rax=1, rbx=handle(4), rcx=0, rdx=0,
        // rsi=0, rdi=iosb, rbp=buf, stack len/byteoff.
        let req = wow64_marshal(
            [1, 0xAAAA_AAAA, 0xBBBB_BBBB, 4, 0x402010, 0, 0x402000],
            17,
            0,
        );
        assert_eq!(req.number, 1);
        assert_eq!(
            req.args,
            [4, 0xAAAA_AAAA, 0xBBBB_BBBB, 0, 0x402000, 0x402010, 17, 0]
        );
        // NtTerminateProcess: EBX=0xFFFFFFFF sign-extends to (HANDLE)-1.
        let req = wow64_marshal([4, 0xC0DE, 0, 0xFFFF_FFFF, 0, 0, 0], 0, 0);
        assert_eq!(req.number, 4);
        assert_eq!(req.args[0], u64::MAX);
        assert_eq!(req.args[1], 0xC0DE);
        // Other numbers zero-extend (no sign extension).
        let req = wow64_marshal([2, 0, 0, 0xFFFF_FFFF, 0, 0, 0], 0, 0);
        assert_eq!(req.args[0], 0xFFFF_FFFF);
        // Garbage in upper halves of number is masked.
        let req = wow64_marshal([0xDEAD_0000_0000_0001, 0, 0, 0, 0, 0, 0], 0, 0);
        assert_eq!(req.number, 1);
    }
}
