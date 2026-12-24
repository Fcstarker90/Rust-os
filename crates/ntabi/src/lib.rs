//! NT ABI surface: `NTSTATUS`, `UNICODE_STRING`, `LARGE_INTEGER`.
//!
//! Canonical record: `ABI_MAP.md` §2–3. Check that file before adding types
//! or codes here — this crate is the only home for shared NT layouts.
//!
//! Status-code values were cross-checked against the ReactOS-derived
//! LiberNT/LiberNT tree (branch `master`), file
//! `sdk/include/psdk/ntstatus.h`; per-code line citations are inline below.

#![no_std]

use core::mem::{align_of, offset_of, size_of};

/// The one error idiom for internal kernel APIs (replaces `goto cleanup`).
pub type KernelResult<T> = Result<T, NtStatus>;

/// `NTSTATUS` status code. `#[repr(transparent)]` over `u32`: same size,
/// alignment, and register passing as the C `NTSTATUS` typedef.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NtStatus(pub u32);

impl NtStatus {
    /// `severity == 0b11`: the operation failed.
    pub const fn is_error(self) -> bool {
        self.0 >> 30 == 0b11
    }

    /// `NT_SUCCESS` semantics: severity is success (00) or informational (01).
    pub const fn is_success(self) -> bool {
        self.0 < 0x8000_0000
    }

    /// Raw status value.
    pub const fn to_u32(self) -> u32 {
        self.0
    }

    /// Wrap a raw status value (FFI/decoder boundary).
    pub const fn from_u32(value: u32) -> Self {
        Self(value)
    }
}

impl Default for NtStatus {
    fn default() -> Self {
        Self::SUCCESS
    }
}

// NTSTATUS codes (ABI_MAP.md §2). Values are canonical winnt.h values;
// extend only via ABI_MAP.md, never by inventing a code.
impl NtStatus {
    pub const SUCCESS: Self = Self(0x0000_0000);
    pub const TIMEOUT: Self = Self(0x0000_0102);
    pub const INFO_LENGTH_MISMATCH: Self = Self(0xC000_0004);
    pub const NO_MORE_FILES: Self = Self(0x8000_0006);
    /// STATUS_NO_MORE_ENTRIES (winnt.h): registry enumeration exhausted.
    pub const NO_MORE_ENTRIES: Self = Self(0x8000_0001);
    pub const INVALID_PARAMETER: Self = Self(0xC000_000D);
    pub const UNSUCCESSFUL: Self = Self(0xC000_0001);
    pub const NOT_IMPLEMENTED: Self = Self(0xC000_0002);
    pub const ACCESS_VIOLATION: Self = Self(0xC000_0005);
    pub const INVALID_HANDLE: Self = Self(0xC000_0008);
    pub const NO_MEMORY: Self = Self(0xC000_0017);
    pub const CONFLICTING_ADDRESSES: Self = Self(0xC000_0018);
    pub const BUFFER_TOO_SMALL: Self = Self(0xC000_0023);
    pub const ACCESS_DENIED: Self = Self(0xC000_0022);
    pub const OBJECT_NAME_NOT_FOUND: Self = Self(0xC000_0034);
    pub const OBJECT_NAME_COLLISION: Self = Self(0xC000_0035);
    pub const OBJECT_PATH_NOT_FOUND: Self = Self(0xC000_003A);
    pub const INSUFFICIENT_RESOURCES: Self = Self(0xC000_009A);
    pub const NOT_SUPPORTED: Self = Self(0xC000_00BB);
    pub const INVALID_SYSTEM_SERVICE: Self = Self(0xC000_001C);
    pub const INVALID_IMAGE_FORMAT: Self = Self(0xC000_007B);
    pub const END_OF_FILE: Self = Self(0xC000_0011);
    pub const CANCELLED: Self = Self(0xC000_0120);
    pub const REGISTRY_CORRUPT: Self = Self(0xC000_014C);
    // Cross-checked additions (LiberNT/LiberNT master,
    // `sdk/include/psdk/ntstatus.h`, line numbers in parentheses):
    /// Unsupported device-control / IRP minor request (`ntstatus.h:346`).
    pub const INVALID_DEVICE_REQUEST: Self = Self(0xC000_0010);
    /// File opened by an FSD does not exist (`ntstatus.h:345`).
    pub const NO_SUCH_FILE: Self = Self(0xC000_000F);
    /// Output buffer too small but data was copied (warning severity,
    /// `ntstatus.h:266`).
    pub const BUFFER_OVERFLOW: Self = Self(0x8000_0005);
    /// Device not ready / not present yet (`ntstatus.h:493`).
    pub const DEVICE_NOT_READY: Self = Self(0xC000_00A3);
    /// Directory removal attempted on a non-empty directory
    /// (`ntstatus.h:587`).
    pub const DIRECTORY_NOT_EMPTY: Self = Self(0xC000_0101);
    /// Object-manager path has invalid syntax (`ntstatus.h:389`).
    pub const OBJECT_PATH_SYNTAX_BAD: Self = Self(0xC000_003B);
    /// A file (not directory) operation targeted a directory
    /// (`ntstatus.h:516`).
    pub const FILE_IS_A_DIRECTORY: Self = Self(0xC000_00BA);
    /// A directory-traversing operation targeted a non-directory
    /// (`ntstatus.h:589`).
    pub const NOT_A_DIRECTORY: Self = Self(0xC000_0103);
    /// Media is write-protected (`ntstatus.h:492`).
    pub const MEDIA_WRITE_PROTECTED: Self = Self(0xC000_00A2);
}

