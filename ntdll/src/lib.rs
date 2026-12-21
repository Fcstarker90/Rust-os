//! User-mode `ntdll` (M6): thin syscall stubs over the kernel SSDT.
//!
//! Calling convention (frozen with `nt/src/entry.rs`): `rax`=number,
//! args 1–4 in `r10,rdx,r8,r9` (rcx moved to r10 in the stub below),
//! args 5–8 on the user stack at `[rsp+32..]`. `syscall` returns the
//! NTSTATUS in `rax`. This crate is built for user targets; the
//! host-`#[cfg]` stub of `invoke_syscall` exists only so host tests
//! can link — it returns `STATUS_NOT_IMPLEMENTED` and is never part
//! of a target binary.
//!
//! Nt*/Zw* convention (ReactOS/LiberNT `ntdll` convention, semantics
//! only): every `Nt*` stub here is also exported under the `Zw*`
//! name. The `Zw*` name is the kernel-mode-visible alias of the same
//! syscall — identical SSDT number, signature, and calling
//! convention; in user mode it is a thin wrapper delegating directly
//! to the `Nt*` implementation (e.g. `ZwClose` -> `NtClose`).

#![no_std]

use ntabi::{NtStatus, UnicodeString};

/// Frozen SSDT numbers (mirror of `nt::ssdt::number`; ABI_MAP.md §1
/// is the single source of truth both sides are checked against).
pub mod number {
    pub const ALLOCATE_VIRTUAL_MEMORY: u32 = 0;
    pub const WRITE_FILE: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const FREE_VIRTUAL_MEMORY: u32 = 3;
    pub const TERMINATE_PROCESS: u32 = 4;
    pub const OPEN_KEY: u32 = 5;
    pub const QUERY_VALUE_KEY: u32 = 6;
    pub const SET_VALUE_KEY: u32 = 7;
    pub const READ_FILE: u32 = 8;
    pub const QUERY_TICK_COUNT: u32 = 9;
    pub const GET_LOCAL_TIME: u32 = 17;
}

/// `SYSTEMTIME` (x64 layout subset; 8×u16: year, month, day of
/// week, day, hour, minute, second, milliseconds).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

/// `MEM_*` allocation types (mirror of `nt::vm::alloc_type`).
pub mod mem {
    pub const COMMIT: u32 = 0x1000;
    pub const RESERVE: u32 = 0x2000;
    pub const RELEASE: u32 = 0x8000;
}

/// User-side `IO_STATUS_BLOCK` (x64 layout; mirror of kernel's).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct IoStatusBlock {
    pub information: u64,
    pub status: i32,
    pub _reserved: u32,
}

const _: () = assert!(core::mem::size_of::<IoStatusBlock>() == 16);
const _: () = assert!(core::mem::offset_of!(IoStatusBlock, status) == 8);

impl IoStatusBlock {
    pub fn status(&self) -> NtStatus {
        NtStatus::from_u32(self.status as u32)
    }
}

/// Raw syscall invocation (arch boundary; see module docs).
///
/// On target builds this executes the `syscall` instruction. The
/// host stub (non-target builds) returns `STATUS_NOT_IMPLEMENTED`.
#[cfg(any(target_os = "none", target_os = "uefi"))]
pub fn invoke_syscall(
    number: u32,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
) -> NtStatus {
    let raw: u32;
    let _clobber_rcx: u64;
    let _clobber_r11: u64;
    // SAFETY: syscall instruction with args in the frozen registers;
    // stack args 5..8 placed in the 64-byte shadow+arg area we reserve
    // (rsp+32..rsp+63; target has the red zone disabled, and we
    // allocate explicitly regardless). rcx/r11 are saved/restored by
    // the CPU per spec and declared as clobbered below. a5..a8 travel
    // in declared input registers (compiler preserves callee-saved).
    unsafe {
        core::arch::asm!(
            "sub rsp, 64",
            "mov [rsp + 32], rsi",
            "mov [rsp + 40], rdi",
            "mov [rsp + 48], r12",
            "mov [rsp + 56], r13",
            "mov r10, rcx",
            "mov eax, r14d",
            "syscall",
            "add rsp, 64",
            in("r14") number,
            inout("rcx") a1 => _clobber_rcx,
            in("rdx") a2,
            in("r8") a3,
            in("r9") a4,
            in("rsi") a5,
            in("rdi") a6,
            in("r12") a7,
            in("r13") a8,
            out("rax") raw,
            out("r11") _clobber_r11,
        );
    }
    NtStatus::from_u32(raw)
}

