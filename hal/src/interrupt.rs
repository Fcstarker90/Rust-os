//! IRQ registration + dispatch policy (M4, closes S5's routing half).
//!
//! The registry is pure/static data (host-tested): handlers are
//! registered per hardware vector (32..=255), dispatch runs the
//! registered handler (timer hook for the LAPIC-timer vector), and the
//! caller in `cpu.rs` sends EOI **after** dispatch returns — except
//! for the spurious vector, which must never receive EOI (Intel SDM
//! Vol. 3A §10.8.4). All locking for concurrent registration is a
//! later SMP concern; boot-time registration is single-CPU.

use core::sync::atomic::{AtomicUsize, Ordering};
use ntabi::{KernelResult, NtStatus};

/// First hardware IRQ vector (LAPIC/IOAPIC delivery).
pub const IRQ_VECTOR_BASE: u8 = 32;
/// LAPIC timer vector (chosen at M4; IOAPIC pins start at 0x21).
pub const TIMER_VECTOR: u8 = 0x20;
/// Spurious-interrupt vector (never EOI).
pub const SPURIOUS_VECTOR: u8 = 0xFF;
/// Number of registrable hardware vectors (32..=255).
pub const NUM_IRQ_VECTORS: usize = 224;

/// An IRQ handler: context pointer in, nothing out (EOI is the
/// dispatcher's job, after this returns).
pub type IrqHandler = extern "C" fn(*mut core::ffi::c_void);

#[derive(Clone, Copy)]
struct IrqRegistration {
    handler: Option<IrqHandler>,
    context: *mut core::ffi::c_void,
}

const EMPTY_REGISTRATION: IrqRegistration = IrqRegistration {
    handler: None,
    context: core::ptr::null_mut(),
};

static mut REGISTRATIONS: [IrqRegistration; NUM_IRQ_VECTORS] =
    [EMPTY_REGISTRATION; NUM_IRQ_VECTORS];
static mut TICK_HOOK: Option<extern "C" fn()> = None;
static SPURIOUS_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Register `handler` for `vector` (32..=255).
///
/// # Safety invariants
/// Boot-time, single-CPU registration before the vector is unmasked.
/// The handler and context must remain valid for as long as the
/// registration lives; handlers run at DIRQL-ish context in interrupt
/// gates (IF cleared by the gate) — they must obey hal/apic rules.
pub fn register(
    vector: u8,
    handler: IrqHandler,
    context: *mut core::ffi::c_void,
) -> KernelResult<()> {
    let idx = irq_index(vector).ok_or(NtStatus::INVALID_PARAMETER)?;
    // SAFETY: static registry, single-CPU boot registration (see docs).
    unsafe {
        (*core::ptr::addr_of_mut!(REGISTRATIONS))[idx] = IrqRegistration {
            handler: Some(handler),
            context,
        };
    }
    Ok(())
}

/// Remove any handler for `vector`.
pub fn unregister(vector: u8) -> KernelResult<()> {
    let idx = irq_index(vector).ok_or(NtStatus::INVALID_PARAMETER)?;
    // SAFETY: as register.
    unsafe {
        (*core::ptr::addr_of_mut!(REGISTRATIONS))[idx] = EMPTY_REGISTRATION;
    }
    Ok(())
}

/// Install the scheduler tick hook (called from dispatch on
/// `TIMER_VECTOR`, before EOI). Boot-time only, like `register`.
pub fn set_tick_hook(hook: extern "C" fn()) {
    // SAFETY: as register.
    unsafe {
        *core::ptr::addr_of_mut!(TICK_HOOK) = Some(hook);
    }
}

fn irq_index(vector: u8) -> Option<usize> {
    if vector < IRQ_VECTOR_BASE {
        return None;
    }
    Some((vector - IRQ_VECTOR_BASE) as usize)
}

/// EOI policy: every real hardware IRQ gets EOI after handling;
/// the spurious vector (0xFF) must NOT (SDM §10.8.4 — a spurious
/// interrupt has no in-service bit set).
pub const fn should_send_eoi(vector: u8) -> bool {
    vector >= IRQ_VECTOR_BASE && vector != SPURIOUS_VECTOR
}

