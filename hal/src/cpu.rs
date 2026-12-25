//! CPU table installation + exception dispatch on target
//! (`target_os = "none"` only, M2/M3).
//!
//! GDT/TSS/IDT construction and privileged loads (`lgdt`/`lidt`/`ltr`)
//! live here; descriptor *encoding* is in `tables.rs` (host-tested).
//!
//! Exceptions (M3): vectors 0–31 have individual asm stubs that push
//! the vector number and enter a common dispatcher. Vectors whose
//! error code the CPU pushes (8, 10–14, 17–19, 21, 29, 30) are decoded
//! by offset. The Rust dispatcher routes #PF through
//! `mm::fault::decode/decide` with CR2 read here; every M3 path ends
//! in BugCheck with context (demand paging arrives in M6 — see
//! `mm/src/fault.rs`). IRQ vectors 32–255 point at the common stub
//! until the M4 IRQ subsystem installs real gates (no IRQ source is
//! unmasked before then, and `sti` is never executed in M3).

use crate::tables::*;
use crate::{bugcheck, serial};

/// GDT slots: null, kernel code, kernel data, user code, user data,
/// TSS low, TSS high.
const GDT_ENTRIES: usize = 8;
/// Full 256-entry IDT (exceptions + reserved + IRQs).
const IDT_ENTRIES: usize = 256;

static mut GDT: [u64; GDT_ENTRIES] = [0; GDT_ENTRIES];
static mut TSS: TaskStateSegment = TaskStateSegment::new(0);
static mut IDT: [IdtEntry; IDT_ENTRIES] = [IdtEntry::ZERO; IDT_ENTRIES];

extern "C" {
    /// Per-vector handler addresses emitted by the asm table below.
    static nt_exception_handlers: [u64; 32];
    /// Common dispatcher entry (reserved-vector placeholder gates).
    fn nt_common_dispatch();
    /// IRQ stub addresses for vectors 32..=47 (asm table below).
    static nt_irq_handlers: [u64; 16];
}

