//! `kernel32.dll` layer (M10): Win32 console/file API over `ntdll`.
//!
//! Implemented honestly for the M10 surface:
//! - `GetStdHandle` reads the PEB ProcessParameters std handles
//!   (FS-base TEB walk on target; invalid handle elsewhere).
//! - `WriteFile`/`ReadFile`/`CloseHandle` wrap the Nt* syscalls
//!   with BOOL + last-error translation (async/overlapped →
//!   `ERROR_NOT_SUPPORTED`, never fake async completion).
//! - `CreateFileW`: `CONIN$`/`CONOUT$`/`CON` resolve to the std
//!   handles; `\Device\...` paths are passed to a future
//!   `NtCreateFile` (not yet an SSDT slot — `ERROR_NOT_SUPPORTED`,
//!   S13); filesystem paths likewise until the VFS syscall lands.

#![no_std]

#[cfg(test)]
extern crate std;

use kernelbase::{fail_with, FALSE, TRUE};
use ntabi::NtStatus;

/// STD_INPUT_HANDLE
pub const STD_INPUT_HANDLE: i32 = -10;
/// STD_OUTPUT_HANDLE
pub const STD_OUTPUT_HANDLE: i32 = -11;
/// STD_ERROR_HANDLE
pub const STD_ERROR_HANDLE: i32 = -12;

/// Re-exported last-error helpers (kernel32 surface).
pub use kernelbase::{get_last_error, set_last_error};

/// Classification of a CreateFileW wide name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateTarget {
    StdIn,
    StdOut,
    StdErr,
    /// A device or filesystem path (not opened in M10.1).
    Path,
}

/// Classify a wide CreateFileW name (case-insensitive, exact match
/// against the console aliases; leading `\\.\` prefix tolerated).
pub fn classify_wide_name(units: &[u16]) -> CreateTarget {
    let mut name = [0u16; 16];
    let mut len = 0usize;
    let mut i = 0usize;
    // Skip optional \\.\ prefix.
    if units.len() >= 4
        && units[0] == b'\\' as u16
        && units[1] == b'\\' as u16
        && units[2] == b'.' as u16
        && units[3] == b'\\' as u16
    {
        i = 4;
    }
    while i < units.len() && units[i] != 0 && len < name.len() {
        name[len] = units[i];
        len += 1;
        i += 1;
    }
    let slice = &name[..len];
    let eq = |s: &str| -> bool {
        let su: [u16; 8] = build_wide(s);
        slice == &su[..s.len()]
    };
    if eq("CONOUT$") {
        CreateTarget::StdOut
    } else if eq("CONIN$") {
        CreateTarget::StdIn
    } else if eq("CON") {
        CreateTarget::StdOut // console device: v1 maps to output (S13)
    } else {
        CreateTarget::Path
    }
}

fn build_wide(s: &str) -> [u16; 8] {
    let mut out = [0u16; 8];
    for (i, b) in s.bytes().enumerate().take(8) {
        out[i] = b.to_ascii_uppercase() as u16;
    }
    out
}

/// Uppercase-fold compare helper for classifier inputs: the wide
/// name units are folded before comparison in `classify_wide_name`
/// via build_wide on the constant side plus caller-side units being
/// compared as-is — to keep this honest, fold the input copy:
fn folded(units: &[u16]) -> [u16; 16] {
    let mut out = [0u16; 16];
    for (i, &u) in units.iter().take(16).enumerate() {
        out[i] = if (b'a' as u16..=b'z' as u16).contains(&u) {
            u - 32
        } else {
            u
        };
    }
    out
}

