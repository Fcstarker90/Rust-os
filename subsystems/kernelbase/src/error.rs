//! NTSTATUS → Win32 error code mapping (`RtlNtStatusToDosError`
//! equivalent subset, M10). Unknown statuses map to
//! `ERROR_UNKNOWN` (317) rather than 0 — 0 means success and must
//! never be produced for a failure status.

use ntabi::NtStatus;

/// ERROR_SUCCESS
pub const ERROR_SUCCESS: u32 = 0;
/// ERROR_INVALID_HANDLE
pub const ERROR_INVALID_HANDLE: u32 = 6;
/// ERROR_NOT_SUPPORTED
pub const ERROR_NOT_SUPPORTED: u32 = 50;
/// ERROR_UNKNOWN (fallback for unmapped failures)
pub const ERROR_UNKNOWN: u32 = 317;

/// Map an NTSTATUS to its Win32 error code.
pub fn ntstatus_to_win32(status: NtStatus) -> u32 {
    if status.is_success() {
        return ERROR_SUCCESS;
    }
    match status {
        NtStatus::INVALID_PARAMETER => 87,      // ERROR_INVALID_PARAMETER
        NtStatus::OBJECT_NAME_NOT_FOUND => 2,   // ERROR_FILE_NOT_FOUND
        NtStatus::OBJECT_PATH_NOT_FOUND => 3,   // ERROR_PATH_NOT_FOUND
        NtStatus::OBJECT_NAME_COLLISION => 183, // ERROR_ALREADY_EXISTS
        NtStatus::INVALID_HANDLE => ERROR_INVALID_HANDLE,
        NtStatus::ACCESS_DENIED => 5,           // ERROR_ACCESS_DENIED
        NtStatus::BUFFER_TOO_SMALL => 122,      // ERROR_INSUFFICIENT_BUFFER
        NtStatus::END_OF_FILE => 38,            // ERROR_HANDLE_EOF
        NtStatus::CANCELLED => 995,             // ERROR_OPERATION_ABORTED
        NtStatus::NO_MEMORY => 8,               // ERROR_NOT_ENOUGH_MEMORY
        NtStatus::INSUFFICIENT_RESOURCES => 8,  // ERROR_NOT_ENOUGH_MEMORY
        NtStatus::CONFLICTING_ADDRESSES => 487, // ERROR_INVALID_ADDRESS
        NtStatus::ACCESS_VIOLATION => 998,      // ERROR_NOACCESS
        NtStatus::NOT_IMPLEMENTED | NtStatus::NOT_SUPPORTED => ERROR_NOT_SUPPORTED,
        NtStatus::INVALID_SYSTEM_SERVICE => ERROR_NOT_SUPPORTED,
        NtStatus::INVALID_IMAGE_FORMAT => 193, // ERROR_BAD_EXE_FORMAT
        NtStatus::REGISTRY_CORRUPT => 1393,    // ERROR_REGISTRY_CORRUPT (approx; see ABI_MAP)
        _ => ERROR_UNKNOWN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_table() {
        assert_eq!(ntstatus_to_win32(NtStatus::SUCCESS), 0);
        assert_eq!(ntstatus_to_win32(NtStatus::INVALID_PARAMETER), 87);
        assert_eq!(ntstatus_to_win32(NtStatus::OBJECT_NAME_NOT_FOUND), 2);
        assert_eq!(ntstatus_to_win32(NtStatus::OBJECT_PATH_NOT_FOUND), 3);
        assert_eq!(ntstatus_to_win32(NtStatus::OBJECT_NAME_COLLISION), 183);
        assert_eq!(ntstatus_to_win32(NtStatus::INVALID_HANDLE), 6);
        assert_eq!(ntstatus_to_win32(NtStatus::ACCESS_DENIED), 5);
        assert_eq!(ntstatus_to_win32(NtStatus::BUFFER_TOO_SMALL), 122);
        assert_eq!(ntstatus_to_win32(NtStatus::END_OF_FILE), 38);
        assert_eq!(ntstatus_to_win32(NtStatus::CANCELLED), 995);
        assert_eq!(ntstatus_to_win32(NtStatus::NO_MEMORY), 8);
        assert_eq!(ntstatus_to_win32(NtStatus::CONFLICTING_ADDRESSES), 487);
        assert_eq!(ntstatus_to_win32(NtStatus::ACCESS_VIOLATION), 998);
        assert_eq!(ntstatus_to_win32(NtStatus::NOT_IMPLEMENTED), 50);
        assert_eq!(ntstatus_to_win32(NtStatus::INVALID_IMAGE_FORMAT), 193);
        assert_eq!(ntstatus_to_win32(NtStatus::REGISTRY_CORRUPT), 1393);
        // Unknown failure never maps to ERROR_SUCCESS.
        assert_ne!(
            ntstatus_to_win32(NtStatus::from_u32(0xC000_9999)),
            ERROR_SUCCESS
        );
        // Informational statuses are successes for mapping purposes.
        assert_eq!(ntstatus_to_win32(NtStatus::from_u32(0x4000_0001)), 0);
    }
}