core::arch::global_asm!(
    // Common dispatcher: 15 GPR pushes (120 bytes), then frame ptr in
    // rdi, vector qword (pushed by per-vector stub) in rsi.
    // Stack at handler entry (ascending): regs[15], vector, [error], RIP, CS, RFLAGS, RSP, SS.
    ".global nt_common_dispatch",
    "nt_common_dispatch:",
    "push rax",
    "push rcx",
    "push rdx",
    "push rbx",
    "push rbp",
    "push rsi",
    "push rdi",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "mov rsi, [rsp + 120]",
    "cld",
    "call nt_exception_dispatch_rust",
    // Demand-paging (M1): a handled #PF returns 1 in rax; restore
    // the 15 GPRs, skip the vector qword (and the error-code qword
    // when one was pushed), then iretq back to the faulting
    // instruction. Unhandled exceptions fall through to the
    // hlt loop as before.
    "test al, al",
    "jz 1f",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rbp",
    "pop rbx",
    "pop rdx",
    "pop rcx",
    "pop rax",
    "add rsp, 8",
    "cmp qword ptr [rip + nt_exc_error_pushed], 1",
    "jne 2f",
    "add rsp, 8",
    "2:",
    "iretq",
    "1:",
    "hlt",
    "jmp nt_common_dispatch",
    // Per-vector stubs 0..=31 (explicit: LLVM IAS rejects .irp here).
    ".global nt_vec_0",
    "nt_vec_0:",
    "push 0",
    "jmp nt_common_dispatch",
    ".global nt_vec_1",
    "nt_vec_1:",
    "push 1",
    "jmp nt_common_dispatch",
    ".global nt_vec_2",
    "nt_vec_2:",
    "push 2",
    "jmp nt_common_dispatch",
    ".global nt_vec_3",
    "nt_vec_3:",
    "push 3",
    "jmp nt_common_dispatch",
    ".global nt_vec_4",
    "nt_vec_4:",
    "push 4",
    "jmp nt_common_dispatch",
    ".global nt_vec_5",
    "nt_vec_5:",
    "push 5",
    "jmp nt_common_dispatch",
    ".global nt_vec_6",
    "nt_vec_6:",
    "push 6",
    "jmp nt_common_dispatch",
    ".global nt_vec_7",
    "nt_vec_7:",
    "push 7",
    "jmp nt_common_dispatch",
    ".global nt_vec_8",
    "nt_vec_8:",
    "push 8",
    "jmp nt_common_dispatch",
    ".global nt_vec_9",
    "nt_vec_9:",
    "push 9",
    "jmp nt_common_dispatch",
    ".global nt_vec_10",
    "nt_vec_10:",
    "push 10",
    "jmp nt_common_dispatch",
    ".global nt_vec_11",
    "nt_vec_11:",
    "push 11",
    "jmp nt_common_dispatch",
    ".global nt_vec_12",
    "nt_vec_12:",
    "push 12",
    "jmp nt_common_dispatch",
    ".global nt_vec_13",
    "nt_vec_13:",
    "push 13",
    "jmp nt_common_dispatch",
    ".global nt_vec_14",
    "nt_vec_14:",
    "push 14",
    "jmp nt_common_dispatch",
    ".global nt_vec_15",
    "nt_vec_15:",
    "push 15",
    "jmp nt_common_dispatch",
    ".global nt_vec_16",
    "nt_vec_16:",
    "push 16",
    "jmp nt_common_dispatch",
    ".global nt_vec_17",
    "nt_vec_17:",
    "push 17",
    "jmp nt_common_dispatch",
    ".global nt_vec_18",
    "nt_vec_18:",
    "push 18",
    "jmp nt_common_dispatch",
    ".global nt_vec_19",
    "nt_vec_19:",
    "push 19",
    "jmp nt_common_dispatch",
    ".global nt_vec_20",
    "nt_vec_20:",
    "push 20",
    "jmp nt_common_dispatch",
    ".global nt_vec_21",
    "nt_vec_21:",
    "push 21",
    "jmp nt_common_dispatch",
    ".global nt_vec_22",
    "nt_vec_22:",
    "push 22",
    "jmp nt_common_dispatch",
    ".global nt_vec_23",
    "nt_vec_23:",
    "push 23",
    "jmp nt_common_dispatch",
    ".global nt_vec_24",
    "nt_vec_24:",
    "push 24",
    "jmp nt_common_dispatch",
    ".global nt_vec_25",
    "nt_vec_25:",
    "push 25",
    "jmp nt_common_dispatch",
    ".global nt_vec_26",
    "nt_vec_26:",
    "push 26",
    "jmp nt_common_dispatch",
    ".global nt_vec_27",
    "nt_vec_27:",
    "push 27",
    "jmp nt_common_dispatch",
    ".global nt_vec_28",
    "nt_vec_28:",
    "push 28",
    "jmp nt_common_dispatch",
    ".global nt_vec_29",
    "nt_vec_29:",
    "push 29",
    "jmp nt_common_dispatch",
    ".global nt_vec_30",
    "nt_vec_30:",
    "push 30",
    "jmp nt_common_dispatch",
    ".global nt_vec_31",
    "nt_vec_31:",
    "push 31",
    "jmp nt_common_dispatch",
    // Handler address table (consumed by init_cpu_tables).
    ".section .rodata",
    ".global nt_exception_handlers",
    "nt_exception_handlers:",
    ".quad nt_vec_0",
    ".quad nt_vec_1",
    ".quad nt_vec_2",
    ".quad nt_vec_3",
    ".quad nt_vec_4",
    ".quad nt_vec_5",
    ".quad nt_vec_6",
    ".quad nt_vec_7",
    ".quad nt_vec_8",
    ".quad nt_vec_9",
    ".quad nt_vec_10",
    ".quad nt_vec_11",
    ".quad nt_vec_12",
    ".quad nt_vec_13",
    ".quad nt_vec_14",
    ".quad nt_vec_15",
    ".quad nt_vec_16",
    ".quad nt_vec_17",
    ".quad nt_vec_18",
    ".quad nt_vec_19",
    ".quad nt_vec_20",
    ".quad nt_vec_21",
    ".quad nt_vec_22",
    ".quad nt_vec_23",
    ".quad nt_vec_24",
    ".quad nt_vec_25",
    ".quad nt_vec_26",
    ".quad nt_vec_27",
    ".quad nt_vec_28",
    ".quad nt_vec_29",
    ".quad nt_vec_30",
    ".quad nt_vec_31",
    ".previous",
);

core::arch::global_asm!(
    // IRQ dispatcher: same push layout as exceptions (15 GPRs + pushed
    // vector imm), but returns via iretq after the Rust handler.
    // Interrupt gates clear IF on entry (gate type 0xE in the IDT).
    ".global nt_irq_common_dispatch",
    "nt_irq_common_dispatch:",
    "push rax",
    "push rcx",
    "push rdx",
    "push rbx",
    "push rbp",
    "push rsi",
    "push rdi",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "mov rdi, rsp",
    "mov rsi, [rsp + 120]",
    "cld",
    "call nt_irq_dispatch_rust",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rbp",
    "pop rbx",
    "pop rdx",
    "pop rcx",
    "pop rax",
    "add rsp, 8", // discard pushed vector immediate (boot triage bug)
    "iretq",
    // Per-IRQ-vector stubs for vectors 32..=47 (IOAPIC pins 0..15 on the
    // default QEMU routing; the LAPIC timer uses vector 0x20 = pin stub 32).
    ".global nt_irq_vec_32",
    "nt_irq_vec_32:",
    "push 32",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_33",
    "nt_irq_vec_33:",
    "push 33",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_34",
    "nt_irq_vec_34:",
    "push 34",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_35",
    "nt_irq_vec_35:",
    "push 35",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_36",
    "nt_irq_vec_36:",
    "push 36",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_37",
    "nt_irq_vec_37:",
    "push 37",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_38",
    "nt_irq_vec_38:",
    "push 38",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_39",
    "nt_irq_vec_39:",
    "push 39",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_40",
    "nt_irq_vec_40:",
    "push 40",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_41",
    "nt_irq_vec_41:",
    "push 41",
    "jmp nt_common_dispatch",
    ".global nt_irq_vec_42",
    "nt_irq_vec_42:",
    "push 42",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_43",
    "nt_irq_vec_43:",
    "push 43",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_44",
    "nt_irq_vec_44:",
    "push 44",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_45",
    "nt_irq_vec_45:",
    "push 45",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_46",
    "nt_irq_vec_46:",
    "push 46",
    "jmp nt_irq_common_dispatch",
    ".global nt_irq_vec_47",
    "nt_irq_vec_47:",
    "push 47",
    "jmp nt_irq_common_dispatch",
    ".section .rodata",
    ".global nt_irq_handlers",
    "nt_irq_handlers:",
    ".quad nt_irq_vec_32",
    ".quad nt_irq_vec_33",
    ".quad nt_irq_vec_34",
    ".quad nt_irq_vec_35",
    ".quad nt_irq_vec_36",
    ".quad nt_irq_vec_37",
    ".quad nt_irq_vec_38",
    ".quad nt_irq_vec_39",
    ".quad nt_irq_vec_40",
    ".quad nt_irq_vec_41",
    ".quad nt_irq_vec_42",
    ".quad nt_irq_vec_43",
    ".quad nt_irq_vec_44",
    ".quad nt_irq_vec_45",
    ".quad nt_irq_vec_46",
    ".quad nt_irq_vec_47",
    ".previous",
);

