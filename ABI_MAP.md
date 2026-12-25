# ABI_MAP.md — Canonical Binary & Syscall Contract

Single source of truth for every binary-compatible surface. **Check here
before defining any ABI type.** Append immediately when a module finishes;
never silently change a frozen layout — bump the version/magic instead.

Conventions:

- All multi-byte structs are little-endian x86_64 layout (`#[repr(C)]`,
  natural alignment, tail padding to `align_of`).
- `NTSTATUS` is a `#[repr(transparent)]` newtype over `u32`; severity is
  bits 31–30 (`00` success, `01` informational, `10` warning, `11` error).
  `NT_SUCCESS(x)` ≡ `x < 0x8000_0000`.
- Every struct below lists: Rust definition location, `size_of`, `align_of`,
  key field offsets, and the C reference header/file it was taken from.
  `— (to be pinned)` means the reference audit for that type has not run yet;
  do not treat the layout as externally verified until it is pinned.

---

## 1. Syscalls (SSDT)

Indices below are **frozen** (M6). Convention: `rax`=number, args 1–4 in
`r10,rdx,r8,r9`, args 5–8 on user stack at `[rsp+32..]`, status in `rax`,
return via `sysretq` (RCX=user RIP, R11=user RFLAGS restored by stub).
User pointers are probed then copied **once** (see `nt/src/probe.rs`).

| SSDT # | Name | Signature (simplified Rust) | Crate |
|---|---|---|---|
| 0 | `NtAllocateVirtualMemory` | `(ProcessHandle: u64, BaseAddress: *mut u64, ZeroBits: u64, RegionSize: *mut u64, AllocationType: u32, Protect: u32) -> NtStatus` — MEM_RESERVE implemented; MEM_COMMIT → `STATUS_NOT_IMPLEMENTED` (S9) | `nt/` handler, `ntdll/` stub |
| 1 | `NtWriteFile` | `(FileHandle: u64, Event: u64, ApcRoutine: u64, ApcContext: u64, IoStatusBlock: *mut IoStatusBlock, Buffer: *const u8, Length: u32, ByteOffset: u64) -> NtStatus` — synchronous subset (async slots unused v1, S9d) | `nt/`, `ntdll/` |
| 2 | `NtClose` | `(Handle: u64) -> NtStatus` | `nt/`, `ntdll/` (+`ZwClose`) |
| 3 | `NtFreeVirtualMemory` | `(ProcessHandle: u64, BaseAddress: *mut u64, RegionSize: *mut u64, FreeType: u32) -> NtStatus` — MEM_RELEASE implemented; MEM_DECOMMIT → `STATUS_NOT_IMPLEMENTED` | `nt/`, `ntdll/` |
| 4 | `NtTerminateProcess` | `(ProcessHandle: u64, ExitStatus: i32) -> NtStatus` — current-process only (`(HANDLE)-1`), records termination (S9e) | `nt/`, `ntdll/` |
| 5 | `NtOpenKey` | `(KeyHandle: *mut u64, DesiredAccess: u32, ObjectAttributes: *const ObjectAttributes) -> NtStatus` — DACL-evaluated (M9); granted mask stored on handle | `nt/`, kernel CM service |
| 6 | `NtQueryValueKey` | `(KeyHandle: u64, KeyName: *const UNICODE_STRING, Class: u32, Info: *mut u8, Length: u32, ResultLength: *mut u32) -> NtStatus` — classes 0=Basic,1=Partial,2=Full; too-small buffer → `STATUS_BUFFER_TOO_SMALL` + ResultLength written | `nt/`, kernel CM service |
| 7 | `NtSetValueKey` | `(KeyHandle: u64, ValueName: *const UNICODE_STRING, TitleIndex: u32, Type: u32, Data: *const u8, DataSize: u32) -> NtStatus` — requires GENERIC_WRITE grant on handle; in-memory tree only (S12) | `nt/`, kernel CM service |
| 8 | `NtReadFile` | `(FileHandle: u64, Event: u64, ApcRoutine: u64, ApcContext: u64, IoStatusBlock: *mut IoStatusBlock, Buffer: *mut u8, ByteOffset: *const u64, Length: *mut u32) -> NtStatus` — Length is in/out (capacity in, bytes read out); non-blocking v1 semantics | `nt/`, `ntdll/` |
| 9 | `NtQueryTickCount` | `(OutMs: *mut u64) -> NtStatus` — internal (2026-12-15): monotonic ms tick count; if `OutMs` non-null, full u64 written (one probed write); low 32 bits also returned in status register (wrapping GetTickCount semantics). Kernel: LAPIC tick × 10 ms. Backs synthetic kernel32 `GetTickCount` | `nt/`, `ntdll/` (+`ZwQueryTickCount`) |
| 10 | `NtCreateFile` | `(Path: *const u8 ANSI cstr, Disposition: u32, DesiredAccess: u32, OutHandle: *mut u64) -> NtStatus` — internal: root FAT32 8.3 file (dispositions 1=new-only, 2=create-always, 3=open-existing, 4=open-always, 5=truncate-existing; GENERIC_WRITE bit gates create/truncate). Handle = OB File object in process table | `nt/`, kernel services |
| 11 | `NtGetFileSize` | `(Handle: u64, _, OutSize: *mut u64) -> NtStatus` — internal: out pointer rides arg2 (WoW64 EDX slot) | `nt/`, kernel services |
| 12 | `NtSetFilePointer` | `(Handle: u64, DistLow: u32, DistHigh: i32, Method: u32, OutPos: *mut u64) -> NtStatus` — internal: dist = (i64)distHigh<<32 \| distLow; methods 0=SET 1=CURRENT 2=END; negative result → INVALID_PARAMETER | `nt/`, kernel services |
| 13 | `NtGetProcAddress` | `(ModuleBase: u64, Name: *const u8 cstr, OutAddr: *mut u64) -> NtStatus` — internal: walks the mapped module's PE export dir in-process (header walk + `find_export`) | `nt/`, kernel services |
| 14 | `NtQueryPerformanceCounter` | `(Counter: *mut u64, Frequency: *mut u64) -> NtStatus` — internal: counter = tick ms, frequency = 1000 (units are ms, honest pair) | `nt/`, kernel services |
| 15 | `NtDeleteFile` | `(Path: *const u8 ANSI cstr) -> NtStatus` — internal: root FAT32 delete | `nt/`, kernel services |
| 16 | `NtGetDiskFreeSpace` | `(Out16: *mut u8) -> NtStatus` — internal: writes 16B pack (sectors/cluster, bytes/sector, free clusters, total clusters) | `nt/`, kernel services |
| 17 | `NtGetLocalTime` | `(Out: *mut u8[16]) -> NtStatus` — internal: SYSTEMTIME 8×u16 LE (year, month, dow=Sakamoto, day, hour, minute, second, ms=0 from CMOS 1s source) | `nt/`, kernel services |
| 18 | `NtCreateWindow` | `(ClassNameOrAtom: u64, Title: *const u8 cstr, Style: u32, X: i32, Y: i32, W: u32, H: u32, OutHwnd: *mut u64) -> NtStatus` — internal (USER32 milestone): creates a top-level win32k window (parent unsupported v1); class name string probed+copied to kernel-owned storage; **out writes 8 bytes** (u64) regardless of caller bitness. Backs synthetic user32 `CreateWindowExA` (stub resolves atom/name → classptr + wndproc map first) | `nt/`, kernel services |
| 19 | `NtDestroyWindow` | `(Hwnd: u64) -> NtStatus` — internal: removes window from WindowManager; missing hwnd → OBJECT_NAME_NOT_FOUND-class error | `nt/`, kernel services |
| 20 | `NtShowWindow` | `(Hwnd: u64, Show: u32(bool), OutPrevVisible: *mut u64) -> NtStatus` — internal: returns previous visibility via out-ptr; **out writes 8 bytes** | `nt/`, kernel services |
| 21 | `NtSetWindowPos` | `(Hwnd: u64, X: i32, Y: i32, W: u32, H: u32) -> NtStatus` — internal: move/resize (SWP_NOSIZE/NOMOVE flag handling lives in the user32 stub — kernel always receives concrete rect) | `nt/`, kernel services |
| 22 | `NtGetWindowRect` | `(Hwnd: u64, OutRect: *mut u8[16]) -> NtStatus` — internal: writes 16B pack {left, top, right, bottom} i32 LE | `nt/`, kernel services |
| 23 | `NtPostMessage` | `(Hwnd: u64, Msg: u32, WParam: u64, LParam: u64) -> NtStatus` — internal: validates hwnd exists (0 = thread message, always accepted), appends to global 128-slot FIFO queue (INSUFFICIENT_RESOURCES when full). Kernel may also post WM_CREATE/WM_SHOWWINDOW on window create | `nt/`, kernel services |
| 24 | `NtPeekMessage` | `(FilterHwnd: u64, Remove: u32(bool), Is64: u32, OutMsg: *mut u8) -> NtStatus` — internal: scans FIFO for first message matching filter (0 = any); packs MSG in caller layout (64-bit 48B / 32-bit 28B, time/pt zero — see §3.17 synthetic-user32 contract); empty/no-match → OBJECT_NAME_NOT_FOUND (internal no-message signal; GetMessageA polls) | `nt/`, kernel services |
| 25 | `NtTranslateMessage` | `(Hwnd: u64, Message: u32, WParam: u64) -> NtStatus` — internal: WM_KEYDOWN (0x0100) → posts WM_CHAR (0x0102) with minimal VK→char map (A–Z→a–z, digits, space, 0x08, 0x0D); always SUCCESS | `nt/`, kernel services |
| 26 | `NtUpdateWindow` | `(Hwnd: u64) -> NtStatus` — internal: marks window damaged (pending-damage drain repaints next desktop compose) | `nt/`, kernel services |
| 27 | `NtSetCursorPos` | `(X: i32, Y: i32) -> NtStatus` — internal: clamps to framebuffer, moves compositor cursor | `nt/`, kernel services |
| 28 | `NtGetWindowLong` | `(Hwnd: u64, Index: i32, Out: *mut u64) -> NtStatus` — internal: −16 style, −20 exstyle, −21 userdata, −4 (WNDPROC) → 0 (proc lives in user32 stub tables), other → style; **out writes 8 bytes** (i64) | `nt/`, kernel services |
| 29 | `NtSetWindowLong` | `(Hwnd: u64, Index: i32, Value: i64, OutPrev: *mut u64) -> NtStatus` — internal: style/long storage in kernel window record; WNDPROC (−4) → NOT_SUPPORTED (stub-side wndproc map is authoritative); **out writes 8 bytes** | `nt/`, kernel services |
| 30 | `NtCreateCompatThread` | `(Start: u64, Parameter: u64, Flags: u32, *OutHandle: *mut u32, *OutTid: *mut u32) -> NtStatus` — internal: creates a cooperative compat-mode thread (flags bit 0x4 = CREATE_SUSPENDED); handle = 0x3000+idx*16, tid = 1000+idx. Thread runs via the compat trampoline stub (SSDT 34 exit) | `nt/`, kernel services |
| 31 | `NtWaitCompatObject` | `(Handle: u64, TimeoutMs: u32) -> u32 raw wait result` — internal: thread handles join cooperatively (switch until done/suspended/timeout-cap); semaphore handles 0x2000+idx*16 decrement on signal; event handles 0x2400+idx*16 (auto/manual reset). Returns WAIT_OBJECT_0(0)/WAIT_TIMEOUT(0x102)/WAIT_FAILED(0xFFFFFFFF) as status-register value | `nt/`, kernel services |
| 32 | `NtCreateCompatSemaphore` | `(Initial: u32, Maximum: u32, *OutHandle) -> NtStatus` — internal: kernel semaphore table (16 slots) | `nt/`, kernel services |
| 33 | `NtReleaseCompatSemaphore` | `(Handle: u64, Count: u32, *PrevCount) -> BOOL` — internal: saturating add capped at maximum; returns previous count via out-ptr | `nt/`, kernel services |
| 34 | `NtExitCompatThread` | `(ExitCode: u32) -> !` — internal: marks slot done, switches to waiter (or slot 0, or kernel main for slot 0). Never returns | `nt/`, kernel services |
| 35 | `NtSetCurrentDirectory` | `(Path: *const u8 ANSI) -> NtStatus` — internal: normalizes via display_path (cwd-relative, `.`/`..`, drive stripped), requires existing directory; root forms clear cwd | `nt/`, kernel services |
| 36 | `NtGetCurrentDirectory` | `(OutBuf: *mut u8, Size: u32) -> required_len_with_nul` — internal: formats `C:\` + display cwd with backslashes; copies only if capacity suffices; returns needed length as status value (WinAPI semantics) | `nt/`, kernel services |
| 37 | `NtCompatYield` | `() -> NtStatus` — internal: cooperative yield to next runnable compat thread | `nt/`, kernel services |
| 38 | `NtResumeCompatThread` | `(Handle: u64) -> previous suspend count or -1` — internal: unsuspends; if resumed from suspended, immediately switches to it (waiter = caller) | `nt/`, kernel services |
| 39 | `NtCreateEventCompat` | `(ManualReset: u32(bool), InitialState: u32(bool), *OutHandle: *mut u32) -> NtStatus` — internal: compat event table | `nt/`, kernel services |
| 40 | `NtSetEventCompat` | `(Handle: u64, SetNotReset: u32(bool)) -> BOOL` — internal: signal compat event | `nt/`, kernel services |
| 41 | `NtD3D8Op` | `(Args: [u64; 8]) -> u32 raw` — internal: D3D8 software-rasterizer op dispatch (see §3.17) | `nt/`, kernel services |
| 42 | `NtCompatInput` | `(Kind: u32, Value: u64, Flags: u32) -> u32` — internal: compat keyboard/mouse injection | `nt/`, kernel services |
| 43 | `NtM1Done` | `(ThreadId: u32, ExitCode: u32) -> !` — internal M1 ring-3 test harness exit: records the exit code, switches to the peer thread or back to the harness. Never returns | `nt/`, kernel services |
| 44 | `NtM1CreateEvent` | `(ManualReset: u32(bool), InitialState: u32(bool), *OutHandle: *mut u32) -> NtStatus` — internal M1: single-slot `ke::sync::Event` (handle 0x5001); second create → `STATUS_CONFLICTING_ADDRESSES` | `nt/`, kernel services |
| 45 | `NtM1SetEvent` | `(Handle: u64) -> NtStatus` — internal M1: signals the event, dequeues a parked waiter, wakes and switches to it | `nt/`, kernel services |
| 46 | `NtM1WaitEvent` | `(Handle: u64, TimeoutMs: u32) -> NtStatus` — internal M1: parks the current thread on the event's `WaitQueue` (scheduler block + peer switch) until signaled (`STATUS_SUCCESS`) or deadline (`STATUS_TIMEOUT` 0x102) | `nt/`, kernel services |
| 47 | `NtCreateThreadEx` | `(ThreadHandle: *mut u64, ClientId: *mut ClientId, DesiredAccess: u32, ObjectAttributes: u64, StartAddress: u64, Argument: u64, CreateSuspended: u32, StackSize: u64) -> NtStatus` — M2: allocates demand-paged user stack (top page mapped for Win64 return slot → `kernel32!ExitThread`), per-thread TEB + static TLS blocks, FXSAVE state, dedicated 16 KiB syscall stack, and scheduler slot (tids 512..519, handles `0x6000 + idx*16`) | `nt/`, kernel services |
| 48 | `NtTerminateThread` | `(ThreadHandle: u64, ExitCode: u32) -> NtStatus` — M2: accepts `0` / `(HANDLE)-2` (current thread) or `0x6000..0x6080`; marks slot exited, terminates scheduler slot, switches to next ready peer (or `MAIN_CONTEXT`) | `nt/`, kernel services |
| 49 | `NtWaitForSingleObject` | `(Handle: u64, TimeoutMs: u32) -> u32 raw wait result` — M2: thread handles (`0x6000..0x6080`) join cooperatively until exited (`WAIT_OBJECT_0=0`) or deadline (`WAIT_TIMEOUT=0x102`); M1 event handle `0x5001` also supported | `nt/`, kernel services |
| 50 | `NtWaitOnAddress` | `(Address: u64, CompareValue: u64, TimeoutMs: u64, Alertable: u32, Size: u64) -> NtStatus` — M2 futex: compares 1/2/4/8-byte user value against `CompareValue`; while equal, parks thread Blocked on `M2_FUTEX_ADDR` and cooperatively switches to ready peer until woken (`STATUS_SUCCESS`) or deadline (`STATUS_TIMEOUT` 0x102) | `nt/`, kernel services |
| 51 | `NtWakeByAddressSingle` | `(Address: u64) -> NtStatus` — M2 futex: wakes one thread parked on `Address` | `nt/`, kernel services |
| 52 | `NtWakeByAddressAll` | `(Address: u64) -> NtStatus` — M2 futex: wakes all threads parked on `Address` | `nt/`, kernel services |
| 53 | `NtGetSystemTimeAsFileTime` | `(OutFileTime: *mut u64) -> NtStatus` — M2: writes 64-bit Windows FILETIME (100-ns ticks since 1601-01-01) derived from CMOS RTC | `nt/`, kernel services |
| 54 | `NtResumeThread` | `(Handle: u64) -> u32 prev suspend count` — M2: decrements suspend count; wakes thread when reaching 0 (`u32::MAX` on invalid handle) | `nt/`, kernel services |
| 55 | `NtSuspendThread` | `(Handle: u64) -> u32 prev suspend count` — M2: increments suspend count and blocks thread (`u32::MAX` on invalid handle) | `nt/`, kernel services |
| 56 | `NtDelayExecution` | `(Alertable: u32(bool), Interval: *const i64 read) -> NtStatus` — M3: 100-ns interval (negative = relative) slept on the RDTSC-calibrated monotonic clock; backs `Sleep`/`std::thread::sleep` without busy-spin | `nt/`, kernel services (`kernel/src/m3.rs`) |
| 57 | `NtWaitForMultipleObjects` | `(Count: u32, Handles: *const u64, WaitType: u32, Alertable: u32, Timeout: *const u64) -> u32 raw` — M3: waits on thread/event handles; `WAIT_ANY`/`WAIT_ALL` semantics over the M2 handle space (`WAIT_OBJECT_0=0`, `WAIT_TIMEOUT=0x102`) | `nt/`, kernel services |
| 58 | `NtCreateUserProcess` | `(ImagePath: *const u16 UTF-16, CmdLine: *const u16, *OutPid: *mut u64, *OutTid: *mut u64, *OutProcessHandle: *mut u64, *OutThreadHandle: *mut u64) -> NtStatus` — M3: spawns a concurrent PE32+ ring-3 process (own CR3/PEB/TEB/TLS/shim DLLs, `kernel/src/m3.rs::create_user_process`); backs `CreateProcessW` | `nt/`, kernel services |
| 59 | `NtOpenProcess` | `(ProcessHandle: *mut u64, DesiredAccess: u32, ClientId: *const ClientId) -> NtStatus` — M3: real PID lookup in the multi-process table; handles `0x7000 + pid*16` | `nt/`, kernel services |
| 60 | `NtQueryInformationProcess` | `(ProcessHandle: u64, InfoClass: u32, Buffer: *mut u8, BufferLen: u32, *ReturnLen: *mut u32) -> NtStatus` — M3: class 0 = `PROCESS_BASIC_INFORMATION` (exit time/PID/PEB addr), class 2 = image file name (`UNICODE_STRING`), class 7 = create time (real monotonic FILETIME) | `nt/`, kernel services |
| 61 | `NtQuerySystemInformation` | `(InfoClass: u32, Buffer: *mut u8, BufferLen: u32, *ReturnLen: *mut u32) -> NtStatus` — M3: class 0 `SystemBasicInformation`, class 2 `SystemPerformanceInformation`, class 5 `SystemProcessInformation` (see §3.18); too-small buffer → `STATUS_INFO_LENGTH_MISMATCH` (0xC0000004) with required length returned | `nt/`, kernel services (`kernel/src/m3.rs`) |
| 62 | `NtSetInformationProcess` | `(ProcessHandle: u64, InfoClass: u32, Buffer: *const u8, BufferLen: u32) -> NtStatus` — M3: priority-class tracking (class 12) for EcoQoS/Efficiency Mode; unknown class → `STATUS_NOT_IMPLEMENTED` | `nt/`, kernel services |
| 63 | `NtQueryDirectoryFile` | `(FileHandle: u64, IoStatusBlock: *mut u64, Buffer: *mut u8, BufferLen: u32, FileInfoClass: u32, SingleEntry: u32(bool), FileName: *const u16, RestartScan: u32) -> NtStatus` — M3: FAT32 enumeration backing `FindFirstFileW`/`FindNextFileW`; end of listing → `STATUS_NO_MORE_FILES` (0x80000006) | `nt/`, kernel services |
| 64 | `NtQueryFileAttributes` | `(FileHandle: u64, Buffer: *mut u8) -> NtStatus` — M3: `FILE_ATTRIBUTE_INFORMATION`-style size/attrs backing `GetFileInformationByHandle`/`GetFileSizeEx` | `nt/`, kernel services |
| 65 | `NtGdiCreateSurface` | `(Width: u32, Height: u32, X: i32, Y: i32, Flags: u32, *Out: *mut NtosSurfaceInfo) -> NtStatus` — M3 compositor: shared BGRA8888 pages mapped into owner + kernel; handle `0x8000 + idx*16`; auto-destroyed on process exit | `nt/`, kernel services, `win32k/src/surface.rs` |
| 66 | `NtGdiDestroySurface` | `(Handle: u64) -> NtStatus` — M3: frees surface pages + compositor slot | `nt/`, kernel services |
| 67 | `NtGdiPresentSurface` | `(Handle: u64, DirtyX: i32, DirtyY: i32, DirtyW: u32, DirtyH: u32) -> NtStatus` — M3: alpha-blends the clipped dirty rect onto the RAM backbuffer in z-order (cursor kept on top) and flushes only damaged GOP rows | `nt/`, kernel services, `win32k/src/surface.rs` |
| 68 | `NtGdiMoveResizeSurface` | `(Handle: u64, X: i32, Y: i32, Width: u32, Height: u32) -> NtStatus` — M3: move/resize a composited window | `nt/`, kernel services |
| 69 | `NtGdiSetWindowZOrder` | `(Handle: u64, ZOrder: u32) -> NtStatus` — M3: restack window (0 = top) | `nt/`, kernel services |
| 70 | `NtGdiPollInputEvent` | `(Handle: u64, TimeoutMs: u32, *Out: *mut NtosInputEvent) -> NtStatus` — M3: blocks (or peeks when timeout = 0) on the window's kernel input queue; `STATUS_TIMEOUT` on expiry. Kernel hit-tests PS/2 input against the z-ordered surface stack and routes window-local + screen coords | `nt/`, kernel services |
| 71 | `NtGdiCaptureScreen` | `(X: i32, Y: i32, Width: u32, Height: u32, Dst: *mut u8, DstLen: u32, *BytesWritten: *mut u32) -> NtStatus` — M3: copies the live composited backbuffer region (no cursor) into a probed user buffer; backs HyperSnip | `nt/`, kernel services, `win32k/src/surface.rs` |
| 72 | `NtGdiInjectInputEvent` | `(Handle: u64, Event: *const NtosInputEvent) -> NtStatus` — M3: synthetic input injection (smoke-test clicks) into a window queue | `nt/`, kernel services |

Template for new rows:

| # | `NtCreateFile` | `fn NtCreateFile(FileHandle: *mut Handle, DesiredAccess: u32, ObjectAttributes: *const ObjectAttributes, IoStatusBlock: *mut IoStatusBlock, AllocationSize: *const LargeInteger, FileAttributes: u32, ShareAccess: u32, CreateDisposition: u32, CreateOptions: u32, EaBuffer: *const u8, EaLength: u32) -> NtStatus` | `extern "win64"` | `nt/` (+ `ntdll/` stub) |

## 2. NTSTATUS Codes

Implemented in `crates/ntabi` (`NtStatus` consts). Values are the canonical
`winnt.h` values; each locks in with a host unit test.

| Symbol | Value | Meaning |
|---|---|---|
| `STATUS_SUCCESS` | `0x00000000` | Operation completed successfully |
| `STATUS_INVALID_PARAMETER` | `0xC000000D` | A parameter is invalid (value corrected 2026-12-13 vs LiberNT/ReactOS `sdk/include/psdk/ntstatus.h:343`; was 0xC0000000) |
| `STATUS_UNSUCCESSFUL` | `0xC0000001` | Generic failure |
| `STATUS_NOT_IMPLEMENTED` | `0xC0000002` | Feature not implemented (stub return) |
| `STATUS_ACCESS_VIOLATION` | `0xC0000005` | Invalid memory access (bad user pointer) |
| `STATUS_INVALID_HANDLE` | `0xC0000008` | Invalid handle |
| `STATUS_NO_MEMORY` | `0xC0000017` | Insufficient memory |
| `STATUS_BUFFER_TOO_SMALL` | `0xC0000023` | Caller buffer too small |
| `STATUS_OBJECT_NAME_NOT_FOUND` | `0xC0000034` | Object name not found in namespace |
| `STATUS_OBJECT_NAME_COLLISION` | `0xC0000035` | Object name already exists in directory (M5) |
| `STATUS_TIMEOUT` | `0x0102` | Wait deadline elapsed (warning severity; used as raw value by `NtM1WaitEvent`) |
| `STATUS_OBJECT_PATH_NOT_FOUND` | `0xC000003A` | Parent directory of object path does not exist (M5) |
| `STATUS_INSUFFICIENT_RESOURCES` | `0xC000009A` | Insufficient system resources |
| `STATUS_ACCESS_DENIED` | `0xC0000022` | Access denied by security check (M9) |
| `STATUS_CONFLICTING_ADDRESSES` | `0xC0000018` | Virtual address range conflicts with existing mapping (M3 mapper/VAD) |
| `STATUS_INVALID_SYSTEM_SERVICE` | `0xC000001C` | Unknown/empty SSDT entry (M6 dispatcher; value corrected 2026-12-13 vs `ntstatus.h:358`, was 0xC000001D) |
| `STATUS_INVALID_IMAGE_FORMAT` | `0xC000007B` | Malformed/unsupported PE image or section (M7 loader; incl. RWX sections) |
| `STATUS_END_OF_FILE` | `0xC0000011` | Read/write offset at or beyond end of device/file (M8) |
| `STATUS_CANCELLED` | `0xC0000120` | IRP cancelled before completion (M8) |
| `STATUS_REGISTRY_CORRUPT` | `0xC000014C` | Hive is structurally corrupt (M9 parser: any bounds/checksum/cycle violation) |
| `STATUS_NOT_SUPPORTED` | `0xC00000BB` | Request not supported |
| `STATUS_NO_SUCH_FILE` | `0xC000000F` | File does not exist (LiberNT cross-check) |
| `STATUS_INVALID_DEVICE_REQUEST` | `0xC0000010` | Invalid device request (LiberNT cross-check) |
| `STATUS_BUFFER_OVERFLOW` | `0x80000005` | Buffer overflow (warning severity; LiberNT cross-check) |
| `STATUS_DEVICE_NOT_READY` | `0xC00000A3` | Device not ready (LiberNT cross-check) |
| `STATUS_MEDIA_WRITE_PROTECTED` | `0xC00000A2` | Media write-protected (LiberNT cross-check) |
| `STATUS_FILE_IS_A_DIRECTORY` | `0xC00000BA` | File is a directory (LiberNT cross-check) |
| `STATUS_DIRECTORY_NOT_EMPTY` | `0xC0000101` | Directory not empty (LiberNT cross-check) |
| `STATUS_NOT_A_DIRECTORY` | `0xC0000103` | Not a directory (LiberNT cross-check) |
| `STATUS_INFO_LENGTH_MISMATCH` | `0xC0000004` | Caller buffer too small; required length returned via ReturnLength (M3 `NtQuerySystemInformation`) |
| `STATUS_NO_MORE_FILES` | `0x80000006` | Directory enumeration exhausted (M3 `NtQueryDirectoryFile` / `FindNextFileW`) |
| `STATUS_OBJECT_PATH_SYNTAX_BAD` | `0xC000003B` | Object path syntax bad (LiberNT cross-check) |

Reference: canonical `ntstatus.h` values. Audit note (2026-12-12): no
`ntstatus.h` exists under `Win11Src-main/NT/public/sdk/inc` (verified by
scan/glob; tree-wide search timed out on the full NT tree) — values above
are the standard SDK constants, to be re-pinned when DDK headers surface
in a later milestone audit. `winnt.h` itself is present at
`Win11Src-main/NT/public/sdk/inc/winnt.h`.

## 3. `#[repr(C)]` Structs & Enums