/// Outcome of one dispatch (for the target EOI path + tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatchOutcome {
    pub handler_called: bool,
    pub tick_hook_called: bool,
    pub eoi_required: bool,
}

/// Dispatch one hardware IRQ: tick hook (timer vector) + registered
/// handler. EOI itself is sent by the caller (`cpu.rs`) strictly
/// after this returns, when `eoi_required`.
pub fn dispatch(vector: u8) -> DispatchOutcome {
    if vector == SPURIOUS_VECTOR {
        SPURIOUS_COUNT.fetch_add(1, Ordering::Relaxed);
        return DispatchOutcome {
            handler_called: false,
            tick_hook_called: false,
            eoi_required: false,
        };
    }
    let mut outcome = DispatchOutcome {
        handler_called: false,
        tick_hook_called: false,
        eoi_required: should_send_eoi(vector),
    };
    if vector == TIMER_VECTOR {
        // SAFETY: tick hook installed at boot (set_tick_hook) or None.
        let hook = unsafe { *core::ptr::addr_of!(TICK_HOOK) };
        if let Some(hook) = hook {
            hook();
            outcome.tick_hook_called = true;
        }
    }
    if let Some(idx) = irq_index(vector) {
        // SAFETY: registry written only by register/unregister at boot.
        let reg = unsafe { (*core::ptr::addr_of!(REGISTRATIONS))[idx] };
        if let Some(handler) = reg.handler {
            handler(reg.context);
            outcome.handler_called = true;
        }
    }
    outcome
}

/// Number of spurious interrupts observed (diagnostic).
pub fn spurious_count() -> usize {
    SPURIOUS_COUNT.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicU32;

    static CALLS_A: AtomicU32 = AtomicU32::new(0);
    static CALLS_B: AtomicU32 = AtomicU32::new(0);
    static TICKS: AtomicU32 = AtomicU32::new(0);

    extern "C" fn handler_a(_ctx: *mut core::ffi::c_void) {
        CALLS_A.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn handler_b(_ctx: *mut core::ffi::c_void) {
        CALLS_B.fetch_add(1, Ordering::SeqCst);
    }
    extern "C" fn tick_hook() {
        TICKS.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn register_dispatch_and_eoi_policy() {
        register(0x21, handler_a, core::ptr::null_mut()).unwrap();
        let out = dispatch(0x21);
        assert!(out.handler_called);
        assert!(out.eoi_required);
        assert_eq!(CALLS_A.load(Ordering::SeqCst), 1);
        // Unregistered vector: no handler, still EOI (real IRQ).
        let out = dispatch(0x30);
        assert!(!out.handler_called);
        assert!(out.eoi_required);
        // Spurious: counted, never EOI.
        let before = spurious_count();
        let out = dispatch(SPURIOUS_VECTOR);
        assert!(!out.eoi_required);
        assert_eq!(spurious_count(), before + 1);
        // Below IRQ base rejected at registration.
        assert!(register(16, handler_b, core::ptr::null_mut()).is_err());
        // Re-register replaces; unregister clears.
        register(0x21, handler_b, core::ptr::null_mut()).unwrap();
        dispatch(0x21);
        assert_eq!(CALLS_A.load(Ordering::SeqCst), 1);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), 1);
        unregister(0x21).unwrap();
        assert!(!dispatch(0x21).handler_called);
    }

    #[test]
    fn timer_vector_runs_tick_hook() {
        set_tick_hook(tick_hook);
        let before = TICKS.load(Ordering::SeqCst);
        let out = dispatch(TIMER_VECTOR);
        assert!(out.tick_hook_called);
        assert!(out.eoi_required);
        assert_eq!(TICKS.load(Ordering::SeqCst), before + 1);
        // Non-timer vectors don't tick.
        dispatch(0x22);
        assert_eq!(TICKS.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn eoi_policy_boundaries() {
        assert!(!should_send_eoi(31));
        assert!(should_send_eoi(32));
        assert!(should_send_eoi(254));
        assert!(!should_send_eoi(SPURIOUS_VECTOR));
        assert_eq!(TIMER_VECTOR, 0x20);
    }
}
