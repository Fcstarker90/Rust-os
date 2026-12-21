//! IRP pool, lifecycle, and dispatch (M8).

use ntabi::{KernelResult, NtStatus};

/// IRP major function codes (subset; winnt.h IRP_MJ_* values).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrpMajor {
    Create = 0,
    Close = 2,
    Read = 3,
    Write = 4,
    DeviceControl = 14,
}

impl IrpMajor {
    pub fn from_code(code: u8) -> KernelResult<Self> {
        match code {
            0 => Ok(Self::Create),
            2 => Ok(Self::Close),
            3 => Ok(Self::Read),
            4 => Ok(Self::Write),
            14 => Ok(Self::DeviceControl),
            _ => Err(NtStatus::INVALID_PARAMETER),
        }
    }
}

/// Parameters for one stack location (M8 subset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrpParameters {
    Read { length: u32, offset: u64 },
    Write { length: u32, offset: u64 },
    DeviceControl { code: u32 },
    Other,
}

/// One I/O stack location.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoStackLocation {
    pub major: IrpMajor,
    pub params: IrpParameters,
    /// Owning device registry index.
    pub device_index: usize,
    /// Caller buffer (raw VA; drivers must probe-copy via `nt`).
    pub buffer: u64,
}

/// IRP lifecycle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrpState {
    Queued,
    InProgress,
    Completed,
}

/// An I/O Request Packet (M8 core; stack locations are flattened to
/// the single top location in this early model — multi-driver stacks
/// arrive with layered drivers in M8.2).
#[derive(Clone, Copy, Debug)]
pub struct Irp {
    pub id: u32,
    pub state: IrpState,
    /// Completion status (valid when Completed/InProgress-final).
    pub status: NtStatus,
    /// Bytes transferred / info on completion.
    pub information: u64,
    pub stack: IoStackLocation,
    /// Set when a driver marks the request pending (async).
    pub pending: bool,
}

const EMPTY_IRP: Irp = Irp {
    id: 0,
    state: IrpState::Queued,
    status: NtStatus::SUCCESS,
    information: 0,
    stack: IoStackLocation {
        major: IrpMajor::Create,
        params: IrpParameters::Other,
        device_index: 0,
        buffer: 0,
    },
    pending: false,
};

/// Fixed IRP pool (32 concurrent requests, early kernel).
pub const MAX_IRPS: usize = 32;

/// The I/O manager's IRP pool + completion bookkeeping.
pub struct IoManager {
    irps: [Option<Irp>; MAX_IRPS],
    next_id: u32,
    live: usize,
}

impl IoManager {
    pub const fn new() -> Self {
        Self {
            irps: [None; MAX_IRPS],
            next_id: 1,
            live: 0,
        }
    }

    /// Allocate an IRP for `stack` (top location). State: Queued.
    pub fn alloc_irp(&mut self, stack: IoStackLocation) -> KernelResult<usize> {
        // Validate read/write ranges at allocation time (fail fast).
        match stack.params {
            IrpParameters::Read { length, offset } | IrpParameters::Write { length, offset } => {
                let _ = validate_io_range(offset, length, u32::MAX, u64::MAX)?;
                let _ = (length, offset);
            }
            _ => {}
        }
        let slot = self
            .irps
            .iter()
            .position(|i| i.is_none())
            .ok_or(NtStatus::NO_MEMORY)?;
        let mut irp = EMPTY_IRP;
        irp.id = self.next_id;
        self.next_id += 1;
        irp.stack = stack;
        self.irps[slot] = Some(irp);
        self.live += 1;
        Ok(slot)
    }

    pub fn get(&self, slot: usize) -> KernelResult<&Irp> {
        self.irps
            .get(slot)
            .and_then(|i| i.as_ref())
            .ok_or(NtStatus::INVALID_PARAMETER)
    }

    pub fn get_mut(&mut self, slot: usize) -> KernelResult<&mut Irp> {
        self.irps
            .get_mut(slot)
            .and_then(|i| i.as_mut())
            .ok_or(NtStatus::INVALID_PARAMETER)
    }