/// LAPIC MMIO base used for EOI writes from IRQ dispatch (0 = unset).
static LAPIC_BASE_FOR_EOI: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Record the LAPIC base for EOI dispatch (call after MADT parse,
/// before arming any IRQ source). Ordering guarantee: the atomic
/// store makes the base visible before interrupts are unmasked.
pub fn set_lapic_base(base: u64) {
    LAPIC_BASE_FOR_EOI.store(base, core::sync::atomic::Ordering::Release);
}

/// Point `TSS.RSP0` at `stack_top` (ring-3 → ring-0 interrupt entry
/// stack). Call before entering ring 3 (S16): the stack must be a
/// mapped kernel stack in the target address space (kernel half is
/// shared across processes, so kernel BSS stacks qualify).
///
/// # Safety invariants
/// - Ring-0 only, single CPU. `stack_top` must be the 16-byte-aligned
///   top of a live kernel stack that outlives the ring-3 excursion.
/// - No interrupt may be taken from ring 3 concurrently with this
///   write (single CPU + caller is at CPL0; the write is one u64).
pub fn set_rsp0(stack_top: u64) {
    // SAFETY: per fn invariants; TSS is our static, loaded by `ltr`
    // at init — the CPU reads RSP0 from this memory on ring3 entry.
    unsafe {
        (*core::ptr::addr_of_mut!(TSS)).rsp[0] = stack_top;
    }
}

/// Overwrite the TSS privileged-stack slots (RSP0..2 + IST1..7).
/// Used by per-process stack switching and S16 diagnostics.
///
/// # Safety invariants
/// - Ring-0 only, single CPU; caller must ensure no ring-3 interrupt
///   is in flight that could consume a half-updated slot set (write
///   order here is rsp0, rsp1, rsp2, ist — update RSP0 last in
///   practice by calling `set_rsp0` after if slots are live).
/// - Nonzero values must be tops of live kernel stacks mapped in
///   every address space that may take an interrupt through them.
pub unsafe fn set_tss_stacks(rsp0: u64, rsp1: u64, rsp2: u64, ist: [u64; 7]) {
    // SAFETY: per fn invariants; TSS is our static, CPU reads these
    // slots from this memory on ring3→ring0 delivery.
    unsafe {
        let tss = &mut *core::ptr::addr_of_mut!(TSS);
        tss.rsp = [rsp0, rsp1, rsp2];
        tss.ist = ist;
    }
}

/// Raw CPUID leaf 0x40000000 hypervisor vendor bytes (12 bytes,
/// EBX/ECX/EDX little-endian). Returns zeros on hardware without a
/// hypervisor leaf.
pub fn hypervisor_vendor() -> [u8; 12] {
    let (max, ebx, ecx, edx) = cpuid_4000_0000();
    if max < 0x4000_0000 {
        return [0; 12];
    }
    let mut out = [0u8; 12];
    out[0..4].copy_from_slice(&ebx.to_le_bytes());
    out[4..8].copy_from_slice(&ecx.to_le_bytes());
    out[8..12].copy_from_slice(&edx.to_le_bytes());
    out
}

fn cpuid_4000_0000() -> (u32, u32, u32, u32) {
    #[cfg(target_os = "none")]
    {
        let (eax, ebx, ecx, edx): (u32, u32, u32, u32);
        // SAFETY: CPUID is unprivileged and side-effect free; leaf
        // 0x40000000 is the architected hypervisor vendor leaf. RBX
        // is callee-saved and cannot be an asm operand, so it is
        // saved/restored around the instruction explicitly.
        unsafe {
            core::arch::asm!(
                "push rbx",
                "cpuid",
                "mov {bx_tmp:e}, ebx",
                "pop rbx",
                inlateout("eax") 0x4000_0000u32 => eax,
                out("ecx") ecx,
                out("edx") edx,
                bx_tmp = out(reg) ebx,
                options(nomem),
            );
        }
        (eax, ebx, ecx, edx)
    }
    #[cfg(not(target_os = "none"))]
    {
        (0, 0, 0, 0)
    }
}

/// Previously worked around a 4-byte-shifted `TaskStateSegment` layout
/// (`rsp[0]` at offset 0 instead of SDM Fig. 7-11 offset 4). Now that
/// `TaskStateSegment` is `#[repr(C, packed)]` with exact architectural
/// offsets, all CPUs (TCG, WHPX, KVM, bare metal) read `rsp[0]` directly.
pub fn qemu_tcg_swaps_tss_stack() -> bool {
    false
}

/// Slot value to store in TSS stack fields (direct, architectural layout).
pub fn delivery_stack_value(top: u64) -> u64 {
    top
}

/// Current `TSS.RSP0` value (diagnostics/tests).
pub fn rsp0() -> u64 {
    // SAFETY: read of our own static; single CPU.
    unsafe { (*core::ptr::addr_of!(TSS)).rsp[0] }
}

/// Rust IRQ dispatcher: registry dispatch (handler + tick hook), then
/// EOI — strictly after handling, and never for the spurious vector
/// (see `hal::interrupt::should_send_eoi`).
#[no_mangle]
extern "C" fn nt_irq_dispatch_rust(_frame: *const u64, vector: u64) {
    let outcome = crate::interrupt::dispatch(vector as u8);
    if outcome.eoi_required {
        send_eoi();
    }
}

/// Send LAPIC EOI (no-op if no base recorded). The dispatch path
/// calls this after handling; a tick hook that switches threads
/// from IRQ context must call it *before* switching — otherwise
/// the vector stays in-service and blocks re-delivery while the
/// new thread runs (deadlock found at boot, S7). The later
/// dispatch-time EOI is then a benign extra write (EOI with no
/// in-service interrupt is ignored by the LAPIC).
pub fn send_eoi() {
    let base = LAPIC_BASE_FOR_EOI.load(core::sync::atomic::Ordering::Acquire);
    if base != 0 {
        // SAFETY: base recorded from firmware MADT by set_lapic_base
        // before any IRQ source was unmasked; direct-map translated
        // by lapic_write (valid under any CR3 sharing the kernel half).
        unsafe {
            crate::apic::lapic_write(base, crate::apic::lapic_reg::EOI, 0);
        }
    }
}

/// Vectors that push a hardware error code (SDM Table 6-2).
fn vector_has_error_code(vector: u64) -> bool {
    matches!(
        vector,
        8 | 10 | 11 | 12 | 13 | 14 | 17 | 18 | 19 | 21 | 29 | 30
    )
}

/// Read CR2 (faulting linear address).
///
/// # Safety invariants
/// Ring-0 only; CR2 is readable at any CPL 0 context and has no side
/// effects. Called from the #PF path only.
fn read_cr2() -> u64 {
    let cr2: u64;
    // SAFETY: per fn docs.
    unsafe {
        core::arch::asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack));
    }
    cr2
}