/// C `UNICODE_STRING`: counted UTF-16LE string (lengths in *bytes*).
///
/// `buffer` is a raw pointer because this type lives on the ABI boundary;
/// dereferencing user pointers is forbidden outside the `nt` probe/copy
/// helpers, which convert this into checked slices.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UnicodeString {
    /// Length in bytes, excluding any NUL terminator.
    pub length: u16,
    /// Capacity of `buffer` in bytes.
    pub maximum_length: u16,
    /// Pointer to UTF-16LE data (may be null when empty).
    pub buffer: *mut u16,
}

impl UnicodeString {
    /// An empty string view (null buffer, zero lengths).
    pub const fn empty() -> Self {
        Self {
            length: 0,
            maximum_length: 0,
            buffer: core::ptr::null_mut(),
        }
    }

    /// True if `length` is zero.
    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Length in UTF-16 code units.
    pub const fn len_units(&self) -> usize {
        (self.length / 2) as usize
    }
}

/// C `LARGE_INTEGER`, exposed through its `LowPart`/`HighPart` view
/// (`QuadPart` via [`LargeInteger::as_i64`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LargeInteger {
    /// Low 32 bits.
    pub low_part: u32,
    /// High 32 bits (signed).
    pub high_part: i32,
}

impl LargeInteger {
    pub const fn from_i64(value: i64) -> Self {
        Self {
            low_part: value as u32,
            high_part: (value >> 32) as i32,
        }
    }

    pub const fn as_i64(&self) -> i64 {
        ((self.high_part as i64) << 32) | self.low_part as i64
    }

    pub const fn zero() -> Self {
        Self::from_i64(0)
    }
}

impl Default for LargeInteger {
    fn default() -> Self {
        Self::zero()
    }
}