/// Host-only placeholder (never present in target binaries).
#[cfg(not(any(target_os = "none", target_os = "uefi")))]
pub fn invoke_syscall(
    _number: u32,
    _a1: u64,
    _a2: u64,
    _a3: u64,
    _a4: u64,
    _a5: u64,
    _a6: u64,
    _a7: u64,
    _a8: u64,
) -> NtStatus {
    NtStatus::NOT_IMPLEMENTED
}

/// `NtClose(Handle)` — SSDT 2.
pub fn NtClose(handle: u64) -> NtStatus {
    invoke_syscall(number::CLOSE, handle, 0, 0, 0, 0, 0, 0, 0)
}

/// `ZwClose` — same stub (user-mode Zw* shares Nt* in this design).
pub fn ZwClose(handle: u64) -> NtStatus {
    NtClose(handle)
}

/// `OBJECT_ATTRIBUTES` (x64, winnt.h): 48 bytes; mirror of the
/// kernel-side layout in `nt/src/ssdt.rs` (checked there).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ObjectAttributes {
    pub length: u32,
    pub _pad0: u32,
    pub root_directory: u64,
    pub object_name: *const UnicodeString,
    pub attributes: u32,
    pub _pad1: u32,
    pub security_descriptor: u64,
    pub security_quality_of_context: u64,
}

const _: () = assert!(core::mem::size_of::<ObjectAttributes>() == 48);
const _: () = assert!(core::mem::offset_of!(ObjectAttributes, object_name) == 16);

impl ObjectAttributes {
    /// Convenience constructor for a named object with no root
    /// directory / security descriptor (the common kernel-open shape).
    pub fn new_named(name: *const UnicodeString) -> Self {
        Self {
            length: 48,
            object_name: name,
            ..Default::default()
        }
    }
}

/// `NtOpenKey(KeyHandle*, DesiredAccess, ObjectAttributes*)` — SSDT 5.
///
/// # Safety invariants
/// `key_handle` must be writable for 8 bytes; `object_attributes`
/// readable for 48 bytes (its `object_name` UNICODE_STRING buffer
/// readable for `length` bytes) for the call.
pub unsafe fn NtOpenKey(
    key_handle: *mut u64,
    desired_access: u32,
    object_attributes: *const ObjectAttributes,
) -> NtStatus {
    invoke_syscall(
        number::OPEN_KEY,
        key_handle as u64,
        desired_access as u64,
        object_attributes as u64,
        0,
        0,
        0,
        0,
        0,
    )
}

/// `ZwOpenKey` — `Zw*` alias of [`NtOpenKey`] (same SSDT 5 stub).
///
/// # Safety invariants
/// Same as [`NtOpenKey`].
pub unsafe fn ZwOpenKey(
    key_handle: *mut u64,
    desired_access: u32,
    object_attributes: *const ObjectAttributes,
) -> NtStatus {
    // SAFETY: caller upholds NtOpenKey's invariants, passed through.
    unsafe { NtOpenKey(key_handle, desired_access, object_attributes) }
}

/// `NtQueryValueKey` — SSDT 6 (KeyHandle, KeyName*, Class, Info*,
/// Length, ResultLength*).
///
/// # Safety invariants
/// `key_name` (if non-null) readable; `info` writable for `length`
/// bytes; `result_length` (if non-null) writable for 4 bytes.
pub unsafe fn NtQueryValueKey(
    handle: u64,
    key_name: *const UnicodeString,
    class: u32,
    info: *mut u8,
    length: u32,
    result_length: *mut u32,
) -> NtStatus {
    invoke_syscall(
        number::QUERY_VALUE_KEY,
        handle,
        key_name as u64,
        class as u64,
        info as u64,
        length as u64,
        result_length as u64,
        0,
        0,
    )
}