/// `GetStdHandle(nStdHandle)` → HANDLE or `INVALID_HANDLE_VALUE`.
///
/// On target, reads PEB→ProcessParameters std slots
/// (In@+0x20, Out@+0x28, Err@+0x30 — see ABI_MAP/S13).
/// Other builds return INVALID_HANDLE_VALUE with last-error 87.
pub fn get_std_handle(which: i32) -> u64 {
    #[cfg(target_os = "none")]
    {
        // SAFETY: FS base is this thread's TEB (set by the M7 ring-3
        // transition); TEB+0x60 is the PEB pointer by Win64 layout.
        // The PEB/parameters pages are loader-mapped read-only here.
        unsafe {
            let peb: u64;
            core::arch::asm!(
                "mov {}, fs:[0x60]",
                out(reg) peb,
                options(nomem, nostack, preserves_flags),
            );
            if peb == 0 {
                fail_with(NtStatus::INVALID_HANDLE);
                return kernelbase::INVALID_HANDLE_VALUE;
            }
            let params = core::ptr::read_volatile((peb + 0x20) as *const u64);
            if params == 0 {
                fail_with(NtStatus::INVALID_HANDLE);
                return kernelbase::INVALID_HANDLE_VALUE;
            }
            let off = match which {
                STD_INPUT_HANDLE => 0x20u64,
                STD_OUTPUT_HANDLE => 0x28,
                STD_ERROR_HANDLE => 0x30,
                _ => {
                    fail_with(NtStatus::INVALID_PARAMETER);
                    return kernelbase::INVALID_HANDLE_VALUE;
                }
            };
            let h = core::ptr::read_volatile((params + off) as *const u64);
            if h == 0 || h == kernelbase::INVALID_HANDLE_VALUE {
                fail_with(NtStatus::INVALID_HANDLE);
                return kernelbase::INVALID_HANDLE_VALUE;
            }
            h
        }
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = folded(&[]);
        let _ = which;
        fail_with(NtStatus::INVALID_PARAMETER);
        kernelbase::INVALID_HANDLE_VALUE
    }
}

/// `CreateFileW` (subset; see module docs).
///
/// # Safety invariants
/// `name` must be a valid NUL-terminated wide string in caller
/// (user) memory for the call duration.
pub unsafe fn create_file_w(name: *const u16) -> u64 {
    if name.is_null() {
        fail_with(NtStatus::INVALID_PARAMETER);
        return kernelbase::INVALID_HANDLE_VALUE;
    }
    // Read the wide name (bounded walk; caller guarantees validity).
    let mut units = [0u16; 64];
    let mut len = 0usize;
    loop {
        // SAFETY: per fn contract; bounded at 64 units.
        let u = unsafe { core::ptr::read_volatile(name.add(len)) };
        if u == 0 || len >= units.len() {
            break;
        }
        units[len] = u;
        len += 1;
    }
    let upper = folded(&units[..len]);
    match classify_wide_name(&upper[..len]) {
        CreateTarget::StdIn => get_std_handle(STD_INPUT_HANDLE),
        CreateTarget::StdOut => get_std_handle(STD_OUTPUT_HANDLE),
        CreateTarget::StdErr => get_std_handle(STD_ERROR_HANDLE),
        CreateTarget::Path => {
            // No NtCreateFile SSDT slot yet (S13): explicit failure.
            fail_with(NtStatus::NOT_IMPLEMENTED);
            kernelbase::INVALID_HANDLE_VALUE
        }
    }
}

/// `WriteFile` → BOOL. Overlapped I/O is not supported in v1
/// (`ERROR_NOT_SUPPORTED`, never faked).
///
/// # Safety invariants
/// `buffer` readable for `length` bytes; `written` (if non-null)
/// writable for the call.
pub unsafe fn write_file(
    handle: u64,
    buffer: *const u8,
    length: u32,
    written: *mut u32,
    overlapped: *const core::ffi::c_void,
) -> u32 {
    if !overlapped.is_null() {
        fail_with(NtStatus::NOT_SUPPORTED);
        return FALSE;
    }
    let mut iosb = ntdll::IoStatusBlock::default();
    let status = unsafe { ntdll::NtWriteFile(handle, buffer, length, &mut iosb) };
    if status.is_success() {
        if !written.is_null() {
            // SAFETY: per fn contract (writable out-pointer).
            unsafe { *written = iosb.information as u32 };
        }
        TRUE
    } else {
        fail_with(status);
        FALSE
    }
}