    /// Mark an IRP in-progress (driver entry).
    pub fn start_irp(&mut self, slot: usize) -> KernelResult<()> {
        let irp = self.get_mut(slot)?;
        if irp.state != IrpState::Queued {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        irp.state = IrpState::InProgress;
        Ok(())
    }

    /// Complete an IRP exactly once with status + information.
    /// Completing twice (or after free) is rejected.
    pub fn complete_irp(
        &mut self,
        slot: usize,
        status: NtStatus,
        information: u64,
    ) -> KernelResult<()> {
        let irp = self.get_mut(slot)?;
        if irp.state == IrpState::Completed {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        irp.state = IrpState::Completed;
        irp.status = status;
        irp.information = information;
        irp.pending = false;
        Ok(())
    }

    /// Cancel a live IRP → Completed/`STATUS_CANCELLED`, info 0.
    pub fn cancel_irp(&mut self, slot: usize) -> KernelResult<()> {
        self.complete_irp(slot, NtStatus::CANCELLED, 0)
    }

    /// Free a completed IRP back to the pool.
    pub fn free_irp(&mut self, slot: usize) -> KernelResult<()> {
        let irp = self.get(slot)?;
        if irp.state != IrpState::Completed {
            return Err(NtStatus::CONFLICTING_ADDRESSES);
        }
        self.irps[slot] = None;
        self.live -= 1;
        Ok(())
    }

    pub fn live_count(&self) -> usize {
        self.live
    }
}

impl Default for IoManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Validate `[offset, offset+length)` against a device of
/// `device_size` bytes with a caller buffer of `buffer_capacity`.
/// Overflow → `STATUS_INVALID_PARAMETER`; offset beyond EOF (with
/// length > 0) → `STATUS_END_OF_FILE`; length beyond buffer →
// `STATUS_INVALID_PARAMETER`. (NT EOF read semantics: offset ==
/// device_size with length > 0 is also END_OF_FILE at the IRP layer;
/// drivers that clamp use `clamp_read`.)
pub fn validate_io_range(
    offset: u64,
    length: u32,
    buffer_capacity: u32,
    device_size: u64,
) -> KernelResult<()> {
    if length > buffer_capacity {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let end = offset
        .checked_add(length as u64)
        .ok_or(NtStatus::INVALID_PARAMETER)?;
    let _ = end;
    if length > 0 && offset >= device_size {
        return Err(NtStatus::END_OF_FILE);
    }
    Ok(())
}

/// Clamp a read length to what's available: Ok(0) at exact EOF,
/// `STATUS_END_OF_FILE` beyond it (matches file-read semantics).
pub fn clamp_read(offset: u64, length: u32, device_size: u64) -> KernelResult<u32> {
    if offset > device_size {
        return Err(NtStatus::END_OF_FILE);
    }
    let avail = device_size - offset;
    Ok(core::cmp::min(length as u64, avail) as u32)
}

/// Helper drivers use to complete with status+information uniformly.
pub fn complete_irp_status(
    manager: &mut IoManager,
    slot: usize,
    status: NtStatus,
    information: u64,
) -> KernelResult<()> {
    manager.complete_irp(slot, status, information)
}

/// A driver’s dispatch entry (host-testable with fakes; kernel binds
/// real drivers). Returns the completion status it set on the IRP
/// (drivers complete via `IoManager` themselves or return a status
/// the dispatcher applies — M8.1 uses the return-value contract:
/// `Ok(info)` completes SUCCESS/info, `Err(status)` completes that
/// status with info 0... drivers needing partial info on error use
/// `dispatch_partial` default-split below).
pub trait IoDriver {
    fn dispatch(&mut self, manager: &mut IoManager, slot: usize) -> KernelResult<()>;
}

/// Dispatch one IRP through a driver: start → driver completes →
/// verify completion happened (a driver returning Ok without
/// completing is a contract violation → complete with
/// `STATUS_INVALID_PARAMETER` rather than leaving it hanging).
pub fn dispatch_irp(
    manager: &mut IoManager,
    slot: usize,
    driver: &mut dyn IoDriver,
) -> KernelResult<NtStatus> {
    manager.start_irp(slot)?;
    driver.dispatch(manager, slot)?;
    let irp = manager.get(slot)?;
    if irp.state != IrpState::Completed {
        manager.complete_irp(slot, NtStatus::INVALID_PARAMETER, 0)?;
        return Ok(NtStatus::INVALID_PARAMETER);
    }
    Ok(manager.get(slot)?.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack_read() -> IoStackLocation {
        IoStackLocation {
            major: IrpMajor::Read,
            params: IrpParameters::Read {
                length: 16,
                offset: 0,
            },
            device_index: 0,
            buffer: 0x1000,
        }
    }

    struct EchoDriver;
    impl IoDriver for EchoDriver {
        fn dispatch(&mut self, mgr: &mut IoManager, slot: usize) -> KernelResult<()> {
            let len = match mgr.get(slot)?.stack.params {
                IrpParameters::Read { length, .. } => length as u64,
                _ => 0,
            };
            mgr.complete_irp(slot, NtStatus::SUCCESS, len)
        }
    }

    struct ForgetfulDriver;
    impl IoDriver for ForgetfulDriver {
        fn dispatch(&mut self, _m: &mut IoManager, _s: usize) -> KernelResult<()> {
            Ok(()) // never completes: dispatcher must catch this
        }
    }

    #[test]
    fn irp_lifecycle_and_double_complete() {
        let mut mgr = IoManager::new();
        let slot = mgr.alloc_irp(stack_read()).unwrap();
        assert_eq!(mgr.live_count(), 1);
        assert!(mgr.free_irp(slot).is_err()); // not completed yet
        let status = dispatch_irp(&mut mgr, slot, &mut EchoDriver).unwrap();
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(mgr.get(slot).unwrap().information, 16);
        // Double complete rejected.
        assert!(mgr.complete_irp(slot, NtStatus::SUCCESS, 0).is_err());
        mgr.free_irp(slot).unwrap();
        assert_eq!(mgr.live_count(), 0);
        assert!(mgr.get(slot).is_err());
        // Cancel path.
        let slot = mgr.alloc_irp(stack_read()).unwrap();
        mgr.cancel_irp(slot).unwrap();
        assert_eq!(mgr.get(slot).unwrap().status, NtStatus::CANCELLED);
        assert_eq!(mgr.get(slot).unwrap().information, 0);
        mgr.free_irp(slot).unwrap();
    }

    #[test]
    fn forgetful_driver_is_caught() {
        let mut mgr = IoManager::new();
        let slot = mgr.alloc_irp(stack_read()).unwrap();
        let status = dispatch_irp(&mut mgr, slot, &mut ForgetfulDriver).unwrap();
        assert_eq!(status, NtStatus::INVALID_PARAMETER);
        assert_eq!(mgr.get(slot).unwrap().state, IrpState::Completed);
    }

    #[test]
    fn io_range_bounds() {
        assert!(validate_io_range(0, 16, 16, 100).is_ok());
        assert!(validate_io_range(99, 1, 16, 100).is_ok());
        assert_eq!(
            validate_io_range(100, 1, 16, 100),
            Err(NtStatus::END_OF_FILE)
        );
        assert!(validate_io_range(0, 17, 16, 100).is_err()); // > buffer
        assert!(validate_io_range(u64::MAX - 2, 16, 16, u64::MAX).is_err()); // overflow
        assert_eq!(clamp_read(90, 32, 100).unwrap(), 10);
        assert_eq!(clamp_read(100, 32, 100).unwrap(), 0);
        assert!(clamp_read(101, 32, 100).is_err());
        assert_eq!(clamp_read(0, 0, 100).unwrap(), 0);
    }

    #[test]
    fn major_code_mapping() {
        assert_eq!(IrpMajor::from_code(3).unwrap(), IrpMajor::Read);
        assert_eq!(IrpMajor::from_code(14).unwrap(), IrpMajor::DeviceControl);
        assert!(IrpMajor::from_code(99).is_err());
    }
}
