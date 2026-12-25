//! System Service Descriptor Table + syscall handlers (M6).
//!
//! Indices are frozen in `ABI_MAP.md` §1. Handlers are thin adapters:
//! they extract args from the [`SysRequest`] (already materialized by
//! the entry stub), copy any user buffers/structs **once** through
//! the probe layer, then call the [`SysServices`] implementation the
//! kernel binds. Unknown slots (empty or ≥ table size) return
//! `STATUS_INVALID_SYSTEM_SERVICE`.

use crate::probe::UserMemory;
use crate::probe::{copy_from_user, copy_to_user, probe_range, read_user_value};
use alloc::string::String;
use alloc::vec::Vec;
use ntabi::{KernelResult, NtStatus};

/// Maximum SSDT slots.
pub const SSDT_SIZE: usize = 128;

/// Frozen syscall numbers (ABI_MAP.md §1).
pub mod number {
    pub const ALLOCATE_VIRTUAL_MEMORY: u64 = 0;
    pub const WRITE_FILE: u64 = 1;
    pub const CLOSE: u64 = 2;
    pub const FREE_VIRTUAL_MEMORY: u64 = 3;
    pub const TERMINATE_PROCESS: u64 = 4;
    pub const OPEN_KEY: u64 = 5;
    pub const QUERY_VALUE_KEY: u64 = 6;
    pub const SET_VALUE_KEY: u64 = 7;
    pub const READ_FILE: u64 = 8;
    pub const QUERY_TICK_COUNT: u64 = 9;
    pub const CREATE_FILE: u64 = 10;
    pub const GET_FILE_SIZE: u64 = 11;
    pub const SET_FILE_POINTER: u64 = 12;
    pub const GET_PROC_ADDRESS: u64 = 13;
    pub const QUERY_PERFORMANCE_COUNTER: u64 = 14;
    pub const DELETE_FILE: u64 = 15;
    pub const GET_DISK_FREE_SPACE: u64 = 16;
    pub const GET_LOCAL_TIME: u64 = 17;
    pub const CREATE_WINDOW: u64 = 18;
    pub const DESTROY_WINDOW: u64 = 19;
    pub const SHOW_WINDOW: u64 = 20;
    pub const SET_WINDOW_POS: u64 = 21;
    pub const GET_WINDOW_RECT: u64 = 22;
    pub const POST_MESSAGE: u64 = 23;
    pub const PEEK_MESSAGE: u64 = 24;
    pub const TRANSLATE_MESSAGE: u64 = 25;
    pub const UPDATE_WINDOW: u64 = 26;
    pub const SET_CURSOR_POS: u64 = 27;
    pub const GET_WINDOW_LONG: u64 = 28;
    pub const SET_WINDOW_LONG: u64 = 29;
    pub const CREATE_COMPAT_THREAD: u64 = 30;
    pub const WAIT_COMPAT_OBJECT: u64 = 31;
    pub const CREATE_SEMAPHORE_COMPAT: u64 = 32;
    pub const RELEASE_SEMAPHORE_COMPAT: u64 = 33;
    pub const EXIT_COMPAT_THREAD: u64 = 34;
    pub const SET_CURRENT_DIRECTORY: u64 = 35;
    pub const GET_CURRENT_DIRECTORY: u64 = 36;
    pub const COMPAT_YIELD: u64 = 37;
    pub const RESUME_COMPAT_THREAD: u64 = 38;
    pub const CREATE_EVENT_COMPAT: u64 = 39;
    pub const SET_EVENT_COMPAT: u64 = 40;
    pub const D3D8_OP: u64 = 41;
    pub const COMPAT_INPUT: u64 = 42;
    /// M1 ring-3 test harness exit: record `code`, switch back to
    /// the harness kernel thread. Never returns.
    pub const M1_DONE: u64 = 43;
    /// M1 blocking event sync: create/set/wait (kernel ke::sync
    /// Event + WaitQueue, scheduler park/wake).
    pub const M1_CREATE_EVENT: u64 = 44;
    pub const M1_SET_EVENT: u64 = 45;
    pub const M1_WAIT_EVENT: u64 = 46;
    /// M2 user-space threading + futex (Stage 2 S13/S7).
    pub const CREATE_THREAD_EX: u64 = 47;
    pub const TERMINATE_THREAD: u64 = 48;
    pub const WAIT_FOR_SINGLE_OBJECT: u64 = 49;
    pub const WAIT_ON_ADDRESS: u64 = 50;
    pub const WAKE_BY_ADDRESS_SINGLE: u64 = 51;
    pub const WAKE_BY_ADDRESS_ALL: u64 = 52;
    /// M2: (out FILETIME*) — SYSTEMTIME (SSDT 17) converted to
    /// 100-ns ticks since 1601-01-01 in the kernel.
    pub const GET_SYSTEM_TIME_AS_FILE_TIME: u64 = 53;
    /// M2: resume a suspended M2 user thread (handle) -> prev count.
    pub const RESUME_THREAD: u64 = 54;
    /// M2: suspend an M2 user thread (handle) -> prev count.
    pub const SUSPEND_THREAD: u64 = 55;
    /// M3: sleep/delay execution in ms (alertable, delay_ms) -> NtStatus.
    pub const DELAY_EXECUTION: u64 = 56;
    /// M3: wait on up to 16 handles (count, handles*, wait_all, timeout_ms) -> u32 wait result.
    pub const WAIT_FOR_MULTIPLE_OBJECTS: u64 = 57;
    /// M3: spawn a new isolated PE32+ user process (path*, cmdline*, flags, out_handle*, out_pid*).
    pub const CREATE_USER_PROCESS: u64 = 58;
    /// M3: open a process handle by PID (desired_access, pid, out_handle*).
    pub const OPEN_PROCESS: u64 = 59;
    /// M3: query process info (handle, class, buf*, buf_len, ret_len*).
    pub const QUERY_INFORMATION_PROCESS: u64 = 60;
    /// M3: query system info (class, buf*, buf_len, ret_len*).
    pub const QUERY_SYSTEM_INFORMATION: u64 = 61;
    /// M3: set process info / priority class (handle, class, buf*, buf_len).
    pub const SET_INFORMATION_PROCESS: u64 = 62;
    /// M3: enumerate FAT32 directory entry at index (dir_ansi*, index, out_buf*, out_len).
    pub const QUERY_DIRECTORY_FILE: u64 = 63;
    /// M3: stat FAT32 path attributes + size (path_ansi*, out_buf16*).
    pub const QUERY_FILE_ATTRIBUTES: u64 = 64;
    /// M3: DWM compositor surface lifecycle & input/capture (SSDT 65..=72).
    pub const GDI_CREATE_SURFACE: u64 = 65;
    pub const GDI_DESTROY_SURFACE: u64 = 66;
    pub const GDI_PRESENT_SURFACE: u64 = 67;
    pub const GDI_MOVE_RESIZE_SURFACE: u64 = 68;
    pub const GDI_SET_WINDOW_ZORDER: u64 = 69;
    pub const GDI_POLL_INPUT_EVENT: u64 = 70;
    pub const GDI_CAPTURE_SCREEN: u64 = 71;
    pub const GDI_INJECT_INPUT_EVENT: u64 = 72;
    /// M5: once-per-symbol ring-3 stub trace (`STUB-HIT: <dll>!<fn>`).
    pub const DEBUG_TRACE_STUB: u64 = 73;
    /// M5: real `GlobalMemoryStatusEx(LPMEMORYSTATUSEX)` backed by `FRAME_ALLOCATOR`.
    pub const GLOBAL_MEMORY_STATUS_EX: u64 = 74;
    /// NtQueryVirtualMemory (Stage 3B Rust): region info for an address.
    pub const QUERY_VIRTUAL_MEMORY: u64 = 75;
    /// NtCreateKey (Stage 3C Registry): create/open a registry key.
    pub const CREATE_KEY: u64 = 76;
    /// NtOpenKeyEx (Stage 3C Registry): open a registry key.
    pub const OPEN_KEY_EX: u64 = 77;
    /// NtEnumerateKey (Stage 3C Registry): enumerate subkeys.
    pub const ENUMERATE_KEY: u64 = 78;
    /// NtEnumerateValueKey (Stage 3C Registry): enumerate values.
    pub const ENUMERATE_VALUE_KEY: u64 = 79;
    /// NtQueryKey (Stage 3C Registry): key info (class, counts).
    pub const QUERY_KEY: u64 = 80;
    /// Phase W1: VirtualProtect (`NtProtectVirtualMemory`).
    pub const PROTECT_VIRTUAL_MEMORY: u64 = 81;
    /// Phase W1: anonymous + file-backed sections.
    pub const CREATE_SECTION: u64 = 82;
    pub const MAP_VIEW_OF_SECTION: u64 = 83;
    pub const UNMAP_VIEW_OF_SECTION: u64 = 84;
    /// Phase W1: anonymous ring-buffer pipe (`CreatePipe`).
    pub const CREATE_PIPE: u64 = 85;
    /// Phase W1: complete FAT32 file & directory info syscalls.
    pub const SET_INFORMATION_FILE: u64 = 86;
    pub const QUERY_INFORMATION_FILE: u64 = 87;
    pub const QUERY_DIRECTORY_FILE_NT: u64 = 88;
    /// Phase W1: runtime recursive streaming `LdrLoadDll` (leaf-first ring-3 DllMain).
    pub const LDR_LOAD_DLL: u64 = 89;
    /// Phase W2/W3: NT Event objects (`NtCreateEvent`..`NtOpenEvent`, SSDT 90..=95).
    pub const CREATE_EVENT: u64 = 90;
    pub const SET_EVENT: u64 = 91;
    pub const RESET_EVENT: u64 = 92;
    pub const PULSE_EVENT: u64 = 93;
    pub const QUERY_EVENT: u64 = 94;
    pub const OPEN_EVENT: u64 = 95;
    /// Phase W3: `NtDeviceIoControlFile` (SSDT 96), backing `\Device\Afd`.
    pub const DEVICE_IO_CONTROL_FILE: u64 = 96;
    /// Commit #2: Mutex primitives (SSDT 100..=103).
    pub const CREATE_MUTANT: u64 = 100;
    pub const OPEN_MUTANT: u64 = 101;
    pub const RELEASE_MUTANT: u64 = 102;
    pub const QUERY_MUTANT: u64 = 103;
    /// Commit #2: Semaphore primitives (SSDT 104..=107).
    pub const CREATE_SEMAPHORE: u64 = 104;
    pub const OPEN_SEMAPHORE: u64 = 105;
    pub const RELEASE_SEMAPHORE: u64 = 106;
    pub const QUERY_SEMAPHORE: u64 = 107;
    /// Commit #2: Duplicate object handle (SSDT 108).
    pub const DUPLICATE_OBJECT: u64 = 108;
    /// Commit #2: Query thread information (SSDT 109).
    pub const QUERY_INFORMATION_THREAD: u64 = 109;
    /// Commit #2: Set thread information (SSDT 110).
    pub const SET_INFORMATION_THREAD: u64 = 110;
    /// Commit #3: TrueType text rendering via ntfont (SSDT 111).
    pub const GDI_EXT_TEXT_OUT_W: u64 = 111;
    /// Commit #3: Get text metrics via ntfont (SSDT 112).
    pub const GDI_GET_TEXT_METRICS_W: u64 = 112;
    /// Commit #3: Get text extent via ntfont (SSDT 113).
    pub const GDI_GET_TEXT_EXTENT_EX_W: u64 = 113;
    /// Commit #4: Flush registry key to persistent hive (SSDT 114).
    pub const FLUSH_KEY: u64 = 114;
}

/// `OBJECT_ATTRIBUTES` (x64, winnt.h): 48 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectAttributes {
    pub length: u32,
    pub _pad0: u32,
    pub root_directory: u64,
    pub object_name: u64, // *mut UNICODE_STRING
    pub attributes: u32,
    pub _pad1: u32,
    pub security_descriptor: u64,
    pub security_quality_of_context: u64,
}

const _: () = assert!(core::mem::size_of::<ObjectAttributes>() == 48);
const _: () = assert!(core::mem::offset_of!(ObjectAttributes, object_name) == 16);

// SAFETY: plain-data value structs (no references held by value;
// the pointers inside are copied as integers, never dereferenced
// by these impls — dereference goes through probe copies).
unsafe impl crate::probe::PlainData for ObjectAttributes {}
unsafe impl crate::probe::PlainData for ntabi::UnicodeString {}

/// Key-value information classes (subset, winnt.h KEY_VALUE_*).
pub mod key_info_class {
    pub const BASIC: u32 = 0;
    pub const PARTIAL: u32 = 1;
    pub const FULL: u32 = 2;
}

/// A materialized syscall request (entry stub fills this from
/// registers + user stack; host tests fill it directly).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysRequest {
    pub number: u64,
    /// Args 1..=8 (win64: r10/rdx/r8/r9 then stack args 5-8).
    pub args: [u64; 8],
    /// True when the request arrived via the WoW64 `int 0x2E` gate
    /// (32-bit compat caller). Out-params that are pointer-sized in
    /// Win64 are only 4 bytes in Win32; handlers must write the low
    /// u32 only (32-bit thunk stack slots are 4 bytes — an 8-byte
    /// write clobbers the saved-register slot above the local).
    /// See `wow64_marshal` in `entry.rs`.
    pub wow64: bool,
}

impl SysRequest {
    pub const fn new(number: u64, args: [u64; 8]) -> Self {
        Self {
            number,
            args,
            wow64: false,
        }
    }
    pub fn arg(&self, index: usize) -> u64 {
        self.args[index]
    }
}

/// `IO_STATUS_BLOCK` (x64): Information@0, Status@8, padding@12.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoStatusBlock {
    pub information: u64,
    pub status: i32,
    pub _reserved: u32,
}

impl IoStatusBlock {
    pub const fn new(status: NtStatus, information: u64) -> Self {
        Self {
            information,
            status: status.to_u32() as i32,
            _reserved: 0,
        }
    }
}

const _: () = assert!(core::mem::size_of::<IoStatusBlock>() == 16);
const _: () = assert!(core::mem::offset_of!(IoStatusBlock, status) == 8);

// IoStatusBlock is plain data for single-copy user reads/writes.
unsafe impl crate::probe::PlainData for IoStatusBlock {}

