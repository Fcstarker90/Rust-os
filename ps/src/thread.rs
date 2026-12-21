//! Thread control block + TEB user view + kernel thread creation (M4).

use crate::process::Process;
use ke::context::{prepare_initial_stack, KernelContext};
use ke::scheduler::{ThreadId, ThreadState};
use ntabi::{KernelResult, NtStatus};

/// 512-byte FXSAVE area, 16-byte aligned (owned by the pinned Thread).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
pub struct FpuArea(pub [u8; 512]);

impl FpuArea {
    /// Initial x87/SSE state matching Windows NT defaults (Intel SDM
    /// Vol. 1 Table 10-2 FXSAVE map): FCW=0x027F (53-bit precision,
    /// all 6 x87 exceptions masked), FSW=0, abridged FTW=0 (empty),
    /// MXCSR=0x1F80 (all 6 SSE exceptions masked). Zeroing FCW/MXCSR
    /// unmasks all FP exceptions and triggers #MF on the first fwait.
    pub const fn default_nt() -> Self {
        let mut bytes = [0u8; 512];
        // FCW @ 0..2 = 0x027F LE
        bytes[0] = 0x7F;
        bytes[1] = 0x02;
        // MXCSR @ 24..28 = 0x0000_1F80 LE
        bytes[24] = 0x80;
        bytes[25] = 0x1F;
        Self(bytes)
    }
}

/// Our ETHREAD/KTHREAD equivalent for kernel threads.
pub struct Thread {
    pub id: ThreadId,
    pub process_id: u32,
    /// Scheduler-visible state (kept in sync by the scheduler owner).
    pub state: ThreadState,
    /// Creation priority 0..=31.
    pub priority: u8,
    /// Switch context (valid once `create_kernel_thread` ran).
    pub context: KernelContext,
    /// FPU/SSE save area; `context.fp_state` points here *after* the
    /// Thread is pinned at its final address (fix-up documented in
    /// `create_kernel_thread` + kernel integration notes).
    pub fpu_state: FpuArea,
    /// Kernel stack range (physical == virtual in the M1/M3 windows).
    pub stack_base: u64,
    pub stack_limit: u64,
    /// TEB pointer for this thread (user view analog; M7 installs the
    /// real one per-process).
    pub teb: *mut Teb,
}

/// Minimal x64 TEB prefix at true Win64 offsets:
/// NtTib (ExceptionList@0x00, StackBase@0x08, StackLimit@0x10,
/// SubSystemTib@0x18, FiberData@0x20, ArbitraryUserPointer@0x28,
/// Self@0x30), EnvironmentPointer@0x38, ClientId.UniqueProcess@0x40 /
/// UniqueThread@0x48, ActiveRpcHandle@0x50, ThreadLocalStoragePtr@0x58,
/// ProcessEnvironmentBlock@0x60.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Teb {
    pub exception_list: *mut u8,            // 0x00
    pub stack_base: u64,                    // 0x08
    pub stack_limit: u64,                   // 0x10
    pub subsystem_tib: *mut u8,             // 0x18
    pub fiber_data: *mut u8,                // 0x20
    pub arbitrary_user_pointer: *mut u8,    // 0x28
    pub self_pointer: *mut Teb,             // 0x30
    pub environment_pointer: *mut u8,       // 0x38
    pub client_id_process: u64,             // 0x40
    pub client_id_thread: u64,              // 0x48
    pub active_rpc_handle: *mut u8,         // 0x50
    pub tls_pointer: *mut u8,               // 0x58
    pub process_environment_block: *mut u8, // 0x60
}

impl Teb {
    pub const fn new() -> Self {
        Self {
            exception_list: core::ptr::null_mut(),
            stack_base: 0,
            stack_limit: 0,
            subsystem_tib: core::ptr::null_mut(),
            fiber_data: core::ptr::null_mut(),
            arbitrary_user_pointer: core::ptr::null_mut(),
            self_pointer: core::ptr::null_mut(),
            environment_pointer: core::ptr::null_mut(),
            client_id_process: 0,
            client_id_thread: 0,
            active_rpc_handle: core::ptr::null_mut(),
            tls_pointer: core::ptr::null_mut(),
            process_environment_block: core::ptr::null_mut(),
        }
    }
}

const _: () = assert!(core::mem::offset_of!(Teb, self_pointer) == 0x30);
const _: () = assert!(core::mem::offset_of!(Teb, client_id_process) == 0x40);
const _: () = assert!(core::mem::offset_of!(Teb, client_id_thread) == 0x48);
const _: () = assert!(core::mem::offset_of!(Teb, process_environment_block) == 0x60);
const _: () = assert!(core::mem::size_of::<Teb>() == 0x68);