/// `ZwQueryValueKey` — `Zw*` alias of [`NtQueryValueKey`] (SSDT 6).
///
/// # Safety invariants
/// Same as [`NtQueryValueKey`].
pub unsafe fn ZwQueryValueKey(
    handle: u64,
    key_name: *const UnicodeString,
    class: u32,
    info: *mut u8,
    length: u32,
    result_length: *mut u32,
) -> NtStatus {
    // SAFETY: caller upholds NtQueryValueKey's invariants, passed through.
    unsafe { NtQueryValueKey(handle, key_name, class, info, length, result_length) }
}

/// `NtSetValueKey` — SSDT 7 (KeyHandle, ValueName*, TitleIndex, Type,
/// Data*, DataSize).
///
/// # Safety invariants
/// `value_name` readable; `data` readable for `data_size` bytes.
pub unsafe fn NtSetValueKey(
    handle: u64,
    value_name: *const UnicodeString,
    title_index: u32,
    ty: u32,
    data: *const u8,
    data_size: u32,
) -> NtStatus {
    invoke_syscall(
        number::SET_VALUE_KEY,
        handle,
        value_name as u64,
        title_index as u64,
        ty as u64,
        data as u64,
        data_size as u64,
        0,
        0,
    )
}

/// `ZwSetValueKey` — `Zw*` alias of [`NtSetValueKey`] (SSDT 7).
///
/// # Safety invariants
/// Same as [`NtSetValueKey`].
pub unsafe fn ZwSetValueKey(
    handle: u64,
    value_name: *const UnicodeString,
    title_index: u32,
    ty: u32,
    data: *const u8,
    data_size: u32,
) -> NtStatus {
    // SAFETY: caller upholds NtSetValueKey's invariants, passed through.
    unsafe { NtSetValueKey(handle, value_name, title_index, ty, data, data_size) }
}

/// `NtTerminateProcess(ProcessHandle, ExitStatus)` — SSDT 4.
/// `(HANDLE)-1` terminates the calling process.
pub fn NtTerminateProcess(process_handle: u64, exit_status: i32) -> NtStatus {
    invoke_syscall(
        number::TERMINATE_PROCESS,
        process_handle,
        exit_status as u64,
        0,
        0,
        0,
        0,
        0,
        0,
    )
}

/// `ZwTerminateProcess` — `Zw*` alias of [`NtTerminateProcess`]
/// (same SSDT 4 stub; see module docs).
pub fn ZwTerminateProcess(process_handle: u64, exit_status: i32) -> NtStatus {
    NtTerminateProcess(process_handle, exit_status)
}

/// `NtWriteFile` — SSDT 1 (synchronous subset; see `ABI_MAP.md`).
///
/// # Safety invariants
/// `buffer` must be readable for `length` bytes and `io_status`
/// (if non-null) writable for 16 bytes for the call duration.
pub unsafe fn NtWriteFile(
    handle: u64,
    buffer: *const u8,
    length: u32,
    io_status: *mut IoStatusBlock,
) -> NtStatus {
    invoke_syscall(
        number::WRITE_FILE,
        handle,
        0,
        0,
        0,
        io_status as u64,
        buffer as u64,
        length as u64,
        0,
    )
}

/// `ZwWriteFile` — `Zw*` alias of [`NtWriteFile`] (same SSDT 1 stub).
///
/// # Safety invariants
/// Same as [`NtWriteFile`]: `buffer` readable for `length` bytes;
/// `io_status` (if non-null) writable for 16 bytes for the call.
pub unsafe fn ZwWriteFile(
    handle: u64,
    buffer: *const u8,
    length: u32,
    io_status: *mut IoStatusBlock,
) -> NtStatus {
    // SAFETY: caller upholds NtWriteFile's invariants, which this
    // wrapper passes through unchanged.
    unsafe { NtWriteFile(handle, buffer, length, io_status) }
}

/// `NtReadFile` — SSDT 8. `length` is in/out (in: capacity,
/// out: bytes read) mirroring the kernel handler contract.
///
/// # Safety invariants
/// `buffer` writable for `*length` bytes; `length`/`io_status`
/// valid pointers for the call.
pub unsafe fn NtReadFile(
    handle: u64,
    buffer: *mut u8,
    io_status: *mut IoStatusBlock,
    length: *mut u32,
) -> NtStatus {
    invoke_syscall(
        number::READ_FILE,
        handle,
        0,
        0,
        0,
        io_status as u64,
        buffer as u64,
        0,
        length as u64,
    )
}