/// Kernel services the dispatcher calls into (kernel binds globals).
pub trait SysServices {
    fn close_handle(&mut self, handle: u64) -> NtStatus;
    fn write_file(&mut self, handle: u64, data: &[u8]) -> NtStatus;
    /// VM alloc/free return (base, size) via the request struct.
    fn alloc_vm(&mut self, req: &mut VmAllocRequest) -> NtStatus;
    fn free_vm(&mut self, process_handle: u64, base: u64, size: u64, free_type: u32) -> NtStatus;
    fn terminate_process(&mut self, handle: u64, exit_status: i32) -> NtStatus;
    /// User-memory backend for probe copies in handlers.
    fn user_mem(&mut self) -> &mut dyn UserMemory;
    /// Region containing `addr` (base, size, protect, committed) for
    /// NtQueryVirtualMemory (SSDT 75); None when unmapped.
    fn vm_region_at(&mut self, addr: u64) -> Option<(u64, u64, u32, bool)>;
    /// Open a registry key by UTF-16 name units; returns (handle, granted).
    fn cm_open_key(&mut self, name_units: &[u16], desired_access: u32) -> KernelResult<(u64, u32)>;
    /// Query a value into kernel scratch `out`; returns (status, required_len).
    fn cm_query_value(
        &mut self,
        handle: u64,
        name_units: Option<&[u16]>,
        info_class: u32,
        out: &mut [u8],
    ) -> (NtStatus, usize);
    /// Set a registry value (data already copied once by the handler).
    fn cm_set_value(&mut self, handle: u64, name_units: &[u16], ty: u32, data: &[u8]) -> NtStatus;
    /// Create/open a registry key by UTF-16 name units; returns
    /// (handle, granted, disposition) — disposition 1 = created new,
    /// 2 = opened existing.
    fn cm_create_key(
        &mut self,
        name_units: &[u16],
        desired_access: u32,
    ) -> KernelResult<(u64, u32, u32)>;
    /// Enumerate the subkey at `index` into kernel scratch `out`;
    /// returns (status, required_len).
    fn cm_enumerate_key(
        &mut self,
        handle: u64,
        index: u32,
        info_class: u32,
        out: &mut [u8],
    ) -> (NtStatus, usize);
    /// Enumerate the value at `index` into kernel scratch `out`;
    /// returns (status, required_len).
    fn cm_enumerate_value_key(
        &mut self,
        handle: u64,
        index: u32,
        info_class: u32,
        out: &mut [u8],
    ) -> (NtStatus, usize);
    /// Query key info (class 0..=3) into kernel scratch `out`;
    /// returns (status, required_len).
    fn cm_query_key(&mut self, handle: u64, info_class: u32, out: &mut [u8]) -> (NtStatus, usize);
    /// Read up to `buf.len()` bytes (non-blocking v1 semantics);
    /// returns (status, bytes_filled).
    fn read_file(&mut self, handle: u64, buf: &mut [u8]) -> (NtStatus, usize);
    /// Monotonic tick count in milliseconds (SSDT 9 backing;
    /// kernel: LAPIC tick counter × its millisecond period).
    fn tick_count_ms(&mut self) -> u64;
    /// Create/open a root FAT32 file by ANSI path bytes (SSDT 10);
    /// returns the handle value. `write_access` gates create/
    /// truncate dispositions.
    fn create_file(
        &mut self,
        path: &[u8],
        disposition: u32,
        write_access: bool,
    ) -> KernelResult<u64>;
    /// Size of an open file handle (SSDT 11).
    fn get_file_size(&mut self, handle: u64) -> KernelResult<u64>;
    /// Move an open file's offset; returns the new absolute
    /// position (SSDT 12). `method`: 0=SET, 1=CURRENT, 2=END.
    fn set_file_pointer(&mut self, handle: u64, dist: i64, method: u32) -> KernelResult<u64>;
    /// Delete a root FAT32 file by ANSI path bytes (SSDT 15).
    fn delete_file(&mut self, path: &[u8]) -> NtStatus;
    /// Resolve `name` in the export table of the mapped module
    /// at `module` (SSDT 13); returns its VA.
    fn get_proc_address(&mut self, module: u64, name: &[u8]) -> KernelResult<u64>;
    /// `(sectors_per_cluster, bytes_per_sector, free_clusters,
    /// total_clusters)` for the active volume (SSDT 16).
    fn disk_free_space(&mut self) -> KernelResult<(u32, u32, u32, u32)>;
    /// Local wall-clock parts `(year, month, day, hour, minute,
    /// second)` from the RTC (SSDT 17 backing; ms resolution is
    /// 1s at the CMOS source — handler reports 0 ms).
    fn local_time_parts(&mut self) -> (u16, u16, u16, u16, u16, u16);
    /// Create a top-level window (SSDT 18). `class` may be an
    /// ATOM value (<0x10000, resolved via the kernel class
    /// registry) or a class-name string; the handler passes the
    /// raw u64 through `class_or_atom` (name bytes when >= 0x10000
    /// via `class_name`). Returns the HWND value.
    fn create_window(
        &mut self,
        class_name: &[u8],
        title: &[u8],
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) -> KernelResult<u64>;
    /// Resolve a class ATOM (1-based registration index) to its
    /// registered name (SSDT 18 helper for atom-form classes).
    fn class_name_for_atom(&mut self, atom: u16) -> KernelResult<[u8; 32]>;
    /// Destroy a window: posts WM_DESTROY, drops its queued
    /// messages, removes it from the compositor (SSDT 19).
    fn destroy_window(&mut self, hwnd: u64) -> NtStatus;
    /// Show/hide a window (SSDT 20); returns previous visibility.
    fn show_window(&mut self, hwnd: u64, show: bool) -> KernelResult<bool>;
    /// Move/resize a window, w/h <= 0 keeps current (SSDT 21).
    fn set_window_pos(&mut self, hwnd: u64, x: i32, y: i32, w: i32, h: i32) -> NtStatus;
    /// Window rect `(x, y, right, bottom)` (SSDT 22).
    fn get_window_rect(&mut self, hwnd: u64) -> KernelResult<(i32, i32, i32, i32)>;
    /// Enqueue a message (SSDT 23). hwnd 0 targets the thread
    /// queue (WM_QUIT path).
    fn post_message(&mut self, hwnd: u64, msg: u32, wparam: u64, lparam: u64) -> NtStatus;
    /// Oldest queued message matching `filter` (0 = any):
    /// `(hwnd, message, wparam, lparam)`, optionally removed.
    /// `OBJECT_NAME_NOT_FOUND` when the queue has no match.
    fn peek_message(&mut self, filter: u64, remove: bool) -> KernelResult<(u32, u32, u64, u64)>;
    /// TranslateMessage core (SSDT 25): WM_KEYDOWN enqueues a
    /// mapped WM_CHAR. Always succeeds (FALSE is a Win32-level
    /// outcome handled in the stub).
    fn translate_message(&mut self, hwnd: u64, msg: u32, wparam: u64) -> NtStatus;
    /// Mark a window's rect damaged for the next compose (26).
    fn update_window(&mut self, hwnd: u64) -> NtStatus;
    /// Set the absolute cursor position (SSDT 27).
    fn set_cursor_pos(&mut self, x: i32, y: i32) -> NtStatus;
    /// Window long value by index (-16 style, -20 exstyle,
    /// -21 userdata, -4 wndproc) (SSDT 28).
    fn get_window_long(&mut self, hwnd: u64, index: i32) -> KernelResult<i64>;
    /// Set a window long; returns the previous value (SSDT 29).
    fn set_window_long(&mut self, hwnd: u64, index: i32, value: i64) -> KernelResult<i64>;
    /// Set the process current directory from a user ANSI path
    /// (SSDT 35). The kernel normalizes + validates existence.
    fn set_current_directory(&mut self, path: &[u8]) -> NtStatus;
    /// Fill `out` with the current-directory display path
    /// (`/`-joined); returns its full length (SSDT 36).
    fn current_directory(&mut self, out: &mut [u8]) -> usize;
    /// Create a compat-mode thread (SSDT 30): schedules cooperatively
    /// at wait/yield syscalls. `flags` bit 0x4 = CREATE_SUSPENDED.
    fn create_compat_thread(
        &mut self,
        start: u64,
        param: u64,
        flags: u32,
        out_handle: &mut u32,
        out_tid: &mut u32,
    ) -> NtStatus;
    /// Wait on a compat thread/semaphore handle (SSDT 31): returns the
    /// raw wait result (0 = WAIT_OBJECT_0, 0x102 = WAIT_TIMEOUT,
    /// 0xFFFF_FFFF = WAIT_FAILED). May context-switch cooperatively.
    fn wait_compat_object(&mut self, handle: u64, timeout_ms: u32) -> u32;
    /// Create a compat semaphore (SSDT 32).
    fn create_semaphore_compat(
        &mut self,
        initial: u32,
        maximum: u32,
        out_handle: &mut u32,
    ) -> NtStatus;
    /// Release a compat semaphore (SSDT 33): returns previous count
    /// via `out_prev`; bool is the Win32 BOOL result.
    fn release_semaphore_compat(&mut self, handle: u64, count: u32, out_prev: &mut u32) -> bool;
    /// Exit the calling compat thread (SSDT 34): marks done and
    /// switches to the waiter/main. Never returns.
    fn exit_compat_thread(&mut self, code: u32) -> !;
    /// Cooperatively yield to another runnable compat thread (SSDT 37).
    fn compat_yield(&mut self);
    /// M1 test thread exit (SSDT 43): never returns. arg0 = the
    /// exiting thread id (201/202), arg1 = exit code.
    fn m1_done(&mut self, id: u32, code: u32) -> NtStatus;
    /// M1 event create (SSDT 44): writes a handle via `out_handle`.
    fn m1_create_event(
        &mut self,
        manual_reset: bool,
        initial_state: bool,
        out_handle: &mut u32,
    ) -> NtStatus;
    /// M1 event set (SSDT 45): wakes a parked waiter if any.
    fn m1_set_event(&mut self, handle: u64) -> NtStatus;
    /// M1 event wait (SSDT 46): parks the current thread until
    /// signaled or `timeout_ms` elapses.
    fn m1_wait_event(&mut self, handle: u64, timeout_ms: u32) -> NtStatus;
    /// Create a user-space thread (SSDT 47, NtCreateThreadEx).
    /// Default: honest NOT_IMPLEMENTED (test mocks / hosts).
    fn create_thread_ex(&mut self, _request: &SysRequest) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Terminate a user-space thread (SSDT 48, NtTerminateThread).
    fn terminate_thread(&mut self, _handle: u64, _exit_code: u32) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Wait on a thread/event handle (SSDT 49): raw WAIT_* result.
    fn wait_for_single_object(&mut self, _handle: u64, _timeout_ms: u32) -> u32 {
        0xFFFF_FFFF // WAIT_FAILED
    }
    /// Futex wait on a user address (SSDT 50, NtWaitOnAddress).
    /// `size` = compare width in bytes (4 or 8).
    fn wait_on_address(
        &mut self,
        _address: u64,
        _comparison_value: u64,
        _timeout_ms: u64,
        _alertable: u32,
        _size: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Futex wake (SSDT 51 single / 52 all).
    fn wake_by_address(&mut self, _address: u64, _wake_all: bool) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// FILETIME (SSDT 53): write 8-byte 100-ns ticks since 1601.
    fn get_system_time_as_file_time(&mut self, _out_ptr: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Resume a suspended M2 thread (SSDT 54): prev suspend count,
    /// or u32::MAX on error.
    fn resume_thread(&mut self, _handle: u64) -> u32 {
        u32::MAX
    }
    /// Suspend an M2 thread (SSDT 55): prev suspend count, or
    /// u32::MAX on error.
    fn suspend_thread(&mut self, _handle: u64) -> u32 {
        u32::MAX
    }
    /// Resume a suspended compat thread (SSDT 38): returns the
    /// previous suspend count, or u32::MAX on error.
    fn resume_compat_thread(&mut self, handle: u64) -> u32;
    /// Create a compat event (SSDT 39).
    fn create_event_compat(
        &mut self,
        manual_reset: bool,
        initial_state: bool,
        out_handle: &mut u32,
    ) -> NtStatus;
    /// Set or reset a compat event (SSDT 40): bool is the Win32 BOOL result.
    fn set_event_compat(&mut self, handle: u64, set_not_reset: bool) -> bool;
    /// Software D3D8 operation (SSDT 41, internal): `args[0]` is `op`.
    fn d3d8_op(&mut self, _args: [u64; 8]) -> i32 {
        0x8000_4001u32 as i32 // E_NOTIMPL
    }
    /// Compat DirectInput/PS2 input bridge (SSDT 42, internal).
    fn compat_input(&mut self, _mode: u32, _buf_ptr: u64, _len: u32) -> i32 {
        0x8000_4001u32 as i32 // E_NOTIMPL
    }
    /// High-resolution monotonic counter in microseconds (SSDT 14 backing,
    /// QPC frequency = 1_000_000 Hz). Defaults to `tick_count_ms() * 1000`.
    fn qpc_counter_us(&mut self) -> u64 {
        self.tick_count_ms().saturating_mul(1000)
    }
    /// Sleep / delay execution for `delay_ms` milliseconds (SSDT 56).
    fn delay_execution(&mut self, _alertable: bool, _delay_ms: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Wait on multiple handles (SSDT 57): returns Win32 wait result.
    fn wait_for_multiple_objects(&mut self, _handles: &[u64], _wait_all: bool, _timeout_ms: u32) -> u32 {
        0xFFFF_FFFF
    }
    /// Spawn a new PE32+ user process (SSDT 58): returns `(handle, pid)`.
    fn create_user_process(
        &mut self,
        _image_path: &[u8],
        _cmdline: &[u8],
        _flags: u32,
    ) -> KernelResult<(u64, u32)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Open an existing process by PID (SSDT 59).
    fn open_process(&mut self, _desired_access: u32, _pid: u32) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Query process information (SSDT 60).
    fn query_information_process(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _buf_ptr: u64,
        _buf_len: u32,
        _ret_len_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Query system information (SSDT 61).
    fn query_system_information(
        &mut self,
        _info_class: u32,
        _buf_ptr: u64,
        _buf_len: u32,
        _ret_len_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Set process information / priority class (SSDT 62).
    fn set_information_process(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _buf_ptr: u64,
        _buf_len: u32,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Enumerate directory entry at `index` (SSDT 63): returns `(attr, size, name_len)`.
    fn query_directory_file(
        &mut self,
        _dir_path: &[u8],
        _index: u32,
        _out_name: &mut [u8; 64],
    ) -> KernelResult<(u32, u64, usize)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Query file attributes and size for `path` (SSDT 64): returns `(attributes, size)`.
    fn query_file_attributes(&mut self, _path: &[u8]) -> KernelResult<(u32, u64)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Log a ring-3 unimplemented-stub hit once per symbol (SSDT 73).
    fn debug_trace_stub(&mut self, _msg: &[u8]) -> NtStatus {
        NtStatus::SUCCESS
    }
    /// Real `GlobalMemoryStatusEx(LPMEMORYSTATUSEX)` (SSDT 74).
    fn global_memory_status_ex(&mut self, _out_ptr: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Create shared-memory compositor surface (SSDT 65).
    fn gdi_create_surface(
        &mut self,
        _width: u32,
        _height: u32,
        _x: i32,
        _y: i32,
        _flags: u32,
        _out_info_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Destroy compositor surface (SSDT 66).
    fn gdi_destroy_surface(&mut self, _handle: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Present dirty rect of compositor surface (SSDT 67).
    fn gdi_present_surface(
        &mut self,
        _handle: u64,
        _dx: i32,
        _dy: i32,
        _dw: u32,
        _dh: u32,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Move/resize compositor surface (SSDT 68).
    fn gdi_move_resize_surface(
        &mut self,
        _handle: u64,
        _x: i32,
        _y: i32,
        _w: u32,
        _h: u32,
        _out_info_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Change surface z-order/focus/visibility (SSDT 69).
    fn gdi_set_window_zorder(&mut self, _handle: u64, _cmd: u32) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Poll or block for next input event on surface (SSDT 70).
    fn gdi_poll_input_event(
        &mut self,
        _handle: u64,
        _timeout_ms: u32,
        _out_event_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Capture live composited screen region into user buffer (SSDT 71).
    fn gdi_capture_screen(
        &mut self,
        _x: i32,
        _y: i32,
        _w: u32,
        _h: u32,
        _dst_ptr: u64,
        _dst_len: u32,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Inject an input event into a surface's queue (SSDT 72).
    fn gdi_inject_input_event(&mut self, _handle: u64, _event_bytes: &[u8; 32]) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Anti-aliased text output via ntfont (SSDT 111). The handler
    /// decodes UTF-16 from user memory once and passes the `&str`;
    /// rendering into the HWND's compositor surface happens in the
    /// kernel implementation over `win32k` + `ntfont`.
    fn gdi_ext_text_out_w(
        &mut self,
        x: i32,
        y: i32,
        _flags: u32,
        text: &str,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Text metrics via ntfont (SSDT 112): fills a `TEXTMETRICW`
    /// structure in user memory at `tm_out_ptr`. Returns
    /// `INVALID_PARAMETER` on bad args, `NOT_IMPLEMENTED` when no
    /// framebuffer is bound.
    fn gdi_get_text_metrics_w(
        &mut self,
        _tm_out_ptr: u64,
        _size: u32,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Text extent via ntfont (SSDT 113): computes `SIZE` and
    /// per-character `DX` widths. Handler decodes UTF-16 text once;
    /// kernel writes `SIZE`, `DX[]`, and `fit` to user memory.
    fn gdi_get_text_extent_ex_w(
        &mut self,
        _text: &str,
        _max_ext: i32,
        _fit_ptr: u64,
        _dx_ptr: u64,
        _sz_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Commit #4: Flush registry key to persistent hive (SSDT 114).
    /// Serializes the in-memory registry tree for `handle` to FAT32
    /// at `\Windows\System32\config\SOFTWARE.HIVE`. Returns
    /// `INVALID_PARAMETER` on bad args, `NOT_IMPLEMENTED` until hive
    /// write-back is fully implemented.
    fn flush_key(&mut self, _handle: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Commit #2/#3-fix: create a named/unnamed mutex (SSDT 100).
    /// `name` is the decoded object name (None = unnamed);
    /// `initial_owner` acquires it for the caller immediately.
    fn create_mutant(
        &mut self,
        _name: Option<&str>,
        _initial_owner: bool,
    ) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Open a mutex by name (SSDT 101).
    fn open_mutant(&mut self, _name: &str) -> KernelResult<u64> {
        Err(NtStatus::OBJECT_NAME_NOT_FOUND)
    }
    /// Release one recursion level (SSDT 102); returns previous count.
    fn release_mutant(&mut self, _handle: u64) -> KernelResult<i32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Query mutant basic info into user buffer (SSDT 103).
    fn query_mutant(
        &mut self,
        _handle: u64,
        _buf_ptr: u64,
        _buf_len: u32,
        _ret_len_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Create a named/unnamed semaphore (SSDT 104).
    fn create_semaphore(
        &mut self,
        _name: Option<&str>,
        _initial: i32,
        _maximum: i32,
    ) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Open a semaphore by name (SSDT 105).
    fn open_semaphore(&mut self, _name: &str) -> KernelResult<u64> {
        Err(NtStatus::OBJECT_NAME_NOT_FOUND)
    }
    /// Release semaphore count (SSDT 106); returns previous count.
    fn release_semaphore_sync(&mut self, _handle: u64, _release_count: i32) -> KernelResult<i32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Query semaphore basic info into user buffer (SSDT 107).
    fn query_semaphore(
        &mut self,
        _handle: u64,
        _buf_ptr: u64,
        _buf_len: u32,
        _ret_len_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Duplicate a handle within the process (SSDT 108, identity).
    fn duplicate_object(
        &mut self,
        _source_handle: u64,
        _desired_access: u32,
        _options: u32,
    ) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Query thread information (SSDT 109): kernel writes directly
    /// to the user buffer (classes 0 basic, 16 exit code).
    fn query_information_thread(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _buf_ptr: u64,
        _buf_len: u32,
        _ret_len_ptr: u64,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Set thread information (SSDT 110): accessibility-class sets
    /// that Wine probes are accepted as no-ops.
    fn set_information_thread(
        &mut self,
        _handle: u64,
        _info_class: u32,
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Phase W1: update page-table protection for `[base, base+size)` (SSDT 81).
    /// Returns previous Win32 `PAGE_*` protection.
    fn protect_virtual_memory(
        &mut self,
        _base: u64,
        _size: u64,
        _new_protect: u32,
    ) -> KernelResult<u32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: create an anonymous or file-backed section (SSDT 82).
    fn create_section(
        &mut self,
        _max_size: u64,
        _protect: u32,
        _alloc_attrs: u32,
        _file_handle: u64,
    ) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: map a view of a section into the current process (SSDT 83).
    /// Returns `(mapped_base, mapped_view_size)`.
    fn map_view_of_section(
        &mut self,
        _section_handle: u64,
        _base_hint: u64,
        _view_size: u64,
        _file_offset: u64,
        _protect: u32,
    ) -> KernelResult<(u64, u64)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: unmap a mapped section view (SSDT 84).
    fn unmap_view_of_section(&mut self, _base: u64) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Phase W1: create an anonymous ring-buffer pipe (SSDT 85).
    /// Returns `(read_handle, write_handle)`.
    fn create_pipe(&mut self, _capacity: u32) -> KernelResult<(u64, u64)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: `NtSetInformationFile` (SSDT 86).
    fn set_information_file(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _data: &[u8],
    ) -> NtStatus {
        NtStatus::NOT_IMPLEMENTED
    }
    /// Phase W1: `NtQueryInformationFile` (SSDT 87). Returns bytes written.
    fn query_information_file(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _out: &mut [u8],
    ) -> KernelResult<usize> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: `NtQueryDirectoryFile` handle-based enumeration (SSDT 88).
    /// Returns bytes written (0 when no more entries match).
    fn query_directory_file_nt(
        &mut self,
        _handle: u64,
        _info_class: u32,
        _pattern: &[u8],
        _restart: bool,
        _out: &mut [u8],
    ) -> KernelResult<usize> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Phase W1: runtime `LdrLoadDll` (SSDT 89). Loads `name` and missing
    /// transitive deps into the active process CR3, patches IATs, and fills
    /// `out_recs` (64-byte leaf-first records: base@0, entry@8, size@16,
    /// name_len@20, name@24). Returns `(primary_base, newly_loaded_count)`.
    fn ldr_load_dll(
        &mut self,
        _name: &[u8],
        _out_recs: &mut [[u8; 64]],
    ) -> KernelResult<(u64, usize)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// NT Event object syscalls (SSDT 90..=95).
    fn nt_create_event(
        &mut self,
        _manual_reset: bool,
        _initial_state: bool,
    ) -> KernelResult<u64> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    fn nt_set_event(&mut self, _handle: u64) -> KernelResult<i32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    fn nt_reset_event(&mut self, _handle: u64) -> KernelResult<i32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    fn nt_pulse_event(&mut self, _handle: u64) -> KernelResult<i32> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    fn nt_query_event(&mut self, _handle: u64) -> KernelResult<(u32, i32)> {
        Err(NtStatus::NOT_IMPLEMENTED)
    }
    /// Observability hook invoked before every dispatch (default no-op;
    /// the kernel logs a bounded trace for async desktop threads).
    fn trace_syscall(&mut self, _number: u64, _args: [u64; 8]) {}
    /// Phase W3: `NtDeviceIoControlFile` (SSDT 96) for `\Device\Afd`.
    fn device_io_control_file(
        &mut self,
        _handle: u64,
        _ioctl: u32,
        _in_buf: &[u8],
        _out_buf: &mut [u8],
    ) -> KernelResult<usize> {
        Err(NtStatus(0xC000_0010)) // STATUS_INVALID_DEVICE_REQUEST
    }
}

/// In/out parameters for `NtAllocateVirtualMemory` (copied once from
/// user pointers by the handler, results written back once).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VmAllocRequest {
    pub process_handle: u64,
    pub base: u64,
    pub size: u64,
    pub alloc_type: u32,
    pub protect: u32,
}

/// Handler signature: request + services → status.
pub type SyscallHandler = fn(&SysRequest, &mut dyn SysServices) -> NtStatus;

/// The SSDT.
pub struct Ssdt {
    pub entries: [Option<SyscallHandler>; SSDT_SIZE],
}

impl Ssdt {
    pub const fn new() -> Self {
        Self {
            entries: [None; SSDT_SIZE],
        }
    }

    pub const fn register(&mut self, number: u64, handler: SyscallHandler) {
        if (number as usize) < SSDT_SIZE {
            self.entries[number as usize] = Some(handler);
        }
    }
}

/// The built-in SSDT (indices in `number` module / ABI_MAP.md §1).
pub const fn builtin_ssdt() -> Ssdt {
    let mut table = Ssdt::new();
    table.register(
        number::ALLOCATE_VIRTUAL_MEMORY,
        handle_allocate_virtual_memory,
    );
    table.register(number::WRITE_FILE, handle_write_file);
    table.register(number::CLOSE, handle_close);
    table.register(number::FREE_VIRTUAL_MEMORY, handle_free_virtual_memory);
    table.register(number::TERMINATE_PROCESS, handle_terminate_process);
    table.register(number::OPEN_KEY, handle_open_key);
    table.register(number::QUERY_VALUE_KEY, handle_query_value_key);
    table.register(number::SET_VALUE_KEY, handle_set_value_key);
    table.register(number::CREATE_KEY, handle_create_key);
    table.register(number::OPEN_KEY_EX, handle_open_key_ex);
    table.register(number::ENUMERATE_KEY, handle_enumerate_key);
    table.register(number::ENUMERATE_VALUE_KEY, handle_enumerate_value_key);
    table.register(number::QUERY_KEY, handle_query_key);
    table.register(number::READ_FILE, handle_read_file);
    table.register(number::QUERY_TICK_COUNT, handle_query_tick_count);
    table.register(number::QUERY_PERFORMANCE_COUNTER, handle_query_performance_counter);
    table.register(number::CREATE_FILE, handle_create_file);
    table.register(number::GET_FILE_SIZE, handle_get_file_size);
    table.register(number::SET_FILE_POINTER, handle_set_file_pointer);
    table.register(number::GET_PROC_ADDRESS, handle_get_proc_address);
    table.register(
        number::QUERY_PERFORMANCE_COUNTER,
        handle_query_performance_counter,
    );
    table.register(number::DELETE_FILE, handle_delete_file);
    table.register(number::GET_DISK_FREE_SPACE, handle_get_disk_free_space);
    table.register(number::GET_LOCAL_TIME, handle_get_local_time);
    table.register(number::CREATE_WINDOW, handle_create_window);
    table.register(number::DESTROY_WINDOW, handle_destroy_window);
    table.register(number::SHOW_WINDOW, handle_show_window);
    table.register(number::SET_WINDOW_POS, handle_set_window_pos);
    table.register(number::GET_WINDOW_RECT, handle_get_window_rect);
    table.register(number::POST_MESSAGE, handle_post_message);
    table.register(number::PEEK_MESSAGE, handle_peek_message);
    table.register(number::TRANSLATE_MESSAGE, handle_translate_message);
    table.register(number::UPDATE_WINDOW, handle_update_window);
    table.register(number::SET_CURSOR_POS, handle_set_cursor_pos);
    table.register(number::GET_WINDOW_LONG, handle_get_window_long);
    table.register(number::SET_WINDOW_LONG, handle_set_window_long);
    table.register(number::SET_CURRENT_DIRECTORY, handle_set_current_directory);
    table.register(number::GET_CURRENT_DIRECTORY, handle_get_current_directory);
    table.register(number::CREATE_COMPAT_THREAD, handle_create_compat_thread);
    table.register(number::WAIT_COMPAT_OBJECT, handle_wait_compat_object);
    table.register(
        number::CREATE_SEMAPHORE_COMPAT,
        handle_create_semaphore_compat,
    );
    table.register(
        number::RELEASE_SEMAPHORE_COMPAT,
        handle_release_semaphore_compat,
    );
    table.register(number::EXIT_COMPAT_THREAD, handle_exit_compat_thread);
    table.register(number::COMPAT_YIELD, handle_compat_yield);
    table.register(number::RESUME_COMPAT_THREAD, handle_resume_compat_thread);
    table.register(number::CREATE_EVENT_COMPAT, handle_create_event_compat);
    table.register(number::SET_EVENT_COMPAT, handle_set_event_compat);
    table.register(number::D3D8_OP, handle_d3d8_op);
    table.register(number::COMPAT_INPUT, handle_compat_input);
    table.register(number::M1_DONE, handle_m1_done);
    table.register(number::M1_CREATE_EVENT, handle_m1_create_event);
    table.register(number::M1_SET_EVENT, handle_m1_set_event);
    table.register(number::M1_WAIT_EVENT, handle_m1_wait_event);
    table.register(number::CREATE_THREAD_EX, handle_create_thread_ex);
    table.register(number::TERMINATE_THREAD, handle_terminate_thread);
    table.register(number::WAIT_FOR_SINGLE_OBJECT, handle_wait_for_single_object);
    table.register(number::WAIT_ON_ADDRESS, handle_wait_on_address);
    table.register(number::WAKE_BY_ADDRESS_SINGLE, handle_wake_by_address_single);
    table.register(number::WAKE_BY_ADDRESS_ALL, handle_wake_by_address_all);
    table.register(number::GET_SYSTEM_TIME_AS_FILE_TIME, handle_get_system_time_as_file_time);
    table.register(number::RESUME_THREAD, handle_resume_thread);
    table.register(number::SUSPEND_THREAD, handle_suspend_thread);
    table.register(number::DELAY_EXECUTION, handle_delay_execution);
    table.register(number::WAIT_FOR_MULTIPLE_OBJECTS, handle_wait_for_multiple_objects);
    table.register(number::CREATE_USER_PROCESS, handle_create_user_process);
    table.register(number::OPEN_PROCESS, handle_open_process);
    table.register(number::QUERY_INFORMATION_PROCESS, handle_query_information_process);
    table.register(number::QUERY_SYSTEM_INFORMATION, handle_query_system_information);
    table.register(number::SET_INFORMATION_PROCESS, handle_set_information_process);
    table.register(number::QUERY_DIRECTORY_FILE, handle_query_directory_file);
    table.register(number::QUERY_FILE_ATTRIBUTES, handle_query_file_attributes);
    table.register(number::GDI_CREATE_SURFACE, handle_gdi_create_surface);
    table.register(number::GDI_DESTROY_SURFACE, handle_gdi_destroy_surface);
    table.register(number::GDI_PRESENT_SURFACE, handle_gdi_present_surface);
    table.register(number::GDI_MOVE_RESIZE_SURFACE, handle_gdi_move_resize_surface);
    table.register(number::GDI_SET_WINDOW_ZORDER, handle_gdi_set_window_zorder);
    table.register(number::GDI_POLL_INPUT_EVENT, handle_gdi_poll_input_event);
    table.register(number::GDI_CAPTURE_SCREEN, handle_gdi_capture_screen);
    table.register(number::GDI_INJECT_INPUT_EVENT, handle_gdi_inject_input_event);
    table.register(number::DEBUG_TRACE_STUB, handle_debug_trace_stub);
    table.register(number::GLOBAL_MEMORY_STATUS_EX, handle_global_memory_status_ex);
    table.register(number::QUERY_VIRTUAL_MEMORY, handle_query_virtual_memory);
    table.register(number::PROTECT_VIRTUAL_MEMORY, handle_protect_virtual_memory);
    table.register(number::CREATE_SECTION, handle_create_section);
    table.register(number::MAP_VIEW_OF_SECTION, handle_map_view_of_section);
    table.register(number::UNMAP_VIEW_OF_SECTION, handle_unmap_view_of_section);
    table.register(number::CREATE_PIPE, handle_create_pipe);
    table.register(number::SET_INFORMATION_FILE, handle_set_information_file);
    table.register(number::QUERY_INFORMATION_FILE, handle_query_information_file);
    table.register(number::QUERY_DIRECTORY_FILE_NT, handle_query_directory_file_nt);
    table.register(number::LDR_LOAD_DLL, handle_ldr_load_dll);
    table.register(number::CREATE_EVENT, handle_create_event);
    table.register(number::SET_EVENT, handle_set_event);
    table.register(number::RESET_EVENT, handle_reset_event);
    table.register(number::PULSE_EVENT, handle_pulse_event);
    table.register(number::QUERY_EVENT, handle_query_event);
    table.register(number::OPEN_EVENT, handle_open_event);
    table.register(number::DEVICE_IO_CONTROL_FILE, handle_device_io_control_file);
    /// Commit #2: Mutex primitives.
    table.register(number::CREATE_MUTANT, handle_create_mutant);
    table.register(number::OPEN_MUTANT, handle_open_mutant);
    table.register(number::RELEASE_MUTANT, handle_release_mutant);
    table.register(number::QUERY_MUTANT, handle_query_mutant);
    /// Commit #2: Semaphore primitives.
    table.register(number::CREATE_SEMAPHORE, handle_create_semaphore);
    table.register(number::OPEN_SEMAPHORE, handle_open_semaphore);
    table.register(number::RELEASE_SEMAPHORE, handle_release_semaphore);
    table.register(number::QUERY_SEMAPHORE, handle_query_semaphore);
    /// Commit #2: Duplicate object handle.
    table.register(number::DUPLICATE_OBJECT, handle_duplicate_object);
    /// Commit #2: Query/Set thread information.
    table.register(number::QUERY_INFORMATION_THREAD, handle_query_information_thread);
    table.register(number::SET_INFORMATION_THREAD, handle_set_information_thread);
    /// Commit #3: TrueType text rendering via ntfont
    table.register(number::GDI_EXT_TEXT_OUT_W, handle_gdi_ext_text_out_w);
    table.register(number::GDI_GET_TEXT_METRICS_W, handle_gdi_get_text_metrics_w);
    table.register(number::GDI_GET_TEXT_EXTENT_EX_W, handle_gdi_get_text_ex_ex_w);
    /// Commit #4: Flush registry key to persistent hive (SSDT 114).
    table.register(number::FLUSH_KEY, handle_flush_key);
    table
}

/// Frozen builtin table instance.
pub static SYSCALLS: Ssdt = builtin_ssdt();

/// Core dispatcher (host-testable with any `SysServices`).
pub fn dispatch(table: &Ssdt, request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let idx = request.number as usize;
    if idx >= SSDT_SIZE {
        return NtStatus::INVALID_SYSTEM_SERVICE;
    }
    services.trace_syscall(request.number, [
        request.arg(0), request.arg(1), request.arg(2), request.arg(3),
        request.arg(4), request.arg(5), request.arg(6), request.arg(7),
    ]);
    match table.entries[idx] {
        Some(handler) => handler(request, services),
        None => NtStatus::INVALID_SYSTEM_SERVICE,
    }
}

// --- Handlers -------------------------------------------------------

/// `NtQueryTickCount` (SSDT 9, internal): monotonic millisecond
/// tick count. If `arg0` is a non-null user pointer it receives
/// the full u64 value (single probed write); the low 32 bits are
/// also returned in the status register (wrapping `GetTickCount`
/// semantics) so the synthetic kernel32 stub needs no stack slot.
/// Backs the synthetic kernel32 `GetTickCount` export.
fn handle_query_tick_count(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let ms = services.tick_count_ms();
    let out_ptr = request.arg(0);
    if out_ptr != 0 {
        // Byte copy (alignment-1): callers may pass stack slots
        // that are only 4-aligned (32-bit thunk frames).
        if let Err(s) = copy_to_user(services.user_mem(), out_ptr, &ms.to_le_bytes()) {
            return s;
        }
    }
    NtStatus(ms as u32)
}

/// Copy a NUL-terminated ANSI path (≤128 bytes incl. NUL) from
/// user memory in ONE probe copy, returning the length without
/// the NUL. Missing NUL → `STATUS_INVALID_PARAMETER`.
fn copy_ansi_cstr(
    services: &mut dyn SysServices,
    ptr: u64,
    out: &mut [u8; 128],
) -> KernelResult<usize> {
    copy_from_user(services.user_mem(), ptr, out)?;
    for (i, &b) in out.iter().enumerate() {
        if b == 0 {
            return Ok(i);
        }
    }
    Err(NtStatus::INVALID_PARAMETER)
}

/// `NtCreateFile` (SSDT 10, internal): (path*, disposition,
/// desired_access, out_handle*). Dispositions: 1=CREATE_NEW,
/// 2=CREATE_ALWAYS, 3=OPEN_EXISTING, 4=OPEN_ALWAYS,
/// 5=TRUNCATE_EXISTING. GENERIC_WRITE bit (0x40000000) in
/// desired_access gates create/truncate.
fn handle_create_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut path = [0u8; 128];
    let plen = match copy_ansi_cstr(services, request.arg(0), &mut path) {
        Ok(n) => n,
        Err(s) => return s,
    };
    // Accept GENERIC_WRITE (0x4000_0000), GENERIC_ALL (0x1000_0000),
    // FILE_WRITE_DATA (0x0002), or FILE_APPEND_DATA (0x0004) — Rust std
    // passes FILE_GENERIC_WRITE (0x0012_0116) on Windows.
    let write_access = request.arg(2) & 0x5000_0006 != 0;
    match services.create_file(&path[..plen], request.arg(1) as u32, write_access) {
        Ok(handle) => {
            // HANDLE is 4 bytes for a 32-bit caller (thunk local slot);
            // an 8-byte write would clobber the saved-EBP slot above it
            // (GTA III cdvd-init fault at operator delete, 0x527004).
            let buf = handle.to_le_bytes();
            let n = if request.wow64 { 4 } else { 8 };
            match copy_to_user(services.user_mem(), request.arg(3), &buf[..n]) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

/// `NtGetFileSize` (SSDT 11, internal): (handle, _, out_size*)
/// — out pointer rides arg2 (EDX) per the WoW64 register
/// convention the thunk uses (arg1/ECX is unused).
fn handle_get_file_size(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.get_file_size(request.arg(0)) {
        Ok(size) => match copy_to_user(services.user_mem(), request.arg(2), &size.to_le_bytes()) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtSetFilePointer` (SSDT 12, internal): (handle,
/// dist_low u32, dist_high i32, method, out_pos* nullable).
/// Distance recombines as sign-extended high | low.
fn handle_set_file_pointer(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let dist =
        ((request.arg(2) as u32 as i32 as i64) << 32) | (request.arg(1) as u32 as u64 as i64);
    match services.set_file_pointer(request.arg(0), dist, request.arg(3) as u32) {
        Ok(pos) => {
            if request.arg(4) != 0 {
                match copy_to_user(services.user_mem(), request.arg(4), &pos.to_le_bytes()) {
                    Ok(()) => NtStatus::SUCCESS,
                    Err(s) => s,
                }
            } else {
                NtStatus::SUCCESS
            }
        }
        Err(s) => s,
    }
}

/// `NtGetProcAddress` (SSDT 13, internal): (module_base,
/// name_or_ordinal, out_addr*).
fn handle_get_proc_address(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut name = [0u8; 128];
    let nlen = if request.arg(1) > 0 && request.arg(1) < 0x10000 {
        // Win32 MAKEINTRESOURCEA(ordinal) lookup: encode as "#<dec>".
        name[0] = b'#';
        let mut tmp = [0u8; 8];
        let mut v = request.arg(1) as u16;
        let mut i = 0usize;
        while v > 0 {
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
            i += 1;
        }
        for k in 0..i {
            name[1 + k] = tmp[i - 1 - k];
        }
        1 + i
    } else {
        match copy_ansi_cstr(services, request.arg(1), &mut name) {
            Ok(n) => n,
            Err(s) => return s,
        }
    };
    match services.get_proc_address(request.arg(0), &name[..nlen]) {
        Ok(addr) => {
            // 32-bit callers store a 4-byte FARPROC in a 4-byte thunk
            // local (see handle_create_file): write the low u32 only.
            let buf = addr.to_le_bytes();
            let n = if request.wow64 { 4 } else { 8 };
            match copy_to_user(services.user_mem(), request.arg(2), &buf[..n]) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

/// `NtQueryPerformanceCounter` (SSDT 14, internal):
/// (counter*, frequency* nullable). Units are microseconds
/// (frequency 1_000_000 Hz) from calibrated RDTSC/monotonic clock.
fn handle_query_performance_counter(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let us = services.qpc_counter_us();
    if let Err(s) = copy_to_user(services.user_mem(), request.arg(0), &us.to_le_bytes()) {
        return s;
    }
    if request.arg(1) != 0 {
        let freq64 = 1_000_000u64.to_le_bytes();
        let freq32 = 1_000_000u32.to_le_bytes();
        let bytes: &[u8] = if request.wow64 { &freq32 } else { &freq64 };
        if let Err(s) = copy_to_user(services.user_mem(), request.arg(1), bytes) {
            return s;
        }
    }
    NtStatus::SUCCESS
}

/// `NtDeleteFile` (SSDT 15, internal): (path*).
fn handle_delete_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut path = [0u8; 128];
    let plen = match copy_ansi_cstr(services, request.arg(0), &mut path) {
        Ok(n) => n,
        Err(s) => return s,
    };
    services.delete_file(&path[..plen])
}

/// `NtGetDiskFreeSpace` (SSDT 16, internal): writes 16 bytes
/// (4×u32 LE: sectors/cluster, bytes/sector, free clusters,
/// total clusters) to `arg0`.
fn handle_get_disk_free_space(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.disk_free_space() {
        Ok((spc, bps, free, total)) => {
            let mut pack = [0u8; 16];
            pack[0..4].copy_from_slice(&spc.to_le_bytes());
            pack[4..8].copy_from_slice(&bps.to_le_bytes());
            pack[8..12].copy_from_slice(&free.to_le_bytes());
            pack[12..16].copy_from_slice(&total.to_le_bytes());
            match copy_to_user(services.user_mem(), request.arg(0), &pack) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

/// Sakamoto's algorithm: day of week (0=Sunday) for a Gregorian
/// date. Pure function for the SSDT 17 handler + host tests.
pub fn weekday_from_ymd(y: u16, m: u16, d: u16) -> u16 {
    const T: [u16; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y } as u32;
    let m = m as u32;
    let d = d as u32;
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] as u32 + d) % 7) as u16
}

/// `NtGetLocalTime` (SSDT 17, internal): writes a 16-byte
/// SYSTEMTIME (8×u16 LE: year, month, dow, day, hour, minute,
/// second, milliseconds) to `arg0`. Milliseconds are 0 (CMOS
/// 1-second source; documented resolution limit).
fn handle_get_local_time(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let (y, mo, d, h, mi, sec) = services.local_time_parts();
    let dow = weekday_from_ymd(y, mo, d);
    let mut pack = [0u8; 16];
    for (i, v) in [y, mo, dow, d, h, mi, sec, 0u16].iter().enumerate() {
        pack[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
    }
    match copy_to_user(services.user_mem(), request.arg(0), &pack) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

/// `NtCreateWindow` (SSDT 18): (class_or_atom, title*, style,
/// x, y, w, h, parent). Atom-form class (< 0x10000) resolves via
/// the kernel class registry. Returns hwnd in `*out` via arg
/// pack: handler convention writes hwnd to arg8 slot? No --
/// internal convention: hwnd returned in RAX low bits through
/// the status word is lossy; instead the caller passes an
/// out-ptr as an implicit 9th stack arg is impossible, so the
/// handler writes the hwnd to the pointer the thunk passes in
/// the `parent` slot when parent==0... Simpler frozen internal
/// contract: **the title pointer slot doubles as out-ptr after
/// the title is copied** is fragile. Frozen contract instead:
/// args = (class_or_atom, title*, style, x, y, w, h, out_hwnd*)
/// with parent unsupported in v1 (top-level only, documented).
fn handle_create_window(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let class_arg = request.arg(0);
    let mut title = [0u8; 128];
    let tlen = match copy_ansi_cstr(services, request.arg(1), &mut title) {
        Ok(n) => n,
        Err(s) => return s,
    };
    let mut atom_buf = [0u8; 32];
    let mut cbuf = [0u8; 128];
    let class_name: &[u8] = if class_arg < 0x10000 {
        match services.class_name_for_atom(class_arg as u16) {
            Ok(nm) => {
                atom_buf = nm;
                let end = nm.iter().position(|&b| b == 0).unwrap_or(32);
                &atom_buf[..end]
            }
            Err(s) => return s,
        }
    } else {
        match copy_ansi_cstr(services, class_arg, &mut cbuf) {
            Ok(n) => &cbuf[..n],
            Err(s) => return s,
        }
    };
    match services.create_window(
        class_name,
        &title[..tlen],
        request.arg(2) as u32,
        request.arg(3) as u32 as i32,
        request.arg(4) as u32 as i32,
        request.arg(5) as u32 as i32,
        request.arg(6) as u32 as i32,
    ) {
        Ok(hwnd) => match copy_to_user(services.user_mem(), request.arg(7), &hwnd.to_le_bytes()) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtDestroyWindow` (SSDT 19): (hwnd).
fn handle_destroy_window(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.destroy_window(request.arg(0))
}

/// `NtShowWindow` (SSDT 20): (hwnd, cmd_show, out_prev*).
fn handle_show_window(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.show_window(request.arg(0), request.arg(1) != 0) {
        Ok(prev) => {
            match copy_to_user(
                services.user_mem(),
                request.arg(2),
                &(prev as u64).to_le_bytes(),
            ) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

/// `NtSetWindowPos` (SSDT 21): (hwnd, x, y, w, h).
fn handle_set_window_pos(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.set_window_pos(
        request.arg(0),
        request.arg(1) as u32 as i32,
        request.arg(2) as u32 as i32,
        request.arg(3) as u32 as i32,
        request.arg(4) as u32 as i32,
    )
}

/// `NtGetWindowRect` (SSDT 22): (hwnd, out_rect16*).
fn handle_get_window_rect(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.get_window_rect(request.arg(0)) {
        Ok((x, y, r, b)) => {
            let mut pack = [0u8; 16];
            pack[0..4].copy_from_slice(&x.to_le_bytes());
            pack[4..8].copy_from_slice(&y.to_le_bytes());
            pack[8..12].copy_from_slice(&r.to_le_bytes());
            pack[12..16].copy_from_slice(&b.to_le_bytes());
            match copy_to_user(services.user_mem(), request.arg(1), &pack) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

/// `NtPostMessage` (SSDT 23): (hwnd, msg, wparam, lparam).
fn handle_post_message(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.post_message(
        request.arg(0),
        request.arg(1) as u32,
        request.arg(2),
        request.arg(3),
    )
}

/// `NtPeekMessage` (SSDT 24): (filter_hwnd, remove, is64,
/// out_msg*). Packs MSG in the caller's layout (28B x86 /
/// 48B x64); time/pt are zero-filled (no cursor tracking in v1).
fn handle_peek_message(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.peek_message(request.arg(0), request.arg(1) != 0) {
        Ok((hwnd, msg, w, l)) => {
            let is64 = request.arg(2) != 0;
            let mut pack = [0u8; 48];
            if is64 {
                pack[0..8].copy_from_slice(&(hwnd as u64).to_le_bytes());
                pack[8..12].copy_from_slice(&msg.to_le_bytes());
                pack[16..24].copy_from_slice(&w.to_le_bytes());
                pack[24..32].copy_from_slice(&l.to_le_bytes());
                match copy_to_user(services.user_mem(), request.arg(3), &pack) {
                    Ok(()) => NtStatus::SUCCESS,
                    Err(s) => s,
                }
            } else {
                pack[0..4].copy_from_slice(&hwnd.to_le_bytes());
                pack[4..8].copy_from_slice(&msg.to_le_bytes());
                pack[8..12].copy_from_slice(&(w as u32).to_le_bytes());
                pack[12..16].copy_from_slice(&(l as u32).to_le_bytes());
                match copy_to_user(services.user_mem(), request.arg(3), &pack[..28]) {
                    Ok(()) => NtStatus::SUCCESS,
                    Err(s) => s,
                }
            }
        }
        Err(s) => s,
    }
}

/// `NtTranslateMessage` (SSDT 25): (hwnd, message, wparam).
fn handle_translate_message(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.translate_message(request.arg(0), request.arg(1) as u32, request.arg(2))
}

/// `NtUpdateWindow` (SSDT 26): (hwnd).
fn handle_update_window(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.update_window(request.arg(0))
}

/// `NtSetCursorPos` (SSDT 27): (x i32, y i32).
fn handle_set_cursor_pos(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.set_cursor_pos(request.arg(0) as u32 as i32, request.arg(1) as u32 as i32)
}

/// `NtGetWindowLong` (SSDT 28): (hwnd, index i32, out*).
fn handle_get_window_long(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.get_window_long(request.arg(0), request.arg(1) as u32 as i32) {
        Ok(v) => match copy_to_user(services.user_mem(), request.arg(2), &v.to_le_bytes()) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtSetWindowLong` (SSDT 29): (hwnd, index i32, value i64,
/// out_prev*).
fn handle_set_window_long(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.set_window_long(
        request.arg(0),
        request.arg(1) as u32 as i32,
        request.arg(2) as i64,
    ) {
        Ok(prev) => match copy_to_user(services.user_mem(), request.arg(3), &prev.to_le_bytes()) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

fn handle_set_current_directory(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut path = [0u8; 128];
    let plen = match copy_ansi_cstr(services, request.arg(0), &mut path) {
        Ok(n) => n,
        Err(s) => return s,
    };
    services.set_current_directory(&path[..plen])
}

/// `NtGetCurrentDirectory` (SSDT 36, internal): (OutBuf*, Size) ->
/// required length incl. NUL returned as the raw status-register
/// value (WinAPI GetCurrentDirectoryA semantics; the services layer
/// supplies the `/`-joined display form, formatted here as
/// `C:\...` backslash form with drive).
fn handle_get_current_directory(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut disp = [0u8; 96];
    let dlen = services.current_directory(&mut disp);
    // Format "C:\" + disp ('/'->'\') + NUL.
    let mut buf = [0u8; 100];
    buf[0] = b'C';
    buf[1] = b':';
    buf[2] = b'\\';
    let mut w = 3usize;
    for &b in &disp[..dlen.min(disp.len())] {
        buf[w] = if b == b'/' { b'\\' } else { b };
        w += 1;
    }
    buf[w] = 0;
    let need = w + 1;
    let out_ptr = request.arg(0);
    let cap = request.arg(1) as usize;
    if out_ptr != 0 && cap >= need {
        if let Err(s) = copy_to_user(services.user_mem(), out_ptr, &buf[..need]) {
            return s;
        }
        return NtStatus::from_u32(w as u32);
    }
    NtStatus::from_u32(need as u32)
}

fn handle_create_compat_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (Start, Parameter, Flags, *OutHandle, *OutTid) -> NtStatus;
    // handle/tid written back as u32 pairs on success.
    let mut handle: u32 = 0;
    let mut tid: u32 = 0;
    let st = services.create_compat_thread(
        request.arg(0),
        request.arg(1),
        request.arg(2) as u32,
        &mut handle,
        &mut tid,
    );
    if !st.is_success() {
        return st;
    }
    if let Err(s) = crate::probe::write_user_value(services.user_mem(), request.arg(3), handle) {
        return s;
    }
    if request.arg(4) != 0 {
        if let Err(s) = crate::probe::write_user_value(services.user_mem(), request.arg(4), tid) {
            return s;
        }
    }
    NtStatus::SUCCESS
}

fn handle_wait_compat_object(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (Handle, TimeoutMs) -> raw wait result in eax (Win32 semantics).
    let r = services.wait_compat_object(request.arg(0), request.arg(1) as u32);
    NtStatus::from_u32(r)
}

fn handle_create_semaphore_compat(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    // (InitialCount, MaximumCount, *OutHandle) -> NtStatus.
    let mut handle: u32 = 0;
    let st =
        services.create_semaphore_compat(request.arg(0) as u32, request.arg(1) as u32, &mut handle);
    if !st.is_success() {
        return st;
    }
    match crate::probe::write_user_value(services.user_mem(), request.arg(2), handle) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_release_semaphore_compat(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    // (Handle, ReleaseCount, *PrevCount) -> BOOL in eax.
    let mut prev: u32 = 0;
    let ok = services.release_semaphore_compat(request.arg(0), request.arg(1) as u32, &mut prev);
    if !ok {
        return NtStatus::from_u32(0);
    }
    if request.arg(2) != 0 {
        if let Err(s) = crate::probe::write_user_value(services.user_mem(), request.arg(2), prev) {
            return s;
        }
    }
    NtStatus::from_u32(1)
}

fn handle_exit_compat_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.exit_compat_thread(request.arg(0) as u32)
}

fn handle_compat_yield(_request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.compat_yield();
    NtStatus::SUCCESS
}

fn handle_resume_compat_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (Handle) -> previous suspend count (or -1) in eax.
    let r = services.resume_compat_thread(request.arg(0));
    NtStatus::from_u32(r)
}

fn handle_create_event_compat(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (ManualReset, InitialState, *OutHandle) -> NtStatus.
    let mut handle: u32 = 0;
    let st = services.create_event_compat(request.arg(0) != 0, request.arg(1) != 0, &mut handle);
    if !st.is_success() {
        return st;
    }
    match crate::probe::write_user_value(services.user_mem(), request.arg(2), handle) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_set_event_compat(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (Handle, SetNotReset) -> BOOL in eax.
    let ok = services.set_event_compat(request.arg(0), request.arg(1) != 0);
    NtStatus::from_u32(if ok { 1 } else { 0 })
}

fn handle_d3d8_op(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    NtStatus::from_u32(services.d3d8_op(request.args) as u32)
}

fn handle_m1_done(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.m1_done(request.arg(0) as u32, request.arg(1) as u32)
}

fn handle_m1_create_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // (ManualReset, InitialState, *OutHandle) -> NtStatus.
    let mut handle: u32 = 0;
    let st = services.m1_create_event(request.arg(0) != 0, request.arg(1) != 0, &mut handle);
    if !st.is_success() {
        return st;
    }
    match crate::probe::write_user_value(services.user_mem(), request.arg(2), handle) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_m1_set_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.m1_set_event(request.arg(0))
}

fn handle_m1_wait_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.m1_wait_event(request.arg(0), request.arg(1) as u32)
}

fn handle_create_thread_ex(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.create_thread_ex(request)
}

fn handle_terminate_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.terminate_thread(request.arg(0), request.arg(1) as u32)
}

fn handle_wait_for_single_object(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    NtStatus::from_u32(services.wait_for_single_object(request.arg(0), request.arg(1) as u32))
}

fn handle_wait_on_address(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // arg4 = compare size in bytes (1, 2, 4, or 8; 0 defaults to 8 —
    // the Win32 WaitOnAddress Size field, forwarded by the shim).
    let size = match request.arg(4) {
        1 | 2 | 4 | 8 => request.arg(4),
        _ => 8,
    };
    services.wait_on_address(
        request.arg(0),
        request.arg(1),
        request.arg(2),
        request.arg(3) as u32,
        size,
    )
}

fn handle_wake_by_address_single(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.wake_by_address(request.arg(0), false)
}

fn handle_wake_by_address_all(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.wake_by_address(request.arg(0), true)
}

fn handle_get_system_time_as_file_time(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.get_system_time_as_file_time(request.arg(0))
}

fn handle_resume_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    NtStatus::from_u32(services.resume_thread(request.arg(0)))
}

fn handle_suspend_thread(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    NtStatus::from_u32(services.suspend_thread(request.arg(0)))
}

fn handle_delay_execution(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.delay_execution(request.arg(0) != 0, request.arg(1))
}

fn handle_wait_for_multiple_objects(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let count = (request.arg(0) as usize).min(16);
    if count == 0 {
        return NtStatus::from_u32(0xFFFF_FFFF);
    }
    let mut handles = [0u64; 16];
    let mut raw = [0u8; 16 * 8];
    if copy_from_user(services.user_mem(), request.arg(1), &mut raw[..count * 8]).is_err() {
        return NtStatus::from_u32(0xFFFF_FFFF);
    }
    for i in 0..count {
        handles[i] = u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().unwrap());
    }
    NtStatus::from_u32(services.wait_for_multiple_objects(
        &handles[..count],
        request.arg(2) != 0,
        request.arg(3) as u32,
    ))
}

fn handle_create_user_process(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut path = [0u8; 128];
    let plen = match copy_ansi_cstr(services, request.arg(0), &mut path) {
        Ok(n) => n,
        Err(s) => return s,
    };
    let mut cmd = [0u8; 128];
    let clen = if request.arg(1) != 0 {
        match copy_ansi_cstr(services, request.arg(1), &mut cmd) {
            Ok(n) => n,
            Err(s) => return s,
        }
    } else {
        0
    };
    match services.create_user_process(&path[..plen], &cmd[..clen], request.arg(2) as u32) {
        Ok((handle, pid)) => {
            if request.arg(3) != 0 {
                if let Err(s) = copy_to_user(services.user_mem(), request.arg(3), &handle.to_le_bytes()) {
                    return s;
                }
            }
            if request.arg(4) != 0 {
                if let Err(s) = crate::probe::write_user_value(services.user_mem(), request.arg(4), pid) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

fn handle_open_process(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.open_process(request.arg(0) as u32, request.arg(1) as u32) {
        Ok(handle) => match copy_to_user(services.user_mem(), request.arg(2), &handle.to_le_bytes()) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

fn handle_query_information_process(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.query_information_process(
        request.arg(0),
        request.arg(1) as u32,
        request.arg(2),
        request.arg(3) as u32,
        request.arg(4),
    )
}

fn handle_query_system_information(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.query_system_information(
        request.arg(0) as u32,
        request.arg(1),
        request.arg(2) as u32,
        request.arg(3),
    )
}

fn handle_set_information_process(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.set_information_process(
        request.arg(0),
        request.arg(1) as u32,
        request.arg(2),
        request.arg(3) as u32,
    )
}

fn handle_query_directory_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut dir = [0u8; 128];
    let dlen = if request.arg(0) != 0 {
        match copy_ansi_cstr(services, request.arg(0), &mut dir) {
            Ok(n) => n,
            Err(s) => return s,
        }
    } else {
        0
    };
    let mut name = [0u8; 64];
    match services.query_directory_file(&dir[..dlen], request.arg(1) as u32, &mut name) {
        Ok((attr, size, nlen)) => {
            // Pack: attr@0 u32, name_len@4 u32, size@8 u64, name@16 [u8;64] = 80 bytes.
            let mut pack = [0u8; 80];
            pack[0..4].copy_from_slice(&attr.to_le_bytes());
            pack[4..8].copy_from_slice(&(nlen as u32).to_le_bytes());
            pack[8..16].copy_from_slice(&size.to_le_bytes());
            pack[16..16 + nlen.min(64)].copy_from_slice(&name[..nlen.min(64)]);
            let want = (request.arg(3) as usize).min(80);
            if want < 16 {
                return NtStatus::BUFFER_TOO_SMALL;
            }
            match copy_to_user(services.user_mem(), request.arg(2), &pack[..want]) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

fn handle_query_file_attributes(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut path = [0u8; 128];
    let plen = match copy_ansi_cstr(services, request.arg(0), &mut path) {
        Ok(n) => n,
        Err(s) => return s,
    };
    match services.query_file_attributes(&path[..plen]) {
        Ok((attr, size)) => {
            let mut pack = [0u8; 16];
            pack[0..4].copy_from_slice(&attr.to_le_bytes());
            pack[8..16].copy_from_slice(&size.to_le_bytes());
            match copy_to_user(services.user_mem(), request.arg(1), &pack) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => s,
            }
        }
        Err(s) => s,
    }
}

fn handle_gdi_create_surface(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_create_surface(
        request.arg(0) as u32,
        request.arg(1) as u32,
        request.arg(2) as i32,
        request.arg(3) as i32,
        request.arg(4) as u32,
        request.arg(5),
    )
}

fn handle_gdi_destroy_surface(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_destroy_surface(request.arg(0))
}

fn handle_gdi_present_surface(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_present_surface(
        request.arg(0),
        request.arg(1) as i32,
        request.arg(2) as i32,
        request.arg(3) as u32,
        request.arg(4) as u32,
    )
}

fn handle_gdi_move_resize_surface(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.gdi_move_resize_surface(
        request.arg(0),
        request.arg(1) as i32,
        request.arg(2) as i32,
        request.arg(3) as u32,
        request.arg(4) as u32,
        request.arg(5),
    )
}

fn handle_gdi_set_window_zorder(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_set_window_zorder(request.arg(0), request.arg(1) as u32)
}

fn handle_gdi_poll_input_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_poll_input_event(request.arg(0), request.arg(1) as u32, request.arg(2))
}

fn handle_gdi_capture_screen(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.gdi_capture_screen(
        request.arg(0) as i32,
        request.arg(1) as i32,
        request.arg(2) as u32,
        request.arg(3) as u32,
        request.arg(4),
        request.arg(5) as u32,
    )
}

fn handle_gdi_inject_input_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let mut ev = [0u8; 32];
    if let Err(s) = copy_from_user(services.user_mem(), request.arg(1), &mut ev) {
        return s;
    }
    services.gdi_inject_input_event(request.arg(0), &ev)
}

fn handle_debug_trace_stub(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let ptr = request.arg(0);
    let len = (request.arg(1) as usize).min(96);
    if ptr == 0 || len == 0 {
        return NtStatus::SUCCESS;
    }
    let mut buf = [0u8; 96];
    if let Err(s) = copy_from_user(services.user_mem(), ptr, &mut buf[..len]) {
        return s;
    }
    services.debug_trace_stub(&buf[..len])
}

fn handle_global_memory_status_ex(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.global_memory_status_ex(request.arg(0))
}

/// NtQueryVirtualMemory(ProcessHandle, BaseAddress, InfoClass,
/// Buffer, BufferLength, ReturnLength): fills a Windows x64
/// MEMORY_BASIC_INFORMATION (48 bytes on Win64) for the region containing
/// the address. Unmapped addresses report MEM_FREE with the
/// distance to the next mapped region (or the canonical limit).
fn handle_query_virtual_memory(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let addr = request.arg(1);
    let buf_ptr = request.arg(3);
    let buf_len = request.arg(4) as usize;
    if buf_ptr == 0 || buf_len < 48 {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    let mut mbi = [0u8; 48];
    if let Some((base, size, protect, committed)) = services.vm_region_at(addr & !0xFFF) {
        let page = addr & !0xFFF;
        mbi[0..8].copy_from_slice(&page.to_le_bytes());
        mbi[8..16].copy_from_slice(&base.to_le_bytes());
        mbi[16..20].copy_from_slice(&protect.to_le_bytes());
        mbi[24..32].copy_from_slice(&size.to_le_bytes());
        mbi[32..36].copy_from_slice(&(if committed { 0x1000u32 } else { 0x2000u32 }).to_le_bytes()); // MEM_COMMIT / MEM_RESERVE
        mbi[36..40].copy_from_slice(&protect.to_le_bytes());
        mbi[40..44].copy_from_slice(&0x20000u32.to_le_bytes()); // MEM_PRIVATE
    } else {
        let page = addr & !0xFFF;
        mbi[0..8].copy_from_slice(&page.to_le_bytes());
        mbi[24..32].copy_from_slice(&0x1000_0000_0000u64.saturating_sub(page).to_le_bytes());
        mbi[32..36].copy_from_slice(&0x10000u32.to_le_bytes()); // MEM_FREE
        mbi[36..40].copy_from_slice(&0x01u32.to_le_bytes()); // PAGE_NOACCESS
    }
    match copy_to_user(services.user_mem(), buf_ptr, &mbi) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_compat_input(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    NtStatus::from_u32(services.compat_input(
        request.arg(0) as u32,
        request.arg(1),
        request.arg(2) as u32,
    ) as u32)
}

fn handle_close(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.close_handle(request.arg(0))
}

fn handle_terminate_process(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.terminate_process(request.arg(0), request.arg(1) as i32)
}

/// Read a u64 from a possibly only-4-byte-aligned user pointer as
/// two u32 halves (32-bit callers' stack slots are 4-aligned, and
/// `read_user_value::<u64>` would reject them on alignment).
fn read_u64_loose<M: UserMemory + ?Sized>(mem: &mut M, ptr: u64) -> KernelResult<u64> {
    let lo: u32 = read_user_value(mem, ptr)?;
    let hi: u32 = read_user_value(mem, ptr + 4)?;
    Ok(lo as u64 | (hi as u64) << 32)
}

/// Write a u64 to a possibly only-4-byte-aligned user pointer (see
/// [`read_u64_loose`]).
fn write_u64_loose<M: UserMemory + ?Sized>(mem: &mut M, ptr: u64, value: u64) -> KernelResult<()> {
    crate::probe::write_user_value(mem, ptr, value as u32)?;
    crate::probe::write_user_value(mem, ptr + 4, (value >> 32) as u32)
}

fn handle_allocate_virtual_memory(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    // NtAllocateVirtualMemory(ProcessHandle, *BaseAddress, ZeroBits,
    //   *RegionSize, AllocationType, Protect)
    let base_ptr = request.arg(1);
    let size_ptr = request.arg(3);
    let alloc_type = request.arg(4) as u32;
    let protect = request.arg(5) as u32;
    let mem = services.user_mem();
    // Single-copy reads of the in/out pointers' targets.
    let base_in: u64 = match read_u64_loose(mem, base_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    let size_in: u64 = match read_u64_loose(mem, size_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    let mut req = VmAllocRequest {
        process_handle: request.arg(0),
        base: base_in,
        size: size_in,
        alloc_type,
        protect,
    };
    let status = services.alloc_vm(&mut req);
    if status.is_success() {
        // Write results back once (on success only, like NT).
        if let Err(s) = write_u64_loose(services.user_mem(), base_ptr, req.base) {
            return s;
        }
        if let Err(s) = write_u64_loose(services.user_mem(), size_ptr, req.size) {
            return s;
        }
    }
    status
}

fn handle_free_virtual_memory(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtFreeVirtualMemory(ProcessHandle, *BaseAddress, *RegionSize, FreeType)
    let base_ptr = request.arg(1);
    let size_ptr = request.arg(2);
    let free_type = request.arg(3) as u32;
    let mem = services.user_mem();
    let base: u64 = match read_u64_loose(mem, base_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    let size: u64 = match read_u64_loose(mem, size_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    let status = services.free_vm(request.arg(0), base, size, free_type);
    if status.is_success() && free_type & crate::vm::alloc_type::MEM_RELEASE != 0 {
        // NT sets *RegionSize to 0 and *BaseAddress to NULL on release.
        let _ = write_u64_loose(services.user_mem(), size_ptr, 0);
        let _ = write_u64_loose(services.user_mem(), base_ptr, 0);
    }
    status
}

fn handle_write_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtWriteFile(FileHandle, Event, ApcRoutine, ApcContext,
    //   IoStatusBlock*, Buffer, Length, ByteOffset, Key)
    // M6 async args (Event/APC/ByteOffset/Key) are validated as
    // ignored-but-probed-when-present in a later milestone; v1 is
    // synchronous positional usage (documented in ABI_MAP.md).
    let handle = request.arg(0);
    let iosb_ptr = request.arg(4);
    let buffer_ptr = request.arg(5);
    let length = request.arg(6) as u32;
    if length == 0 {
        let status = services.write_file(handle, &[]);
        write_iosb(services, iosb_ptr, status, 0);
        return status;
    }
    // Probe the whole range up front (single validation), then stream
    // it through a kernel-owned scratch buffer in chunks (each chunk
    // is one snapshot copy; user mutation between chunks is visible
    // as new data — same streaming semantics as NT scatter reads).
    if let Err(s) = probe_range(buffer_ptr, length as u64, 1) {
        write_iosb(services, iosb_ptr, s, 0);
        return s;
    }
    let mut scratch = [0u8; 512];
    let mut done: u32 = 0;
    let mut status = NtStatus::SUCCESS;
    while done < length {
        let chunk = core::cmp::min(512, (length - done) as usize);
        let piece = &mut scratch[..chunk];
        if let Err(s) = copy_from_user(services.user_mem(), buffer_ptr + done as u64, piece) {
            status = s;
            break;
        }
        status = services.write_file(handle, piece);
        if !status.is_success() {
            break;
        }
        done += chunk as u32;
    }
    if status.is_success() {
        write_iosb(services, iosb_ptr, status, done as u64);
    } else {
        write_iosb(services, iosb_ptr, status, done as u64);
    }
    status
}

/// Copy a user UNICODE_STRING's units into a kernel scratch array
/// (single probe-copy of the string struct, single copy of the text).
fn copy_name_units(
    services: &mut dyn SysServices,
    string_ptr: u64,
) -> KernelResult<([u16; 128], usize)> {
    let us: ntabi::UnicodeString = read_user_value(services.user_mem(), string_ptr)?;
    if us.length % 2 != 0 || us.length as usize > 256 {
        return Err(NtStatus::INVALID_PARAMETER);
    }
    let units = (us.length / 2) as usize;
    let mut scratch = [0u16; 128];
    if units > 0 {
        if us.buffer.is_null() {
            return Err(NtStatus::ACCESS_VIOLATION);
        }
        // SAFETY (buffer view): scratch is a valid [u16;128] kernel
        // array; the byte view covers exactly its initialized storage
        // for the copy duration (copy_from_user fills it or errors).
        let byte_view =
            unsafe { core::slice::from_raw_parts_mut(scratch.as_mut_ptr() as *mut u8, units * 2) };
        copy_from_user(services.user_mem(), us.buffer as u64, byte_view)?;
    }
    Ok((scratch, units))
}

fn handle_open_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtOpenKey(KeyHandle*, DesiredAccess, ObjectAttributes*)
    let handle_out_ptr = request.arg(0);
    let desired = request.arg(1) as u32;
    let oa_ptr = request.arg(2);
    let oa: ObjectAttributes = match read_user_value(services.user_mem(), oa_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    if oa.length < 48 {
        return NtStatus::INVALID_PARAMETER;
    }
    if oa.object_name == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let (units, count) = match copy_name_units(services, oa.object_name) {
        Ok(v) => v,
        Err(s) => return s,
    };
    match services.cm_open_key(&units[..count], desired) {
        Ok((handle, _granted)) => {
            match crate::probe::write_user_value(services.user_mem(), handle_out_ptr, handle) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => {
                    // The key was opened but the handle couldn't be
                    // returned: close it (best effort) and report.
                    let _ = services.close_handle(handle);
                    s
                }
            }
        }
        Err(s) => s,
    }
}

fn handle_query_value_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtQueryValueKey(KeyHandle, KeyName*, Class, Info*, Length, ResultLength*)
    let handle = request.arg(0);
    let name_ptr = request.arg(1);
    let class = request.arg(2) as u32;
    let info_ptr = request.arg(3);
    let length = request.arg(4) as u32;
    let result_len_ptr = request.arg(5);
    let (units, count) = if name_ptr == 0 {
        ([0u16; 128], 0usize)
    } else {
        match copy_name_units(services, name_ptr) {
            Ok(v) => v,
            Err(s) => return s,
        }
    };
    let name_opt = if name_ptr == 0 {
        None
    } else {
        Some(&units[..count])
    };
    let mut scratch = [0u8; 640];
    let (status, required) = services.cm_query_value(handle, name_opt, class, &mut scratch);
    if result_len_ptr != 0 {
        let _ =
            crate::probe::write_user_value(services.user_mem(), result_len_ptr, required as u32);
    }
    if !status.is_success() {
        return status;
    }
    if (length as usize) < required {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    match copy_to_user(services.user_mem(), info_ptr, &scratch[..required]) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_set_value_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtSetValueKey(KeyHandle, ValueName*, TitleIndex, Type, Data*, DataSize)
    let handle = request.arg(0);
    let name_ptr = request.arg(1);
    let ty = request.arg(3) as u32;
    let data_ptr = request.arg(4);
    let data_size = request.arg(5) as usize;
    if data_size > 512 {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    let (units, count) = match copy_name_units(services, name_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    let mut data = [0u8; 512];
    if data_size > 0 {
        if let Err(s) = copy_from_user(services.user_mem(), data_ptr, &mut data[..data_size]) {
            return s;
        }
    }
    services.cm_set_value(handle, &units[..count], ty, &data[..data_size])
}

/// Parse OBJECT_ATTRIBUTES from a user pointer (48-byte x64 layout).
fn read_object_attributes(services: &mut dyn SysServices, oa_ptr: u64) -> Option<ObjectAttributes> {
    let oa: ObjectAttributes = read_user_value(services.user_mem(), oa_ptr).ok()?;
    if oa.length < 48 || oa.object_name == 0 {
        return None;
    }
    Some(oa)
}

fn handle_create_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtCreateKey(KeyHandle*, DesiredAccess, ObjectAttributes*,
    //   TitleIndex, Class*, Options, Disposition*)
    let handle_out_ptr = request.arg(0);
    let desired = request.arg(1) as u32;
    let oa_ptr = request.arg(2);
    let disposition_ptr = request.arg(6);
    let Some(oa) = read_object_attributes(services, oa_ptr) else {
        return NtStatus::INVALID_PARAMETER;
    };
    let (units, count) = match copy_name_units(services, oa.object_name) {
        Ok(v) => v,
        Err(s) => return s,
    };
    match services.cm_create_key(&units[..count], desired) {
        Ok((handle, _granted, disposition)) => {
            if let Err(s) =
                crate::probe::write_user_value(services.user_mem(), handle_out_ptr, handle)
            {
                let _ = services.close_handle(handle);
                return s;
            }
            if disposition_ptr != 0 {
                if let Err(s) =
                    crate::probe::write_user_value(services.user_mem(), disposition_ptr, disposition)
                {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

fn handle_open_key_ex(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtOpenKeyEx(KeyHandle*, DesiredAccess, ObjectAttributes*, Options)
    // Same shape as NtOpenKey; Options (arg 3) is accepted and ignored
    // (no OBJ_* options are modeled).
    let handle_out_ptr = request.arg(0);
    let desired = request.arg(1) as u32;
    let oa_ptr = request.arg(2);
    let Some(oa) = read_object_attributes(services, oa_ptr) else {
        return NtStatus::INVALID_PARAMETER;
    };
    let (units, count) = match copy_name_units(services, oa.object_name) {
        Ok(v) => v,
        Err(s) => return s,
    };
    match services.cm_open_key(&units[..count], desired) {
        Ok((handle, _granted)) => {
            match crate::probe::write_user_value(services.user_mem(), handle_out_ptr, handle) {
                Ok(()) => NtStatus::SUCCESS,
                Err(s) => {
                    let _ = services.close_handle(handle);
                    s
                }
            }
        }
        Err(s) => s,
    }
}

fn handle_enumerate_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtEnumerateKey(KeyHandle, Index, KeyInformationClass, KeyInformation*,
    //   Length, ResultLength*)
    let handle = request.arg(0);
    let index = request.arg(1) as u32;
    let class = request.arg(2) as u32;
    let info_ptr = request.arg(3);
    let length = request.arg(4) as u32;
    let result_len_ptr = request.arg(5);
    let mut scratch = [0u8; 1024];
    let (status, required) = services.cm_enumerate_key(handle, index, class, &mut scratch);
    if result_len_ptr != 0 {
        let _ =
            crate::probe::write_user_value(services.user_mem(), result_len_ptr, required as u32);
    }
    if !status.is_success() {
        return status;
    }
    if (length as usize) < required {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    match copy_to_user(services.user_mem(), info_ptr, &scratch[..required]) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_enumerate_value_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtEnumerateValueKey(KeyHandle, Index, KeyInformationClass,
    //   KeyValueInformation*, Length, ResultLength*)
    let handle = request.arg(0);
    let index = request.arg(1) as u32;
    let class = request.arg(2) as u32;
    let info_ptr = request.arg(3);
    let length = request.arg(4) as u32;
    let result_len_ptr = request.arg(5);
    let mut scratch = [0u8; 1024];
    let (status, required) =
        services.cm_enumerate_value_key(handle, index, class, &mut scratch);
    if result_len_ptr != 0 {
        let _ =
            crate::probe::write_user_value(services.user_mem(), result_len_ptr, required as u32);
    }
    if !status.is_success() {
        return status;
    }
    if (length as usize) < required {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    match copy_to_user(services.user_mem(), info_ptr, &scratch[..required]) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_query_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtQueryKey(KeyHandle, KeyInformationClass, KeyInformation*,
    //   Length, ResultLength*)
    let handle = request.arg(0);
    let class = request.arg(1) as u32;
    let info_ptr = request.arg(2);
    let length = request.arg(3) as u32;
    let result_len_ptr = request.arg(4);
    let mut scratch = [0u8; 1024];
    let (status, required) = services.cm_query_key(handle, class, &mut scratch);
    if result_len_ptr != 0 {
        let _ =
            crate::probe::write_user_value(services.user_mem(), result_len_ptr, required as u32);
    }
    if !status.is_success() {
        return status;
    }
    if (length as usize) < required {
        return NtStatus::BUFFER_TOO_SMALL;
    }
    match copy_to_user(services.user_mem(), info_ptr, &scratch[..required]) {
        Ok(()) => NtStatus::SUCCESS,
        Err(s) => s,
    }
}

fn handle_read_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    // NtReadFile(FileHandle, Event, ApcRoutine, ApcContext,
    //   IoStatusBlock*, Buffer, ByteOffset*, Length*)
    let handle = request.arg(0);
    let iosb_ptr = request.arg(4);
    let buffer_ptr = request.arg(5);
    let length_ptr = request.arg(7);
    let want: u32 = match read_user_value(services.user_mem(), length_ptr) {
        Ok(v) => v,
        Err(s) => return s,
    };
    if want == 0 {
        write_iosb(services, iosb_ptr, NtStatus::SUCCESS, 0);
        return NtStatus::SUCCESS;
    }
    if let Err(s) = probe_range(buffer_ptr, want as u64, 1) {
        write_iosb(services, iosb_ptr, s, 0);
        return s;
    }
    let mut scratch = [0u8; 2048];
    let mut done: usize = 0;
    let mut status = NtStatus::SUCCESS;
    while done < want as usize {
        let chunk = core::cmp::min(2048, want as usize - done);
        let (st, filled) = services.read_file(handle, &mut scratch[..chunk]);
        status = st;
        if filled > 0 {
            if let Err(s) = copy_to_user(
                services.user_mem(),
                buffer_ptr + done as u64,
                &scratch[..filled],
            ) {
                status = s;
                break;
            }
            done += filled;
        }
        if !status.is_success() || filled == 0 {
            break;
        }
    }
    // *Length (in/out): bytes read.
    let _ = crate::probe::write_user_value(services.user_mem(), length_ptr, done as u32);
    write_iosb(services, iosb_ptr, status, done as u64);
    status
}

fn write_iosb(services: &mut dyn SysServices, iosb_ptr: u64, status: NtStatus, information: u64) {
    if iosb_ptr != 0 {
        let _ = copy_to_user(
            services.user_mem(),
            iosb_ptr,
            IoStatusBlock::new(status, information).as_bytes(),
        );
    }
}

impl IoStatusBlock {
    fn as_bytes(&self) -> &[u8; 16] {
        // SAFETY: plain-data repr(C) struct, fully initialized; the
        // byte view is exactly its representation (no padding reads
        // beyond the initialized _reserved field, which we zero).
        unsafe { &*(self as *const IoStatusBlock as *const [u8; 16]) }
    }
}

/// `NtProtectVirtualMemory` (SSDT 81): (proc, base*, size*, new_prot, old_prot*).
fn handle_protect_virtual_memory(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let base_ptr = request.arg(1);
    let size_ptr = request.arg(2);
    let new_prot = request.arg(3) as u32;
    let old_prot_ptr = request.arg(4);
    if base_ptr == 0 || size_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let (base, size) = match (
        read_user_value::<dyn UserMemory, u64>(services.user_mem(), base_ptr),
        read_user_value::<dyn UserMemory, u64>(services.user_mem(), size_ptr),
    ) {
        (Ok(b), Ok(s)) => (b, s),
        _ => return NtStatus::ACCESS_VIOLATION,
    };
    let page_base = base & !0xFFF;
    let page_end = (base.saturating_add(size).saturating_add(0xFFF)) & !0xFFF;
    let aligned_size = page_end.saturating_sub(page_base);
    if aligned_size == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    match services.protect_virtual_memory(page_base, aligned_size, new_prot) {
        Ok(old_prot) => {
            let _ = crate::probe::write_user_value(services.user_mem(), base_ptr, page_base);
            let _ = crate::probe::write_user_value(services.user_mem(), size_ptr, aligned_size);
            if old_prot_ptr != 0 {
                let _ = crate::probe::write_user_value(services.user_mem(), old_prot_ptr, old_prot);
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtCreateSection` (SSDT 82): (out_handle*, max_size, protect, alloc_attrs, file_handle).
fn handle_create_section(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_handle = request.arg(0);
    let max_size = request.arg(1);
    let protect = request.arg(2) as u32;
    let alloc_attrs = request.arg(3) as u32;
    let file_handle = request.arg(4);
    if out_handle == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    match services.create_section(max_size, protect, alloc_attrs, file_handle) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_handle, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => {
                let _ = services.close_handle(h);
                s
            }
        },
        Err(s) => s,
    }
}

/// `NtMapViewOfSection` (SSDT 83): (sec_h, proc, base*, view_size*, file_offset, protect).
fn handle_map_view_of_section(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let sec_h = request.arg(0);
    let base_ptr = request.arg(2);
    let view_size_ptr = request.arg(3);
    let file_offset = request.arg(4);
    let protect = request.arg(5) as u32;
    if base_ptr == 0 || view_size_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let (base_hint, view_size) = match (
        read_user_value::<dyn UserMemory, u64>(services.user_mem(), base_ptr),
        read_user_value::<dyn UserMemory, u64>(services.user_mem(), view_size_ptr),
    ) {
        (Ok(b), Ok(s)) => (b, s),
        _ => return NtStatus::ACCESS_VIOLATION,
    };
    match services.map_view_of_section(sec_h, base_hint, view_size, file_offset, protect) {
        Ok((mapped_base, mapped_size)) => {
            if let Err(s) =
                crate::probe::write_user_value(services.user_mem(), base_ptr, mapped_base)
            {
                return s;
            }
            if let Err(s) =
                crate::probe::write_user_value(services.user_mem(), view_size_ptr, mapped_size)
            {
                return s;
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtUnmapViewOfSection` (SSDT 84): (proc, base).
fn handle_unmap_view_of_section(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.unmap_view_of_section(request.arg(1))
}

/// `NtCreatePipe` (SSDT 85): (out_read*, out_write*, capacity).
fn handle_create_pipe(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_read = request.arg(0);
    let out_write = request.arg(1);
    let cap = request.arg(2) as u32;
    if out_read == 0 || out_write == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    match services.create_pipe(cap) {
        Ok((rh, wh)) => {
            if let Err(s) = crate::probe::write_user_value(services.user_mem(), out_read, rh) {
                let _ = services.close_handle(rh);
                let _ = services.close_handle(wh);
                return s;
            }
            if let Err(s) = crate::probe::write_user_value(services.user_mem(), out_write, wh) {
                let _ = services.close_handle(rh);
                let _ = services.close_handle(wh);
                return s;
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtSetInformationFile` (SSDT 86): (handle, info_class, buf*, len).
fn handle_set_information_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let info_class = request.arg(1) as u32;
    let buf_ptr = request.arg(2);
    let len = request.arg(3) as usize;
    if len > 512 {
        return NtStatus::INVALID_PARAMETER;
    }
    let mut kbuf = [0u8; 512];
    if len > 0 {
        if let Err(s) = copy_from_user(services.user_mem(), buf_ptr, &mut kbuf[..len]) {
            return s;
        }
    }
    services.set_information_file(handle, info_class, &kbuf[..len])
}

/// `NtQueryInformationFile` (SSDT 87): (handle, info_class, buf*, len, ret_len*).
fn handle_query_information_file(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let handle = request.arg(0);
    let info_class = request.arg(1) as u32;
    let buf_ptr = request.arg(2);
    let len = (request.arg(3) as usize).min(512);
    let ret_len_ptr = request.arg(4);
    let mut kbuf = [0u8; 512];
    match services.query_information_file(handle, info_class, &mut kbuf[..len]) {
        Ok(written) => {
            if written > 0 {
                if let Err(s) = copy_to_user(services.user_mem(), buf_ptr, &kbuf[..written]) {
                    return s;
                }
            }
            if ret_len_ptr != 0 {
                let _ = crate::probe::write_user_value(
                    services.user_mem(),
                    ret_len_ptr,
                    written as u64,
                );
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtQueryDirectoryFile` handle-based (SSDT 88):
/// (handle, info_class, out_buf*, out_len, pattern_ansi*, restart, ret_len*).
fn handle_query_directory_file_nt(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    let handle = request.arg(0);
    let info_class = request.arg(1) as u32;
    let buf_ptr = request.arg(2);
    let len = (request.arg(3) as usize).min(4096);
    let pat_ptr = request.arg(4);
    let restart = request.arg(5) != 0;
    let ret_len_ptr = request.arg(6);
    let mut pat = [0u8; 128];
    let pat_len = if pat_ptr != 0 {
        match copy_ansi_cstr(services, pat_ptr, &mut pat) {
            Ok(n) => n,
            Err(_) => 0,
        }
    } else {
        0
    };
    let mut kbuf = [0u8; 4096];
    match services.query_directory_file_nt(handle, info_class, &pat[..pat_len], restart, &mut kbuf[..len]) {
        Ok(0) => NtStatus(0x8000_0006), // STATUS_NO_MORE_FILES
        Ok(written) => {
            if let Err(s) = copy_to_user(services.user_mem(), buf_ptr, &kbuf[..written]) {
                return s;
            }
            if ret_len_ptr != 0 {
                let _ = crate::probe::write_user_value(
                    services.user_mem(),
                    ret_len_ptr,
                    written as u64,
                );
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtLdrLoadDll` (SSDT 89): (name_ansi*, out_base*, out_recs*, max_recs, out_count*).
fn handle_ldr_load_dll(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let name_ptr = request.arg(0);
    let out_base_ptr = request.arg(1);
    let out_recs_ptr = request.arg(2);
    let max_recs = (request.arg(3) as usize).min(32);
    let out_count_ptr = request.arg(4);
    if name_ptr == 0 || out_base_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let mut name = [0u8; 128];
    let nlen = match copy_ansi_cstr(services, name_ptr, &mut name) {
        Ok(n) => n,
        Err(s) => return s,
    };
    let mut recs = [[0u8; 64]; 32];
    match services.ldr_load_dll(&name[..nlen], &mut recs[..max_recs]) {
        Ok((base, count)) => {
            if let Err(s) = crate::probe::write_user_value(services.user_mem(), out_base_ptr, base) {
                return s;
            }
            if out_recs_ptr != 0 && count > 0 {
                let raw = unsafe {
                    core::slice::from_raw_parts(recs.as_ptr() as *const u8, count * 64)
                };
                if let Err(s) = copy_to_user(services.user_mem(), out_recs_ptr, raw) {
                    return s;
                }
            }
            if out_count_ptr != 0 {
                let _ = crate::probe::write_user_value(
                    services.user_mem(),
                    out_count_ptr,
                    count as u64,
                );
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtCreateEvent` (SSDT 90): (out_handle*, event_type, initial_state).
/// `event_type`: 0 = NotificationEvent (manual-reset), 1 = SynchronizationEvent (auto-reset).
fn handle_create_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_h = request.arg(0);
    let event_type = request.arg(1) as u32;
    let initial_state = (request.arg(2) & 0xFF) != 0;
    if out_h == 0 || event_type > 1 {
        return NtStatus::INVALID_PARAMETER;
    }
    let manual_reset = event_type == 0;
    match services.nt_create_event(manual_reset, initial_state) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_h, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtSetEvent` (SSDT 91): (handle, prev_state_out*).
fn handle_set_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let prev_out = request.arg(1);
    match services.nt_set_event(handle) {
        Ok(prev) => {
            if prev_out != 0 {
                if let Err(s) = crate::probe::write_user_value(services.user_mem(), prev_out, prev) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtResetEvent` (SSDT 92): (handle, prev_state_out*).
fn handle_reset_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let prev_out = request.arg(1);
    match services.nt_reset_event(handle) {
        Ok(prev) => {
            if prev_out != 0 {
                if let Err(s) = crate::probe::write_user_value(services.user_mem(), prev_out, prev) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtPulseEvent` (SSDT 93): (handle, prev_state_out*).
fn handle_pulse_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let prev_out = request.arg(1);
    match services.nt_pulse_event(handle) {
        Ok(prev) => {
            if prev_out != 0 {
                if let Err(s) = crate::probe::write_user_value(services.user_mem(), prev_out, prev) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtQueryEvent` (SSDT 94): (handle, info_buf*, info_len, ret_len*).
fn handle_query_event(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let buf_ptr = request.arg(1);
    let buf_len = request.arg(2) as usize;
    let ret_len_ptr = request.arg(3);
    if buf_ptr == 0 || buf_len < 8 {
        return NtStatus::INFO_LENGTH_MISMATCH;
    }
    match services.nt_query_event(handle) {
        Ok((etype, state)) => {
            let mut out = [0u8; 8];
            out[0..4].copy_from_slice(&etype.to_le_bytes());
            out[4..8].copy_from_slice(&state.to_le_bytes());
            if let Err(s) = copy_to_user(services.user_mem(), buf_ptr, &out) {
                return s;
            }
            if ret_len_ptr != 0 {
                let _ = crate::probe::write_user_value(services.user_mem(), ret_len_ptr, 8u32);
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtOpenEvent` (SSDT 95): named events not yet registered globally.
fn handle_open_event(_request: &SysRequest, _services: &mut dyn SysServices) -> NtStatus {
    NtStatus::OBJECT_NAME_NOT_FOUND
}

/// `NtDeviceIoControlFile` (SSDT 96): (handle, ioctl, in_buf*, in_len, out_buf*, out_len, out_info*).
fn handle_device_io_control_file(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    let ioctl = request.arg(1) as u32;
    let in_ptr = request.arg(2);
    let in_len = (request.arg(3) as usize).min(2048);
    let out_ptr = request.arg(4);
    let out_len = (request.arg(5) as usize).min(2048);
    let out_info_ptr = request.arg(6);
    let mut in_buf = [0u8; 2048];
    if in_ptr != 0 && in_len > 0 {
        if let Err(s) = copy_from_user(services.user_mem(), in_ptr, &mut in_buf[..in_len]) {
            return s;
        }
    }
    let mut out_buf = [0u8; 2048];
    match services.device_io_control_file(handle, ioctl, &in_buf[..in_len], &mut out_buf[..out_len]) {
        Ok(written) => {
            let n = written.min(out_len);
            if out_ptr != 0 && n > 0 {
                if let Err(s) = copy_to_user(services.user_mem(), out_ptr, &out_buf[..n]) {
                    return s;
                }
            }
            if out_info_ptr != 0 {
                let _ = crate::probe::write_user_value(services.user_mem(), out_info_ptr, written as u64);
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// Commit #2: Mutex primitives.

/// Read an optional object name from OBJECT_ATTRIBUTES* (arg `oa_ptr`):
/// copies the UNICODE_STRING once and decodes UTF-16 to String.
/// Returns None for a null OA / null name (unnamed object).
fn read_oa_name(services: &mut dyn SysServices, oa_ptr: u64) -> Option<String> {
    let oa = read_object_attributes(services, oa_ptr)?;
    let (units, count) = copy_name_units(services, oa.object_name).ok()?;
    Some(
        core::char::decode_utf16(units[..count].iter().copied())
            .map(|r| r.unwrap_or('\u{FFFD}'))
            .collect(),
    )
}

/// `NtCreateMutant` (SSDT 100): (Handle*, DesiredAccess, ObjectAttributes*, InitialOwner).
fn handle_create_mutant(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_ptr = request.arg(0);
    if out_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let name = read_oa_name(services, request.arg(2));
    let initial_owner = request.arg(3) != 0;
    match services.create_mutant(name.as_deref(), initial_owner) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_ptr, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtOpenMutant` (SSDT 101): (Handle*, DesiredAccess, ObjectAttributes*).
fn handle_open_mutant(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_ptr = request.arg(0);
    if out_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let Some(name) = read_oa_name(services, request.arg(2)) else {
        return NtStatus::INVALID_PARAMETER;
    };
    match services.open_mutant(&name) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_ptr, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtReleaseMutant` (SSDT 102): (Handle, PreviousCount* optional).
fn handle_release_mutant(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.release_mutant(request.arg(0)) {
        Ok(prev) => {
            let prev_ptr = request.arg(1);
            if prev_ptr != 0 {
                if let Err(s) = crate::probe::write_user_value(
                    services.user_mem(),
                    prev_ptr,
                    prev as u32,
                ) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtQueryMutant` (SSDT 103): (Handle, Class, Buffer*, Length, ReturnLength*).
fn handle_query_mutant(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.query_mutant(
        request.arg(0),
        request.arg(2),
        request.arg(3) as u32,
        request.arg(4),
    )
}

/// `NtCreateSemaphore` (SSDT 104): (Handle*, DesiredAccess, ObjectAttributes*, Initial, Maximum).
fn handle_create_semaphore(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_ptr = request.arg(0);
    if out_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let name = read_oa_name(services, request.arg(2));
    let initial = request.arg(3) as i32;
    let maximum = request.arg(4) as i32;
    match services.create_semaphore(name.as_deref(), initial, maximum) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_ptr, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtOpenSemaphore` (SSDT 105): (Handle*, DesiredAccess, ObjectAttributes*).
fn handle_open_semaphore(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let out_ptr = request.arg(0);
    if out_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let Some(name) = read_oa_name(services, request.arg(2)) else {
        return NtStatus::INVALID_PARAMETER;
    };
    match services.open_semaphore(&name) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), out_ptr, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtReleaseSemaphore` (SSDT 106): (Handle, ReleaseCount, PreviousCount*).
fn handle_release_semaphore(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    match services.release_semaphore_sync(request.arg(0), request.arg(1) as i32) {
        Ok(prev) => {
            let prev_ptr = request.arg(2);
            if prev_ptr != 0 {
                if let Err(s) = crate::probe::write_user_value(
                    services.user_mem(),
                    prev_ptr,
                    prev as u32,
                ) {
                    return s;
                }
            }
            NtStatus::SUCCESS
        }
        Err(s) => s,
    }
}

/// `NtQuerySemaphore` (SSDT 107): (Handle, Class, Buffer*, Length, ReturnLength*).
fn handle_query_semaphore(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    services.query_semaphore(
        request.arg(0),
        request.arg(2),
        request.arg(3) as u32,
        request.arg(4),
    )
}

/// `NtDuplicateObject` (SSDT 108): (SrcProc, SrcHandle, TgtProc, Target*, Access, Inherit, Options).
fn handle_duplicate_object(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let target_ptr = request.arg(3);
    if target_ptr == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    match services.duplicate_object(
        request.arg(1),
        request.arg(4) as u32,
        request.arg(6) as u32,
    ) {
        Ok(h) => match crate::probe::write_user_value(services.user_mem(), target_ptr, h) {
            Ok(()) => NtStatus::SUCCESS,
            Err(s) => s,
        },
        Err(s) => s,
    }
}

/// `NtQueryInformationThread` (SSDT 109): (Handle, Class, Buffer*, Length, ReturnLength*).
fn handle_query_information_thread(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.query_information_thread(
        request.arg(0),
        request.arg(1) as u32,
        request.arg(2),
        request.arg(3) as u32,
        request.arg(4),
    )
}

/// `NtSetInformationThread` (SSDT 110): (Handle, Class, Buffer*, Length).
fn handle_set_information_thread(
    request: &SysRequest,
    services: &mut dyn SysServices,
) -> NtStatus {
    services.set_information_thread(request.arg(0), request.arg(1) as u32)
}

/// Commit #3: TrueType text rendering via ntfont (SSDT 111).
///
/// The nt crate cannot directly access kernel framebuffer statics
/// (circular dependency), so this handler decodes UTF-16 from user
/// memory once and delegates rendering to `services.gdi_ext_text_out_w`,
/// implemented in `kernel/src/main.rs` over `win32k` + `ntfont`.
fn handle_gdi_ext_text_out_w(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let _hdc = request.arg(0) as i32; // ignored (DC state resolved in win32u stub)
    let x = request.arg(1) as i32;
    let y = request.arg(2) as i32;
    let flags = request.arg(3);
    let _clip_ptr = request.arg(4); // not passed via raw_syscall6 (6-arg limit)
    let text_ptr = request.arg(5);
    let len = request.arg(6) as usize;
    let _adv_ptr = request.arg(7); // not passed via raw_syscall6

    if text_ptr == 0 || len == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let max_len = 4096; // safety cap
    let n = len.min(max_len);
    let mut utf16: Vec<u16> = Vec::with_capacity(n);
    unsafe { utf16.set_len(n); }
    for u in utf16.iter_mut() { *u = 0; }
    let byte_slice: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(
            utf16.as_mut_ptr() as *mut u8,
            n * core::mem::size_of::<u16>(),
        )
    };
    if let Err(s) = copy_from_user(services.user_mem(), text_ptr, byte_slice) {
        return s;
    }
    // Decode UTF-16 → String, replacing invalid surrogates with U+FFFD.
    let text: String = core::char::decode_utf16(utf16.into_iter())
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect();

    services.gdi_ext_text_out_w(x, y, flags as u32, &text)
}

/// `NtGdiGetTextMetricsW` (SSDT 112): returns text metrics.
fn handle_gdi_get_text_metrics_w(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let tm_out_ptr = request.arg(1);
    let size = request.arg(2) as u32;

    services.gdi_get_text_metrics_w(tm_out_ptr, size)
}

/// `NtGdiGetTextExtentExW` (SSDT 113): returns text extent.
fn handle_gdi_get_text_ex_ex_w(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let _hdc = request.arg(0);
    let str_ptr = request.arg(1);
    let count = request.arg(2) as i32;
    let max_ext = request.arg(3) as i32;
    let fit_ptr = request.arg(4);
    let dx_ptr = request.arg(5);
    let sz_ptr = request.arg(6);
    let _flags = request.arg(7);

    if count < 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    let n = count as usize;
    let max_len = 4096;
    if n > max_len {
        return NtStatus::INVALID_PARAMETER;
    }
    let mut utf16: Vec<u16> = Vec::with_capacity(n);
    unsafe { utf16.set_len(n); }
    for u in utf16.iter_mut() { *u = 0; }
    if n > 0 {
        let byte_slice: &mut [u8] = unsafe {
            core::slice::from_raw_parts_mut(
                utf16.as_mut_ptr() as *mut u8,
                n * core::mem::size_of::<u16>(),
            )
        };
        if let Err(s) = copy_from_user(services.user_mem(), str_ptr, byte_slice) {
            return s;
        }
    }
    let text: String = core::char::decode_utf16(utf16.into_iter())
        .map(|r| r.unwrap_or('\u{FFFD}'))
        .collect();

    services.gdi_get_text_extent_ex_w(&text, max_ext, fit_ptr, dx_ptr, sz_ptr)
}

/// Commit #4: `NtFlushKey` (SSDT 114): flushes a registry key to the
/// persistent hive on FAT32. Currently a stub that validates the handle
/// and returns NOT_IMPLEMENTED until hive write-back is implemented.
fn handle_flush_key(request: &SysRequest, services: &mut dyn SysServices) -> NtStatus {
    let handle = request.arg(0);
    if handle == 0 {
        return NtStatus::INVALID_PARAMETER;
    }
    services.flush_key(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::UserMemory;
    use alloc::vec::Vec;

    /// Recording fake services + fake user memory (single arena).
    struct FakeServices {
        close_calls: Vec<u64>,
        written: Vec<u8>,
        alloc_result: (u64, u64),
        alloc_status: NtStatus,
        term_status: NtStatus,
        mem_base: u64,
        mem: Vec<u8>,
        read_eof: bool,
        cwd: [u8; 96],
        cwd_len: usize,
    }

    impl FakeServices {
        fn new() -> Self {
            Self {
                close_calls: Vec::new(),
                written: Vec::new(),
                alloc_result: (0x40_0000, 0x1000),
                alloc_status: NtStatus::SUCCESS,
                term_status: NtStatus::SUCCESS,
                mem_base: 0x0000_0040_0000_0000,
                mem: {
                    let mut v = Vec::new();
                    v.resize(64 * 1024, 0u8);
                    v
                },
                read_eof: false,
                cwd: [0u8; 96],
                cwd_len: 0,
            }
        }
        fn off(&self, addr: u64) -> usize {
            (addr - self.mem_base) as usize
        }
    }

    impl UserMemory for FakeServices {
        fn read(&mut self, addr: u64, buf: &mut [u8]) -> KernelResult<()> {
            let o = self.off(addr);
            buf.copy_from_slice(&self.mem[o..o + buf.len()]);
            Ok(())
        }
        fn write(&mut self, addr: u64, data: &[u8]) -> KernelResult<()> {
            let o = self.off(addr);
            self.mem[o..o + data.len()].copy_from_slice(data);
            Ok(())
        }
    }

    impl SysServices for FakeServices {
        fn close_handle(&mut self, handle: u64) -> NtStatus {
            self.close_calls.push(handle);
            NtStatus::SUCCESS
        }
        fn write_file(&mut self, handle: u64, data: &[u8]) -> NtStatus {
            let _ = handle;
            self.written.extend_from_slice(data);
            NtStatus::SUCCESS
        }
        fn alloc_vm(&mut self, req: &mut VmAllocRequest) -> NtStatus {
            if self.alloc_status.is_success() {
                req.base = self.alloc_result.0;
                req.size = self.alloc_result.1;
            }
            self.alloc_status
        }
        fn free_vm(&mut self, _p: u64, _b: u64, _s: u64, _t: u32) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn terminate_process(&mut self, _h: u64, _e: i32) -> NtStatus {
            self.term_status
        }
        fn user_mem(&mut self) -> &mut dyn UserMemory {
            self
        }
        fn vm_region_at(&mut self, _addr: u64) -> Option<(u64, u64, u32, bool)> {
            None
        }
        fn cm_open_key(&mut self, _name: &[u16], _desired: u32) -> KernelResult<(u64, u32)> {
            if self.alloc_status.is_success() {
                Ok((0xABC4, 0xC000_0000))
            } else {
                Err(self.alloc_status)
            }
        }
        fn cm_query_value(
            &mut self,
            _h: u64,
            _name: Option<&[u16]>,
            _class: u32,
            out: &mut [u8],
        ) -> (NtStatus, usize) {
            out[..4].copy_from_slice(&[9, 9, 9, 9]);
            (NtStatus::SUCCESS, 4)
        }
        fn cm_set_value(&mut self, _h: u64, _name: &[u16], ty: u32, data: &[u8]) -> NtStatus {
            self.written = data.to_vec();
            let _ = ty;
            NtStatus::SUCCESS
        }
        fn cm_create_key(&mut self, _name: &[u16], _desired: u32) -> KernelResult<(u64, u32, u32)> {
            Ok((0xABC4, 0xC000_0000, 2))
        }
        fn cm_enumerate_key(
            &mut self,
            _h: u64,
            _index: u32,
            _class: u32,
            out: &mut [u8],
        ) -> (NtStatus, usize) {
            out[..4].copy_from_slice(&[9, 9, 9, 9]);
            (NtStatus::SUCCESS, 4)
        }
        fn cm_enumerate_value_key(
            &mut self,
            _h: u64,
            _index: u32,
            _class: u32,
            out: &mut [u8],
        ) -> (NtStatus, usize) {
            out[..4].copy_from_slice(&[9, 9, 9, 9]);
            (NtStatus::SUCCESS, 4)
        }
        fn cm_query_key(&mut self, _h: u64, _class: u32, out: &mut [u8]) -> (NtStatus, usize) {
            out[..4].copy_from_slice(&[9, 9, 9, 9]);
            (NtStatus::SUCCESS, 4)
        }
        fn read_file(&mut self, _h: u64, buf: &mut [u8]) -> (NtStatus, usize) {
            if self.read_eof {
                return (NtStatus::SUCCESS, 0);
            }
            let n = buf.len().min(3);
            buf[..n].copy_from_slice(&[b'a', b'b', b'c'][..n]);
            (NtStatus::SUCCESS, n)
        }
        fn tick_count_ms(&mut self) -> u64 {
            12340
        }
        fn create_file(&mut self, _path: &[u8], _disp: u32, _w: bool) -> KernelResult<u64> {
            Ok(0x1004)
        }
        fn get_file_size(&mut self, _h: u64) -> KernelResult<u64> {
            Ok(42)
        }
        fn set_file_pointer(&mut self, _h: u64, _d: i64, _m: u32) -> KernelResult<u64> {
            Ok(7)
        }
        fn delete_file(&mut self, _path: &[u8]) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn get_proc_address(&mut self, _m: u64, name: &[u8]) -> KernelResult<u64> {
            if name == b"ExitProcess" {
                Ok(0x401000)
            } else {
                Err(NtStatus::OBJECT_NAME_NOT_FOUND)
            }
        }
        fn disk_free_space(&mut self) -> KernelResult<(u32, u32, u32, u32)> {
            Ok((8, 512, 100, 200))
        }
        fn local_time_parts(&mut self) -> (u16, u16, u16, u16, u16, u16) {
            (2026, 12, 15, 12, 30, 45)
        }
        fn create_window(
            &mut self,
            _c: &[u8],
            _t: &[u8],
            _s: u32,
            _x: i32,
            _y: i32,
            _w: i32,
            _h: i32,
        ) -> KernelResult<u64> {
            Ok(0x2000)
        }
        fn class_name_for_atom(&mut self, atom: u16) -> KernelResult<[u8; 32]> {
            if atom == 1 {
                let mut b = [0u8; 32];
                b[..4].copy_from_slice(b"Test");
                Ok(b)
            } else {
                Err(NtStatus::OBJECT_NAME_NOT_FOUND)
            }
        }
        fn destroy_window(&mut self, _h: u64) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn show_window(&mut self, _h: u64, _s: bool) -> KernelResult<bool> {
            Ok(false)
        }
        fn set_window_pos(&mut self, _h: u64, _x: i32, _y: i32, _w: i32, _hh: i32) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn get_window_rect(&mut self, _h: u64) -> KernelResult<(i32, i32, i32, i32)> {
            Ok((10, 20, 410, 320))
        }
        fn post_message(&mut self, _h: u64, _m: u32, _w: u64, _l: u64) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn peek_message(&mut self, _f: u64, _r: bool) -> KernelResult<(u32, u32, u64, u64)> {
            Ok((0x2000, 0x401, 7, 9))
        }
        fn translate_message(&mut self, _h: u64, _m: u32, _w: u64) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn update_window(&mut self, _h: u64) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn set_cursor_pos(&mut self, _x: i32, _y: i32) -> NtStatus {
            NtStatus::SUCCESS
        }
        fn get_window_long(&mut self, _h: u64, _i: i32) -> KernelResult<i64> {
            Ok(0x1234)
        }
        fn set_window_long(&mut self, _h: u64, _i: i32, _v: i64) -> KernelResult<i64> {
            Ok(0x99)
        }
        fn set_current_directory(&mut self, path: &[u8]) -> NtStatus {
            if path.len() > 96 {
                return NtStatus::INVALID_PARAMETER;
            }
            self.cwd[..path.len()].copy_from_slice(path);
            self.cwd_len = path.len();
            NtStatus::SUCCESS
        }
        fn current_directory(&mut self, out: &mut [u8]) -> usize {
            let n = self.cwd_len.min(out.len());
            out[..n].copy_from_slice(&self.cwd[..n]);
            self.cwd_len
        }
        fn create_compat_thread(
            &mut self,
            _start: u64,
            _param: u64,
            _flags: u32,
            out_handle: &mut u32,
            out_tid: &mut u32,
        ) -> NtStatus {
            *out_handle = 0x3000;
            *out_tid = 1;
            NtStatus::SUCCESS
        }
        fn wait_compat_object(&mut self, _h: u64, _t: u32) -> u32 {
            0 // WAIT_OBJECT_0
        }
        fn create_semaphore_compat(&mut self, _i: u32, _m: u32, out_handle: &mut u32) -> NtStatus {
            *out_handle = 0x2000;
            NtStatus::SUCCESS
        }
        fn release_semaphore_compat(&mut self, _h: u64, _c: u32, out_prev: &mut u32) -> bool {
            *out_prev = 0;
            true
        }
        fn exit_compat_thread(&mut self, _code: u32) -> ! {
            loop {}
        }
        fn compat_yield(&mut self) {}
        fn m1_done(&mut self, _id: u32, _code: u32) -> NtStatus {
            NtStatus::NOT_IMPLEMENTED
        }
        fn m1_create_event(
            &mut self,
            _manual_reset: bool,
            _initial_state: bool,
            _out_handle: &mut u32,
        ) -> NtStatus {
            NtStatus::NOT_IMPLEMENTED
        }
        fn m1_set_event(&mut self, _handle: u64) -> NtStatus {
            NtStatus::NOT_IMPLEMENTED
        }
        fn m1_wait_event(&mut self, _handle: u64, _timeout_ms: u32) -> NtStatus {
            NtStatus::NOT_IMPLEMENTED
        }
        fn resume_compat_thread(&mut self, _h: u64) -> u32 {
            0
        }
        fn create_event_compat(
            &mut self,
            _manual: bool,
            _init: bool,
            out_handle: &mut u32,
        ) -> NtStatus {
            *out_handle = 0x2400;
            NtStatus::SUCCESS
        }
        fn set_event_compat(&mut self, _h: u64, _set: bool) -> bool {
            true
        }
    }

    fn req(n: u64, args: [u64; 8]) -> SysRequest {
        SysRequest::new(n, args)
    }

    #[test]
    fn dispatch_query_tick_count_writes_ms() {
        let mut svc = FakeServices::new();
        let out_ptr = svc.mem_base + 0x500;
        let st = dispatch(
            &SYSCALLS,
            &req(number::QUERY_TICK_COUNT, [out_ptr, 0, 0, 0, 0, 0, 0, 0]),
            &mut svc,
        );
        assert_eq!(st.to_u32(), 12340); // low 32 bits returned in RAX
        let o = (out_ptr - svc.mem_base) as usize;
        assert_eq!(
            u64::from_le_bytes(svc.mem[o..o + 8].try_into().unwrap()),
            12340
        );
        // Kernel-half pointer fails closed at the probe layer.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::QUERY_TICK_COUNT,
                [0xFFFF_FFFF_8000_0000, 0, 0, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert!(st.is_error());
    }

    #[test]
    fn dispatch_file_and_misc_services() {
        let mut svc = FakeServices::new();
        let base = svc.mem_base;
        let rd64 = |svc: &FakeServices, off: u64| -> u64 {
            let o = off as usize;
            u64::from_le_bytes(svc.mem[o..o + 8].try_into().unwrap())
        };
        // NtCreateFile: path "DATA.BIN" at base+0x100, handle out +0x200.
        svc.mem[0x100..0x108].copy_from_slice(b"DATA.BIN");
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::CREATE_FILE,
                [base + 0x100, 3, 0x8000_0000, base + 0x200, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(rd64(&svc, 0x200), 0x1004);
        // NtGetFileSize writes 42 (out pointer in arg2/EDX slot).
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::GET_FILE_SIZE,
                [0x1004, 0, base + 0x208, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(rd64(&svc, 0x208), 42);
        // NtSetFilePointer: distLow=5 distHigh=-1 (sign-extended
        // -2^32+5 total) method SET, out written with 7.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::SET_FILE_POINTER,
                [0x1004, 5, 0xFFFF_FFFF, 0, base + 0x210, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(rd64(&svc, 0x210), 7);
        // NtQueryPerformanceCounter writes counter + frequency.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::QUERY_PERFORMANCE_COUNTER,
                [base + 0x218, base + 0x220, 0, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(rd64(&svc, 0x218), 12_340_000);
        assert_eq!(rd64(&svc, 0x220), 1_000_000);
        // NtGetDiskFreeSpace packs 4x u32.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::GET_DISK_FREE_SPACE,
                [base + 0x228, 0, 0, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let o = 0x228usize;
        let u32at =
            |i: usize| u32::from_le_bytes(svc.mem[o + i * 4..o + i * 4 + 4].try_into().unwrap());
        assert_eq!((u32at(0), u32at(1), u32at(2), u32at(3)), (8, 512, 100, 200));
        // NtGetProcAddress: hit + miss.
        svc.mem[0x300..0x300 + 12].copy_from_slice(b"ExitProcess\0");
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::GET_PROC_ADDRESS,
                [0x400000, base + 0x300, base + 0x310, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(rd64(&svc, 0x310), 0x401000);
        svc.mem[0x320..0x320 + 8].copy_from_slice(b"Missing\0");
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::GET_PROC_ADDRESS,
                [0x400000, base + 0x320, base + 0x310, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::OBJECT_NAME_NOT_FOUND);
        // NtDeleteFile success.
        let st = dispatch(
            &SYSCALLS,
            &req(number::DELETE_FILE, [base + 0x100, 0, 0, 0, 0, 0, 0, 0]),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
    }

    #[test]
    fn dispatch_wow64_out_params_write_u32_only() {
        // Regression (GTA III cdvd init): the 32-bit CreateFileA thunk
        // keeps the out HANDLE in a 4-byte stack local directly below
        // the saved-EBP slot. The handler's 8-byte write zeroed that
        // slot, so the thunk returned EBP=0 to its caller and the
        // later operator delete(NULL) faulted at GTA3 0x527004. A
        // wow64 request must write only the low u32 (sentinel intact).
        let mut svc = FakeServices::new();
        let base = svc.mem_base;
        svc.mem[0x100..0x108].copy_from_slice(b"DATA.BIN");
        svc.mem[0x204..0x208].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        let mut r = req(
            number::CREATE_FILE,
            [base + 0x100, 3, 0x8000_0000, base + 0x200, 0, 0, 0, 0],
        );
        r.wow64 = true;
        let st = dispatch(&SYSCALLS, &r, &mut svc);
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(
            u32::from_le_bytes(svc.mem[0x200..0x204].try_into().unwrap()),
            0x1004
        );
        assert_eq!(
            u32::from_le_bytes(svc.mem[0x204..0x208].try_into().unwrap()),
            0xDEAD_BEEF,
            "wow64 HANDLE write must not touch the following dword"
        );
        // QPF frequency local is likewise 4 bytes in the 32-bit thunk
        // (counter at +0x300 is a caller LARGE_INTEGER; freq at +0x310).
        let mut r = req(
            number::QUERY_PERFORMANCE_COUNTER,
            [base + 0x300, base + 0x310, 0, 0, 0, 0, 0, 0],
        );
        svc.mem[0x314..0x318].copy_from_slice(&0x0BAD_F00Du32.to_le_bytes());
        r.wow64 = true;
        let st = dispatch(&SYSCALLS, &r, &mut svc);
        assert_eq!(st, NtStatus::SUCCESS);
        assert_eq!(
            u64::from_le_bytes(svc.mem[0x300..0x308].try_into().unwrap()),
            12_340_000,
            "counter stays a full u64 LARGE_INTEGER"
        );
        assert_eq!(
            u32::from_le_bytes(svc.mem[0x310..0x314].try_into().unwrap()),
            1_000_000
        );
        assert_eq!(
            u32::from_le_bytes(svc.mem[0x314..0x318].try_into().unwrap()),
            0x0BAD_F00D,
            "wow64 frequency write must not touch the following dword"
        );
    }

    #[test]
    fn dispatch_get_local_time_packs_systemtime() {
        // 2026-12-15 was a Tuesday (dow=2).
        assert_eq!(weekday_from_ymd(2026, 12, 15), 2);
        assert_eq!(weekday_from_ymd(2024, 2, 29), 4); // leap day, Thursday
        assert_eq!(weekday_from_ymd(2000, 1, 1), 6); // Saturday
        let mut svc = FakeServices::new();
        let out = svc.mem_base + 0x600;
        let st = dispatch(
            &SYSCALLS,
            &req(number::GET_LOCAL_TIME, [out, 0, 0, 0, 0, 0, 0, 0]),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let o = 0x600usize;
        let u16at =
            |i: usize| u16::from_le_bytes(svc.mem[o + i * 2..o + i * 2 + 2].try_into().unwrap());
        assert_eq!(
            (
                u16at(0),
                u16at(1),
                u16at(2),
                u16at(3),
                u16at(4),
                u16at(5),
                u16at(6),
                u16at(7)
            ),
            (2026, 12, 2, 15, 12, 30, 45, 0)
        );
    }

    #[test]
    fn dispatch_window_services_roundtrip() {
        let mut svc = FakeServices::new();
        let base = svc.mem_base;
        // Class name "Test" at +0x100 (atom 1 resolves to same).
        svc.mem[0x100..0x104].copy_from_slice(b"Test");
        svc.mem[0x120..0x125].copy_from_slice(b"Title");
        // NtCreateWindow by name: (class, title, style, x, y, w, h, out*)
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::CREATE_WINDOW,
                [
                    base + 0x100,
                    base + 0x120,
                    0xC00000,
                    10,
                    20,
                    400,
                    300,
                    base + 0x200,
                ],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let o = 0x200usize;
        assert_eq!(
            u64::from_le_bytes(svc.mem[o..o + 8].try_into().unwrap()),
            0x2000
        );
        // NtCreateWindow by atom 1.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::CREATE_WINDOW,
                [1, base + 0x120, 0, 0, 0, 0, 0, base + 0x208],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::CREATE_WINDOW,
                [77, base + 0x120, 0, 0, 0, 0, 0, base + 0x208],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::OBJECT_NAME_NOT_FOUND);
        // NtPeekMessage x86 pack (28B): hwnd,msg,w,l at 0,4,8,12.
        let st = dispatch(
            &SYSCALLS,
            &req(number::PEEK_MESSAGE, [0, 1, 0, base + 0x300, 0, 0, 0, 0]),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let o = 0x300usize;
        let u32at =
            |i: usize| u32::from_le_bytes(svc.mem[o + i * 4..o + i * 4 + 4].try_into().unwrap());
        assert_eq!(
            (u32at(0), u32at(1), u32at(2), u32at(3)),
            (0x2000, 0x401, 7, 9)
        );
        // NtGetWindowLong writes prev-style value via out slot.
        let st = dispatch(
            &SYSCALLS,
            &req(
                number::GET_WINDOW_LONG,
                [0x2000, (-16i32) as u32 as u64, base + 0x320, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(st, NtStatus::SUCCESS);
        let o = 0x320usize;
        assert_eq!(
            i64::from_le_bytes(svc.mem[o..o + 8].try_into().unwrap()),
            0x1234
        );
    }

    #[test]
    fn dispatch_unknown_and_unregistered() {
        let mut svc = FakeServices::new();
        assert_eq!(
            dispatch(&SYSCALLS, &req(999, [0; 8]), &mut svc),
            NtStatus::INVALID_SYSTEM_SERVICE
        );
        assert_eq!(
            dispatch(&SYSCALLS, &req(97, [0; 8]), &mut svc),
            NtStatus::INVALID_SYSTEM_SERVICE
        );
    }

    #[test]
    fn dispatch_close_and_terminate() {
        let mut svc = FakeServices::new();
        assert_eq!(
            dispatch(
                &SYSCALLS,
                &req(number::CLOSE, [0x1234, 0, 0, 0, 0, 0, 0, 0]),
                &mut svc
            ),
            NtStatus::SUCCESS
        );
        assert_eq!(svc.close_calls, Vec::from([0x1234u64]));
        assert_eq!(
            dispatch(
                &SYSCALLS,
                &req(number::TERMINATE_PROCESS, [u64::MAX, 7, 0, 0, 0, 0, 0, 0]),
                &mut svc
            ),
            NtStatus::SUCCESS
        );
    }

    #[test]
    fn dispatch_write_file_copies_once_and_fills_iosb() {
        let mut svc = FakeServices::new();
        let buf = svc.mem_base + 0x100;
        let iosb = svc.mem_base + 0x200;
        svc.mem[0x100..0x105].copy_from_slice(b"hello");
        let status = dispatch(
            &SYSCALLS,
            &req(number::WRITE_FILE, [9, 0, 0, 0, iosb, buf, 5, 0]),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(svc.written, b"hello");
        let off = svc.off(iosb);
        let info = u64::from_le_bytes(svc.mem[off..off + 8].try_into().unwrap());
        let st = i32::from_le_bytes(svc.mem[off + 8..off + 12].try_into().unwrap());
        assert_eq!(info, 5);
        assert_eq!(st, 0);
        // Kernel buffer pointer must be rejected before any write.
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::WRITE_FILE,
                [9, 0, 0, 0, iosb, 0xFFFF_8000_0000_0000, 4, 0],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::ACCESS_VIOLATION);
        assert_eq!(svc.written, b"hello"); // unchanged
    }

    #[test]
    fn dispatch_alloc_vm_inout_pointers() {
        let mut svc = FakeServices::new();
        let base_ptr = svc.mem_base + 0x400;
        let size_ptr = svc.mem_base + 0x408;
        svc.mem[0x400..0x408].copy_from_slice(&0u64.to_le_bytes());
        svc.mem[0x408..0x410].copy_from_slice(&0x2000u64.to_le_bytes());
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::ALLOCATE_VIRTUAL_MEMORY,
                [u64::MAX, base_ptr, 0, size_ptr, 0x2000, 0x04, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        let base_out = u64::from_le_bytes(svc.mem[0x400..0x408].try_into().unwrap());
        let size_out = u64::from_le_bytes(svc.mem[0x408..0x410].try_into().unwrap());
        assert_eq!(base_out, 0x40_0000);
        assert_eq!(size_out, 0x1000);
        // Kernel pointer for base rejected at read.
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::ALLOCATE_VIRTUAL_MEMORY,
                [
                    u64::MAX,
                    0xFFFF_8000_0000_0000,
                    0,
                    size_ptr,
                    0x2000,
                    0x04,
                    0,
                    0,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::ACCESS_VIOLATION);
    }

    fn put_unicode(svc: &mut FakeServices, str_off: u64, data_off: u64, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        svc.mem[(data_off as usize)..(data_off as usize) + units.len() * 2]
            .copy_from_slice(bytemuck_units(&units));
        let o = str_off as usize;
        svc.mem[o..o + 2].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        svc.mem[o + 2..o + 4].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        svc.mem[o + 8..o + 16].copy_from_slice(&(svc.mem_base + data_off).to_le_bytes());
    }

    fn bytemuck_units(units: &[u16]) -> &[u8] {
        // SAFETY (test helper): u16 slice byte view of equal length.
        unsafe { core::slice::from_raw_parts(units.as_ptr() as *const u8, units.len() * 2) }
    }

    #[test]
    fn dispatch_open_query_set_key() {
        let mut svc = FakeServices::new();
        // Name "\Machine" at data 0x1000, UNICODE_STRING at 0x900.
        put_unicode(&mut svc, 0x900, 0x1000, "\\Machine");
        // ObjectAttributes at 0x800: length 48, object_name @+16.
        svc.mem[0x800..0x804].copy_from_slice(&48u32.to_le_bytes());
        svc.mem[0x810..0x818].copy_from_slice(&(svc.mem_base + 0x900).to_le_bytes());
        let handle_out = svc.mem_base + 0xA00;
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::OPEN_KEY,
                [handle_out, 0xC000_0000, svc.mem_base + 0x800, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        let handle = u64::from_le_bytes(svc.mem[0xA00..0xA08].try_into().unwrap());
        assert_eq!(handle, 0xABC4);

        // Open failure propagates (fake alloc_status repurposed as error).
        svc.alloc_status = NtStatus::OBJECT_NAME_NOT_FOUND;
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::OPEN_KEY,
                [handle_out, 0xC000_0000, svc.mem_base + 0x800, 0, 0, 0, 0, 0],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::OBJECT_NAME_NOT_FOUND);
        svc.alloc_status = NtStatus::SUCCESS;

        // Query with a too-small user buffer: BUFFER_TOO_SMALL +
        // ResultLength written (4).
        put_unicode(&mut svc, 0x910, 0x1100, "InstallPath");
        let info_ptr = svc.mem_base + 0x1200;
        let result_len_ptr = svc.mem_base + 0x1300;
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::QUERY_VALUE_KEY,
                [
                    handle,
                    svc.mem_base + 0x910,
                    1,
                    info_ptr,
                    2,
                    result_len_ptr,
                    0,
                    0,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::BUFFER_TOO_SMALL);
        let rl = u32::from_le_bytes(svc.mem[0x1300..0x1304].try_into().unwrap());
        assert_eq!(rl, 4);
        // With adequate buffer it succeeds.
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::QUERY_VALUE_KEY,
                [
                    handle,
                    svc.mem_base + 0x910,
                    1,
                    info_ptr,
                    64,
                    result_len_ptr,
                    0,
                    0,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(&svc.mem[0x1200..0x1204], &[9u8, 9, 9, 9]);

        // SetValueKey copies data once into the service.
        put_unicode(&mut svc, 0x920, 0x1400, "NewVal");
        svc.mem[0x1500..0x1504].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::SET_VALUE_KEY,
                [
                    handle,
                    svc.mem_base + 0x920,
                    0,
                    4,
                    svc.mem_base + 0x1500,
                    4,
                    0,
                    0,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(svc.written, 0x1234_5678u32.to_le_bytes());

        // NtReadFile: Length in/out pointer semantics.
        let len_ptr = svc.mem_base + 0x1600;
        svc.mem[0x1600..0x1604].copy_from_slice(&5u32.to_le_bytes());
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::READ_FILE,
                [
                    handle,
                    0,
                    0,
                    0,
                    svc.mem_base + 0x1700,
                    svc.mem_base + 0x1800,
                    0,
                    len_ptr,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        assert_eq!(&svc.mem[0x1800..0x1805], b"abcab"); // fake refills each call
        let remaining = u32::from_le_bytes(svc.mem[0x1600..0x1604].try_into().unwrap());
        assert_eq!(remaining, 5); // Length out = bytes read (loop to want)

        // EOF contract (M13.4 blocking console read): device
        // timeout (SUCCESS/0) surfaces as SUCCESS with *Length=0
        // and IOSB Information=0 — callers treat 0 bytes as EOF,
        // never an error status or a partial-buffer corruption.
        svc.read_eof = true;
        svc.mem[0x1700..0x1710].copy_from_slice(&[0xFF; 16]); // poison IOSB
        let status = dispatch(
            &SYSCALLS,
            &req(
                number::READ_FILE,
                [
                    handle,
                    0,
                    0,
                    0,
                    svc.mem_base + 0x1700,
                    svc.mem_base + 0x1800,
                    0,
                    len_ptr,
                ],
            ),
            &mut svc,
        );
        assert_eq!(status, NtStatus::SUCCESS);
        let remaining = u32::from_le_bytes(svc.mem[0x1600..0x1604].try_into().unwrap());
        assert_eq!(remaining, 0);
        let info = u64::from_le_bytes(svc.mem[0x1700..0x1708].try_into().unwrap());
        assert_eq!(info, 0); // IoStatusBlock.Information = 0
    }
}