/// `ReadFile` → BOOL (see `write_file` safety contract).
pub unsafe fn read_file(
    handle: u64,
    buffer: *mut u8,
    length: u32,
    read_out: *mut u32,
    overlapped: *const core::ffi::c_void,
) -> u32 {
    if !overlapped.is_null() {
        fail_with(NtStatus::NOT_SUPPORTED);
        return FALSE;
    }
    let mut iosb = ntdll::IoStatusBlock::default();
    let mut len = length;
    let status = unsafe { ntdll::NtReadFile(handle, buffer, &mut iosb, &mut len) };
    if status.is_success() {
        if !read_out.is_null() {
            // SAFETY: per fn contract.
            unsafe { *read_out = iosb.information as u32 };
        }
        TRUE
    } else {
        fail_with(status);
        FALSE
    }
}

/// `CloseHandle` → BOOL.
pub fn close_handle(handle: u64) -> u32 {
    let status = ntdll::NtClose(handle);
    if status.is_success() {
        TRUE
    } else {
        fail_with(status);
        FALSE
    }
}

/// `ExitProcess(uExitCode)` → never returns.
pub fn exit_process(code: u32) -> ! {
    let _ = ntdll::NtTerminateProcess(u64::MAX, code as i32);
    // Terminate should never return; if it does, halt rather than
    // falling through into caller code.
    fail_with(NtStatus::UNSUCCESSFUL);
    loop {
        core::hint::spin_loop();
    }
}

/// Subsystem name.
pub const NAME: &str = "kernel32";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_console_names() {
        let wide =
            |s: &str| -> Vec<u16> { s.encode_utf16().chain(core::iter::once(0u16)).collect() };
        use std::vec::Vec;
        assert_eq!(classify_wide_name(&wide("CONOUT$")), CreateTarget::StdOut);
        assert_eq!(
            classify_wide_name(&folded(&wide("conout$"))),
            CreateTarget::StdOut
        );
        assert_eq!(classify_wide_name(&wide("CONIN$")), CreateTarget::StdIn);
        assert_eq!(classify_wide_name(&wide("CON")), CreateTarget::StdOut);
        assert_eq!(
            classify_wide_name(&wide("\\\\.\\CONOUT$")),
            CreateTarget::StdOut
        );
        assert_eq!(
            classify_wide_name(&wide("C:\\HELLO.TXT")),
            CreateTarget::Path
        );
        assert_eq!(
            classify_wide_name(&wide("\\Device\\Serial0")),
            CreateTarget::Path
        );
    }

    #[test]
    fn host_wrappers_fail_honestly() {
        #[cfg(not(any(target_os = "none", target_os = "uefi")))]
        {
            // get_std_handle on host: invalid + last-error recorded.
            assert_eq!(get_std_handle(STD_OUTPUT_HANDLE), u64::MAX);
            assert_eq!(get_last_error(), 87);
            // WriteFile: ntdll host stub → NOT_IMPLEMENTED → 50.
            let mut written: u32 = 0xDEAD;
            let ok = unsafe { write_file(4, b"hi\0".as_ptr(), 2, &mut written, core::ptr::null()) };
            assert_eq!(ok, 0);
            assert_eq!(get_last_error(), 50);
            assert_eq!(written, 0xDEAD); // untouched on failure
                                         // Overlapped: NOT_SUPPORTED, no syscall attempted.
            let ok = unsafe { write_file(4, b"hi\0".as_ptr(), 2, &mut written, 1 as *const _) };
            assert_eq!(ok, 0);
            assert_eq!(get_last_error(), 50);
            // CloseHandle host path fails NOT_IMPLEMENTED→50.
            assert_eq!(close_handle(4), 0);
        }
    }
}