/// Read CR3 (current PML4 physical root).
///
/// # Safety invariants
/// Ring-0 only; read has no side effects.
pub fn read_cr3() -> u64 {
    let cr3: u64;
    // SAFETY: per fn docs.
    unsafe {
        core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack));
    }
    cr3
}

/// Optional user-fault hook (compat-launch abort): when set and a
/// ring-3 #PF fires, the hook runs instead of the BugCheck path and
/// MUST NOT return (it switches to the waiting kernel context,
/// abandoning the faulting compat thread like NtTerminateProcess).
static mut USER_FAULT_HOOK: Option<extern "C" fn() -> !> = None;

/// Install/clear the user-fault hook (single-CPU plain store).
pub fn set_user_fault_hook(hook: Option<extern "C" fn() -> !>) {
    // SAFETY: single-CPU; function-pointer store only.
    unsafe {
        USER_FAULT_HOOK = hook;
    }
}

/// Whether the current exception frame carries a hardware error
/// code qword (read by the asm stub after a handled return).
#[no_mangle]
pub static nt_exc_error_pushed: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

/// Demand-pager hook (M1/S6): called for user non-present #PFs
/// before the BugCheck path. Returns true when the fault was
/// handled (page mapped); the stub then iretq's to retry.
/// `None` = no pager installed (M3 behavior: BugCheck).
pub type DemandPagerHook = extern "C" fn(address: u64, error_code: u64) -> bool;
static mut DEMAND_PAGER_HOOK: Option<DemandPagerHook> = None;

/// Install/clear the demand-pager hook (single-CPU plain store).
pub fn set_demand_pager_hook(hook: Option<DemandPagerHook>) {
    // SAFETY: single-CPU; function-pointer store only.
    unsafe {
        DEMAND_PAGER_HOOK = hook;
    }
}