### 3.1 `BootInfo` — bootloader → kernel handoff (`crates/bootinfo`)

Kernel/bootloader private contract (not a Microsoft ABI); versioned by
`magic` + `version` + `info_size` so it can evolve.

**M1 handoff convention (frozen):** bootloader `ExitBootServices`, then
`jmp` to the kernel's *physical* entry (identity-mapped) with `BootInfo*`
in **RDI**; all pointers in the struct are physical/identity addresses.
Kernel linked `0xFFFF_FFFF_8000_0000` (`kernel/link.ld`), loaded by delta
from that base; kernel switches CR3 itself and continues higher-half.

```rust
#[repr(C)]
pub struct BootInfo {
    pub magic: u32,                      // offset 0   BOOT_INFO_MAGIC = 0x4F54_4E54 ("NTOS")
    pub version: u32,                    // offset 4   = 1
    pub info_size: u32,                  // offset 8   sizeof(BootInfo) at time of writing
    pub flags: u32,                      // offset 12  reserved, 0
    pub memory_map_ptr: u64,             // offset 16  -> MemoryRegion array (normalized)
    pub memory_map_len: u64,             // offset 24  bytes in array
    pub memory_map_entry_size: u64,      // offset 32  sizeof(MemoryRegion)
    pub framebuffer_ptr: u64,            // offset 40  GOP base (physical)
    pub framebuffer_width: u32,          // offset 48
    pub framebuffer_height: u32,         // offset 52
    pub framebuffer_pitch: u32,          // offset 56  bytes per row
    pub framebuffer_bpp: u32,            // offset 60
    pub rsdp_ptr: u64,                   // offset 64  ACPI RSDP physical addr, 0 if none
    pub uefi_system_table_ptr: u64,      // offset 72
    pub kernel_load_base: u64,           // offset 80  physical base kernel was loaded at
    pub command_line_ptr: u64,           // offset 88  -> UTF-16LE, may be 0
    pub command_line_len: u64,           // offset 96  bytes
    pub kernel_image_size: u64,          // offset 104 bytes (ELF span, M1)
    pub framebuffer_pixel_format: u32,   // offset 112 PixelFormat raw u32:
                                            // 0=Rgb, 1=Bgr (kernel word 0x00RRGGBB),
                                            // 2=Bitmask, 3=BltOnly, 4=Unknown
}
```

- `size_of::<BootInfo>() == 120`, `align_of == 8` (compile-time asserted).
- C reference: **none — original contract**, documented here as canonical.
- Status: **frozen for M1** (v1). `kernel_image_size` was appended during M1
  before v1 had any shipped consumer (104 → 112 only at the tail; all
  earlier offsets unchanged). Further changes require a version bump.
- `framebuffer_ptr` (offset 40) = `EFI_GRAPHICS_OUTPUT_PROTOCOL_MODE`
  `.FrameBufferBase` at **Mode+24** (UEFI §12.9), read via the `Mode*`
  at protocol+24 — **not** protocol+24 itself (that is the Mode
  pointer; misreading it handed the kernel firmware RAM instead of
  the display LFB and the QEMU window never updated — boot-proven via
  screendump, fixed post-v1.0 with QueryMode/SetMode selection of the
  1280×800 direct-format mode; pure helpers `gop_framebuffer_from_
  mode_bytes`/`gop_mode_is_desktop` in `crates/bootinfo`, host-tested).
- `framebuffer_pixel_format` (offset 112) = `PixelFormat` raw UEFI
  enum value stored as `u32`:
  `0`=Rgb (`PixelRedGreenBlueReserved8BitPerColor`), `1`=Bgr
  (`PixelBlueGreenRedReserved8BitPerColor`; kernel draws `0x00RRGGBB`
  LE words → bytes B,G,R,0 on screen), `2`=BitMask, `3`=BltOnly,
  `4`=Unknown. `0` when the bootloader could not determine it. The
  bootloader enumerates GOP modes preferring 1920×1080 (fallback
  1280×800 → 1280×720 → largest usable direct 32-bpp mode) and writes
  the selected mode's format here; `win32k::FramebufferInfo` mirrors it.

### 3.2 `MemoryRegion` — normalized memory-map entry (`crates/bootinfo`)

Bootloader converts UEFI `EFI_MEMORY_DESCRIPTOR`s into this normalized form
so the kernel never depends on UEFI descriptor sizes.

```rust
#[repr(C)]
pub struct MemoryRegion {
    pub start: u64,        // offset 0
    pub end: u64,          // offset 8  exclusive
    pub kind: MemoryRegionKind, // offset 16, repr(u32)
    pub reserved: u32,     // offset 20, must be 0
}
```

- `size_of == 24`, `align_of == 8`.
- `MemoryRegionKind` (`#[repr(u32)]`, frozen): `Usable=0`, `Reserved=1`,
  `AcpiReclaimable=2`, `AcpiNvs=3`, `Framebuffer=4`, `KernelImage=5`,
  `BootServices=6`, `RuntimeServices=7`, `Unknown=8`.
  UEFI `EFI_MEMORY_TYPE` → kind mapping table gets pinned in M1.
- C reference: normalized original; source descriptors are UEFI spec
  `EFI_MEMORY_DESCRIPTOR` (`tiny os/sources` / UEFI headers — to be pinned).

### 3.3 `NtStatus` (`crates/ntabi`)

```rust
#[repr(transparent)]
pub struct NtStatus(pub u32);
```

- `size_of == 4`, `align_of == 4`; passed/returned in `eax`/`rax` per win64 ABI.
- Codes: see §2. Helpers: `is_error()` (severity `11`), `is_success()` ==
  `NT_SUCCESS` semantics (`value < 0x8000_0000`).
- C reference: `NTSTATUS` in `winnt.h` (to be pinned to exact file at audit).

### 3.4 `UNICODE_STRING` (`crates/ntabi`)