// --- Compile-time layout contract (ABI_MAP.md §3.3–3.5) ---
const _: () = assert!(size_of::<NtStatus>() == 4);
const _: () = assert!(align_of::<NtStatus>() == 4);
const _: () = assert!(size_of::<UnicodeString>() == 16);
const _: () = assert!(align_of::<UnicodeString>() == 8);
const _: () = assert!(offset_of!(UnicodeString, buffer) == 8);
const _: () = assert!(size_of::<LargeInteger>() == 8);
const _: () = assert!(align_of::<LargeInteger>() == 4);
const _: () = assert!(offset_of!(LargeInteger, high_part) == 4);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ntstatus_code_values_are_frozen() {
        assert_eq!(NtStatus::SUCCESS.to_u32(), 0x0000_0000);
        assert_eq!(NtStatus::INVALID_PARAMETER.to_u32(), 0xC000_000D);
        assert_eq!(NtStatus::UNSUCCESSFUL.to_u32(), 0xC000_0001);
        assert_eq!(NtStatus::NOT_IMPLEMENTED.to_u32(), 0xC000_0002);
        assert_eq!(NtStatus::ACCESS_VIOLATION.to_u32(), 0xC000_0005);
        assert_eq!(NtStatus::INVALID_HANDLE.to_u32(), 0xC000_0008);
        assert_eq!(NtStatus::NO_MEMORY.to_u32(), 0xC000_0017);
        assert_eq!(NtStatus::CONFLICTING_ADDRESSES.to_u32(), 0xC000_0018);
        assert_eq!(NtStatus::BUFFER_TOO_SMALL.to_u32(), 0xC000_0023);
        assert_eq!(NtStatus::ACCESS_DENIED.to_u32(), 0xC000_0022);
        assert_eq!(NtStatus::OBJECT_NAME_NOT_FOUND.to_u32(), 0xC000_0034);
        assert_eq!(NtStatus::OBJECT_NAME_COLLISION.to_u32(), 0xC000_0035);
        assert_eq!(NtStatus::OBJECT_PATH_NOT_FOUND.to_u32(), 0xC000_003A);
        assert_eq!(NtStatus::INSUFFICIENT_RESOURCES.to_u32(), 0xC000_009A);
        assert_eq!(NtStatus::NOT_SUPPORTED.to_u32(), 0xC000_00BB);
        assert_eq!(NtStatus::INVALID_SYSTEM_SERVICE.to_u32(), 0xC000_001C);
        assert_eq!(NtStatus::INVALID_IMAGE_FORMAT.to_u32(), 0xC000_007B);
        assert_eq!(NtStatus::END_OF_FILE.to_u32(), 0xC000_0011);
        assert_eq!(NtStatus::CANCELLED.to_u32(), 0xC000_0120);
        assert_eq!(NtStatus::REGISTRY_CORRUPT.to_u32(), 0xC000_014C);
        // Cross-checked against LiberNT/LiberNT master
        // `sdk/include/psdk/ntstatus.h` (line per constant below).
        assert_eq!(NtStatus::INVALID_DEVICE_REQUEST.to_u32(), 0xC000_0010); // :346
        assert_eq!(NtStatus::NO_SUCH_FILE.to_u32(), 0xC000_000F); // :345
        assert_eq!(NtStatus::BUFFER_OVERFLOW.to_u32(), 0x8000_0005); // :266
        assert_eq!(NtStatus::DEVICE_NOT_READY.to_u32(), 0xC000_00A3); // :493
        assert_eq!(NtStatus::DIRECTORY_NOT_EMPTY.to_u32(), 0xC000_0101); // :587
        assert_eq!(NtStatus::OBJECT_PATH_SYNTAX_BAD.to_u32(), 0xC000_003B); // :389
        assert_eq!(NtStatus::FILE_IS_A_DIRECTORY.to_u32(), 0xC000_00BA); // :516
        assert_eq!(NtStatus::NOT_A_DIRECTORY.to_u32(), 0xC000_0103); // :589
        assert_eq!(NtStatus::MEDIA_WRITE_PROTECTED.to_u32(), 0xC000_00A2); // :492
    }

    #[test]
    fn ntstatus_severity_classification() {
        assert!(NtStatus::SUCCESS.is_success());
        assert!(!NtStatus::SUCCESS.is_error());
        assert!(NtStatus::NOT_IMPLEMENTED.is_error());
        assert!(!NtStatus::NOT_IMPLEMENTED.is_success());
        // Informational (severity 01) counts as NT_SUCCESS.
        assert!(NtStatus::from_u32(0x4000_0001).is_success());
        assert!(!NtStatus::from_u32(0x4000_0001).is_error());
        // Warning (severity 10) is neither success nor error-severity.
        assert!(!NtStatus::from_u32(0x8000_0001).is_success());
        assert!(!NtStatus::from_u32(0x8000_0001).is_error());
        // Cross-checked additions: all are error-severity (0xC000_xxxx)
        // except BUFFER_OVERFLOW, a warning (0x8000_0005) — neither
        // NT_SUCCESS nor error-severity, matching real NT semantics.
        for code in [
            NtStatus::INVALID_DEVICE_REQUEST,
            NtStatus::NO_SUCH_FILE,
            NtStatus::DEVICE_NOT_READY,
            NtStatus::DIRECTORY_NOT_EMPTY,
            NtStatus::OBJECT_PATH_SYNTAX_BAD,
            NtStatus::FILE_IS_A_DIRECTORY,
            NtStatus::NOT_A_DIRECTORY,
            NtStatus::MEDIA_WRITE_PROTECTED,
        ] {
            assert!(code.is_error(), "{code:?} must be error-severity");
            assert!(!code.is_success(), "{code:?} must not be NT_SUCCESS");
        }
        assert!(!NtStatus::BUFFER_OVERFLOW.is_error());
        assert!(!NtStatus::BUFFER_OVERFLOW.is_success());
    }

    #[test]
    fn unicode_string_layout_and_empty() {
        let s = UnicodeString::empty();
        assert!(s.is_empty());
        assert_eq!(s.len_units(), 0);
        assert!(s.buffer.is_null());
        assert_eq!(offset_of!(UnicodeString, length), 0);
        assert_eq!(offset_of!(UnicodeString, maximum_length), 2);
    }

    #[test]
    fn large_integer_round_trip() {
        for value in [0i64, 1, -1, 0x1234_5678_9ABC_DEF0u64 as i64, i64::MIN] {
            let li = LargeInteger::from_i64(value);
            assert_eq!(li.as_i64(), value);
        }
        let li = LargeInteger::from_i64(0x1_0000_0001);
        assert_eq!(li.low_part, 1);
        assert_eq!(li.high_part, 1);
    }
}