/// Rust exception dispatcher. Returns true when a #PF was handled
/// by the demand pager (stub iretq's); otherwise BugChecks (`!`).
/// `frame` points at the 15 pushed GPRs; layout documented above.
#[no_mangle]
extern "C" fn nt_exception_dispatch_rust(frame: *const u64, vector: u64) -> bool {
    // Frame qword indices: 0..14 regs, 15 vector, 16 error?(if any), then RIP.
    let has_err = vector_has_error_code(vector);
    nt_exc_error_pushed.store(
        if has_err { 1 } else { 0 },
        core::sync::atomic::Ordering::Relaxed,
    );
    // SAFETY: frame is the dispatcher stub's stack frame (asm above);
    // reads stay within the pushed regs + CPU frame the CPU/stub built.
    let (error_code, rip) = unsafe {
        let err = if has_err { *frame.add(16) } else { 0 };
        let rip = *frame.add(if has_err { 17 } else { 16 });
        (err, rip)
    };
    // int 0x29 (Rust panic first-chance breakpoint): pass through
    // (unhandled first-chance exception) so the panic hook runs.
    // Dump the PanicInfo (rcx = frame[2]) message for triage.
    if vector == 0x29 {
        let info = unsafe { *frame.add(1) };
        serial::write_str("PANIC info=");
        serial::write_u64_hex(info);
        serial::write_str("\n");
        if info >= 0x10000 && info < 0x0000_8000_0000_0000 {
            // PanicInfo layout: message: fmt::Arguments (ptr, len),
            // location: &Location (ptr). Dump first 32 bytes.
            for i in 0..8u64 {
                let v = unsafe { *((info + i * 8) as *const u64) };
                serial::write_str(" ");
                serial::write_u64_hex(v);
            }
            serial::write_str("\n");
            // info[0] may be a &str (ptr, len) stored inline, or a
            // &[&str] ptr. Dump 64 bytes at info[0] either way.
            let p0 = unsafe { *(info as *const u64) };
            if p0 >= 0x10000 && p0 < 0x0000_8000_0000_0000 {
                serial::write_str("PANIC bytes @");
                serial::write_u64_hex(p0);
                serial::write_str(": ");
                for i in 0..64u64 {
                    let b = unsafe { *((p0 + i) as *const u8) };
                    if b == 0 { break; }
                    serial::write_byte(b);
                }
                serial::write_str("\n");
            }
        }
        return true;
    }
    // M1/S6 fast path: silent demand-paging for user non-present #PFs.
    if vector == 14 && error_code & 4 != 0 && error_code & 1 == 0 {
        let cr2 = read_cr2();
        let pager = unsafe { DEMAND_PAGER_HOOK };
        if let Some(p) = pager {
            if p(cr2, error_code) {
                return true;
            }
        }
    }
    serial::init_com1();
    serial::write_str("\nHAL EXCEPTION vector=");
    serial::write_u64_dec(vector);
    serial::write_str(" rip=");
    serial::write_u64_hex(rip);
    // Debug: FS_BASE/GS_BASE at fault time (M2 shell #GP triage).
    unsafe {
        let (mut lo, mut hi): (u32, u32);
        core::arch::asm!("mov ecx, 0xC0000100", "rdmsr", out("eax") lo, out("edx") hi, options(nomem, nostack));
        serial::write_str(" fs_base=");
        serial::write_u64_hex((hi as u64) << 32 | lo as u64);
        core::arch::asm!("mov ecx, 0xC0000101", "rdmsr", out("eax") lo, out("edx") hi, options(nomem, nostack));
        serial::write_str(" gs_base=");
        serial::write_u64_hex((hi as u64) << 32 | lo as u64);
        serial::write_str("\n");
    }
    if has_err {
        serial::write_str(" error=");
        serial::write_u64_hex(error_code);
    }
    serial::write_str("\n");

    if vector == 13 && rip >= 0x10000 && rip < 0x0000_8000_0000_0000 {
        let rax = unsafe { *frame.add(14) };
        let rcx = unsafe { *frame.add(13) };
        let rdx = unsafe { *frame.add(12) };
        let rbx = unsafe { *frame.add(11) };
        let cs = unsafe { *frame.add(18) };
        let usp = unsafe { *frame.add(20) };
        serial::write_str("HAL #GP cs=");
        serial::write_u64_hex(cs);
        serial::write_str(" rax=");
        serial::write_u64_hex(rax);
        serial::write_str(" rcx=");
        serial::write_u64_hex(rcx);
        serial::write_str(" rdx=");
        serial::write_u64_hex(rdx);
        serial::write_str(" rbx=");
        serial::write_u64_hex(rbx);
        serial::write_str(" usp=");
        serial::write_u64_hex(usp);
        serial::write_str("\n");
        if usp >= 0x1000 && usp < 0x0000_8000_0000_0000 {
            serial::write_str("HAL #GP stack:");
            for i in 0..8u64 {
                let v = unsafe { *((usp + i * 4) as *const u32) };
                serial::write_str(" ");
                serial::write_u64_hex(v as u64);
            }
            serial::write_str("\n");
        }
    }

    // User-mode ud2 (Rust panic abort): dump the user stack top so
    // the panic call chain is identifiable.
    if vector == 6 && rip >= 0x10000 && rip < 0x0000_8000_0000_0000 {
        let cs = unsafe { *frame.add(if has_err { 18 } else { 17 }) };
        serial::write_str("HAL #UD cs=");
        serial::write_u64_hex(cs);
        serial::write_str(" bytes:");
        for i in 0..16u64 {
            let b = unsafe { *((rip + i) as *const u8) };
            serial::write_str(" ");
            serial::write_u64_hex(b as u64);
        }
        serial::write_str("\n");
        let usp = unsafe { *frame.add(if has_err { 20 } else { 19 }) };
        serial::write_str("HAL user stack @");
        serial::write_u64_hex(usp);
        serial::write_str(":");
        if usp >= 0x1000 && usp < 0x0000_8000_0000_0000 {
            for i in 0..48u64 {
                let v = unsafe { *((usp + i * 8) as *const u64) };
                serial::write_str(" ");
                serial::write_u64_hex(v);
            }
        }
        serial::write_str("\n");
    }

    if vector == vector::PAGE_FAULT as u64 {
        // Structured #PF path: CR2 + decode via mm, then deterministic
        // BugCheck (M3 has no demand pager yet — see mm::fault docs).
        let cr2 = read_cr2();
        serial::write_str("HAL #PF cr2=");
        serial::write_u64_hex(cr2);
        serial::write_str(" present=");
        serial::write_u64_dec(if error_code & 1 != 0 { 1 } else { 0 });
        serial::write_str(" write=");
        serial::write_u64_dec(if error_code & 2 != 0 { 1 } else { 0 });
        serial::write_str(" user=");
        serial::write_u64_dec(if error_code & 4 != 0 { 1 } else { 0 });
        serial::write_str(" ifetch=");
        serial::write_u64_dec(if error_code & 16 != 0 { 1 } else { 0 });
        serial::write_str("\n");
        if error_code & 4 != 0 {
            // User-mode fault: report the faulting RIP/RSP and the active
            // CR3 so the faulting instruction and page-table context are
            // observable from serial without a debugger. The demand-pager
            // hook (kernel) prints the PML4E/PDPTE/PDE/PTE walk and the
            // VmRegionTable entry for CR2.
            let rip = unsafe { *frame.add(17) };
            let rsp = unsafe { *frame.add(20) };
            serial::write_str("HAL #PF user rip=");
            serial::write_u64_hex(rip);
            serial::write_str(" rsp=");
            serial::write_u64_hex(rsp);
            serial::write_str(" cr3=");
            serial::write_u64_hex(read_cr3());
            serial::write_str("\n");
            // User-mode fault: dump the user stack top (return-address
            // chain identifies the faulting call site in compat guests).
            // Frame layout: qword 20 = user RSP (iretq frame member).
            // SAFETY: user CR3 is active; reads stay within the faulting
            // ring-3 stack page region [rsp, rsp+48). A stack-overflow
            // fault could re-fault here, landing in the BugCheck path.
            let usp = unsafe { *frame.add(20) };
            serial::write_str("HAL user regs rcx=");
            serial::write_u64_hex(unsafe { *frame.add(13) });
            serial::write_str(" rbx=");
            serial::write_u64_hex(unsafe { *frame.add(11) });
            serial::write_str(" rbp=");
            serial::write_u64_hex(unsafe { *frame.add(10) });
            serial::write_str("\n");
            serial::write_str("HAL user stack @");
            serial::write_u64_hex(usp);
            serial::write_str(":");
            if usp >= 0x1000 && usp < 0x0000_8000_0000_0000 {
                for i in 0..32u64 {
                    let v = unsafe { *((usp + i * 4) as *const u32) };
                    serial::write_str(" ");
                    serial::write_u64_hex(v as u64);
                }
            }
            serial::write_str("\n");
        } else {
            // Kernel-mode #PF: dump CS, RSP, regs, and top 8 stack qwords.
            // SAFETY: fault frame layout from dispatcher asm; stack is readable.
            let cs = unsafe { *frame.add(18) };
            let ksp = unsafe { *frame.add(20) };
            let rax = unsafe { *frame.add(14) };
            let rcx = unsafe { *frame.add(13) };
            let rdx = unsafe { *frame.add(12) };
            let rbx = unsafe { *frame.add(11) };
            let rbp = unsafe { *frame.add(10) };
            serial::write_str("HAL kPF cs=");
            serial::write_u64_hex(cs);
            serial::write_str(" ksp=");
            serial::write_u64_hex(ksp);
            serial::write_str(" rax=");
            serial::write_u64_hex(rax);
            serial::write_str(" rcx=");
            serial::write_u64_hex(rcx);
            serial::write_str(" rdx=");
            serial::write_u64_hex(rdx);
            serial::write_str(" rbx=");
            serial::write_u64_hex(rbx);
            serial::write_str(" rbp=");
            serial::write_u64_hex(rbp);
            serial::write_str("\n");
            let sp_base = frame as u64 + 22 * 8;
            serial::write_str("HAL kPF stack @");
            serial::write_u64_hex(sp_base);
            serial::write_str(":");
            if sp_base >= 0xFFFF_8000_0000_0000 {
                for i in 0..8u64 {
                    let v = unsafe { *((sp_base + i * 8) as *const u64) };
                    serial::write_str(" ");
                    serial::write_u64_hex(v);
                }
            }
            serial::write_str("\n");
        }
        if error_code & 4 != 0 {
            // M1/S6 demand paging: any user-mode fault. Give the
            // installed pager first crack; handled -> iretq and
            // retry the faulting instruction. The pager handles both
            // non-present faults (map zeroed page) and protection
            // violations (e.g. write to read-only committed page:
            // make it writable via flip protection).
            let pager = unsafe { DEMAND_PAGER_HOOK };
            if let Some(p) = pager {
                if p(cr2, error_code) {
                    return true;
                }
            }
        }
        if error_code & 4 != 0 {
            // Ring-3 fault with a compat-launch hook armed: abort the
            // compat thread back to the waiting kernel context. The
            // hook must not return (context switch away); if it does,
            // fall through to the deterministic BugCheck below.
            let hook = unsafe { USER_FAULT_HOOK };
            if let Some(h) = hook {
                h();
            }
        }
        match mm::fault::decode(cr2, error_code) {
            Ok(info) => match mm::fault::decide(&info) {
                mm::fault::FaultAction::BugCheck => bugcheck::bug_check(
                    0x0000_0050, // PAGE_FAULT_IN_NONPAGED_AREA
                    "kernel page fault - demand paging not wired (M3 structured handler)",
                ),
                // The demand-pager hook already declined (unmapped /
                // guard address): user-fault teardown was attempted
                // above; fall through to the deterministic BugCheck.
                mm::fault::FaultAction::DemandZero => bugcheck::bug_check(
                    0x0000_0050, // PAGE_FAULT_IN_NONPAGED_AREA
                    "user fault in unmapped/guard address - demand pager declined",
                ),
            },
            Err(_) => bugcheck::bug_check(0xDEAD_0002, "page fault with non-canonical CR2"),
        }
    }

    bugcheck::bug_check(0xDEAD_0001, "unhandled CPU exception (M3)")
}