```rust
#[repr(C)]
pub struct UnicodeString {
    pub length: u16,          // offset 0  bytes, not incl. NUL
    pub maximum_length: u16,  // offset 2
    pub buffer: *mut u16,     // offset 8  UTF-16LE
}
```

- `size_of == 16`, `align_of == 8` on x86_64 (`buffer` offset 8).
- Raw pointer is correct *at the ABI boundary*; internal code must convert
  (after probing, in `nt/`) to `&mut [u16]` slices. No safe wrapper yet.
- C reference: `UNICODE_STRING` in `winnt.h` (to be pinned at audit).

### 3.5 `LARGE_INTEGER` (`crates/ntabi`)

```rust
#[repr(C)]
pub struct LargeInteger {
    pub low_part: u32,    // offset 0
    pub high_part: i32,   // offset 4
}
```

- `size_of == 8`, `align_of == 4`; `as_i64()`/`from_i64()` reinterpretation.
- C reference: `LARGE_INTEGER` union,
  `Win11Src-main/NT/public/sdk/inc/winnt.h:924`. Rust exposes the
  `LowPart`/`HighPart` view; `QuadPart` access via `as_i64()`.

### 3.6 `KernelResult<T>` (`crates/ntabi`)

```rust
pub type KernelResult<T> = Result<T, NtStatus>;
```

Not an ABI type. The one error idiom for all internal kernel APIs
(replaces `goto cleanup`).

### 3.7 ELF64 load plan (`crates/bootinfo`, M1)

Internal bootloader↔plan contract (not a kernel ABI): `elf64_load_plan`
parses an ELF64-LE image and returns `ElfLoadPlan { entry_offset,
image_span, segments[16] }` with `ElfLoadSegment { dest_offset,
file_offset, file_size, mem_size, flags }` (all `u64` except `flags: u32`).
Offsets are relative to the page-aligned lowest `PT_LOAD` vaddr, so a
higher-half image loads at any physical base by delta. `size_of` is not
frozen (internal only, both sides same crate). Host-tested against a
synthetic higher-half ELF. UEFI `EFI_MEMORY_TYPE` → `MemoryRegionKind`
mapping (`map_efi_memory_type`, §3.2 kinds): Conventional/Persistent →
Usable; Loader*/BootServices* → BootServices; RuntimeServices* →
RuntimeServices; ACPI reclaim/NVS → AcpiReclaimable/AcpiNvs;
Reserved/MMIO/Unusable/PalCode → Reserved; unknown → Unknown.

---

### 3.8 HAL CPU-table & firmware types (`hal/`, M2)

Canonical ACPI/SDM layouts; no ACPI/UEFI headers exist in the local
reference trees (verified by scan) — offsets are spec values, to be
boot-cross-checked. All sizes compile-time asserted in `hal/src/tables.rs`.

| Type | Repr | Size/Align | Key offsets | C/spec reference |
|---|---|---|---|---|
| `Irql` (`KIRQL`) | `#[repr(transparent)] u8` | 1/1 | value 0..31 (`PASSIVE`0 `APC`1 `DISPATCH`2 `CLOCK`13 `IPI`14 `POWER`15 `PROFILE`27 `HIGH`31) | NT `KIRQL` (UCHAR) |
| `DescriptorRegister` (GDTR/LDTR operand) | `#[repr(C, packed)] {limit:u16, base:u64}` | 10/1 | limit@0, base@2 | SDM §3.4.1 |
| `IdtEntry` | `#[repr(C)] {low:u64, high:u64}` | 16/8 | handler split across low[15:0]+low[63:48]+high[31:0]; selector@16; access@40 | SDM Fig. 3-11 |
| `TaskStateSegment` | `#[repr(C)]` | 104/8 | rsp@0, ist@32, io_map_base@98 (=104) | SDM Fig. 7-11 |
| Segment descriptor | encoded `u64` | 8 | limit split 0/48, base split 16/56, access@40, flags@52 | SDM Fig. 3-8 |
| ACPI RSDP | parsed from bytes | — | sig@0 `"RSD PTR "`, csum@8, rev@15, RSDT@16, len@20, XSDT@24, ext-csum@32 | ACPI spec §5.2.5.1 (boot-verified vs OVMF: rev 2) |
| ACPI RSDP config-table GUID | 16 fixed bytes | 16 | `8868e871-e4f1-11d3-bc22-0080c73c8881` in UEFI wire order (Data1/2/3 little-endian: 71 E8 68 88 F1 E4 D3 11 …); boot fix: Data2 was display-order — Data1/Data2/Data3 are all LE | UEFI spec §10.1 / ACPI §5.2.5.1 (boot-verified: RSDP found at 0xf77e014) |
| ACPI SDT header | parsed | 36 hdr | sig@0, len@4, csum@9; XSDT entries@36 (u64 each) | ACPI spec §5.2.6 |
| MADT (`APIC`) | parsed | — | LAPIC addr@36, flags@40, entries@44 (type0 LAPIC len8, type1 IOAPIC len16) | ACPI spec §5.2.12 |
| MCFG | parsed | — | entries@44, 16B each: base@0, seg@8, start@10, end@11 | ACPI spec §5.2.12/PCI FW |
| FADT (`FACP`) | parsed subset | — | rev@8, fw_ctrl@36, dsdt@40, pm1a@64, pm_tmr@76, x_fw@120*, x_dsdt@128* (*PROVISIONAL offsets — unverified vs spec; consumer prints `dsdt` only; boot-verified dsdt=0xf77a000 vs OVMF) | ACPI spec §5.2.9 |
| PCI ECAM offset | computed `u64` | — | `(bus<<20)|(dev<<15)|(fn<<12)|reg` + per-segment MCFG base | PCI FW ECAM |

`ntstatus.h`/DDK `KIRQL` headers were not found in-tree; constants above
are the canonical NT/ACPI/SDM values (same status as §2 NTSTATUS codes).

### 3.9 MM types (`mm/`, M3)

| Type | Repr | Size/Align | Contract |
|---|---|---|---|
| `PageFlags` (PTE low bits + NX) | `#[repr(transparent)] u64` | 8/8 | P=0x1 W=0x2 U/S=0x4 HUGE=0x80 NX=1<<63. `kernel_code`=P, `kernel_data`=P\|W\|NX, `user_code`=P\|U, `user_data`=P\|W\|U\|NX. **W^X enforced**: W+exec rejected `STATUS_INVALID_PARAMETER` (no `PAGE_EXECUTE_READWRITE` anywhere) |
| Pool block header | byte layout in arena | 16/16 | tag@0 u32, total_size@4 u32, state@8 (`POOL`/`FREE`), aux@12 (requested size / next-free offset). NT 4-byte tags; paged alloc at IRQL≥2 rejected |
| `Vad` | `#[repr(C)]`-equivalent struct | 32/8* | start@0, end@8 (exclusive), flags@16 (`PageFlags`), tag@24 u32. Page-aligned, canonical, non-overlapping; adjacent same flags+tag coalesce |
| `PoolType` | `#[repr(u32)]` enum | 4/4 | `NonPagedPool=0`, `PagedPool=1` (winnt.h `POOL_TYPE` values) |
| #PF error code | hardware `u64` | — | bit0 present, bit1 write, bit2 user, bit3 reserved, bit4 ifetch (SDM §6.15); CR2 read in `hal::cpu` with `// SAFETY:` |

*`Vad` is an internal Rust struct (not shared with user mode); layout
recorded for allocator accounting consistency, not as an ABI promise.

**W^X audit note (M3):** all mappings created through `mm::Mapper` and
the kernel's higher-half early tables are W^X-clean (text RX / rodata
R+NX / data RW+NX, split by `__kernel_rodata_start`/`__kernel_data_start`
linker symbols). The **identity 1 GiB early window remains RWX
transitionally** (pre-switch code/stack/tables) — an explicit audited
exception, removed when the M6 VMM owns address-space construction.
Canonical-address validation (48-bit sign extension) precedes every
mapper walk and #PF decode.

### 3.10 KE/PS types (`ke/`, `ps/`, `hal::interrupt`, M4)

| Type | Repr | Size/Align | Contract |
|---|---|---|---|
| `KernelContext` | `#[repr(C)]` | 104/8 | rsp@0, rbp@8, rbx@16, rsi@24, rdi@32, r12@40, r13@48, r14@56, r15@64, rip@72, fp_state@80 (`*mut u8`, 512 B FXSAVE area or null), cr3@88 (0 = keep), gs_base@96 (IA32_GS_BASE at switch-out; saved/restored by the switch asm via rdmsr/wrmsr 0xC000_0100). Switch asm offsets 80/88/96 asserted |
| Initial thread stack frame | byte layout | 72 B @ rsp | ascending r15,r14,r13,r12,rdi=arg,rsi,rbx,rbp,rip=entry; rsp 16-aligned via `align_down(top-72,16)` |
| `Teb` (subset) | `#[repr(C)]` | 104/8 (0x68) | ExceptionList@0x00, StackBase@0x08, StackLimit@0x10, Self@0x30, ClientId pid@0x40 tid@0x48, TlsPtr@0x58, PEB@0x60 — true Win64 offsets |
| `Peb` (subset) | `#[repr(C)]` | 40/8 (0x28) | BeingDebugged@0x02, Mutant@0x04, ImageBase@0x10, Ldr@0x18, ProcessParameters@0x20 |
| Scheduler | policy constants | — | 32 priorities (higher wins), per-level FIFO ready queues, `QUANTUM_TICKS=6`; quantum expiry requeues at tail; higher-priority Ready preempts at next tick |
| IRQ vectors | hardware | — | LAPIC timer = 0x20; IOAPIC stub gates 32–47 (interrupt gates, IF cleared); spurious 0xFF never EOI; EOI sent **after** handler+tick-hook dispatch |
| Sync IRQL rules | behavioral | — | `SpinLock` raises to DISPATCH_LEVEL (restores on drop); `FastMutex`/`Event` contended waits at ≥DISPATCH_LEVEL → `STATUS_INVALID_PARAMETER` (never sleep); already-signaled/owned paths legal at any IRQL |

### 3.11 OB/SE types (`ob/`, `se/`, M5)