/// `ZwReadFile` — `Zw*` alias of [`NtReadFile`] (same SSDT 8 stub).
///
/// # Safety invariants
/// Same as [`NtReadFile`]: `buffer` writable for `*length` bytes;
/// `length`/`io_status` valid pointers for the call.
pub unsafe fn ZwReadFile(
    handle: u64,
    buffer: *mut u8,
    io_status: *mut IoStatusBlock,
    length: *mut u32,
) -> NtStatus {
    // SAFETY: caller upholds NtReadFile's invariants, passed through.
    unsafe { NtReadFile(handle, buffer, io_status, length) }
}

/// `NtQueryTickCount` — SSDT 9 (internal): monotonic millisecond
/// tick count. Low 32 bits are returned in the status register;
/// if `out_ms` is non-null it also receives the full u64 value
/// via one probed copy. Backs synthetic kernel32 `GetTickCount`.
///
/// # Safety invariants
/// `out_ms` must be null or a valid writable user pointer to
/// `u64` for the call.
pub unsafe fn NtQueryTickCount(out_ms: *mut u64) -> NtStatus {
    invoke_syscall(number::QUERY_TICK_COUNT, out_ms as u64, 0, 0, 0, 0, 0, 0, 0)
}

/// `ZwQueryTickCount` — `Zw*` alias of [`NtQueryTickCount`]
/// (same SSDT 9 stub).
///
/// # Safety invariants
/// Same as [`NtQueryTickCount`]: `out_ms` writable `u64` pointer.
pub unsafe fn ZwQueryTickCount(out_ms: *mut u64) -> NtStatus {
    // SAFETY: caller upholds NtQueryTickCount's invariants.
    unsafe { NtQueryTickCount(out_ms) }
}

/// `NtGetLocalTime` — SSDT 17 (internal): writes a 16-byte
/// SYSTEMTIME to `out` (1-second resolution source).
///
/// # Safety invariants
/// `out` must be a valid writable user pointer to
/// `SystemTime` (16 bytes) for the call.
pub unsafe fn NtGetLocalTime(out: *mut SystemTime) -> NtStatus {
    invoke_syscall(number::GET_LOCAL_TIME, out as u64, 0, 0, 0, 0, 0, 0, 0)
}

/// `ZwGetLocalTime` — `Zw*` alias of [`NtGetLocalTime`]
/// (same SSDT 17 stub).
///
/// # Safety invariants
/// Same as [`NtGetLocalTime`]: `out` writable `SystemTime`.
pub unsafe fn ZwGetLocalTime(out: *mut SystemTime) -> NtStatus {
    // SAFETY: caller upholds NtGetLocalTime's invariants.
    unsafe { NtGetLocalTime(out) }
}

/// `NtAllocateVirtualMemory` — SSDT 0.
///
/// # Safety invariants
/// `base_address`/`region_size` must be valid writable user pointers
/// to `u64` for the call.
pub unsafe fn NtAllocateVirtualMemory(
    process_handle: u64,
    base_address: *mut u64,
    region_size: *mut u64,
    allocation_type: u32,
    protect: u32,
) -> NtStatus {
    invoke_syscall(
        number::ALLOCATE_VIRTUAL_MEMORY,
        process_handle,
        base_address as u64,
        0,
        region_size as u64,
        allocation_type as u64,
        protect as u64,
        0,
        0,
    )
}

/// `ZwAllocateVirtualMemory` — `Zw*` alias of
/// [`NtAllocateVirtualMemory`] (same SSDT 0 stub).
///
/// # Safety invariants
/// Same as [`NtAllocateVirtualMemory`]: `base_address`/`region_size`
/// valid writable user pointers to `u64` for the call.
pub unsafe fn ZwAllocateVirtualMemory(
    process_handle: u64,
    base_address: *mut u64,
    region_size: *mut u64,
    allocation_type: u32,
    protect: u32,
) -> NtStatus {
    // SAFETY: caller upholds NtAllocateVirtualMemory's invariants,
    // passed through unchanged.
    unsafe {
        NtAllocateVirtualMemory(
            process_handle,
            base_address,
            region_size,
            allocation_type,
            protect,
        )
    }
}