impl Thread {
    /// Create a kernel thread control block with its initial context
    /// prepared over `stack` (caller-owned backing, must outlive the
    /// thread and stay pinned once stored — see `fpu_state` note).
    ///
    /// `entry` is the thread procedure (`extern "C" fn(u64) -> !`,
    /// address passed as integer by the target binding).
    pub fn create_kernel_thread(
        id: ThreadId,
        owner: &mut Process,
        priority: u8,
        entry: u64,
        argument: u64,
        stack: &mut [u8],
    ) -> KernelResult<Self> {
        if priority >= 32 || id == ThreadId::NONE {
            return Err(NtStatus::INVALID_PARAMETER);
        }
        let rsp = prepare_initial_stack(stack, entry, argument)?;
        let stack_base = stack.as_ptr() as u64;
        let stack_limit = stack_base + stack.len() as u64;
        owner.add_thread();
        Ok(Self {
            id,
            process_id: owner.id,
            state: ThreadState::Ready,
            priority,
            context: KernelContext::for_entry(rsp, entry),
            fpu_state: FpuArea::default_nt(),
            stack_base,
            stack_limit,
            teb: core::ptr::null_mut(),
        })
    }

    /// Valid after this Thread lives at its final (pinned) address:
    /// points the context's FXSAVE pointer at the owned area.
    ///
    /// # Safety invariants
    /// Caller guarantees the Thread will not move afterwards (stored
    /// in a static / never relocated). Moving it later would leave
    /// `context.fp_state` dangling — the kernel stores threads in
    /// statics and calls this exactly once after placement.
    pub unsafe fn pin_fpu_state(&mut self) {
        // SAFETY: per fn contract (pinned, correctly aligned area).
        self.context.fp_state = self.fpu_state.0.as_mut_ptr();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Process;

    // Host-test thread entry placeholder (never called by host tests).
    extern "C" fn dummy_entry(_arg: u64) -> ! {
        loop {}
    }

    #[repr(align(16))]
    struct AlignedStack([u8; 8192]);

    #[test]
    fn create_kernel_thread_prepares_context() {
        let mut process = Process::system();
        let mut aligned = AlignedStack([0u8; 8192]);
        let stack = &mut aligned.0;
        let entry = dummy_entry as *const core::ffi::c_void as u64;
        let thread =
            Thread::create_kernel_thread(ThreadId(7), &mut process, 10, entry, 0xABCD, &mut *stack)
                .unwrap();
        assert_eq!(process.thread_count, 1);
        assert_eq!(thread.process_id, 0);
        assert_eq!(thread.priority, 10);
        assert_eq!(thread.state, ThreadState::Ready);
        assert_eq!(thread.context.rip, entry);
        assert_eq!(thread.stack_limit - thread.stack_base, 8192);
        // Initial rsp sits near the stack top within the slice.
        assert!(thread.context.rsp >= thread.stack_base);
        assert!(thread.context.rsp < thread.stack_limit);
    }

    #[test]
    fn create_rejects_bad_priority_and_tiny_stack() {
        let mut process = Process::system();
        let mut stack = [0u8; 8192];
        assert!(
            Thread::create_kernel_thread(ThreadId(1), &mut process, 32, 0x1000, 0, &mut stack)
                .is_err()
        );
        let mut tiny = [0u8; 32];
        assert!(
            Thread::create_kernel_thread(ThreadId(1), &mut process, 8, 0x1000, 0, &mut tiny)
                .is_err()
        );
        assert_eq!(process.thread_count, 0); // failures don't leak counts
    }

    #[test]
    fn teb_offsets_are_win64() {
        let teb = Teb::new();
        assert_eq!(teb.client_id_process, 0);
        assert_eq!(core::mem::size_of::<Teb>(), 0x68);
    }

    #[test]
    fn default_fpu_area_masks_x87_and_sse_exceptions() {
        let fpu = FpuArea::default_nt();
        let fcw = u16::from_le_bytes([fpu.0[0], fpu.0[1]]);
        let fsw = u16::from_le_bytes([fpu.0[2], fpu.0[3]]);
        let mxcsr = u32::from_le_bytes([fpu.0[24], fpu.0[25], fpu.0[26], fpu.0[27]]);
        assert_eq!(fcw, 0x027F);
        assert_eq!(fsw, 0);
        assert_eq!(mxcsr, 0x1F80);
    }
}