/// Build and load GDT/TSS/IDT. `privileged_stack_top` becomes `TSS.RSP0`
/// (used on future ring 3 → 0 transitions; pass current RSP).
///
/// # Safety invariants (function is safe to call; effects are CPU-global)
/// - Call exactly once, single-threaded, before `sti` (never executed
///   in M3; interrupts remain masked from the UEFI handoff).
/// - Reloads data *and code* segment selectors to our GDT (`retfq`
///   far-return reload for CS — closes the M2 stub noted in S4;
///   byte-exact RIP arithmetic is documented at the asm site).
pub fn init_cpu_tables(privileged_stack_top: u64) {
    // M1-A: enable FPU/SSE for ring 3 (kernel target stays
    // soft-float; user code may use SSE2 freely). CR0: clear EM
    // (x87 emulation), set MP (math coprocessor present), clear TS
    // (no x87 task switch). CR4: set OSFXSR + OSXMMEXCPT so FXSAVE
    // and SSE instructions are usable. CPUID leaf 1 ECX bits 25/28
    // are verified and logged (QEMU/OVMF exposes both).
    // SAFETY: control-register writes are ring-0 only; single CPU,
    // interrupts masked, before any user code exists. CR0.PG is
    // already set by the UEFI handoff and must stay set.
    unsafe {
        let cr0: u64;
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack));
        let cr0_new = (cr0 & !(1u64 << 2)) | (1u64 << 1); // EM=0, MP=1; TS bit 3 untouched-clear below
        let cr0_new = cr0_new & !(1u64 << 3); // TS=0
        core::arch::asm!("mov cr0, {}", in(reg) cr0_new, options(nomem, nostack));
        let cr4: u64;
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack));
        let cr4_new = cr4 | (1u64 << 9) | (1u64 << 10); // OSFXSR, OSXMMEXCPT
        core::arch::asm!("mov cr4, {}", in(reg) cr4_new, options(nomem, nostack));
        // CPUID leaf 1 feature check (log only; QEMU exposes SSE).
        // SAFETY: __cpuid is unprivileged and side-effect free.
        let info = unsafe { core::arch::x86_64::__cpuid(1) };
        let ecx = info.ecx;
        serial::write_str("HAL: SSE enabled OSFXSR=");
        serial::write_u64_dec(if ecx & (1 << 25) != 0 { 1 } else { 0 });
        serial::write_str(" OSXMMEXCPT=");
        serial::write_u64_dec(if ecx & (1 << 28) != 0 { 1 } else { 0 });
        serial::write_str("\n");
    }
    // SAFETY: statics are ours; single CPU, interrupts masked, no other
    // aliases exist at this boot stage. All writes complete before the
    // loads that publish them.
    unsafe {
        let tss_addr = core::ptr::addr_of_mut!(TSS) as u64;
        *core::ptr::addr_of_mut!(TSS) = TaskStateSegment::new(privileged_stack_top);

        let gdt = &mut *core::ptr::addr_of_mut!(GDT);
        gdt[0] = 0;
        gdt[1] = segment_descriptor(0, 0xF_FFFF, ACCESS_KERNEL_CODE, FLAGS_CODE_64);
        // Slots 2/3 are user data/code (sysretq derivation, see tables.rs);
        // slot 4 is the kernel data descriptor (syscall-entry SS).
        // Slot 2 carries D=1 (FLAGS_DATA_32): ignored in 64-bit
        // mode, required for ESP stack ops in compatibility mode.
        gdt[2] = segment_descriptor(0, 0xF_FFFF, ACCESS_USER_DATA, FLAGS_DATA_32);
        gdt[3] = segment_descriptor(0, 0xF_FFFF, ACCESS_USER_CODE, FLAGS_CODE_64);
        gdt[4] = segment_descriptor(0, 0xF_FFFF, ACCESS_KERNEL_DATA, FLAGS_DATA_64);
        let (tss_lo, tss_hi) = tss_descriptor(tss_addr, 103);
        gdt[5] = tss_lo;
        gdt[6] = tss_hi;
        // Slot 7: user 32-bit compatibility code (WoW64 spike).
        gdt[7] = segment_descriptor(0, 0xF_FFFF, ACCESS_USER_CODE, FLAGS_CODE_32);

        let handlers = &*core::ptr::addr_of!(nt_exception_handlers);
        let irq_handlers = &*core::ptr::addr_of!(nt_irq_handlers);
        let common = nt_common_dispatch as *const core::ffi::c_void as u64;
        let idt = &mut *core::ptr::addr_of_mut!(IDT);
        for (i, entry) in idt.iter_mut().enumerate() {
            // 0..31 exceptions, 32..47 IRQ stubs (interrupt gates),
            // 48..255 reserved → common stub (never unmasked in M4).
            let handler = if i < 32 {
                handlers[i]
            } else if i < 48 {
                irq_handlers[i - 32]
            } else {
                common
            };
            // Vector 0x29 (first-chance breakpoint, Rust panic path)
            // must be user-invokable: DPL 3, else ring-3 int 0x29 #GPs.
            let dpl = if i == 0x29 { 3 } else { 0 };
            *entry = IdtEntry::gate(handler, SELECTOR_KERNEL_CODE, 0, TYPE_INTERRUPT_GATE, dpl);
        }

        let gdt_reg =
            DescriptorRegister::for_table(core::ptr::addr_of!(GDT) as u64, GDT_ENTRIES, 8);
        let idt_reg =
            DescriptorRegister::for_table(core::ptr::addr_of!(IDT) as u64, IDT_ENTRIES, 16);

        // lgdt; lidt; reload DS/ES/SS; reload CS via retfq; ltr TSS.
        // SAFETY: registers point at the statics above (identity-mapped
        // 1 GiB window at this boot stage); selector values index the
        // GDT just loaded; `ltr` requires the TSS descriptor present.
        // CS reload byte math: `lea rax,[rip+3]` sets rax to the address
        // of the instruction after `retfq` (push rax = 1 byte,
        // retfq = REX.W+0xCB = 2 bytes; RIP at lea completion points
        // at `push rax`, +3 lands just past retfq). Stack at retfq:
        // [rsp]=RIP(rax), [rsp+8]=CS(kernel code selector) — far
        // return pops RIP then CS, landing in the new code segment.
        core::arch::asm!(
            "lgdt [{gdt_reg}]",
            "lidt [{idt_reg}]",
            "mov ax, {data_sel}",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "push {code_sel}",
            "lea rax, [rip + 3]",
            "push rax",
            "retfq",
            "mov ax, {tss_sel}",
            "ltr ax",
            gdt_reg = in(reg) &gdt_reg,
            idt_reg = in(reg) &idt_reg,
            data_sel = const SELECTOR_KERNEL_DATA as u16,
            code_sel = const SELECTOR_KERNEL_CODE as u16,
            tss_sel = const SELECTOR_TSS as u16,
            options(nostack),
        );
    }
    serial::write_str("HAL: GDT/TSS/IDT installed (per-vector exceptions, #PF structured)\n");
}

