//! Process control block + PEB user view (M4 v1).

use ntabi::KernelResult;

/// Process lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    /// Kernel/init pseudo-process (system).
    System,
    /// Created, threads may run.
    Active,
    /// Exiting (threads being torn down).
    Terminating,
    /// Reaped.
    Terminated,
}

/// Our EPROCESS equivalent (fields the kernel uses today; grows by
/// milestone — see module docs in `lib.rs`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Process {
    /// Kernel-unique process id (0 = system process).
    pub id: u32,
    /// Parent process id (`u32::MAX` for system).
    pub parent_id: u32,
    /// Number of live threads.
    pub thread_count: u32,
    pub state: ProcessState,
    /// Main image base in the process address space (0 for kernel).
    pub image_base: u64,
    /// Pointer to this process's PEB (user view; 0 until M7).
    pub peb: *mut Peb,
    /// CR3 root of the process page tables (0 = kernel tables, M6+).
    pub cr3: u64,
}

impl Process {
    pub const fn new(id: u32, parent_id: u32) -> Self {
        Self {
            id,
            parent_id,
            thread_count: 0,
            state: ProcessState::Active,
            image_base: 0,
            peb: core::ptr::null_mut(),
            cr3: 0,
        }
    }

    pub const fn system() -> Self {
        let mut p = Self::new(0, u32::MAX);
        p.state = ProcessState::System;
        p
    }

    pub fn add_thread(&mut self) {
        self.thread_count += 1;
    }

    pub fn remove_thread(&mut self) -> KernelResult<()> {
        if self.thread_count == 0 {
            return Err(ntabi::NtStatus::INVALID_PARAMETER);
        }
        self.thread_count -= 1;
        Ok(())
    }
}

/// Minimal x64 PEB prefix (offsets are the well-known Win64 ones;
/// only fields M7 will populate are modeled, at their true offsets
/// inside a zeroed 0x30-byte prefix window actually we model the
/// first 0x28 bytes which cover every field below).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Peb {
    /// InheritedAddressSpace @0x00 (u8) + padding to BeingDebugged.
    pub _inherited_address_space: [u8; 2],
    /// BeingDebugged @0x02.
    pub being_debugged: u8,
    /// BitField @0x03 (u8).
    pub _bit_field: u8,
    /// Mutant @0x04 (pointer).
    pub mutant: *mut u8,
    /// ImageBaseAddress @0x10.
    pub image_base_address: u64,
    /// Ldr @0x18 (PEB_LDR_DATA*).
    pub ldr: *mut u8,
    /// ProcessParameters @0x20.
    pub process_parameters: *mut u8,
}

impl Peb {
    pub const fn new() -> Self {
        Self {
            _inherited_address_space: [0; 2],
            being_debugged: 0,
            _bit_field: 0,
            mutant: core::ptr::null_mut(),
            image_base_address: 0,
            ldr: core::ptr::null_mut(),
            process_parameters: core::ptr::null_mut(),
        }
    }
}

const _: () = assert!(core::mem::offset_of!(Peb, being_debugged) == 0x02);
const _: () = assert!(core::mem::offset_of!(Peb, image_base_address) == 0x10);
const _: () = assert!(core::mem::offset_of!(Peb, ldr) == 0x18);
const _: () = assert!(core::mem::offset_of!(Peb, process_parameters) == 0x20);
const _: () = assert!(core::mem::size_of::<Peb>() == 0x28);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_lifecycle_counts() {
        let mut p = Process::new(42, 4);
        assert_eq!(p.state, ProcessState::Active);
        p.add_thread();
        p.add_thread();
        assert_eq!(p.thread_count, 2);
        p.remove_thread().unwrap();
        p.remove_thread().unwrap();
        assert!(p.remove_thread().is_err());
        let sys = Process::system();
        assert_eq!(sys.id, 0);
        assert_eq!(sys.state, ProcessState::System);
    }

    #[test]
    fn peb_offsets_are_win64() {
        let peb = Peb::new();
        assert_eq!(peb.being_debugged, 0);
        assert!(peb.ldr.is_null());
    }
}