| Type | Repr | Size/Align | Contract |
|---|---|---|---|
| `ObjectHeader` | `#[repr(C)]` | 16/8 | pointer_count@0 i32, handle_count@4 i32, type_id@8 u32, flags@12 u32 (PERMANENT=0x10). Release below zero rejected |
| `ObjectTypeId` | `#[repr(u32)]` | 4/4 | Directory=1, Device=2, Event=3, Process=4, Token=5 |
| Handle value | encoding | 4 | user handle = (index+1) << 2; low bits 0; decode validates → `STATUS_INVALID_HANDLE` |
| `Sid` wire | bytes | 8+4n (n≤15) | Revision@0 (=1), SubAuthorityCount@1, Authority@2..8 big-endian 48-bit, SubAuthorities u32 LE. S-1-1-0 Everyone, S-1-5-18 SYSTEM, S-1-5-32-544 Admins |
| Access masks | constants | 4 | GENERIC_READ=0x80000000, WRITE=0x40000000, EXECUTE=0x20000000, ALL=0x10000000, DELETE=0x10000, READ_CONTROL=0x20000, WRITE_DAC=0x40000, WRITE_OWNER=0x80000, SYNCHRONIZE=0x100000 |
| DACL evaluation | behavioral | — | No descriptor → `STATUS_ACCESS_DENIED`; null DACL → grant-all (NT semantics, explicit); empty DACL → deny-all; deny ACE match on any desired bit → deny; all desired bits must be allowed (all-or-nothing API) |
| Object path | normalized buffer | ≤256 B | Absolute `\`-rooted, components 1..=64 printable ASCII (M5 subset — see STATE S8); `.`/`..` resolved, duplicate separators collapse |

### 3.12 NT syscall types (`nt/`, `ntdll/`, M6)

| Type | Repr | Size/Align | Contract |
|---|---|---|---|
| `SysRequest` | `#[repr(C)]` | 72/8 | number@0 u64, args@8 `[u64;8]` — materialized by entry stub from regs + user stack |
| `IoStatusBlock` | `#[repr(C)]` | 16/8 | information@0 u64, status@8 i32, reserved@12 u32 (zero) |
| User probe limit | constant | — | `USER_ADDRESS_LIMIT = 0x0000_8000_0000_0000`; canonical user = top bits zero; kernel-half always rejected; failures → `STATUS_ACCESS_VIOLATION` |
| `IA32_STAR` value | MSR | 8 | `(0x08 << 48) \| (0x08 << 32)` (sysret base=kernel code slot 1; `[47:32]` is the **SYSCALL CS** field per SDM §5.8 — boot fix: was 0x20 kernel-data, leaving CS=0x20 after terminate switch-back → timer `iretq` #GP. SYSCALL SS = base+8 = slot 2 user data, never used: entry stub switches RSP first) |
| `IA32_FMASK` value | MSR | 4 | `0x0004_0700` (clear TF/IF/DF/AC on entry) |
| VM protections | constants | — | NOACCESS=0x01 RO=0x02 RW=0x04 EXEC=0x10 EXEC_READ=0x20; EXEC_READWRITE=0x40 and unknown bits rejected (W^X); 0 rejected |
| VM alloc types | constants | — | COMMIT=0x1000 RESERVE=0x2000 DECOMMIT=0x4000 RELEASE=0x8000 |

GDT slot order (M6, `sysretq`-derived): 0 null, 1 kernel code@0x08,
2 user data@0x10, 3 user code@0x18, 4 kernel data@0x20, 5–6 TSS@0x28.

### 3.13 PE32+ loader & ring-3 transition (`ldr/`, `kernel/`, M7)

Reference: `IMAGE_*` structs in `Win11Src-main/NT/public/sdk/inc/winnt.h`
(verified in-tree). All multi-byte fields little-endian.

| Item | Value/offset contract |
|---|---|
| DOS header | MZ@0, `e_lfanew`@0x3C → NT headers |
| NT64 headers | `PE\0\0`, Machine=0x8664, OptionalHeader magic=0x20B, size 240 (16 dirs) |
| Optional64 key offsets | EntryPoint@16, ImageBase@24 (u64), SectionAlignment@32, FileAlignment@36, SizeOfImage@56, SizeOfHeaders@60, Subsystem@68, DllCharacteristics@70, NumberOfRvaAndSizes@108, DataDirectory@112 |
| Directory indices | EXPORT=0, IMPORT=1, BASERELOC=5, TLS=9 |
| Section header (40 B) | Name@0, VirtualSize@8, VirtualAddress@12, SizeOfRawData@16, PointerToRawData@20, Characteristics@36 |
| Section → flags | EXECUTE→user RX, WRITE→user RW+NX, else user R+NX; EXECUTE+WRITE → `STATUS_INVALID_IMAGE_FORMAT` (no audited RWX exception in image path) |
| Relocations | block: PageRVA@0 u32, Size@4 u32, entries u16 (type<<12\|offset); type ABSOLUTE=0 skip, DIR64=10 apply, others → `STATUS_INVALID_IMAGE_FORMAT` |
| Thunks (imports) | 8-byte entries, ordinal flag `0x8000_0000_0000_0000` |
| TLS directory64 | AddressOfCallBacks@24 u64 VA → u64 array, 0-terminated (parsed; execution S10) |
| Ring-3 entry | `iretq` frame: SS=0x13 (user data\|3), RSP=stack top (16-aligned), RFLAGS=0x202, CS=0x1B (user code\|3), RIP=entry; FS base=TEB VA (wrmsr), GS=0 via `swapgs`; process CR3 = new PML4 with kernel half (entries 256–511) shared |
| Hello test image | `ldr::synthetic`: base 0x140000000, entry RVA 0x1000 (.text RX), message RVA 0x2000 (.rdata R), `NtWriteFile` then `NtTerminateProcess(-1,7)` |

### 3.14 IO / storage / FAT32 (`io/`, `fs/`, `drivers/`, M8)

| Item | Contract |
|---|---|
| IRP majors | CREATE=0, CLOSE=2, READ=3, WRITE=4, DEVICE_CONTROL=14 (winnt `IRP_MJ_*`) |
| IRP lifecycle | Queued → InProgress → Completed (exactly once); free only when Completed; cancel → `STATUS_CANCELLED`/info 0; driver returning without completing is caught by dispatcher → `STATUS_INVALID_PARAMETER` |
| IO range checks | overflow → `STATUS_INVALID_PARAMETER`; offset ≥ size with len>0 → `STATUS_END_OF_FILE`; `clamp_read` = min(len, avail) with 0 at exact EOF |
| MBR | sig 0x55AA@510, entries@446 (16 B): type@+4, LBA@+8 u32, sectors@+12 u32 |
| GPT | "EFI PART"@LBA1, header CRC (field zeroed) + entries CRC32 both validated; entries ≥128 B; first/last within usable range; membership beyond 64 KiB table rejected (S11) |
| FAT32 BPB (key offsets) | bytes/sector@11 u16, spc@13 u8, reserved@14 u16, nfats@16, root_entries@17 (=0), total16@19, fat16@22 (=0), total32@32, fat32_size@36, root_cluster@44; FAT entries u32 & 0x0FFFFFFF, EOC ≥0x0FFFFFF8; chains bounded by total_clusters (loops → `STATUS_INVALID_IMAGE_FORMAT`) |
| FAT directory | 32 B entries: name@0 (8.3), attr@11 (LFN=0x0F skip, VOLUME=0x08 skip, DIR=0x10), cluster hi@20 u16, cluster lo@26 u16, size@28 u32 |
| CRC32 | IEEE reflected poly 0xEDB88320, init/xorout 0xFFFFFFFF (check: `"123456789"` → 0xCBF43926) |
| `\DosDevices` links | `ObjectBody::SymbolicLink` → absolute target, ≤8 hops, loops fail closed |

### 3.15 Configuration Manager (`cm/`, M9)

| Item | Contract |
|---|---|
| `regf` header | sig@0, seq1@4 = seq2@8, root cell@0x24 rel. (from 0x1000), hbin size@0x28, checksum@0x1FC = XOR of dwords @0..0x1FC |
| `hbin` block | sig@0, offset@4, size@8 (multiple of 0x1000); chain must tile the declared hbin size |
| Cell | i32 size (negative=allocated, abs incl. 4B field), 8-aligned offsets rel. to 0x1000 |
| `nk` (80B hdr) | sig@0, flags@2, parent@20, subkey count@24, lf offset@32, value count@40, vk-list@44, sk@48, name_len@76 (bytes), name@80 UTF-16LE |
| `lf`/`lh` | count@2 u16, entries@4 × {cell u32, hash[4]} |
| `vk` | name_len@2, data_len@4 (0x80000000=inline≤4B), data_offset@8/inline@8, type@12, flags@16 (1=ANSI name), name@20 |
| `sk` | prev@4, next@8, active@12, refcount@16, descriptor@20; descriptor: owner/dacl offsets rel. desc start; ACL: size@+2 u16, count@+4 u16; ACE: type@0, size@+2, mask@+4, sid@+8 |
| `OBJECT_ATTRIBUTES` (x64) | 48B: length@0, root@8, object_name@16, attributes@24, sec_desc@32, sec_quality@40 |
| Key info classes | 0=Basic (hdr12+name16), 1=Partial (hdr12+data), 2=Full (hdr20+name16+data); TitleIndex always 0 |

### 3.16 Win32 layer & dynamic loading (`subsystems/`, `ntdll/`, M10)

| Item | Contract |
|---|---|
| NTSTATUS→Win32 (`kernelbase::ntstatus_to_win32`) | SUCCESS=0, INVALID_PARAMETER=87, OBJECT_NAME_NOT_FOUND=2, PATH_NOT_FOUND=3, NAME_COLLISION=183, INVALID_HANDLE=6, ACCESS_DENIED=5, BUFFER_TOO_SMALL=122, END_OF_FILE=38, CANCELLED=995, NO_MEMORY/INSUFFICIENT=8, CONFLICTING_ADDRESSES=487, ACCESS_VIOLATION=998, NOT_IMPLEMENTED/NOT_SUPPORTED/INVALID_SYSTEM_SERVICE=50, INVALID_IMAGE_FORMAT=193, REGISTRY_CORRUPT=1393, unknown failure=317 (never 0) |
| Synthetic system DLLs | `ntdll` preferred base 0x00007FF6_00000000, `kernel32` 0x00007FF6_10000000 (pinned; stubs use absolute imm64 — reloc-free by construction, S13) |
| Loader trampoline | Per call: `mov rax,target; mov rcx,hinst; mov edx,reason; xor r8d,r8d; xor r9d,r9d; call rax` (33 B), final `mov rax,final; jmp rax` (12 B); page mapped RX after phys write |
| ProcessParameters std handles (provisional, S13) | StandardInput@0x20, StandardOutput@0x28, StandardError@0x30 (x64 offsets, verify at first boot) |
| MEM_COMMIT (SSDT 0) | Reserve+commit now maps pages (kernel service + `VmRegionTable::commit_range` ledger); `PAGE_NOACCESS` commit → `STATUS_NOT_IMPLEMENTED` (no x86 PROT_NONE equivalent) |

### 3.17 Input / display / windowing (`win32k/`, `drivers/ps2`, M11)

| Item | Contract |
|---|---|
| `FramebufferInfo` | base≠0, bpp=32, pitch ≥ width×4 and %4=0, pitch×height checked (overflow → `STATUS_INVALID_PARAMETER`); pixel word 0x00RRGGBB (BGRX byte order); `pixel_format` = BootInfo `PixelFormat` raw u32 (0=Rgb, 1=Bgr default, 2=BitMask, 3=BltOnly, 4=Unknown); `stride = pitch_bytes` must never be assumed == width×4 |
| `Msg` | `#[repr(C)]` 32B: hwnd@0 u32, message@4 u32, wparam@8 u64, lparam@16 u64, time@24 u32 |
| WM codes | DESTROY=2, PAINT=0xF, QUIT=0x12, KEYDOWN=0x100, CHAR=0x102, USER=0x400 |
| PS/2 keyboard | Scancode set 2; make/break (0xF0), extended (0xE0); shift L/R + caps folding in decoder; port I/O 0x60/0x64 status-poll bounded (16 B/IRQ) |
| PS/2 mouse | 3-byte packets, bit3 sync, sign-extended 9-bit deltas, Y inverted for screen space; IRQ12 cursor/buttons statics (M13.2) |
| IRQ routing | Keyboard IRQ1 → IOAPIC pin 1 → vector 0x21; mouse IRQ12 → pin 12 → vector 0x2C (handlers registered before unmask; EOI after dispatch per M4) |
| Kernel FB window | GOP mapped at VA `0xFFFF_9000_0000_0000` (kernel_data RW+NX pages via `mm::Mapper`) |
| Window bounds | w/h ∈ 1..=16384, |x|,|y| ≤ 32768 (else `STATUS_INVALID_PARAMETER`); clip rects intersect in i64 |
| `WindowFrame` + `draw_window_frame` (M13.1) | `#[repr(C)]`-equivalent struct {x,y,w,h i32; border,title_bar,client,title_fg u32}; `WINDOW_TITLE_H=18`; degenerate (w<16 or h<26) writes 0; layered fills (client→title→border→title glyphs 5×7 @+6,+5 advance 6, clipped at inner edge) all via clipped `fill_rect`/`put_pixel`; boot-verified 360×220 @48,48 on 1280×800 GOP |
| IRQ-context switch (S7) | `ke::context_switch_from_irq(old,new)`: same asm core/FPU/CR3 contract as cooperative, but resume never `sti`s (IF stays 0 through handler `iretq`); tick-hook preemption demo boot-verified (worker switches in from IRQ, straight back, EOI after return) |
| `hal::cpu::set_tss_stacks` + `delivery_stack_value` (S16, closed) | Writes TSS rsp[0..3]+IST[1..7]; per-process before ring-3 launch. QEMU TCG loads the delivery stack with 32-bit halves swapped (measured: stored 0xFFFF800000001701 → loaded 0x00001701_FFFF8000) — `delivery_stack_value` pre-swaps only when CPUID 0x40000000 vendor starts `TCG` (QEMU TCG); real hardware direct. Launch mask retired (12/12+ clean unmasked boots) |
| APIC MMIO direct-map (S16) | `hal::apic::set_direct_map_base(0xFFFFA00000000000)` once after CR3 switch; `lapic_read/write` + `ioapic_read/write` translate phys→direct-map VA (identity fallback when unset). Required: process CR3s lack the identity window (EOI at identity 0xFEE000B0 #PF'd) |
| `win32k::composite` (M13.2) | `composite(sink, wm, &dyn Fn(&Window)->WindowColors) -> (pixels, drawn)`; iterates Visible windows in slot/creation order (bottom→top, same order as `hit_test` — later wins overlap); hidden/destroyed skipped; degenerate/fully-clipped draw 0 and don't count. Boot-verified: 2 windows, 154755 px, focused window purple title |
| `DamageSet` + `composite_damage` (M13.3) | ≤8 `ClipRect`s, FB-clipped on add, overlapping/touching merged to bounding union (repeat-until-stable), overflow collapses to one bounding rect (bounded count, coverage preserved); `composite_damage` paints only damage intersections per window in z-order. Boot: repaint 120827 px < full 154755 |
| `Shell` pointer/drag contract (M13.3) | Cursor saturating i64 accum → clamp [0,fb); press edge → `hit_test` → `show_window(true)` focus + grab offset; drag → `move_window` with pos clamped x∈[32-w, fb_w-32], y∈[0, fb_h-8]; release ends drag; destroyed-mid-drag drops drag. Returns damaged `ClipRect` per step (empty = none) |
| `Shell::sync_cursor` + cursor damage (M13.4) | Absolute IRQ-statics position → clamp → delta vs shell cursor → pointer rules (idempotent at rest); `cursor_damage(old,new)` = union of 12×12 footprints (empty if unmoved); `draw_cursor` white L (2×11 + 9×2, sink-clipped); `on_key` ESC(0x1B)→quit=true. Kernel loop: ≤200 iters, ≤16 keys/iter, repaint+cursor only on damage, all mutation in thread context (handlers lock-free producers) |
| Blocking console read (M13.4) | Kernel serial-device `read_file`: bounded first-byte PIO poll (5,000,000 spins, syscall context, no locks/IRQL raise needed — FMASK has IF clear), then drain available. Timeout (0 bytes) → `STATUS_SUCCESS` + 0 bytes + IOSB.Information=0 + *Length=0 — callers treat as EOF (nt host test locks this). Invalid handle/bad pointer still fail via probe/handle resolution before any poll |
| `LineEditor` (M13.5) | 64-byte fixed buffer, append-only; BS/DEL pop (empty = no-op), CR/LF → `Ready` (empty line allowed), ETX → `Aborted`+clear, other controls ignored, overflow bytes dropped (line intact). Host-tested incl. 200-byte flood → capped at 64 |
| Dedicated shell thread (M13.5, S7-integrated) | `ps::Thread` on own 16 KiB stack (pinned FXSAVE, launched from init_m11 FB path); FB sink reconstructed in-thread over the outliving GOP slice; scheduler-registered (id 7, prio 8; main blocked during phase), tick-preempted by hog (id 9, prio 12, bounded tick-target spin); stop on ESC/hog-finished/cap → scheduler-consistent hand-off to main. IRQ handlers remain lock-free producers (atomics + ring) |
| Synthetic kernel32 exports (M13.3) | 44 exports sorted (2026-12-15 Batch-A; legacy 12 keep their RVAs: CloseHandle@0x10C0, CreateFileW@0x1100, ExitProcess@0x10E0, GetCurrentProcess@0x11B0, GetCurrentProcessId@0x11C0, GetCurrentThreadId@0x11D0, GetLastError@0x11E0, GetStdHandle@0x1010, GetTickCount@0x11A0, ReadFile@0x1120, SetLastError@0x11F0, WriteFile@0x1040): file trio CreateFileA@0x1450/GetFileSize@0x14A0/SetFilePointer@0x14E0 (SSDT 10–12), DeleteFileA@0x1560 (SSDT 15), GetDiskFreeSpaceA@0x1590 (SSDT 16); memory VirtualAlloc@0x1280/VirtualFree@0x12C0/LocalAlloc@0x1300/GlobalAlloc@0x1380/LocalFree@0x1390/GlobalFree@0x13D0/HeapAlloc@0x13E0/HeapFree@0x1410/GetProcessHeap@0x1430/HeapCreate@0x1440 (SSDT 0/3); module GetModuleHandleA@0x1200/GetProcAddress@0x1240 (SSDT 13)/LoadLibraryA@0x1770 (kernel32/ntdll name match only)/FreeLibrary@0x17F0; misc GetCommandLineA@0x1800/GetStartupInfoA@0x1820/GetEnvironmentStringsA@0x1850/FreeEnvironmentStringsA@0x1860/QueryPerformanceCounter@0x1870+Frequency@0x18A0 (SSDT 14)/GetDriveTypeA@0x1610/GetCurrentDirectoryA@0x1620/SetCurrentDirectoryA@0x1640/CreateDirectoryA@0x1650 (honest FALSE)/lstrcpyA@0x1660/MultiByteToWideChar@0x16A0 (CP_ACP only)/GetVersionExA@0x1720 (6.2.9200 compat claim). Export layout funcs@0x2040/names@0x2070/ordinals@0x20A0/strings@0x20C0. The 32-bit synthetic kernel32 (`ldr::synthetic32::build_kernel32_32_image`, base 0x10000000) mirrors this surface as stdcall int-0x2E thunks (76 exports incl. `GetEnvironmentStrings` alias, Tls* over .data arrays, spinlock critical sections, honest-fail semaphore/thread/find stubs). ReadFile stub: SSDT 8, len in/out cell is a **stack local** [rsp+24] inside a 64B frame (arg area [rsp+32..64) must lie within the frame — shallower frames overwrite the return address; IOSB scratch page is ring-3 RO) |
| Synthetic user32 exports (USER32 milestone, 2026-12-15) | 64-bit (`ldr::synthetic::build_user32_image`, base 0x7FF620000000) + 32-bit thunk (`ldr::synthetic32::build_user32_32_image`, base 0x20000000), each **39 exports** sorted, export dir funcs@0x2028/names@0x20C4/ordinals@0x2160/strings@0x21AE, dll-name string "user32.dll"@0x2580. Shared RVA layout (64-bit): AdjustWindowRect@0x1010, AdjustWindowRectEx@0x1040, ClientToScreen@0x1050, ClipCursor@0x1090, CreateWindowExA@0x10A0, DefWindowProcA@0x11E0, DestroyWindow@0x11F0, DispatchMessageA@0x1250, GetClientRect@0x12A0, GetKeyState@0x1310, GetKeyboardLayout@0x1320, GetMenu@0x1330, GetMessageA@0x1340, GetWindowLongA@0x1380, GetWindowPlacement@0x13B0, GetWindowRect@0x1430, IsIconic@0x1450, LoadCursorA@0x1460, MapVirtualKeyA@0x1470, MessageBoxA@0x1500, MessageBoxW@0x1510, PeekMessageA@0x1520, PostMessageA@0x1560, PostQuitMessage@0x1580, RegisterClassA@0x15A0, ReleaseCapture@0x1620, SendMessageA@0x1630, SetCapture@0x1680, SetCursor@0x1690, SetCursorPos@0x16A0, SetFocus@0x16C0, SetWindowLongA@0x16D0, SetWindowPos@0x1700, ShowCursor@0x17B0, ShowWindow@0x17C0, SystemParametersInfoA@0x17F0, TranslateMessage@0x1820, UpdateWindow@0x1850, WaitMessage@0x1870. **Stub-side tables** (`.data`, absolute VAs baked into stubs — bases pinned): class table 16×40B @RVA 0x3000 (wndproc@+0, name[32]@+8; RegisterClassA copies WNDCLASSA `lpfnWndProc`@+8/`lpszClassName`@+64 (64-bit) / @+4/+36 (32-bit); atom = slot+1), window map @RVA 0x3280 (64 slots; 64-bit {hwnd@+0 u64, proc@+8}, 32-bit {hwnd@+0, proc@+4}), VK→scancode table (26B) @RVA 0x3680 for MapVirtualKeyA type 0. Window/message sugar implemented **in stub asm** over those tables (RegisterClassA/CreateWindowExA/DestroyWindow-map-clear/DispatchMessageA/SendMessageA/DefWindowProcA); all kernel marshals target **SSDT 18–29** (§1). GetMessageA/WaitMessage are stub-side poll loops over NtPeekMessage (pause-spin). **MSG packing contract** (SSDT 24): 64-bit 48B {hwnd@0 u64, msg@8 u32, wParam@16, lParam@24, time@32=0, pt@40/44=0}; 32-bit 28B {hwnd@0, msg@4, wParam@8, lParam@12, time@16=0, pt@20/24=0} (is64 arg = 0/1). **8-byte out-slot wart**: kernel SSDT 18 (out_hwnd), 20 (prev-visible), 28/29 (LONG) write `u64` out-params regardless of caller bitness — 32-bit thunks must allocate 8-byte slots (a 4-byte slot overlaps the next local; boot-verified bug). GUI test exe (`build_win32_gui_test_image`, base 0x400000) boot-proves the 32-bit surface end-to-end (`WIN32-GUI-OK`). GTA III scoreboard now **103/172** (all user32 37/37 by name) |
| Synthetic stub DLLs (2026-12-15) | 32-bit PE32 thunks (`ldr::synthetic32`), each with DllMain@0x1000 + shared COM1 name logger (@0x1010, stdcall ret 4, THRE-polled `out dx,al` to port 0x3F8) called by every export (push name-VA; call log) before an honest return. Bases/exports: `mss32.dll` @0x30000000 (56 `_AIL_*@N` exports, exact stdcall-decorated names incl. `@N`, all log+`xor eax,eax` ret N; `_AIL_startup@0` returns 0 = no-audio path), `advapi32.dll` @0x31000000 (RegCloseKey→0 ret 4; RegOpenKeyExA→2 ret 20; RegQueryValueExA→2 ret 24; ERROR_FILE_NOT_FOUND — no Reg* SSDT services yet), `ole32.dll` @0x32000000 (CoInitialize→S_OK ret 4; CoUninitialize void ret 0; CoCreateInstance→E_NOTIMPL 0x80004001 with *ppvOut=null, ret 20), `winmm.dll` @0x33000000 (timeGetTime→live NtQueryTickCount (SSDT 9 via int 0x2E) low dword, ret 0; timeBeginPeriod/timeEndPeriod→0; timeGetDevCaps→1 MMSYSERR_ERROR ret 12), `ddraw.dll` @0x34000000 (DirectDrawCreateEx→E_NOTIMPL+null out arg2, ret 16), `dinput8.dll` @0x35000000 (DirectInput8Create→E_NOTIMPL+null out arg4, ret 20), `d3d8.dll` @0x36000000 (Direct3DCreate8→E_NOTIMPL+null out arg2, ret 8). Export-dir layout per-DLL funcs@0x2028, names/ordinals/strings computed from count (mss32: names@0x2108, ordinals@0x21E8, strings@0x2258, dllname@0x2864; .rdata 0x900). GTA III scoreboard = **172/172** (reference: `target/GTA3_AUDIT.md`, imports enumerated from gta3.exe) |
| SA stub DLLs + `.xstub` extension (2026-12-22) | `ldr::synthetic32` gains a `.xstub` section mechanism (old export tables rebuilt alphabetically in a new appended section, header patched in place): `kernel32.dll` 79→153 exports (74 added, incl. keystone-verified custom bodies: GetSystemInfo, GetModuleFileNameA/W, GetSystemDirectoryA, GetStartupInfoW, GetSystemTimeAsFileTime, GetConsoleMode, GetCurrentDirectoryW, lstrlenA/lstrcatA/lstrcmpiA, Interlocked*, Lock/Load/SizeofResource by identity, GetModuleHandleW, Decode/EncodePointer by identity, InitializeCriticalSectionAndSpinCount), `user32.dll` 39→48 (wsprintfA cdecl `xor eax;ret` + 8 honest-fail), `advapi32.dll` 3→6 (RegCreateKeyExA→2 ret 32, RegOpenKeyA→2 ret 20, RegSetValueExA→2 ret 24). Seven new byte-literal DLLs (DllMain@0x1000 + logger@0x1010, `.text` RX + `.rdata` R): `d3d9.dll` @0x37000000 (`Direct3DCreate9` → fake object RVA 0x3000, ret 4; placeholder pending QI/device bring-up), `dsound.dll` @0x38000000 (ordinal #11 DirectSoundCreate8), `xinput1_3.dll` @0x3B000000 (#2 XInputGetState → -1, ret 8), `eax.dll` @0x3C000000 (#6 EAXDirectSoundCreate8), `gdi32.dll` @0x3D000000 (DeleteObject → 1, ret 4), `vorbisfile.dll` @0x3E000000 (7 `ov_*` named stubs), `ws2_32.dll` @0x3A000000 (10 ordinal exports base 3: closesocket/connect/inet_addr/recv/send/socket→failure values, htons byte-swap real, WSAStartup fills wVersion 2.2 + 0, WSAGetLastError/WSACleanup→0). Ordinal resolution: `ldr::pe::find_export_ordinal` (AddressOfFunctions[ord-Base], forwarder→NOT_SUPPORTED). Kernel `TEST_PE` scratch 8192→0x4000 to fit the extended kernel32_32 image. GTA: San Andreas scoreboard = **221/221** (reference: `target/GTASA_AUDIT.md` via `tools/pe_audit.py`) |
| Compat threads + display paths + D3D8/DInput8 shims (2026-12-16) | **Threads**: cooperative compat-mode threads (SSDT 30–38, §1): slots 0..3, per-thread TEB32 + 64 KiB user stack mapped in the process CR3, kernel stacks in COMPAT_KSTACKS statics; entry via `COMPAT_THREAD_STUB_BASE` 0x61000000 trampoline stub (EDI=&{proc,param} record at TEB+0x100; proc return -> NtExitCompatThread). Switches happen only at wait/yield/resume/exit syscalls; FS base MSR + TSS delivery stacks retargeted per switch (`compat_switch_to`). Kernel32_32 stubs rewired to SSDT 30–33/37/38 (relocated into extended .text tail RVAs 0x1B70–0x1C50; old slots NOPed, funcs[] repointed); EnterCriticalSection spins with SSDT37 yield. **Display paths**: `ObjectBody::File` carries a 96-byte normalized display path; kernel cwd static (SSDT 35/36); fs generic `create_file`/`delete_file`/`stamp_file_datetime` for any directory; `collect_entries` skips `.`/`..`. Desktop sidebar loads `\DESKTOP`. **Staging**: `tools/make_blk.py` mirrors the full game tree under `DESKTOP\GTA3` (8.3-filtered), priority-pruned to a 256 MiB SPC=8 volume (OVMF crashes on SPC=1 ≥128 MiB and on volumes >256 MiB here — bisected). **D3D8**: `Direct3DCreate8` returns fake IDirect3D8 singleton (vtable .data, real IUnknown refcounts, IID_IUnknown QI; CreateDevice slot 10 returns S_OK + fake IDirect3DDevice8; Present/BeginScene/EndScene/Clear/TestCooperativeLevel/GetDeviceCaps/GetAvailableTextureMem/GetDirect3D/GetAdapterCount functional; other device methods E_NOTIMPL argbyte-class stubs — slot argbytes best-effort per d3d8.h, documented risk). **DInput8**: analogous fake IDirectInput8/Device (CreateDevice S_OK, Acquire/Unacquire S_OK, rest E_NOTIMPL). GTA3 progress: DllMains run, CRT init completes, cdvd worker thread runs + waits correctly; blocked at CRT aligned-alloc returning NULL (GTA3 heap arena logic) -> delete(NULL) fault at 0x527004, cleanly aborted. GetThreadPriority ret8->ret4 stub fix (stack imbalance) |
| GTA3 compat launch contract + alloc completion (2026-12-15) | **Launch**: `run_gta3_compat` (kernel) reads `C:\GTA3.EXE` via FAT services, maps kernel32_32/user32_32/mss32/advapi32/ole32/winmm/ddraw/dinput8/d3d8 at pinned bases + loader stub @0x60000000 + GTA3 @0x400000 (TLS callbacks parsed, count logged — GTA3's is 0), resolves imports, enters the stub in compat mode: stub calls each synthetic DllMain(base+0x1000)(hinst, 1, NULL) then tail-jumps GTA3 entry 0x5C1E70. Boot auto-launch gated on `C:\GTA3GO.TXT`; desktop click forces. **Budget watchdog**: `nt::entry::set_compat_budget(n)` — each wow64 int 0x2E decrements; at 0 the gate synthesizes NtTerminateProcess(-1, 0xDEADB0) through the shared dispatch (terminate switch-back). **Fault hook**: `hal::cpu::set_user_fault_hook` — ring-3 #PF during a budgeted launch calls the hook (kernel `compat_fault_abort`: context_switch_from_irq to MAIN_CONTEXT) instead of BugCheck; HAL also dumps the user stack on user faults. **Alloc completion**: `NtAllocateVirtualMemory` MEM_RESERVE|MEM_COMMIT lands committed and the kernel maps zeroed pages in the active CR3 (frames tracked in ALLOC_FRAME_TRACK[32], reclaimed on MEM_RELEASE which requires size=0 + reservation base); bare MEM_COMMIT succeeds iff it names an existing reservation base within its size. Alloc/free handlers read/write base+size as **u32 pairs** (wow64 stack slots are only 4-byte aligned; u64 probe reads rejected them). **kernel32_32 stub corrections**: alloc/free family rewritten (push-pair 8B base/size slots; WoW64 regs ebx=-1, ecx=&base, edx=0, esi=&size, edi=type, ebp=protect); 11 plain-ret stubs fixed to stdcall `ret N` (CloseHandle/DeleteFileA/QPC/QPF slot-fitted bool tails; tiny mov+ret stubs); `GetCurrentDirectoryA` arg order is (size, buffer); `DuplicateHandle` = same-process identity duplicate (writes source handle to out, TRUE); bring-up sync fakes: `CreateSemaphoreA`/`CreateThread` → handle 0x4400, `WaitForSingleObject[Ex]` → WAIT_OBJECT_0, `ReleaseSemaphore` → TRUE (real threads/semaphores are the next milestone). **Staging**: `tools/make_blk.py` stages GTA3.EXE+GTA3.IMG+GTA3.DIR+GTA3.INI+KEYS.DAT at the C: root (kernel file service is basename-flat) on a 256 MiB SPC=8 volume — OVMF's FAT driver crashes booting SPC=1 volumes ≥128 MiB on this QEMU/OVMF (verified by bisection); SPC=8 boots cleanly. GTA3 progress: CRT init + cdvd_stream semaphore bypass + `models\gta3.img` open/read succeed; blocked on the cdvd worker thread (stream buffer never filled → null-stream fault at GTA3 0x5AC3BB, cleanly aborted) |
| GTA3 live state-9 gameplay loop milestone (2026-12-21) | **COM/Win32 shims (`ldr/src/synthetic32.rs`, `ldr/src/pe.rs`)**: `dinput8_32` (`IDirectInput8A` 11 stdcall slots, `CreateDevice` slot 3 `+0x0c` `ret 16`; `IDirectInputDevice8A` 32 slots); `d3d8_32` expanded `0x1000→0x1400` B (`SizeOfImage=0x504000`, `.bss` `0x500000` @`0x36004000`: VB 512 KiB, IB 512 KiB, tex/surf scratch 4 MiB; `IDirect3D8` 16 slots, `IDirect3DDevice8` 97 DX8.0 slots, `obj3` surface @`dd+0x230`, `obj4` VB @`dd+0x280`, `obj5` IB @`dd+0x288`, `obj6` `IDirect3DTexture8` 19 slots @`dd+0x310`, `obj7` tex/image surface 11 slots @`dd+0x360`, `tex_w/h/fmt/levels` @`dd+0x390..0x3a0`, `CreateTexture @0x1600`, `CreateCubeTexture @0x1650`, `CreateImageSurface @0x16a0`, `LockRect_Tex @0x1800`, `LockRect_TexSurf @0x1850`, `LockRect_BackBuf @0x18a0` with format-aware pitch); `user32_32!AdjustWindowRect @0x1010` and `AdjustWindowRectEx @0x1040` read `dwStyle` at `[esp+0x08]`, `GetClientRect @0x1260` returns full window rect; `kernel32_32!ReadFile @0x1ce0` (149B stdcall 20) seeks via `NtSetFilePointer` (SSDT 12) when `lpOverlapped != NULL` and writes `Internal=0`/`InternalHigh=nread` (slot `@0x1820` left unused). **FPU (`ps/src/thread.rs`)**: `FpuArea::default_nt()` initializes FXSAVE `FCW=0x027F`, `MXCSR=0x1F80` (Intel SDM Vol. 1 Table 10-2; prevents `#MF` on first `fwait`). **FAT32 (`fs/src/fat32.rs`, `fs/src/lib.rs`)**: `FileHint` + `read_file_at_hint` (1-sector FAT cache, early exit, multi-sector reads), cached FAT scans in `walk_chain`/`create_root_file`/`write_file_at`/`disk_free_space`/`refresh_fsinfo_free` (unused `fat_entry` removed). **VM/Syscall/Kernel (`nt/src/vm.rs`, `nt/src/ssdt.rs`, `kernel/src/main.rs`)**: `MAX_REGIONS=1024` with O(1)-stack `first_fit`; `alloc_vm`/`free_vm` switched to per-page `alloc_frame()` + `mapper.unmap()` + `invlpg` (no fixed `ALLOC_FRAME_TRACK` array; uncommitted loader reservations stay FrameLog-managed); `alloc_zeroed_frame` and `load_image_into` now use `phys_to_va`; `handle_read_file` scratch 512→2048 B; `FILE_OFFSETS`/`FILE_HINTS` 16→64 slots; `display_push` strips trailing spaces/dots (Win32 `RtlDosPathNameToNtPathName_U` rule); `_start` `PT_HIGHER` stride bug fixed (`slot * 4096`, was `slot * 4096 * 512` — 800 MiB SPC=8 volume now boots cleanly on `-m 256M`). No SSDT index or NTSTATUS changes |
| GTA III visible rendering — SSDT 41 `NtD3d8Op` + `win32k::d3d8_sw` (2026-12-21) | **Syscall** (SSDT 41, `nt::ssdt::handle_d3d8_op` → kernel `d3d8_sw_dispatch`): `args[0]`=op (0 RESET, 1 CLEAR(flags,color,zbits), 2 PRESENT, 3 CREATE_TEX(w,h,levels,fmt)→handle, 4 UPLOAD_TEX(handle,src), 5 CREATE_VB(size)→handle, 6 UPLOAD_VB(handle,off,ptr,size), 7 CREATE_IB(size,fmt), 8 UPLOAD_IB, 9 SET_STREAM_SOURCE(stream,vb,stride), 10 SET_INDICES(ib,base_vert), 11 SET_FVF(fvf), 12 SET_TEXTURE(stage,handle), 13 SET_TRANSFORM(state,mat64), 14 SET_RENDER_STATE(state,value), 15 SET_VIEWPORT(24B), 16 DRAW_PRIM(ptype,start,prims), 17 DRAW_INDEXED_PRIM(ptype,minverts,numverts,startidx,prims), 18 DRAW_PRIM_UP(ptype,prims,vdata,stride), 19 DRAW_INDEXED_PRIM_UP(ptype,numverts,prims,idata,ifmt,vdata@stack7,stride@stack8), 20 RELEASE_TEX(handle), 21 SET_PALETTE(idx,entries1024), 22 SET_CURRENT_PALETTE(idx)); WoW64 arg regs ebx,ecx,edx,esi,edi,ebp,stack7,stack8 (`nt::entry::wow64_marshal`). Guest stubs in `d3d8_32` @0x1900–0x1fd5 (`ldr/src/synthetic32.rs`); **DrawIndexedPrimitiveUP rewritten 2026-12-21** (was shifted one slot: edx=prim_count/stack=vdata-junk; now edx=num_verts, esi=prim_count, edi=idata, ebp=ifmt, stack7=vdata, stack8=stride) with byte asserts at file offset 0xEB0. **Rasterizer** (`win32k/src/d3d8_sw.rs`, pure integer Q16.16, no FP): 640×480 color+Z16 buffers, incremental attribute interpolation with perspective-correct `u/w,v/w,1/w` (RHW skips divide), alpha test/blend (SRCALPHA/INVSRCALPHA + ONE/ONE + SRCALPHA/ONE + ZERO/SRCCOLOR), texture formats P8/DXT1/DXT3/DXT5/R5G6B5/X1R5G5B5/A1R5G5B5/A4R4G4B4/X8R8G8B8/A8R8G8B8 (refs: `d3d8types.h` FVF/format/blend/render-state enums), capped-mip (≤256²) pools managed by **free-list allocators with LRU eviction** (4096 tex slots, 1024 VB/IB slots; kernel arena 32 MiB tex fallback 16/8 + 4 MiB VB + 2 MiB IB + 4 MiB scratch). Signed-space bbox clamp (negative max must not wrap to huge `usize` — hung first 3D frame), wild-vertex + prim-count (2^18) guards, fast `div255`. `Present` letterboxes 4:3 into GOP (1280×800) via `present_to_gop` |
| Task Manager snapshot contract (2026-12-21) | No new SSDT index. Internal-only: `ke::Scheduler::snapshot(out: &mut [(u32,u8,ThreadState)]) -> usize` (registration/slot order, `id@0, priority@4, state@5` packed rows in caller buffer); kernel `TICKS_BUSY` atomic (ticks with a user thread id>=100 running, counted in `kernel_tick_hook` after scheduler accounting; CPU% = Δbusy/Δ`TICK_COUNT`); `win32k::taskmgr` consumes plain snapshot structs (`TmThreadInfo {id u32, priority u8, state}`, `TmWindowInfo {hwnd u32, title[24], visible}`) — End Task resolves in-kernel to `WindowManager::show_window(hwnd,false)` or `Scheduler::terminate(ThreadId)` (user threads only, id>=100 guard) |
| Event Viewer log ring (2026-12-21) | No new SSDT. `hal::serial` retains the last 192 written lines (`LOG_CAP=192`, `LOG_LINE_MAX=96` B prefix-truncated, `\r` dropped, empty lines skipped) fed from the single `write_byte` funnel; each committed line carries monotonic `seq` + tick stamp from the registered tick fn (`set_log_tick_fn`, kernel registers its 100 Hz `TICK_COUNT`). Snapshot API: `log_snapshot(out) -> usize` oldest-first. `win32k::eventviewer::classify` maps line prefixes to Boot/Desktop/GTA/Kernel/Network/Storage (pure logic, host-tested) |
| Device Manager scan contract (2026-12-21) | No new SSDT. Kernel captures the first 4 MCFG entries at boot (`MCFG_ENTRIES: [(base u64, segment u16, start_bus u8, end_bus u8); 4]`); inventory = `hal::pci::enumerate(seg, start, end, read)` with ECAM reads `phys_read_u32(base + PciAddress::ecam_offset(reg))` (PCI FW spec §3 offsets); `PciDevice.class_subclass` = (class<<8 \| subclass). Disable state = kernel-side packed-BDF set (`DEVMGR_DISABLED`, session-scoped; toggling is a recorded inventory flag + serial log, not a bus power-down) |
| Sequential launches (M13.3) | `run_dynamic_image` per process; VM_REGIONS reservations released on return (images+stack/PEB/TEB/params/trampoline) so the next launch can re-reserve preferred bases; frames/page-tables leak v1 |
| PS/2 mouse IRQ12 (M13.2) | Handler vector 0x2C (IOAPIC pin 12), registered before aux enable (0xA8/0x20 cfg|0x02/0x60/0xD4+0xF4, all polls ≤100k bounded); per IRQ ≤4 `poll_byte` reads; cursor atomics clamped to FB dims (4096² pre-FB); EOI after handler via hal dispatch. IOAPIC probe fallback: version-reg sanity at 0xFEC00000 when MADT lists none (OVMF: 24 pins) |

### 3.18 Networking (`net/`, `drivers/virtio_net`, M12)

| Item | Contract |
|---|---|
| Frame cap | `MAX_FRAME = 1536` bytes; builders/parser bounds-check every field before slicing; truncated/corrupt → `STATUS_INVALID_IMAGE_FORMAT` (parse) |
| Checksums | RFC 1071 internet checksum (verify `"123456789"`-class vectors + self-verifying headers); TCP/UDP pseudo-header incl. protocol+length; UDP zero checksum = absent (receive), always computed (send) |
| IPv4 | version 4, IHL ≥ 5, header checksum verified, total_len ≤ buffer; fragmentation (MF/offset) → `STATUS_NOT_SUPPORTED` (no reassembly, S15) |
| ARP | htype/ptype/hlen/plen fixed Ethernet/IPv4; cache learn on any ARP/IPv4 sender; requests for other IPs ignored |
| TCP states | Closed/Listen/SynSent/SynReceived/Established/FinWait1/FinWait2/CloseWait/LastAck/TimeWait(10 ticks); MSS 512, one segment in flight, retransmit oldest unacked after 3 ticks, in-order receive only (out-of-order dropped) |
| AFD errors → WSA | WouldBlock=10035, InvalidHandle=10038, NotConnected=10057, ConnectionReset=10054, AddressInUse=10048, InvalidParameter=10022, NotSupported=10045, AccessDenied=13; `sockaddr_in` = 16 B (family u16 LE=2, port BE, ip, zero[8]) |
| VirtIO-Net | PCI vendor 0x1AF4, devices 0x1000 (legacy) / 0x1041 (transitional); discovery only (S15) |
| VirtIO modern transport (S15 closed) | Vendor caps (id 9, cfg_type 1 common/2 notify/3 isr/4 device); common cfg offsets feature_select@0x00, msix_vector@0x10, num_queues@0x12, device_status@0x14, queue_select@0x16, queue_size@0x18, queue_enable@0x1C (readback-probed), queue_notify_off@0x1E, desc/avail/used lo/hi@0x20/0x28/0x30. Features: require VERSION_1(32), accept MAC(0). Queues: 16-deep, single-outstanding TX (desc0 reuse), RX pre-posted 16×2048B; all ring writes volatile + mfence (memory clobber) before volatile idx/notify — plain stores sink below volatile writes (boot-proven) and used loads must be volatile (compiler hoists plain loads out of reap spins). Notify: `notify_base + queue_notify_off×4` (QEMU returns index-scaled off 0/1; cap +12 reads 0x1000 = region length, stride is 4 — 0x1000-stride forms boot-disproven). BAR may sit >4GiB → kernel maps 64KiB window via Mapper at 0xFFFF910000000000 |
| VirtIO-Blk requests (S11 closed) | PCI 0x1AF4:0x1001/0x1042; features VERSION_1|FLUSH(9); config capacity u64@device_cfg+0 (sectors). Request chain: desc0 header `{type u32, ioprio u32, sector u64}` 16B flags=NEXT → desc1 data (flags=NEXT|WRITE for IN) → desc2 status 1B flags=WRITE. Types IN=0 OUT=1 FLUSH=4 (flush chain omits data desc — malformed flush wedges queue). Status byte: 0 OK → SUCCESS, 1 IOERR → UNSUCCESSFUL, 2 UNSUPP → NOT_SUPPORTED (poisoned 0xFF pre-post). `fs::BlockDevice`: 512B sectors, ≤16 sectors/request over 8KiB bounce, `validate_sector_range` gate before any DMA. BAR window at 0xFFFF910000100000 |
| DHCP client (`net::dhcp`) | DISCOVER/REQUEST builders (300B BOOTP, broadcast flag, opts 53/50/54/55); `parse_reply` bounds-checked (cookie/op/yiaddr/type); stack accepts any dst while unconfigured (ip==0.0.0.0) for unicast offers; paced resends in kernel (≤5) |
| Block IRP driver (M8.2) | `BlockIrpDriver<D: BlockDevice>`: range-validated (`validate_io_range`), sector-stepped transfers via caller scratch (partial-sector read-modify-write), always exactly-once `complete_irp` (EOF→info=bytes-done, range errors→info=0). Boot: FAT32 mount + HELLO.TXT read + FSInfo-sector IRP read on virtio-blk |
| FAT32 write path (M15, v1.0 final) | `create_root_file` (truncate-replace: old entry marked deleted, clusters leaked v1 per S11b): first-fit cluster alloc, FAT chain entries in both FATs, zero-padded tail sector, root-dir slot search; invalid names (slash/long/empty) rejected `INVALID_PARAMETER` pre-write. Flush chain is header+status only (data desc on FLUSH wedges queue — boot-proven). Stale-completion drain before submit + separate flush spin budget (host fsync latency) |
| File Explorer (post-v1.0) | `win32k::explorer`: bounded snapshot state (`ExplorerState`, ≤32 entries, 48B display path) — selection wrap/Home/End/PgUp/PgDn, type-ahead, Enter=activate, Backspace=parent; layout `path_bar_rect`/`list_rect`/`details_rect`/`row_rect` relative to the window frame + scroll-aware `entry_at`. Key-ring codes: printable ASCII + `\r`/BS/Tab + `KEY_UP..KEY_PGDN` (0x80–0x87, mapped in kernel PS/2 drain from extended VKs). Backed by `Fat32Volume::list_dir` (≤32 entries; root forms `""`/`"/"`/`"\\"`; file-as-dir → `INVALID_PARAMETER`, missing → `OBJECT_NAME_NOT_FOUND`) + `read_file` preview (≤192B sanitized). Kernel renders only on Explorer∩Damage; failures degrade to `(no FAT32 volume)` preview, never panic |
| Desktop compositing overhaul (post-v1.0) | Backbuffered presentation: desktop renders into a dedicated BSS backbuffer (1920×1080×32bpp cap, sliced to validated GOP total) and presents via `win32k::fb::copy_damage_to_framebuffer` (damage-union rect, row-wise copy, clamped, undersized→0). Cursor sprite (16×20 outlined arrow) composites last into the backbuffer over restored scene (old-cursor rect always in damage → no trails). Drag bounds: `Shell::with_drag_bounds` + `clamp_window_pos_in` keep whole windows inside `[0,fb_w)×[0,desktop_bottom)` (taskbar excluded), grab offset preserved. Chrome: gradient title (frame-relative strips), inner pinstripe, focus-tinted border/title (focused blue `0x1F4E9E`), title buttons 16×12 at `TITLE_BUTTON_*` offsets shared by `fb` paint + `window::{close,minimize}_button_rect` hit tests (click hides; Start reopens). Explorer layout adds `HEADER_H`/`STATUS_H` strips + scrollbar; preview via `explorer::wrap_text_into` (sanitize + word wrap, hard-split only >width words). Focus changes damage old+new windows; UI-consumed presses latch to release |
| Layered compositor + apps (post-v1.0 overhaul) | Strict layer order into backbuffer clipped to damage: wallpaper gradient + desktop icons → windows back-to-front (frame+contents per window, Visible∩Damage gated; hidden windows paint nothing) → taskbar (gated) + Start menu → cursor last. Cursor damage footprint padded 1px (`cursor_rect` = sprite+outline bounds) — unpadded outline pixels were the 1px black-trail defect. Input: every-iteration bounded poll drains (kbd 16/mouse 48) + IRQ drains; UI-consumed presses latch to release (`ui_press_active`). Explorer layout v2: `toolbar_rect`/`toolbar_button_rect` (Back/Up/Refresh/New File), `sidebar_rect`/`sidebar_item_rect` (Quick Access/C:/RamDisk), list/details offset accordingly; source switching via `with_explorer_dev` (VirtIO-Blk static dev or RAMDISK_DATA slice). Terminal commands (`term_exec`): help/ls/cat/write/rm over `list_dir`/`read_file`/`create_root_file`/`delete_root_file` (args uppercased for 8.3), ps (scheduler states), mem (FRAME_ALLOCATOR stats), net (DHCP/ARP statics), uptime/clear/echo. Notepad: `win32k::notepad::NotepadState` (1KiB bounded), Save button rect `notepad_save_rect`, FAT32 load/save NOTEPAD.TXT |
| Layered compositor v2 + Win11 theme (post-v1.0 overhaul) | Strict layer order into backbuffer clipped to damage: 3-stop wallpaper + desktop icons → windows back-to-front (frame + contents per window, Visible∩Damage; hidden = nothing) → taskbar (gated; centered group Start+pills, tray DISK/NET/clock facets, pill indicators) → Start menu (floating panel centered on Start, Pinned header, icon-tile rows, USER/POWER footer; hover domain includes power=4) → cursor last. Window elevation shadow (+6/+8, damage grown accordingly; menu shadow rect likewise). Cursor damage footprint padded 1px for outline. Rounded window corners (fb radius const `WINDOW_CORNER_RADIUS`, cut via `window_corner_cut` in all frame fills). Fast fills: `fill_rect_gop` row-chunk writes wired into wallpaper. Present = per-damage-rect blits (no bounding union). Contents gated per line/row by damage union. Explorer v2 layout: `toolbar_*` (Back/Up/Refresh/New File), `sidebar_*` (Quick Access/C:/RamDisk; source via `with_explorer_dev`), `entry_icon` type glyphs. Terminal `term_exec` commands over FAT32/scheduler/allocator/net statics (args uppercased 8.3). PS/2 config-read race guard `PS2_CONFIGURING` (IRQ1 drain suppressed during controller config; release-only deterministic steal). Boot images use the **release** kernel (debug also built/verified) |
| LiberNT adoption (post-v1.0) | Semantics-only cross-checks vs `LiberNT/LiberNT@master` (ReactOS fork; raw/API fetched, GPL headers — no code copied): ntdll exports `Zw*` aliases for every `Nt*` stub (same SSDT numbers/signatures; kernel-side SSDT 5–7 now mirrored in ntdll numbers+stubs); NTSTATUS values corrected (§2) + 9 additions from `sdk/include/psdk/ntstatus.h`; namespace seed `\??`→`\DosDevices`; synthetic hive gains `Machine\SYSTEM\Select`+`ControlSet001`; `drivers::nvme` probe-only CAP decode reconciled to `stornvme/nvme.h` spec layout (ASQ 0x28/ACQ 0x30, TO@31:24, DSTRD@35:32, NSS@47:36) — no MMIO/queues yet; DOS timestamps on `RootEntry`/`ExplorerEntry` (`dos_date`/`dos_time`, `format_dos_datetime`) |
| Win11 overhaul wave 3 (post-v1.0) | New workspace crates `crates/ntgfx` (`PixelSink` u32 `0x00RRGGBB`, `blend_over`, rounded/gradient/blur/shadow), `crates/ntfont` (6×8 stroke glyphs, `GlyphSink`, text metrics), `crates/ntui` (widgets over ntgfx+ntfont); win32k modules `wallpaper` (Bloom themes; bounded BMP subset 24/32bpp BI_RGB with spec row padding, `BmpInfo` incl. `bpp`), `settings`, `calculator` (milliunit fixed-point); `icons::Icon32` coverage masks (255/128 halo); `gdi::fill_glass_panel`/`fill_rounded_rect_clipped`; `monitor::Series`/`sparkline_bars`; `shell::note_title_click` + snap rects; explorer command bar + 5-item sidebar; startmenu `PINNED_APPS` = 6. Kernel-side: 1280×800 wallpaper cache static; early-boot PT pool 16 tables (32 MiB image cap); `WINDOW_TITLE_H` 18→24, `TITLE_BUTTON_Y` 3→6 (win32k frame geometry); LAPIC tick ≈100 Hz basis for seconds + double-click scaling; CMOS RTC (`0x70/0x71`) tray date. Follow-up fix round (same day): hide-damage covers full shadow extent (`window_gone_rect` +6/+8) so closed windows leave no stale strips; `PixelSink::fill_rect_fast` default+`GopSink` override (row-chunk fills, run-batched `draw_text`, corner-span `fill_rect_window`) + wallpaper row-memcpy for drag smoothness — internal-only, no ABI/layout changes. Polish round (same day): floating taskbar bar (690×36, `fb_h-44`, radius 12; maximized reserve 44), Start search field, Explorer proportional columns (Name/Date/Type/Size) + live search-filter state (`feed_search`/`entry_matches_query`), window corner radius 12 (cut<7, AA band <12), Bloom depth post-process (vignette+glow, integer-only). Fluent overhaul (same day): pre-rasterized Segoe/Consolas AA glyph atlas (`crates/ntfont/assets/*.bin`, PIL-generated, zero-alloc `BlendSink` runtime; stroke API retained for ntui), SDF AA rounded rects + feathered drop shadows (`gdi`), blurred Mica backdrop cache (320×200 downscale+box blur at theme load), floating glass-island dock (logo/search-pill/pills + tray islands, 12px radius), frameless neutral chrome + caption hover pills, Explorer titlebar tab pill. Fluent overhaul (same day): pre-rasterized Segoe/Consolas AA glyph atlas (`crates/ntfont/assets/*.bin`, PIL-generated from system TTFs, zero-alloc `BlendSink` runtime; stroke API retained for ntui), SDF AA rounded rects + feathered shadows (`gdi`), blurred Mica backdrop cache (320×200 downscale+box blur at theme load), floating glass-island dock (logo/search-pill/pills + tray islands, 12px radius, dynamic tray width), frameless neutral chrome (36px titlebar, 44px caption buttons) + caption hover pills, Explorer titlebar tab pill. Fluent precision pass (same day): pre-rasterized Segoe/Consolas AA atlas (`crates/ntfont/assets/*.bin`, PIL-generated, zero-alloc `BlendSink` runtime), SDF AA rounded rects + feathered shadows (`gdi`), blurred+tinted Mica caches (320×200, recomputed on theme/transparency change), glass-island dock (logo/search-pill/pills + dynamic tray island), 36px titlebars with 44px caption buttons, corner radius 8 (cut<3, AA band shade−10). No SSDT/NTSTATUS changes |
| Win11 reference match (post-v1.0, subagent wave) | `win32k::theme` palette/geometry consts + `lerp_color`/`shade`; `win32k::icons::Icon16` glyph set (folder/file-text/file-bin/generic/apps/gear/power/wifi/disk/star/search) blitted in desktop tiles, Start tiles, taskbar pills, Explorer rows (by `entry_icon` class D/T/B/F); `win32k::startmenu` search state (query filter over pinned apps, selection wrap, Launch/Close actions, Power never from keys); `win32k::terminal::parse_command` pure parser (kernel executor unchanged); `win32k::monitor` formatters + `MetricsCache::changed_fields` dirty groups; `win32k::explorer` breadcrumb `path_segments`/`size_column_x`/`sidebar_selected_item`; DOS timestamps on `RootEntry`/`ExplorerEntry` (`dos_date`/`dos_time`, `format_dos_datetime`); window maximize state + `raise_to_top` + true z-order iteration in the compositor; Shell drag threshold (3px Manhattan engage latch) |
| High-precision rendering pass (post-v1.0, internal only — no ABI/layout changes) | Cursor: `fb::draw_cursor` SDF polygon arrow (14×24px in a 24×34 damage box, `CURSOR_W`/`CURSOR_H`), feathered outline + offset soft shadow via new `PixelSink::get_pixel` (default `None`; `GopSink` override). Window/panel corners: circular arc coverage256 (radius 8 in `fb`, arbitrary radius in `gdi::fill_rounded_rect_clipped`), 1px AA band with coverage-proportional shade — replaces the triangular cut + flat band. `ntfont::BlendSink::bounds()` default method `(i32::MAX, i32::MAX)` enables glyph-rect clipping in `draw_text_aa` (kernel `AaSink` implements it; default sinks keep per-pixel `in_bounds`). Kernel `draw_icon32_bg` bilinear coverage sampling; `fill_mica_client` row-run pattern fills. No SSDT/NTSTATUS/struct changes |
| RustyFiles 1:1 Obsidian Glass GUI (2026-12-15, live-QEMU VERIFIED, internal binary asset & compositor contracts — no SSDT/NTSTATUS/ABI changes) | **Font atlas (`crates/ntfont/gen_atlas.py`, `assets/*.bin`)**: 13 pre-baked AA glyph atlases (`118 KB` total, zero-alloc): Segoe UI Regular (`12/13/14/16/20/24`), true Windows 11 Semibold `seguisb.ttf` (`12/13/14/16/20`), Consolas Mono (`13/14`). **8×-supersampled icon atlases (`win32k/gen_icons.py`, `rf_icons.rs`, `win32k/assets/*.bin`, `67,200 B` total, compile-time size-tested)**: `rf_mono16.bin` = 56 × 16×16 8-bit alpha (`14,336 B`), `rf_color20.bin` = 10 × 20×20×4 RGBA8888 (`16,000 B`), `rf_apps32.bin` = 9 × 32×32×4 RGBA8888 (`36,864 B`). **Glass compositor (`win32k::rf_theme`, `rf_gfx`)**: neutral obsidian palette (`#0C0C0D`/`#080809`/`#101012`/`#141416`, accents `#B88CFF`/`#FF6B1A`), direct `PixelSink` read-modify-write alpha blending, Q8 SDF rounded fills & 1px specular borders, bilinear 3-pass Gaussian backdrop (`rf_wallpaper::blur_wallpaper_3pass` 320×200), Q12 interpolated 2-ribbon Obsidian Silk wallpaper + 12 aspect-correct gallery artworks. **Shell & Explorer (`win32k::rf_explorer`, `rf_shell`, `kernel/src/main.rs`)**: shared hit-test + render geometry for 40px tabbar, 46px nav+Omnibar, transparent sidebar (`Home/Pinned/Drives/Tags/Recycle Bin/Settings` flush with 34px status bar), Lucide command bar, 4-col List View, 4×3 Thumbnail Grid + letterboxed Details Pane (`RfExplorerUi`), Settings + vivid-orange dark-knob switch + Toast, flush Dock/Tray (`DOCK_H=46`, `TRAY_H=44`), Start Menu, Spotlight Quick Search, Control Center (`RfControlCenterState`). Reference tokens audited against `rustyfiles-main/crates/rf-app/src/{theme.rs,liquid.rs,dock/look.rs}`. Zero SSDT/NTSTATUS/ABI struct changes |
| WoW64 compat spike (2026-12-15, boot-verified execution) + PE32 loader support + GTA III audit | **Compat execution proven live**: GDT slot 7 user compat-code descriptor (`SELECTOR_USER_COMPAT_CODE`=0x38, flags G|D|L=0), user-data slot 2 now D=1 (`FLAGS_DATA_32`, ignored in 64-bit mode); synthetic PE32 spike (`ldr::synthetic32`) enters via iretq compat CS with IOPL=3, writes COM1 markers from ring 3, calls real `NtWriteFile` through `int 0x2E`, terminates cleanly (switch-back). Int-0x2E gate (`nt::entry::wow64_int2e_entry`, DPL3): CPU pushes 5 zero-extended qwords `[EIP,CS,EFLAGS,ESP,SS]` (= iretq frame, measured on TCG); convention EAX=num, EBX/ECX/EDX/ESI/EDI/EBP=args1-6, stack args7-8 probe-copied; `wow64_marshal` (host-tested) sign-extends only TerminateProcess arg1. SSDT 9 `NtQueryTickCount` added (see §1). Synthetic kernel32 expanded 6→44 exports (64-bit) and a **32-bit thunk DLL** (`build_kernel32_32_image`, 76 exports, stdcall over int 0x2E) with a boot-proven 32-bit test exe; SSDT 10–17 file/memory/module/time services. GTA III import scoreboard = **172/172 resolved — every import by name** (host test, either DLL; USER32 milestone + stub-DLL milestone added synthetic user32/mss32/advapi32/ole32/winmm/ddraw/dinput8/d3d8). Remaining blockers: real compat threads (cdvd worker thread is the immediate wall; fake sync handles today), D3D8/DDRAW/DInput8 device implementation. PE32 DllMain sequencing + TLS parsing are done (loader stub + tls_callbacks_ex); alloc commit semantics completed (see row below) |
| PE32 (i386) loader support + GTA III audit (2026-12-15; parse/plan/resolve only — no execution) | `ldr::pe` generalized: `PeInfo.is_64`/`machine` (AMD64↔PE32+ 0x20B, I386 0x14C↔PE32 0x10B enforced pairings; PE32 ImageBase u32@28, NumDirs@92, Dir@96), HIGHLOW (type 3) relocations alongside DIR64, `resolve_imports_ex(is_64)` (4-byte thunks, ordinal flag 0x80000000, >u32::MAX resolver addr → `STATUS_NOT_SUPPORTED`, 512-descriptor cap), `tls_callbacks_ex(is_64)` (PE32 AddressOfCallBacks u32@12). Verified against real `gta3.exe` (PE32 i386, 13 sections, 172 imports/10 DLLs, 69,344 HIGHLOW + 13 out-of-image tail fixups documented in `target/GTA3_AUDIT.md`). Kernel gate: `load_image_into` rejects `!is_64` with `STATUS_NOT_SUPPORTED` + serial log (no WoW64 in this kernel); exe resolver logs `LDR: unresolved import dll!name/#ord` on every miss. Blockers: WoW64 execution layer, 113 non-DirectX Win32 imports (vs 6 synthetic kernel32 exports), Direct3D8/DDRAW/DInput8 COM, Miles mss32, Win32 threads. No SSDT/NTSTATUS/struct changes |
| Ring-3 preemption + watcher (M13.6) | User thread scheduler-registered (101@16) ⇄ watcher (11@17) via tick Preempt (delivery on TSS.RSP0 user kernel stack; EOI before switch). Watcher: `ke::Event` wait → scheduler.block + hand-back; tick hook signals+wakes at threshold. Invariants: (a) scheduler-update+switch pairs under `cli` (tick between them preempts off wrong stack — boot-proven wedge); (b) first-entry threads `sti` at entry (prepared-frame ret skips wrapper epilogue); (c) finished threads re-park Blocked, never `halt_forever` (prio-17 halt-spin starves user by quantum self-renewal); (d) blocking syscall polls re-enable interrupts in bounded windows (FMASK-masked forever starves tick); (e) phase resync (terminate+wake+mark main) under `cli` immediately after terminate switch-back |
| Multi-thread ring-3 + teardown (M14) | Two ring-3 threads (101/102) share one CR3 (own kernel stacks, user stacks, TEBs; same PEB/handles); tick rotates by quantum; `arm_user_resume(id)` sets TSS.RSP0 (delivery_stack_value) + terminate-resume=next live user peer or main — recomputed in the terminate service (scheduler slot freed there; stale resume→self-switch wedge boot-proven+fixed). Watcher wait via `WaitQueue` enqueue-under-cli before block; tick dequeues (`signal_one`)+wakes (no lost wakeups). Teardown: VM regions freed, std handle closed, all logged frames freed (`FrameLog` ranges recorded at alloc incl. PT pages; overflow reported) |
| Scheduler preemption (S7) | `mark_running`/`switch_to` keep scheduler.current synced across cooperative switches; tick Preempt switches from IRQ context **after EOI** (`hal::cpu::send_eoi` before `context_switch_from_irq`) — without it the vector stays in-service and blocks re-delivery (deadlock). Priority: higher Ready preempts next tick; quantum 6 ticks rotates equal levels; hog (prio12) monopolizes bounded by tick-target (starvation-aware) |

| Slint shell (Phase 3, internal only — no NT ABI surface) | `shell_ui` (Slint 1.19.1, `#![no_std]`): `MinimalSoftwareWindow` + `RepaintBufferType::ReusedBuffer`; kernel owns the PS/2->`WindowEvent` translation (pointer move/down/up edges, key-ring chars as `KeyPressed`/`KeyReleased` text), the wallpaper-primed `0x00RRGGBB` backbuffer presentation (`win32k::fb::copy_damage_to_framebuffer`), and cursor save/restore. `shell_ui::composite_dirty` blends premultiplied RGBA over the backbuffer (stride = GOP `pitch_bytes`). Text fonts are genuine OFL Inter TTFs (`shell_ui/assets/fonts/Inter-Regular.ttf` + `Inter-SemiBold.ttf`, static instances of the vendored variable font via `shell_ui/gen_assets.py`) imported in `ui/main.slint` and embedded by `slint-build` (`EmbedForSoftwareRenderer`, standard pre-rasterized alpha bitmaps, no SDF); the earlier custom PIL `BitmapFont` blob (`inter_bitmap.bin`) was removed 2026-12-22 after a blob-relative vs file-absolute alpha-offset bug corrupted all glyphs. Kernel-added diagnostics only: `SLINT: cursor x=.. y=.. frame_cycles=..` (rdtsc present cost, rate-limited). No SSDT/NTSTATUS/`#[repr(C)]` NT types added or changed |
| Stage 2 M2: Real PE32+ `std` runtime (`ldr/src/shim.rs`, `ldr/shim_bodies.asm`, `ke/src/context.rs`, `nt/src/entry.rs`, `kernel/src/main.rs`, 2026-12-23, QEMU `M2-PASS`) | **Syscall entry (`nt/src/entry.rs`)**: preserves Win64 callee-saved `rbx`/`rdi`/`rsi` across SysV `nt_dispatch_entry` (`push rcx; push r11; push rdi; push rsi`, 16-byte aligned). **`KernelContext` (`ke/src/context.rs`)**: size 144, align 8 (`rsp@0`, `fp_state@80`, `cr3@88`, `gs_base@96`, `user_rsp@104`, `syscall_stack_top@112`, `fs_base@120`, `kernel_gs_base@128`, `in_syscall@136`); `context_switch_asm` addresses `CpuArea` directly via `kernel_gs_base` (guarded on non-zero) so fresh user threads (`in_syscall=0`) get their own `syscall_stack_top` and kernel threads (`kernel_gs_base=0`) keep `GS_BASE` intact. **Win64 `TEB` (mapped per thread, `GS_BASE`/`FS_BASE` = `teb_va`, ref `winnt.h`/`ntddk.h`)**: `StackBase@0x08`, `StackLimit@0x10`, `NtTib.Self@0x30`, `ClientId.UniqueProcess@0x40`, `ClientId.UniqueThread@0x48`, `ThreadLocalStoragePointer@0x58` (`teb_va+0x558`), `ProcessEnvironmentBlock@0x60`, `LastErrorValue@0x68`, FLS bitmap@0x3C0, `TlsSlots[64]@0x558`, `FlsSlots[32]@0x758`. **Win64 `PEB` (ref `winternl.h`)**: `InheritedAddressSpace@0x00`, `ImageBaseAddress@0x10`, `Ldr@0x18`, `ProcessParameters@0x20`, `ProcessHeap@0x30`, `NumberOfHeaps@0xE8`, `MaximumNumberOfHeaps@0xEC`, `ProcessHeaps@0xF0`, CRT cells (`argc@0x4F0`, `argv@0x4F8`, `commode@0x500`, `fmode@0x504`). **Win64 `RTL_USER_PROCESS_PARAMETERS`**: `Length@0x00`, `MaximumLength@0x04`, `StandardInput@0x20`, `StandardOutput@0x28`, `StandardError@0x30`, `CurrentDirectory.DosPath@0x38`, `ImagePathName@0x60`, `CommandLine@0x70`, `Environment@0x80`, `DesktopName@0xC0`. **Shim DLLs (`ldr/src/shim.rs` + NASM `shim_bodies.asm`)**: 7 PE32+ images with dynamic section RVAs (`ntdll` @`0x7FF6_0000_0000`, `kernel32` @`0x7FF6_1000_0000`, `ucrtbase` @`0x7FF6_2000_0000`, `bcryptprimitives` @`0x7FF6_3000_0000`, `userenv` @`0x7FF6_4000_0000`, `ws2_32` @`0x7FF6_5000_0000`, `synch` @`0x7FF6_6000_0000`); `NtWriteFile`/`NtReadFile` shims translate kernel `IoStatusBlock` (info@0, status@8) to Windows x64 `IO_STATUS_BLOCK` (status@0, info@8). **VFS path normalization (`kernel/src/main.rs::display_path`)**: strips `\\?\` and `\??\` prefixes before drive-letter stripping |
| Stage 2 M3/M4: multi-process + compositor surfaces (`kernel/src/m3.rs`, `win32k/src/surface.rs`, `crates/gpui_ntos/src/ntos_sys.rs`, 2026-12-23, QEMU `M3-PASS`/`M4-PASS`) | **High-res clock**: RDTSC calibrated against the 100 Hz LAPIC tick (per-ms cycles clamped 10⁴–10⁷); QPC frequency = 1,000,000 Hz (µs units, monotonic via `fetch_max`); `tick_count_ms_hires` = max(TSC-derived, LAPIC ticks×10). Fixes M2 `elapsed=0ns`. **Process table**: fixed slots keyed by PID (kernel pids 0/4 reserved, never terminable), real `CreateTime` (monotonic FILETIME), kernel/user tick accounting from the timer IRQ, committed-page working-set counts. **SSDT 56–72** as tabled above. **`SYSTEM_PROCESS_INFORMATION` (Win64, ref `winternl.h`/`ntddk.h`)**: `NextEntryOffset: u32@0`, `NumberOfThreads: u32@4`, `WorkingSetPrivateSize: u64@8`, `HardFaultCount: u32@16` (pad), `NumberOfThreadsHighWatermark: u32@20` (pad), `CycleTime: u64@24`, `CreateTime: FILETIME@32`, `UserTime: FILETIME@40`, `KernelTime: FILETIME@48`, `ImageName: UNICODE_STRING@56` (16 B), `BasePriority: i32@72` (pad), `ProcessId: HANDLE@80`, `InheritedFromProcessId: HANDLE@88`, `HandleCount: u32@96` (+pad), `SessionId: u32@104` (+pad), `PagefileUsage: usize@112`, `PeakPagefileUsage: usize@120`, `PrivatePageCount: usize@128`; followed immediately by `NumberOfThreads` × `SYSTEM_THREAD_INFORMATION` (u64×7 + `ThreadState: u32`, sizes per `win32k::surface` formatter). **`NtosSurfaceInfo` (`crates/gpui_ntos`, 32 B, align 8)**: `handle: u64@0`, `user_va: u64@8`, `stride: u32@16`, `width: u32@20`, `height: u32@24`, `flags: u32@28`. **`NtosInputEvent` (32 B)**: `kind: u32@0` (1=mouse move, 2=down, 3=up, 4=wheel, 5=key down, 6=key up, 7=focus, 8=blur, 9=close, 10=hotkey), `x: i32@4`, `y: i32@8`, `code: u32@12`, `modifiers: u32@16`, `char_u32: u32@20`, `wheel_delta: i32@24`, `timestamp_us: u32@28`. **D3D8 (`win32k/src/d3d8_sw.rs`)**: homogeneous near-plane clipping, perspective-correct 1/w UV, WRAP/CLAMP/MIRROR addressing, DXT1/3/5 via texture arena, Z/alpha test+blend states, lighting/fog modulation, 60-present FPS telemetry (`present/fps/avg_ms/pres_us/gs/ticks/t5f/f5f/fa/pg/draws/tris/cs`) |
| Stage 2 M5-Part 1: `TASKMON.EXE` runtime & loader scaling (`nt/src/ssdt.rs`, `nt/src/vm.rs`, `ldr/src/shim.rs`, `hal/src/cpu.rs`, `kernel/src/main.rs`, 2026-12-23) | **SSDT 73 `DEBUG_TRACE_STUB`** (`handle_debug_trace_stub`, `SysServices::debug_trace_stub`): once-per-symbol FNV-1a deduplicated `STUB-HIT: <dll>!<fn>` trace (128 slots) emitted by `build_shim_dll_traced` for `Null`/`RetVal(u32)` shim exports (28 DLLs via `all_shim_specs()`). **SSDT 74 `GLOBAL_MEMORY_STATUS_EX`** (`handle_global_memory_status_ex`, `ldr/shim_bodies.asm::global_memory_status_ex`): fills 64-byte Win64 `MEMORYSTATUSEX` (`dwLength=64`, `dwMemoryLoad`, `ullTotalPhys`, `ullAvailPhys`, pagefile/virtual sizes) directly from `FRAME_ALLOCATOR.stats()`. **`ExportKind::RetVal(u32)`**: returns honest Windows error codes (`E_NOTIMPL=0x80004001`, `ERROR_FILE_NOT_FOUND=2`, `PDH_NO_DATA=0x800007D5`, `ERROR_ACCESS_DENIED=5`, `ERROR_NOT_SUPPORTED=50`). **Runtime limits**: `HEAP_SIZE=96 MiB`, `PT_HIGHER=48` (96 MiB early higher-half span), `SyscallStack=64 KiB`, `M2_MAX_THREADS=24` (`tid 512..=535`, handles `0x6000..0x6180`, futex `32`, sleep `64`), `VmRegionTable` sorted by `base` (`O(log N)` lookups, single-pass `first_fit`, `MAX_REGIONS=32768`). **`hal/src/cpu.rs`**: added `cld` before `nt_exception_dispatch_rust` / `nt_irq_dispatch_rust` (prevents `DF=1` corruption during user reverse-`memmove` demand-page `#PF`). **Async desktop coexistence**: `ThreadId(1)` runs at priority `16` (mapped to `MAIN_CONTEXT` in `scheduler_ctx` and included in `switch_to_ready_peer*`), `create_user_process` normalizes `\`→`/` and publishes `ACTIVE_CR3`/`M2_PEB_VA`/`M2_EXIT_THREAD_VA`, `m3::DESKTOP_SURFACE_MODE` delegates compositing to the unified desktop loop (wallpaper → Slint → surfaces → Start → kernel cursor), and exiting processes automatically reclaim their surfaces. **Desktop gate**: `init_m5_taskmon()` runs automatically only if `C:\TASKMONG.TXT` exists (`make_blk.py --taskmon-go`), otherwise spawns asynchronously when clicking **Monitor** / **Task Monitor** on the desktop, dock, or Start menu |

| Stage 3A: Streaming Recursive PE32+ Loader + Native `ntdll.dll` + WHPX TSS Fix (`hal/src/tables.rs`, `ldr/src/loader.rs`, `ntdll_pe/`, `kernel/src/main.rs`, 2026-12-24, WHPX `STAGE3A-PASS`) | **`TaskStateSegment` (SDM Vol. 3A Fig. 7-11, `#[repr(C, packed)]`, 104 B)**: fixed 4-byte shift (`_reserved0@0`, `rsp@4`, `_reserved1@28`, `ist@36`, `_reserved2@92`, `_reserved3@100`, `io_map_base@102`); removed the historical TCG-only `swap32` workaround. **`wow64_entry_trampoline`**: loads `FS = SELECTOR_USER_DATA | 3` (`0x13`) before `wrmsr(IA32_FS_BASE, teb_va)` to eliminate `#GP(0)` on `mov fs:[0x34], eax` under real VT-x/WHPX. **`PEB_LDR_DATA` (`0x58` B, align 8)**: `InLoadOrderModuleList@0x10`, `InMemoryOrderModuleList@0x20`, `InInitializationOrderModuleList@0x30`. **`LDR_DATA_TABLE_ENTRY` (`0x78` B prefix)**: `DllBase@0x30`, `EntryPoint@0x38`, `SizeOfImage@0x40`, `FullDllName@0x48`, `BaseDllName@0x58`, `TlsIndex@0x6E`. **`KUSER_SHARED_DATA` (`0x7FFE_0000`, read-only user page)**: `TickCountMultiplier@0x004`, `InterruptTime@0x008`, `SystemTime@0x014`, `NtSystemRoot@0x030` (`C:\Windows`), `NtProductType@0x264`, `NtMajorVersion@0x26C` (10), `ProcessorFeatures@0x274`, `NumberOfPhysicalPages@0x2E8`, `TickCount@0x320`, `ActiveProcessorCount@0x3C0`, `QpcFrequency@0x3C8`. **`RuntimeFunction` (`.pdata`, 12 B)**: `BeginAddress@0`, `EndAddress@4`, `UnwindData@8`. **Native `C:\Windows\System32\ntdll.dll`**: 493 PE32+ exports (86 real + 407 traced Wine-10.0 `STATUS_NOT_IMPLEMENTED` stubs), 0 external DLL imports, 8-arg Windows x64 `syscall` ABI (`r10/rdx/r8/r9` + `[rsp+0x20..0x38]`). |
| Stage 3B: Wine 10.0 Core DLLs + Real `.nls` Mapping + FLS (`ntdll_pe/`, `kernel/src/main.rs`, `tools/stage_wine_dlls.py`, `tools/make_blk.py`, 2026-12-24, WHPX `STAGE3B-WINE-PASS`) | **NLS read-only user VA map (`0x7FF5_0000_0000..`, metadata sizes at `0x7FF5_00F0_0000`)**: `LOCALE.NLS@0x7FF5_0000_0000` (+0), `C_1252.NLS@0x7FF5_0010_0000` (+4), `SORTDEF.NLS@0x7FF5_0020_0000` (+8), `C_437.NLS@0x7FF5_0060_0000` (+12), `C_20127.NLS@0x7FF5_0070_0000` (+16), `L_INTL.NLS@0x7FF5_0080_0000` (+20). **`CPTABLEINFO` (`0x40` B, ref Wine 10.0 `kernelbase!get_codepage_table`)**: fixed `mem_zero` from 128→64 B so `oem_cpinfo` does not overwrite adjacent `ansi_cpinfo`. **`PEB.TlsBitmap@0x78`** → `RTL_BITMAP{64, peb+0x80}`. **`ntdll.dll`**: 501 exports (139 real + 362 traced stubs), incl. `RtlFlsAlloc`/`Free`/`GetValue`/`SetValue`/`RtlProcessFlsData`, `NtQueryVolumeInformationFile`, `RtlRunOnceExecuteOnce`, `LdrGetDllFullName`, `LdrGetDllHandleEx`, `RtlExitUserProcess`, `RtlGetVersion` (build 22631). |
| Stage 3C Foundation: Native `win32u.dll` + PE Relocation + Wine 10.0 GUI/Registry DLLs (`win32u_pe/`, `ntdll_pe/`, `kernel/src/main.rs`, 2026-12-24) | **Native `C:\Windows\System32\win32u.dll`**: 380 exports (20 real + 360 traced stubs), imports only `ntdll.dll!ntdll_log_missing`; bridges `NtUser*`/`NtGdi*` onto SSDT 56–63 (`win32k` compositor). **`ntdll.dll`**: 513 exports (146 real + 367 traced stubs, covers all 53 Stage 3C `ntdll.dll` imports), incl. `RtlImageNtHeader`, `RtlImageRvaToVa`, `RtlCreateUnicodeString`, `RtlUpcaseUnicodeString`, `RtlInitializeNtUserPfn`, `RtlRetrieveNtUserPfn(void **a, void **w, void **wk)`, `LdrAddRefDll`. **`load_image_into_inner`**: relocates 64-bit DLLs to a free VA via `regions.alloc(None, ...)` on `CONFLICTING_ADDRESSES` (`entry_va = base + entry_rva`). |
| Stage 3C Complete (`STAGE3B-RUST-PASS` + `cm` Registry + `STAGE3C-GUI-PASS`, 2026-12-24, WHPX 14s) | **New SSDT syscalls**: `75` `NtQueryVirtualMemory`, `76` `NtCreateKey`, `77` `NtOpenKeyEx`, `78` `NtEnumerateKey`, `79` `NtEnumerateValueKey`, `80` `NtQueryKey` (all wired to `cm::RegistryTree` with pre-populated Windows 11 keys under `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion`, `HKLM\SYSTEM\CurrentControlSet\Control\Nls\{CodePage,Language}`, `HKCU\Control Panel\International`, `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`). **Win64 `TEB` fix (`kernel/src/main.rs`)**: mapped 2 × 4 KiB pages (`0x2000`) for `TEB` so Wine's `TlsSlots[64]` (`TEB+0x1480..0x1680`) and `TlsExpansionSlots` (`TEB+0x1780`) are backed by real RAM while static `.tls` stays separate at `TEB+0x058` → `teb_va+0x558`. **Syscall trampoline fix**: standalone Win64 asm `raw_syscall8` (`ntdll_pe/ntdll.c`) and `raw_syscall6` (`win32u_pe/win32u.c`). **Native `ntdll.dll`**: added `KERNEL_IOSB`→Win64 `IO_STATUS_BLOCK` translation in `NtWriteFile`/`NtReadFile` (`&io_len` pointer), `NtCreateFile`/`NtOpenFile` (SSDT 10), `NtCreateThreadEx`/`RtlCreateUserThread` (SSDT 47), `NtResumeThread`/`NtSuspendThread` (SSDT 54/55), `RtlExitUserThread`, `NtWaitForMultipleObjects` (SSDT 57). |
| Stage 3D: Full Wine 10.0 `System32` Desktop Stack + Async Arbitrary `.exe` Runner (`tools/stage_wine_dlls.py`, `tools/make_blk.py`, `ntdll_pe/`, `win32u_pe/`, `kernel/src/main.rs`, 2026-12-24, WHPX `STAGE3D-EXE-PASS`) | **30 Wine 10.0 PE32+ DLLs** staged in `C:\Windows\System32\` (`blk-test.img` 321 MiB). **Native `ntdll.dll`**: 534 exports (170 real + 364 traced stubs; covers full 492-symbol Stage 3D import union). **Native `win32u.dll`**: 390 exports (37 real + 353 traced stubs; covers full 386-symbol Stage 3D import union). **`spawn_wine_pe_async`**: launches any PE32+ `.exe` asynchronously on the live desktop with isolated CR3, `Box<VmRegionTable>`, `Box<FrameLog>`, `KUSER_SHARED_DATA`, NLS maps, 2-page TEB, `PEB.Ldr`, and topological `DllMain(DLL_PROCESS_ATTACH)` stub (0 `ldr/src/shim.rs` shims). `term_exec` spawns any `.exe` path typed in Terminal (`C:\> stage3c.exe` → `started pid=108`). |
| Software Direct3D 9 Fixed-Function Core (`win32k/src/d3d9_sw.rs`, 2026-12-24) | `D3d9Caps` (`#[repr(C)]`, `vertex_shader_version = 0`, `pixel_shader_version = 0`, DXT1/3/5 + D24S8/D16 format checks), `D3d9Device` wrapping `Option<D3d8State>` with `VertexDecl9` slots (`MAX_VERTEX_DECLS9=32`), sampler addressing states (`ADDRESSU`/`ADDRESSV`), `base_vertex_index`, and `on_present()` counter. Host unit-tested (`win32k` 296/296). |

No new SSDT syscalls in M12: AFD is an internal layer over the stack
API (ob-backed AFD objects are future work, S15e).

### Phase W1: Streaming PE32+ Loader + SSDTs 81–89 (`nt/src/ssdt.rs`, `ntdll_pe/ntdll.c`, `kernel/src/main.rs`, `fs/src/fat32.rs`, 2026-12-24, WHPX `WIN-CLI-PASS`)

| SSDT | Name | Role / Signature Notes |
|---:|---|---|
| 81 | `PROTECT_VIRTUAL_MEMORY` | `NtProtectVirtualMemory`: real leaf PTE RW/RX/RO updates + `invlpg` TLB flush |
| 82 | `CREATE_SECTION` | `NtCreateSection`: anonymous `SEC_COMMIT` and file-backed section objects (`W1_SECTIONS`) |
| 83 | `MAP_VIEW_OF_SECTION` | `NtMapViewOfSection`: maps section backing frames into user VA |
| 84 | `UNMAP_VIEW_OF_SECTION` | `NtUnmapViewOfSection`: unmaps view from user VA |
| 85 | `CREATE_PIPE` | `NtCreateNamedPipeFile` / `CreatePipe`: `W1_PIPES` ring-buffer pipe hooked into `read_file`/`write_file`/`close_handle` |
| 86 | `SET_INFORMATION_FILE` | `NtSetInformationFile`: `FileRenameInformation`(10, FAT32 `rename_file`), `FileDispositionInformation`(13), `FilePositionInformation`(14), `FileEndOfFileInformation`(20) |
| 87 | `QUERY_INFORMATION_FILE` | `NtQueryInformationFile`: `FileBasicInformation`(4), `FileStandardInformation`(5), `FileNameInformation`(9), `FilePositionInformation`(14) |
| 88 | `QUERY_DIRECTORY_FILE_NT` | `NtQueryDirectoryFile`: handle-based wildcard `*`/`?` matching (`w1_match_wildcard_ci`), classes 1/2/3/12 |
| 89 | `LDR_LOAD_DLL` | `NtLdrLoadDll`: seeds from `PEB.Ldr`, recursively stream-loads missing DLLs via `load_pe_streaming_fat32`, patches IATs/forwarders, returns 64-byte leaf-first `(DllBase, EntryPoint)` records for ring-3 `DllMain` |
| 90 | `CREATE_EVENT` | `NtCreateEvent(out_handle*, event_type, initial_state)` → `NT_EVENTS` handle `0x2600..0x2A00` (`0`=manual-reset, `1`=auto-reset) |
| 91 | `SET_EVENT` | `NtSetEvent(handle, prev_state_out*)` → sets event signaled, returns prior state |
| 92 | `RESET_EVENT` | `NtResetEvent(handle, prev_state_out*)` / `NtClearEvent` → clears event state |
| 93 | `PULSE_EVENT` | `NtPulseEvent(handle, prev_state_out*)` → pulses and resets event state |
| 94 | `QUERY_EVENT` | `NtQueryEvent(handle, info_buf*, info_len, ret_len*)` → writes 8-byte `EVENT_BASIC_INFORMATION` |
| 95 | `OPEN_EVENT` | `NtOpenEvent` → returns `STATUS_OBJECT_NAME_NOT_FOUND` (global named events pending) |
| 96 | `DEVICE_IO_CONTROL_FILE` | `NtDeviceIoControlFile(handle, ioctl, in_buf*, in_len, out_buf*, out_len, out_info*)` → dispatches `\Device\Afd\Endpoint` (`0x7000..0x7100`) IOCTLs (`CREATE`/`BIND`/`LISTEN`/`CONNECT`/`SENDMSG`/`RECVMSG`/`GETSOCKNAME`/`GET_INFO`/`POLL`/`SHUTDOWN`) onto `net::afd` |
| 100 | `NtCreateMutant` | `(ObjectAttributes*, DesiredAccess, InitialOwner, Name*) -> NtStatus` — M6: named/unnamed kernel mutex; owner count tracked on handle | `nt/`, `ntdll/` (+`ZwCreateMutant`) |
| 101 | `NtOpenMutant` | `(ObjectAttributes*, DesiredAccess, Name*) -> NtStatus` — M6: open existing mutant by name | `nt/`, `ntdll/` |
| 102 | `NtReleaseMutant` | `(Handle, PreviousCount*) -> NtStatus` — M6: release mutant ownership | `nt/`, `ntdll/` |
| 103 | `NtQueryMutant` | `(Handle, MutantInformationClass, Buffer, Length, ReturnLength*) -> NtStatus` — M6: query mutant state | `nt/`, `ntdll/` |
| 104 | `NtCreateSemaphore` | `(ObjectAttributes*, DesiredAccess, InitialCount, MaximumCount, Name*) -> NtStatus` — M6: named/unnamed semaphore | `nt/`, `ntdll/` |
| 105 | `NtOpenSemaphore` | `(ObjectAttributes*, DesiredAccess, Name*) -> NtStatus` — M6: open existing semaphore | `nt/`, `ntdll/` |
| 106 | `NtReleaseSemaphore` | `(Handle, ReleaseCount, PreviousCount*) -> NtStatus` — M6: release semaphore count | `nt/`, `ntdll/` |
| 107 | `NtQuerySemaphore` | `(Handle, SemaphoreInformationClass, Buffer, Length, ReturnLength*) -> NtStatus` — M6: query semaphore state | `nt/`, `ntdll/` |
| 108 | `NtDuplicateObject` | `(SourceProcessHandle, SourceHandle, TargetProcessHandle, TargetHandle*, DesiredAccess, HandleAttributes, Options) -> NtStatus` — M6: duplicate handle across processes | `nt/`, `ntdll/` |
| 109 | `NtQueryInformationThread` | `(Handle, ThreadInformationClass, Buffer, Length, ReturnLength*) -> NtStatus` — M6: thread info class query | `nt/`, `ntdll/` |
| 110 | `NtSetInformationThread` | `(Handle, ThreadInformationClass, Buffer, Length) -> NtStatus` — M6: thread info class set | `nt/`, `ntdll/` |
| 111 | `NtGdiExtTextOutW` | `(Hwnd, X, Y, Flags, ClipRect*, Text*, Len, Advance*) -> NtStatus` — Commit #3 stub: TrueType text rendering via ntfont; returns `NOT_IMPLEMENTED` (framebuffer access in win32k/shell_ui, not nt crate) | `nt/` (stub), `ntdll/` |
| 112 | `NtGdiGetTextMetricsW` | `(Hdc, TextMetrics*) -> NtStatus` — Commit #3 stub: text metrics query | `nt/` (stub), `ntdll/` |
| 113 | `NtGdiGetTextExtentExW` | `(Hdc, String*, Len, MaxExtent, Fit*, Count*, Size*) -> NtStatus` — Commit #3 stub: text extent query | `nt/` (stub), `ntdll/` |
| 114 | `NtFlushKey` | `(Handle) -> NtStatus` — Commit #4 stub: flush registry key to persistent hive on FAT32; returns `NOT_IMPLEMENTED` until hive write-back is implemented | `nt/` (stub), `ntdll/` |

### Phase W2: `win32u.dll` Multi-HWND + GDI Expansion (`win32u_pe/win32u.c`, 2026-12-24)

- **`win32u.dll` exports**: `37 / 390` → **`96 / 390` real (294 stubs)** (+59 real exports, −59 stubs).
- **Window tree & close**: 64-slot parent/child HWND table (`WS_CHILD` shares parent surface; only top-level creates/destroys `SURFACE_INFO`). Crisp titlebar `[X]` chrome; `input_kind::CLOSE` or `[X]` click dispatches `WM_CLOSE` → `NtUserDestroyWindow` → `SSDT_GDI_DESTROY_SURFACE` + `WM_QUIT`.
- **GDI objects & text**: 128-slot object table (brushes, pens, regions, 4×256×256 memory bitmaps, DIB sections), 16-slot DC state (clip rect, pen/brush/bitmap, `bk_color`/`text_color`/`bk_mode`), `MoveTo`/`LineTo`, `BitBlt`/`StretchBlt`/`StretchDIBitsInternal`, `GetTextMetricsW`/`GetTextExtentExW`, built-in 5×7 glyph renderer in `ExtTextOutW`, caret, menus, and `CF_UNICODETEXT` clipboard.

---

## 4. Planned ABI Surfaces (not yet defined — do not invent layouts early)

PE headers (`IMAGE_DOS_HEADER`…, `ldr/`), `IO_STATUS_BLOCK`, IRP
(`io/`), `OBJECT_ATTRIBUTES`, SSDT entries (`nt/`), handle-table entries
(`ob/`), security descriptors/SIDs (`se/`), TEB/PEB views (`ps/`).
Each lands here — with size/offsets + reference file — in the same change
that implements it.