/// Install (or replace) a ring-3-callable interrupt gate at
/// `vector` (e.g. 0x2E for the WoW64 compat syscall path):
/// DPL=3 interrupt gate through the kernel code selector (IF
/// cleared on entry, per SDM). Call after `init_cpu_tables`,
/// single-CPU boot context.
///
/// # Safety invariants
/// `handler` must be a valid kernel-text entry point obeying the
/// gate contract of its owner (the WoW64 handler in `nt` saves
/// all registers it touches and returns via `iretq`).
/// Diagnostic: read back a GDT slot qword (called from the
/// WoW64 spike before compat entry to verify slot 7 encoding).
pub fn debug_gdt_slot(i: usize) -> u64 {
    // SAFETY: static GDT, read-only here.
    unsafe { (*core::ptr::addr_of!(GDT))[i] }
}

/// Diagnostic: read back an IDT gate's (low, high) qwords.
pub fn debug_idt_gate(vector: u8) -> (u64, u64) {
    // SAFETY: static IDT, read-only here.
    unsafe {
        let e = &(*core::ptr::addr_of!(IDT))[vector as usize];
        (e.low, e.high)
    }
}

pub fn install_user_gate(vector: u8, handler: u64) {
    // SAFETY: IDT static is ours; single-CPU boot install before
    // the vector can be invoked (WoW64 gate installed at init,
    // first invoked only by the spike thread long after).
    unsafe {
        let idt = &mut *core::ptr::addr_of_mut!(IDT);
        idt[vector as usize] =
            IdtEntry::gate(handler, SELECTOR_KERNEL_CODE, 0, TYPE_INTERRUPT_GATE, 3);
    }
}
