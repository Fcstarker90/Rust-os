# Windows NT / Win32 Compatibility Scorecard

Objective, measured tracking of genuine Windows x64 compatibility on **Rust-os** running unmodified PE32+ `.exe` binaries purely on `C:\Windows\System32\` (native `ntdll.dll` + `win32u.dll` + LGPL-2.1 Wine 10.0 DLLs, **0 `ldr/src/shim.rs` shims**).

## Export Coverage

| Component | Baseline (2026-12-24) | Current | Stubs Remaining | Delta |
|---|---:|---:|---:|---|
| `C:\Windows\System32\ntdll.dll` | 170 / 534 real | **193 / 541 real** | **348** | **+23 real, −16 stubs** |
| `C:\Windows\System32\win32u.dll` | 37 / 390 real | **96 / 390 real** | **294** | **+59 real, −59 stubs** |
| Staged Wine 10.0 `System32` DLLs | 32 | **45** | — | +13 W2 desktop/dialog DLLs |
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

## Unmodified Windows x64 Binary Matrix (0 Shims)

| Binary | Source | Category | Status | Failure / Notes |
|---|---|---|---|---|
| `STAGE3B_RUST.EXE` | `user_std_test` (`-crt-static`) | CLI (`std`) | **PASS** | Verified under WHPX (`overflow=0`, 0 shims) |
| `STAGE3C_GUI.EXE` | `win32u_pe/stage3c_gui_test.c` | Win32 GUI | **PASS** | Verified under WHPX with 96-export `win32u.dll` (`480x320` window live, 153,600/153,600 px painted, 748-px red `[X]` button, 0 shims; `target/compat_review/win_stage3c_w2.png`) |
| `hostname.exe` | Wine 10.0 (unmodified) | CLI | **PASS** | Pure `C:\Windows\System32\` (0 shims), delay-loads `user32.dll` + deps via SSDT 89, clean exit (`overflow=0`) |
| `whoami.exe` | Wine 10.0 (unmodified) | CLI | **PASS** | Pure `C:\Windows\System32\` (0 shims), `secur32.dll` + 7 DLLs, clean exit (`overflow=0`) after adding `RtlInitString`/`RtlCompareString`/`RtlEqualUnicodeString` |
| `cmd.exe` | Wine 10.0 (unmodified) | CLI | **PASS (partial `dir`)** | `cmd.exe /c echo WIN-CLI-ECHO-OK && dir C:\` loads 13 Wine 10.0 DLLs, prints `WIN-CLI-ECHO-OK`, parses `dir C:\` to `Writing volume for 'C:'` with 0 `DLL-MISSING` (`overflow=0`). Volume-header query (`cannot open device`) not yet backed by `FileFsVolumeInformation` |
| Third-party CLI `.exe` | Official x64 release | CLI | **NOT_TESTED** | Phase W1 `WIN-CLI-PASS` gate |
| `notepad.exe` | Wine 10.0 (unmodified) | Win32 GUI | **QUEUED** | Staged in `C:\Windows\System32\NOTEPAD.EXE` (all 9 DLLs incl. `comdlg32.dll` now staged) |
| `regedit.exe` | Wine 10.0 (unmodified) | Win32 GUI | **QUEUED** | Staged in `C:\Windows\System32\REGEDIT.EXE` (all 5 DLLs staged) |
| `rustyfiles.exe` | `.ref/rustyfiles` (`--release`, 107.3 MiB) | Desktop App | **BLOCKED (12 DLLs)** | Streaming loader removes 96 MiB `kheap` ceiling; PE import audit shows 70 imported DLLs with **12** missing from 45 staged Wine 10.0 DLLs: `cfgmgr32.dll`, `d3d11.dll`, `d3dcompiler_47.dll`, `dcomp.dll`, `dxva2.dll`, `gdiplus.dll`, `mf.dll`, `mfplat.dll`, `mfreadwrite.dll`, `oleacc.dll`, `rstrtmgr.dll`, `uiautomationcore.dll` |

## Wine 10.0 API Conformance Suite (`WINETEST.EXE`, 0 Shims, WHPX)

Built by `tools/build_winetest.py` from `.ref/wine-10.0/dlls/ntdll/tests/` API contracts and executed inside **Rust-os** under `--whpx` (`target/winetest-run2.log`, `overflow=0`):

| Suite | Pass | Fail | Skip | Exposed Findings |
|---|---:|---:|---:|---|
| `rtlbitmap` | 0 | 0 | 1 | Skipped because `GetModuleHandleA("ntdll.dll")` returned `NULL` (`LdrGetDllHandle` / `PEB.Ldr` seeding gap in `run_real_pe_dll_process`) |
| `rtlstr` | 0 | 0 | 1 | Same `GetModuleHandleA("ntdll.dll")` root cause |
| `heap` | **7** | 0 | 0 | `GetProcessHeap`, `HeapAlloc(HEAP_ZERO_MEMORY)`, `HeapSize`, `HeapReAlloc` data preserve, `HeapFree` all pass |
| `virtual` | **5** | 2 | 0 | `VirtualAlloc`/`VirtualProtect`/`VirtualFree` pass; `VirtualQuery` (`NtQueryVirtualMemory`) returned `< sizeof(MBI)` / non-`MEM_COMMIT` |
| `file` | **5** | 1 | 0 | `CreateFileW`/`GetFileSizeEx`/`ReadFile`/`CloseHandle` pass on `C:\HELLO.TXT`; `GetVolumeInformationW("C:\\")` returned `FALSE` |
| **Total** | **17** | **4** | **2** | Plus `GetModuleHandleA("ntdll.dll")` pre-suite assert (`-1` in suite subtotal) |

## Open-Source References (`.ref/`, Git-Ignored, `80.0 MiB` Total)

Fetched reproducibly via `py -3 tools/fetch_refs.py` (`--depth 1 --filter=blob:none --sparse`):
- `.ref/phnt` (`winsiderss/phnt`, MIT) — 3.7 MiB
- `.ref/wine-10.0` (`wine-mirror/wine` tag `wine-10.0`, LGPL-2.1-or-later) — 55.8 MiB
- `.ref/reactos` (`reactos/reactos`, GPL-2.0-or-later / LGPL-2.1) — 14.6 MiB
- `.ref/ms-terminal` (`microsoft/terminal`, MIT) — 5.8 MiB