/// `NtFreeVirtualMemory` — SSDT 3.
///
/// # Safety invariants
/// `base_address`/`region_size` as above.
pub unsafe fn NtFreeVirtualMemory(
    process_handle: u64,
    base_address: *mut u64,
    region_size: *mut u64,
    free_type: u32,
) -> NtStatus {
    invoke_syscall(
        number::FREE_VIRTUAL_MEMORY,
        process_handle,
        base_address as u64,
        region_size as u64,
        free_type as u64,
        0,
        0,
        0,
        0,
    )
}

/// `ZwFreeVirtualMemory` — `Zw*` alias of [`NtFreeVirtualMemory`]
/// (same SSDT 3 stub).
///
/// # Safety invariants
/// Same as [`NtFreeVirtualMemory`]: `base_address`/`region_size`
/// valid writable user pointers to `u64` for the call.
pub unsafe fn ZwFreeVirtualMemory(
    process_handle: u64,
    base_address: *mut u64,
    region_size: *mut u64,
    free_type: u32,
) -> NtStatus {
    // SAFETY: caller upholds NtFreeVirtualMemory's invariants,
    // passed through unchanged.
    unsafe { NtFreeVirtualMemory(process_handle, base_address, region_size, free_type) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_frozen_and_distinct() {
        let all = [
            number::ALLOCATE_VIRTUAL_MEMORY,
            number::WRITE_FILE,
            number::CLOSE,
            number::FREE_VIRTUAL_MEMORY,
            number::TERMINATE_PROCESS,
        ];
        assert_eq!(all, [0, 1, 2, 3, 4]);
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }
    }

    #[test]
    fn io_status_block_layout() {
        let mut iosb = IoStatusBlock::default();
        iosb.information = 5;
        iosb.status = NtStatus::SUCCESS.to_u32() as i32;
        assert_eq!(iosb.status(), NtStatus::SUCCESS);
        assert_eq!(core::mem::size_of::<IoStatusBlock>(), 16);
    }

    #[test]
    fn zw_aliases_have_identical_signatures_to_nt() {
        // Compile-only presence + signature identity: assigning both
        // names to the same fn-pointer type fails to compile if a
        // Zw* signature ever drifts from its Nt* counterpart.
        let _: fn(u64) -> NtStatus = NtClose;
        let _: fn(u64) -> NtStatus = ZwClose;
        let _: fn(u64, i32) -> NtStatus = NtTerminateProcess;
        let _: fn(u64, i32) -> NtStatus = ZwTerminateProcess;
        let _: unsafe fn(u64, *const u8, u32, *mut IoStatusBlock) -> NtStatus = NtWriteFile;
        let _: unsafe fn(u64, *const u8, u32, *mut IoStatusBlock) -> NtStatus = ZwWriteFile;
        let _: unsafe fn(u64, *mut u8, *mut IoStatusBlock, *mut u32) -> NtStatus = NtReadFile;
        let _: unsafe fn(u64, *mut u8, *mut IoStatusBlock, *mut u32) -> NtStatus = ZwReadFile;
        let _: unsafe fn(u64, *mut u64, *mut u64, u32, u32) -> NtStatus = NtAllocateVirtualMemory;
        let _: unsafe fn(u64, *mut u64, *mut u64, u32, u32) -> NtStatus = ZwAllocateVirtualMemory;
        let _: unsafe fn(u64, *mut u64, *mut u64, u32) -> NtStatus = NtFreeVirtualMemory;
        let _: unsafe fn(u64, *mut u64, *mut u64, u32) -> NtStatus = ZwFreeVirtualMemory;
    }

    #[cfg(not(any(target_os = "none", target_os = "uefi")))]
    #[test]
    fn zw_aliases_match_nt_on_host() {
        // Host `invoke_syscall` ignores its args and returns
        // NOT_IMPLEMENTED, so each Zw* must observe the same result
        // as its Nt* counterpart for identical inputs.
        assert_eq!(ZwClose(0x1234), NtClose(0x1234));
        assert_eq!(ZwTerminateProcess(0x1234, 7), NtTerminateProcess(0x1234, 7));
        let mut buf = [0u8; 8];
        let mut iosb = IoStatusBlock::default();
        let mut len: u32 = buf.len() as u32;
        let mut base: u64 = 0;
        let mut size: u64 = 0x1000;
        // SAFETY: all pointer args are valid locals satisfying each
        // stub's contract; the host stub never dereferences them.
        unsafe {
            assert_eq!(
                ZwWriteFile(0x1234, buf.as_ptr(), len, &mut iosb),
                NtWriteFile(0x1234, buf.as_ptr(), len, &mut iosb)
            );
            assert_eq!(
                ZwReadFile(0x1234, buf.as_mut_ptr(), &mut iosb, &mut len),
                NtReadFile(0x1234, buf.as_mut_ptr(), &mut iosb, &mut len)
            );
            assert_eq!(
                ZwAllocateVirtualMemory(
                    0x1234,
                    &mut base,
                    &mut size,
                    mem::RESERVE | mem::COMMIT,
                    0x02,
                ),
                NtAllocateVirtualMemory(
                    0x1234,
                    &mut base,
                    &mut size,
                    mem::RESERVE | mem::COMMIT,
                    0x02,
                )
            );
            assert_eq!(
                ZwFreeVirtualMemory(0x1234, &mut base, &mut size, mem::RELEASE),
                NtFreeVirtualMemory(0x1234, &mut base, &mut size, mem::RELEASE)
            );
        }
    }

    #[test]
    fn key_numbers_are_frozen_and_distinct() {
        assert_eq!(number::OPEN_KEY, 5);
        assert_eq!(number::QUERY_VALUE_KEY, 6);
        assert_eq!(number::SET_VALUE_KEY, 7);
        let _: unsafe fn(*mut u64, u32, *const ObjectAttributes) -> NtStatus = NtOpenKey;
        let _: unsafe fn(*mut u64, u32, *const ObjectAttributes) -> NtStatus = ZwOpenKey;
        let _: unsafe fn(u64, *const UnicodeString, u32, *mut u8, u32, *mut u32) -> NtStatus =
            NtQueryValueKey;
        let _: unsafe fn(u64, *const UnicodeString, u32, *mut u8, u32, *mut u32) -> NtStatus =
            ZwQueryValueKey;
        let _: unsafe fn(u64, *const UnicodeString, u32, u32, *const u8, u32) -> NtStatus =
            NtSetValueKey;
        let _: unsafe fn(u64, *const UnicodeString, u32, u32, *const u8, u32) -> NtStatus =
            ZwSetValueKey;
        assert_eq!(core::mem::size_of::<ObjectAttributes>(), 48);
    }

    #[cfg(not(any(target_os = "none", target_os = "uefi")))]
    #[test]
    fn key_zw_aliases_match_nt_on_host() {
        let mut handle: u64 = 0;
        let mut units = [b'X' as u16; 4];
        let name = UnicodeString {
            length: 8,
            maximum_length: 8,
            buffer: units.as_mut_ptr(),
        };
        let oa = ObjectAttributes::new_named(&name);
        let mut info = [0u8; 64];
        let mut result_len: u32 = 0;
        let data = b"v";
        // SAFETY: all pointer args are valid locals satisfying each
        // stub's contract; the host stub never dereferences them.
        unsafe {
            assert_eq!(
                ZwOpenKey(&mut handle, 0x20019, &oa),
                NtOpenKey(&mut handle, 0x20019, &oa)
            );
            assert_eq!(
                ZwQueryValueKey(0x1234, &name, 0, info.as_mut_ptr(), 64, &mut result_len),
                NtQueryValueKey(0x1234, &name, 0, info.as_mut_ptr(), 64, &mut result_len)
            );
            assert_eq!(
                ZwSetValueKey(0x1234, &name, 0, 1, data.as_ptr(), data.len() as u32),
                NtSetValueKey(0x1234, &name, 0, 1, data.as_ptr(), data.len() as u32)
            );
        }
    }

    #[test]
    fn host_invoke_is_explicit_not_implemented() {
        // On host builds invoke_syscall is the documented placeholder.
        #[cfg(not(any(target_os = "none", target_os = "uefi")))]
        assert_eq!(NtClose(0x1234), NtStatus::NOT_IMPLEMENTED);
    }
}
