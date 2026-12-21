//! `VirtualAlloc` / `VirtualFree` over `ntdll` (M10).

use crate::{fail_with, FALSE, TRUE};
use core::ffi::c_void;

/// `VirtualAlloc(lpAddress, dwSize, flAllocationType, flProtect)`
/// → base pointer or null (last-error set on failure).
pub fn virtual_alloc(
    base: *mut c_void,
    size: usize,
    allocation_type: u32,
    protect: u32,
) -> *mut c_void {
    let mut b = base as u64;
    let mut sz = size as u64;
    let status = unsafe {
        ntdll::NtAllocateVirtualMemory(
            u64::MAX, // pseudo CURRENT_PROCESS
            &mut b,
            &mut sz,
            allocation_type,
            protect,
        )
    };
    if status.is_success() {
        b as *mut c_void
    } else {
        fail_with(status);
        core::ptr::null_mut()
    }
}

/// `VirtualFree(lpAddress, dwSize, dwFreeType)` → BOOL.
pub fn virtual_free(base: *mut c_void, size: usize, free_type: u32) -> u32 {
    let mut b = base as u64;
    let mut sz = size as u64;
    let status = unsafe { ntdll::NtFreeVirtualMemory(u64::MAX, &mut b, &mut sz, free_type) };
    if status.is_success() {
        TRUE
    } else {
        fail_with(status);
        FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_wrappers_fail_honestly() {
        // On host builds ntdll invoke is the NOT_IMPLEMENTED stub:
        // wrappers must surface failure, never fake a pointer.
        #[cfg(not(any(target_os = "none", target_os = "uefi")))]
        {
            let p = virtual_alloc(core::ptr::null_mut(), 0x1000, ntdll::mem::RESERVE, 0x04);
            assert!(p.is_null());
            assert_eq!(crate::get_last_error(), 50); // NOT_SUPPORTED mapping
            assert_eq!(
                virtual_free(core::ptr::null_mut(), 0, ntdll::mem::RELEASE),
                FALSE
            );
        }
    }
}
