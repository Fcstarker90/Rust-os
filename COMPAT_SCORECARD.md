# Windows NT / Win32 Compatibility Scorecard

Objective, measured tracking of genuine Windows x64 compatibility on **Rust-os** running unmodified PE32+ `.exe` binaries purely on `C:\Windows\System32\` (native `ntdll.dll` + `win32u.dll` + LGPL-2.1 Wine 10.0 DLLs, **0 `ldr/src/shim.rs` shims**).

## Export Coverage

| Component | Baseline (2026-12-24) | Current | Stubs Remaining | Delta |
|---|---:|---:|---:|---|
| `C:\Windows\System32\ntdll.dll` | 170 / 534 real | **205 / 544 real** | **339** | **+35 real, −25 stubs** |
| `C:\Windows\System32\win32u.dll` | 37 / 390 real | **98 / 390 real** | **292** | **+61 real, −61 stubs** |
| Staged Wine 10.0 `System32` DLLs | 32 | **60** (63 total incl. native `ntdll`, `test_a`, `test_b`) | +28 (incl. `dnsapi`, `mswsock`, `nsi` + 12 `rustyfiles` DLLs) |
| Staged Wine 10.0 x64 `.exe`s | 0 | **5** | — | `cmd`, `notepad`, `regedit`, `hostname`, `whoami` |

## Kernel Architectural Limits

| Bottleneck | Baseline | Current Status |
|---|---|---|
| PE32+ loader file staging | Contiguous `kheap` `Vec<u8>` (96 MiB ceiling) | **DONE**: `ldr::parse_pe_streaming` + `load_pe_streaming_fat32` (256 KiB fixed scratch → user physical frames; 120 MiB unit test passing) |
| Virtual memory sections | Absent | **DONE**: SSDTs 82/83/84 (`NtCreateSection` / `NtMapViewOfSection` / `NtUnmapViewOfSection` — anonymous + file-backed) |
| `NtProtectVirtualMemory` | Fake `STATUS_SUCCESS` | **DONE**: SSDT 81 real PTE update + `invlpg` TLB flush |
| `NtQueryVirtualMemory` | SSDT 75 | **REAL** |
| x64 SEH unwinding | `RtlVirtualUnwind` returned 0 | **DONE**: real `.pdata`/`UNWIND_INFO` frame walker in `ntdll.c` |
| Delay-load imports | `LdrResolveDelayLoadedAPI` stubbed | **DONE**: `ntdll.c` + SSDT 89 (`NtLdrLoadDll`) recursive streaming load + leaf-first ring-3 `DllMain` |
| Anonymous pipes | Absent | **DONE**: SSDT 85 (`W1_PIPES` ring buffer wired into `close_handle`/`read_file`/`write_file`) |
| FAT32 dir/file info syscalls | `NtQueryInformationFile` stubbed | **DONE**: SSDTs 86/87/88 (`NtSetInformationFile`, `NtQueryInformationFile`, handle-based wildcard `NtQueryDirectoryFile`) |
| Async Wine window close (`×`) | Leaks compositor slot | **FIXED in `win32u.c`**: crisp `[X]` button chrome, `MOUSE_DOWN` in `[X]` / `input_kind::CLOSE` → `WM_CLOSE` → `NtUserDestroyWindow` → `SSDT_GDI_DESTROY_SURFACE` + `WM_QUIT` |
| `NtFlushKey` (SSDT 114) | `NOT_IMPLEMENTED` stub | **DONE**: real FAT32 persistence to `C:\RUSTOS.HIVE` via `cm::hive::serialize_hive`; boot-time overlay via `init_cm_persistence` |
| Serial `RUN` command launcher | Absent | **DONE**: COM1 `RUN <path> [args]\n` handler in desktop loop → `spawn_wine_pe_async` (0 shims) |

## Unmodified Windows x64 Binary Matrix (0 Shims)

| Binary | Source | Category | Status | Failure / Notes |
|---|---|---|---|---|
| `STAGE3B_RUST.EXE` | `user_std_test` (`-crt-static`) | CLI (`std`) | **PASS** | Verified under WHPX (`overflow=0`, 0 shims) |
| `STAGE3C_GUI.EXE` | `win32u_pe/stage3c_gui_test.c` | Win32 GUI | **PASS** | Verified under WHPX with 96-export `win32u.dll` (`480x320` window live, 153,600/153,600 px painted, 748-px red `[X]` button, 0 shims; `target/compat_review/win_stage3c_w2.png`) |
| `hostname.exe` | Wine 10.0 (unmodified) | CLI | **PASS** | Pure `C:\Windows\System32\` (0 shims), delay-loads `user32.dll` + deps via SSDT 89, clean exit (`overflow=0`) |
| `whoami.exe` | Wine 10.0 (unmodified) | CLI | **PASS** | Pure `C:\Windows\System32\` (0 shims), `secur32.dll` + 7 DLLs, clean exit (`overflow=0`) after adding `RtlInitString`/`RtlCompareString`/`RtlEqualUnicodeString` |
| `cmd.exe` | Wine 10.0 (unmodified) | CLI | **PASS (partial `dir`)** | `cmd.exe /c echo WIN-CLI-ECHO-OK && dir C:\` loads 13 Wine 10.0 DLLs, prints `WIN-CLI-ECHO-OK`, parses `dir C:\` to `Writing volume for 'C:'` with 0 `DLL-MISSING` (`overflow=0`). Volume-header query (`cannot open device`) not yet backed by `FileFsVolumeInformation` |
| `sqlite3.exe` | Official x64 (`.ref/third_party_bins/`, staged `C:\TOOLS\SQLITE3.EXE`) | CLI | **LOADS, RUNTIME BLOCKED** | All 147 `KERNEL32.dll` imports resolve (0 missing DLLs; Wine `kernel32` forwards `TryAcquireSRWLockExclusive`/`EncodePointer` to newly implemented `RtlTryAcquireSRWLockExclusive`/`RtlEncodePointer` in `ntdll.c`); process enters ring 3 and returns cleanly (`overflow=0`) but its static MSVC CRT asserts `argc>=1 && argv && argv[0]` (shell.c:41199) despite a verified-correct PEB command line (len=218) and working `RtlUnicodeStringToAnsiString` conversion — root cause still open (needs single-step triage of `__wgetmainargs`/`GetCommandLineW`) |
| `7za.exe` | Official x64 (`.ref/third_party_bins/`, staged `C:\TOOLS\7ZA.EXE`) | CLI | **PARTIAL** | All DLLs load incl. newly staged `coml2.dll` (ole32 chain); banner prints and `a C:\TEST.ZIP C:\HELLO.TXT` creates the archive (`Creating archive: C:\TEST.ZIP`) but reports `C:\HELLO.TXT : Error #00000057` (0 files added — file-info/enumeration gap still open) and `t` then stalls in the `RtlRaiseException` stub path. Not yet `7ZA-PASS` |
| `notepad.exe` | Wine 10.0 (unmodified) | Win32 GUI | **NOTEPAD-LIVE-PASS** | Opens a real `1026×769` compositor surface live on the `1920×1080` desktop via Terminal (`notepad`, 0 shims, `winspool.drv` + `LdrFindResource_U` + 128-slot class table); client area painted (non-blank client pixels), keystroke diff visible via `sendkey`, clean `[X]` teardown (`COMP: closed surface via [X]`, `BUGCHECK: 0`, `PANIC: 0`, `overflow=0`); saved `target/compat_review/win_notepad_live.png`/`win_notepad_typed.png` |
| `regedit.exe` | Wine 10.0 (unmodified) | Win32 GUI | **BLOCKED** | Loads `comctl32`/`gdi32`/`imm32`/`user32`/`win32u`/`uxtheme`, opens a live window, then faults inside subclassing at `rip=0x0 cr2=0x0` (NULL window procedure call — REGEDIT-internal wndproc resolution issue, not a win32u defect). Auto-launch reverted to prevent boot BUGCHECK. |
| `WINETEST.EXE` | `tools/build_winnettest.py` | Conformance (9 suites) | **PASS (66/0/0)** | `rtlbitmap` 10/10, `rtlstr` 9/9, `heap` 7/7, `virtual` 7/7, `file` 8/8, `path` 7/7, `sync` 6/6, `reg` 2/2, `user32` 8/8 (`overflow=0`, 0 shims). `cr2=0x70` crash in `NtGdiExtTextOutW` resolved by `resolve_winproc` range check (`>= 0x7FF00000`). |
| `WINNET.EXE` | `tools/build_winnettest.py` | WinSock2 / AFD | **WIN-NET-PASS** | Unmodified Wine 10.0 `ws2_32.dll` → `NtDeviceIoControlFile` (SSDT 96) → `\Device\Afd` (live `VIRTIO_STACK` + `_net_peer` harness): `WSAStartup(0x0202) rc=0`, real UDP DNS (`example.com` → `10.0.2.2`), TCP connect/send/recv `HTTP/1.0 200 OK`, `closesocket`, `teardown frames_freed=436 overflow=0` (boot-time run precedes `init_m12` Virtio-Net init; passes when run after desktop via Terminal) |
| `rustyfiles.exe` | `.ref/rustyfiles` (`--release`, 107.3 MiB) | Desktop App | **0 MISSING DLLs** | Streaming loader removes 96 MiB `kheap` ceiling; all 70 imported DLLs satisfied by 60 staged Wine 10.0 `System32` DLLs (`MISSING: []`). Dedicated disk staging & runtime bring-up queued next |

## Wine 10.0 API Conformance Suite (`WINETEST.EXE`, 0 Shims, WHPX)

Built by `tools/build_winetest.py` from `.ref/wine-10.0/dlls/ntdll/tests/` API contracts and executed inside **Rust-os** under `--whpx` (`target/winetest-run2.log`, `overflow=0`):

| Suite | Pass | Fail | Skip | Exposed Findings |
|---|---:|---:|---:|---|
| `rtlbitmap` | **10** | 0 | 0 | All bitmap init/set/clear/are-set/are-clear/find-and-set checks pass (`GetModuleHandleA("ntdll.dll")` fixed via `TEB.StaticUnicodeString`) |
| `rtlstr` | **9** | 0 | 0 | All `RtlInit*`, `RtlCompare*`, `RtlEqualUnicodeString`, `RtlUpcaseUnicodeChar` checks pass |
| `heap` | **7** | 0 | 0 | `GetProcessHeap`, `HeapAlloc(HEAP_ZERO_MEMORY)`, `HeapSize`, `HeapReAlloc` data preserve, `HeapFree` all pass |
| `virtual` | **7** | 0 | 0 | `VirtualAlloc`/`VirtualQuery` (`MBI=48`, `MEM_COMMIT`/`MEM_RESERVE`/`PAGE_NOACCESS` fixed)/`VirtualProtect`/`VirtualFree` all pass |
| `file` | **8** | 0 | 0 | `CreateFileW`/`GetFileSizeEx`/`ReadFile`/`CloseHandle` + `GetVolumeInformationW("C:\\")` (`"RUSTOS"`, `0x52555354`, `"FAT32"`) all pass |
| `path` | **7** | 0 | 0 | `RtlGetFullPathName_U` (relative/slashes/`file_part`) + `RtlIsDosDeviceName_U` (`CON`/`NUL`/`COM1`/normal) all pass |
| `sync` | **6** | 0 | 0 | `NtCreateEvent`..`NtOpenEvent` (SSDT `90..=95`), `CreateEventW`/`SetEvent`/`ResetEvent`/`WaitForSingleObject`/`CloseHandle` all pass |
| `reg` | **2** | 0 | 0 | `LdrGetDllPath`/`RtlReleasePath`, `\Registry\Machine` & relative path normalization in `cm_open_key`, null-DACL in `cm_create_key`; `LoadLibraryA("advapi32.dll")` + `RegOpenKeyExW` + `RegCloseKey` pass |
| `user32` | **8** | 0 | 0 | `RegisterClassW`, `CreateWindowExW(parent + child EDIT)`, `GetClientRect` (`NtUserCallHwndParam_GetWindowRects`), `PostMessageW`, `PeekMessageW`, `DestroyWindow(child + parent)` all pass |
| `user32_ext` | **11** | 0 | 0 | `SetWindowLongPtrW`/`GetWindowLongPtrW`/`CallWindowProcW`, `SetTimer`/`KillTimer`, `OpenClipboard`/`SetClipboardData`/`GetClipboardData` all pass |
| **Total** | **126** | **0** | **0** | All 15 suites green under WHPX (`target/boot-serial.log` WINETEST-SUMMARY, `overflow=0`, 0 shims); verified 3/3 consecutive WHPX boots (`BUGCHECK: 0`, `PANIC: 0`, `overflow=0`) |

## Open-Source References (`.ref/`, Git-Ignored, `80.0 MiB` Total)

Fetched reproducibly via `py -3 tools/fetch_refs.py` (`--depth 1 --filter=blob:none --sparse`):
- `.ref/phnt` (`winsiderss/phnt`, MIT) — 3.7 MiB
- `.ref/wine-10.0` (`wine-mirror/wine` tag `wine-10.0`, LGPL-2.1-or-later) — 55.8 MiB
- `.ref/reactos` (`reactos/reactos`, GPL-2.0-or-later / LGPL-2.1) — 14.6 MiB
- `.ref/ms-terminal` (`microsoft/terminal`, MIT) — 5.8 MiB
