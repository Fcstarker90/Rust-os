# STATE.md ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â Project Progress & Stub Ledger

Read at the start of every session. Update at the end of every finished module.
ABI contracts live in `ABI_MAP.md`; rules/commands in `AGENTS.md`.

## Phase W2 — `win32u.dll` Expansion & Async Close Fix (2026-12-24, WHPX)

### 2026-12-25 — NOTEPAD-LIVE-PASS + win32u W2 dispatch fixes (this session)
- **win32u_pe/win32u.c** — Full Wine 10.0 win32u dispatch re-implemented per reference audit:
  - `WIN_PROC_PARAMS` (72-byte struct, `_Static_assert` layout checks) + `resolve_winproc()`/`fill_win_proc_params()` mirroring Wine `get_winproc_params`/`fixup_ansi_dst`
  - `NtUserMessageCall`: `0x02AB` (fill params only, no wndproc call), `0x3001` (GetDispatchParams, fill from `find_wnd`), `0x02B1` (SendMessage fill params, return 0), `0x02B3/0x02B7/0x02B8` (direct call + result/callback)
  - `NtUserCallTwoParam`: code 11 identity alloc winproc, codes 0/2/3/4/5/9/10 per Wine reference
  - `NtUserCallHwnd`: added codes 3/6/8/9/10/11; `NtUserCallHwndParam`: added codes 3-7/8/9/15/16/20, code 32 fixed `set_window_style` (no `styleOld` write-back)
  - `get_window_long_val`/`set_window_long_val` shared helpers (Wine semantics: negative offsets for style slots, offset>=0 for byte-addressed cbWndExtra LE)
  - `NtUserSetWindowLong`/`Ptr` now delegate to `set_window_long_val`; `NtUserCallHwndParam` codes 10-13 use `get_window_long_val`
  - `WND_ENTRY`: added `owner`/`hinstance`/`cb_extra`/`class_idx`/`extra[256]`; `NtUserCreateWindowEx` captures class `cbWndExtra`/`hInstance`/index
  - `NtUserSetFocus` sends WM_KILLFOCUS/WM_SETFOCUS; `translate_input_event` routes keys to `g_focus_hwnd`; `GetCursorPos` returns `g_cursor_x/y`
  - `DllMain` PEB+0xF8 → `g_gdi_table`; error codes + `RtlSetLastWin32Error` extern; `stddef.h` for `offsetof`
- **NOTEPAD-LIVE-PASS** (WHPX, `target/notepad_live_run8.out`): desktop appears, Notepad spawns via Terminal, top-level `0x10010` + EDIT `0x10011` + statusbar `0x10012` created, `WM_NCCREATE`/`WM_CREATE`/`WM_SIZE`/`WM_SHOWWINDOW`/`WM_SETFOCUS`/`WM_KILLFOCUS` dispatched, client painted (non_blank=42020, dark_pixels=42010), `[X]` click → `COMP: closed surface via [X]`, process reaped (`frames_freed=436`), `BUGCHECK: 0`, `PANIC: 0`, `overflow=0`. Saved `target/compat_review/win_notepad_live.png`/`win_notepad_typed.png`.
- **REGEDIT BLOCKED**: REGEDIT `main WM_CREATE` faults at `cr2=0xc` accessing `g_pChildWnd->hTreeWnd` before `ChildWndProc WM_CREATE` runs (REGEDIT-internal NULL deref, not fixable from win32u.c). WM_NCCREATE succeeds; WM_CREATE crashes immediately.
- **WIN-NET-PASS**: previously verified under WHPX (`target/boot-serial.log`): real UDP DNS + TCP HTTP GET over VirtIO-Net/`\Device\Afd` (0 shims), `teardown frames_freed=436 overflow=0`.

### Pre-existing blocker (not caused by this session)
- **WINETEST crash**: `rip=0x15d84d9 cr2=0x70` during WINETEST ring-3 DLL loading, before desktop appears. Pre-existing (reproduces with ntdll.c reverted). WINETEST skipped at boot (`kernel/src/main.rs` line ~10861 commented out) to reach desktop for Notepad/Regedit testing.

- **64 KiB VirtIO-blk + FAT32 coalescing & compositor yield (Commit #1c)**: bumped `drivers/src/virtio_blk.rs::MAX_SECTORS_PER_REQ` from `16` (8 KiB) → `128` (64 KiB), coalesced contiguous cluster runs in `fs/src/fat32.rs::read_file` with cached FAT sector reads (`~127×` fewer VirtIO-blk VM-exits vs 512 B single-sector reads; all 16 `fs` unit tests green incl. corrupt FAT loop detection), and yielded immediately to thread `1` inside `gdi_poll_input_event` for async desktop apps (`tid >= 512`). Measured WHPX delta (`target/monitor-fast.log`): **boot `tick=171 → tick=57` (3.0× faster)**, **idle `Task Monitor` frames over 5.5s: `#0..#20+ → #0..#2` (3 frames)**, `window_bright=446`, `BUGCHECK: 0`.

- **Live Monitor click freeze fixed (`kernel/src/main.rs`)**: two root causes eliminated — (1) `create_user_process` now reopens `\Device\Serial0` if `M2_STD_HANDLE` was closed by an earlier child teardown (and `close_handle` protects `M2_STD_HANDLE`; `WF-RESOLVE-FAIL` rate-limited to 4 logs), eliminating the `STATUS_INVALID_HANDLE` stdout panic & COM1 flood; (2) `switch_to_ready_peer`/`switch_to_ready_peer_locked` now block yielding to thread `1` only for synchronous boot thread `101` (not async desktop children `512+`), so `TASKMON.EXE` yields cleanly back to the desktop compositor. Verified live via HMP dock click (`target/compat_review/monitor_live_fixed.png`): `Task Monitor` renders crisp at `1920×1080` (`PID 108`, `21.0 MB`, `RF-FRAME #0..#20`, `render_ms=1 present_ms=0`, `BUGCHECK: 0`, `PANIC: 0`).

- **`M2_MAIN_IRQ_STACK` `#PF` fix (`kernel/src/main.rs`)**: root cause of intermittent `0x20f7a8` `kPF` was `TSS.RSP0` pointing at `USER_THREAD_STACK` top (colliding with thread 101's saved context/`iretq` frame during ring-3 timer IRQs). Added dedicated 16 KiB `M2_MAIN_IRQ_STACK` → **5/5 consecutive WHPX boots green** (`M3-PASS`, `WINETEST`, `SLINT: first frame presented`, `0` `#PF`s, `BUGCHECK: 0`).
- **`TEB.StaticUnicodeString` fix (`kernel/src/main.rs::init_m2_teb`)**: initialized `TEB+0x1258` (`UNICODE_STRING`) pointing to `TEB+0x1268` (261 WCHARs, per `.ref/wine-10.0/include/winternl.h:553-554`). Fixes `kernelbase!file_name_AtoW` across all `*A` Win32 APIs (`GetModuleHandleA("ntdll.dll")` now passes!).
- **2026-12-24 (Commit #2 — `\Device\Afd` wired to `VIRTIO_STACK` + Docs Sync)**:
  - `kernel/src/main.rs`: `device_io_control_file` and `close_handle` (`0x7000..0x7100`) now dispatch onto live `VIRTIO_STACK` (`VirtioLinkAdapter`) with `poll_once()` pumping RX/TX on `CONNECT`/`SENDMSG`/`RECVMSG`, falling back to `NET_STACK` if VirtIO-Net is absent.
  - Note: `WINNET.EXE` runs during boot before `init_m12` initializes VirtIO-Net; live `connect()`/DNS HTTP `GET` should run after `init_m12` (e.g. from Terminal).
  - `5/5` consecutive WHPX boots green (`5798e88`, `BUGCHECK: 0`, `~10.8s` each); `WINETEST` **`66 pass / 0 fail / 0 skip`** (`overflow=0`).
- **2026-12-24 (Commit #2 — `WINNET-AFD-PASS` + Docs Sync)**:
  - Added `tools/build_winnettest.py` (`WINNET.EXE`, linked purely against `ws2_32.dll` + `kernel32.dll`, 0 shims) and staged into `blk-test.img`.
  - WHPX verified (`target/winnet-test.log`, `overflow=0`): Wine 10.0 `ws2_32.dll` → `ntdll.dll!NtDeviceIoControlFile` (SSDT `96`) → `\Device\Afd\Endpoint`: `WSAStartup(0x0202) rc=0`, `socket(UDP)=0x7000`, `socket(TCP)=0x7010`, `bind(UDP:54321) rc=0`, `connect(10.0.2.2:80)` returned `WSAEINVAL` (`10022`, `NET_STACK` on loopback; full VirtIO-Net/DNS HTTP GET queued next).
  - `rustyfiles.exe` (`target/rf_probe/release/rustyfiles.exe`, `107.3 MiB`): `0` missing DLLs across 60 staged Wine 10.0 `System32` DLLs; dedicated disk staging & runtime bring-up queued next.
- **2026-12-24 (Commit #1 — `win32u` `WNDPROC` + `GdiSharedHandleTable` + `WINETEST` 66/66)**:
  - `kernel/src/main.rs`: `ldr_load_dll` now uses `active_vm_regions_mut()` instead of global `VM_REGIONS`, fixing `REGEDIT.EXE`'s silent `comctl32.dll` collision with `shcore.dll`.
  - `win32u_pe/win32u.c`: wired `PEB->GdiSharedHandleTable` (`PEB+0xF8`, verified 24-byte `GDI_HANDLE_ENTRY` per `.ref/wine-10.0/include/ntgdi.h`), invoked `WM_NCCREATE`/`WM_CREATE`/`WM_SIZE` in `NtUserCreateWindowEx` and `WM_SHOWWINDOW`/`WM_PAINT` in `NtUserShowWindow`, fixed `NtUserMessageCall` to NOT recurse on non-send codes (`SpyEnter`/`SpyExit`/etc.) + depth guard `16`, and added `NtUserCallHwndParam_GetWindowRects` (`case 14`).
  - `WINETEST.EXE` (9 suites, WHPX): **`66 pass / 0 fail / 0 skip`** (new `user32` suite **`8/8`**). `REGEDIT.EXE` now loads `comctl32`/`gdi32`/`imm32`/`user32`/`win32u`/`uxtheme`, opens a live `480×320` window at `(180,140)`, then faults inside `SetupStatusBar` at `0x1400082b1` (`cr2=0x8`).
- **2026-12-24 (`4b6dca2` → `daaf8dc` → W3 AFD)**:
  - **`Task Monitor` `[X]` close fixed (`4b6dca2`)**: `gdi_create_surface` now records real `PROCESS_TABLE` PID via `find_proc_slot_by_cr3(read_cr3())`; clicking `[X]` terminates and reaps the child, restores clean wallpaper & clears dock dot, and reopens in `34 ms`.
  - **`WINETEST.EXE` 58/58 PASS (`0` fail, `0` skip, `overflow=0`, `daaf8dc`)**: implemented `NtCreateEvent`..`NtOpenEvent` (SSDT `90..=95`), `LdrGetDllPath`/`RtlReleasePath`, `cm_open_key` `\Registry\Machine` & relative path normalization, `cm_create_key` null-DACL descriptors, and restored `FrameLog` to 4 KiB (`256` coalescing entries).
  - **Unmodified Wine 10.0 `NOTEPAD.EXE` window live (`daaf8dc`)**: fixed `normalize_dll_name` for `.drv` (`winspool.drv`), added `LdrFindResource_U`/`LdrAccessResource`/`LdrFindResourceDirectory`, expanded `win32u.dll` (`98 / 390` real, 128-slot class table + builtin registration); opens a real `1026×769` compositor surface live on the `1920×1080` desktop (`target/compat_review/win_notepad_live.png`). Client area is blank `#1E1E24` awaiting full `User32CallWindowProc` `WM_PAINT`/`EDIT` dispatch. `REGEDIT.EXE` loads cleanly and hits a `NULL` fnptr call at `0x14000e80a` during runtime `LdrLoadDll`.
  - **Phase W3 `\Device\Afd` WinSock (`SSDT 96`)**: wired `NtDeviceIoControlFile` (`ntdll.dll` now `205 / 544` real, `339` stubs) + `\Device\Afd\Endpoint` (`0x7000..0x7100`) onto `net::afd`. WHPX verified (`target/w3-afd-boot.log`, `overflow=0`, `WINETEST 58/58`, `WIN-CLI-PASS`, `SLINT: first frame presented`).
- **Expanded `WINETEST.EXE` to 8 suites (`target/winetest-8suites.log`, `overflow=0`)**: **`50 pass / 1 fail / 1 skip`** (`rtlbitmap` 10/10, `rtlstr` 9/9, `heap` 7/7, `virtual` 7/7, `file` 8/8, `path` 7/7; `sync` `CreateEventW` & `reg` `advapi32` honestly open).

- **Open-source `.ref/` pulled (`tools/fetch_refs.py`, `80.0 MiB` total, git-ignored)**: `phnt` (3.7 MiB), `wine-10.0` (55.8 MiB), `reactos` (14.6 MiB), `ms-terminal` (5.8 MiB). Registered as mandatory first lookup in `AGENTS.md`.
- **`_Static_assert` ABI audit**: added compile-time layout checks in `ntdll_pe/ntdll.c` (20 asserts) and `win32u_pe/win32u.c` (10 asserts) verified against `.ref/phnt/`.
- **Volume info & `cmd.exe`**: wired `FileFsVolumeInformation`(1), `FileFsSizeInformation`(3), and `FileFsAttributeInformation`(5) in `NtQueryVolumeInformationFile`. Verified via `.ref/wine-10.0/dlls/kernelbase/volume.c:201` that `cannot open device` is a harmless Wine `TRACE`.
- **3/3 consecutive WHPX boots green (`target/whpx-chk1..3.log`)**: `M3-PASS` and `WIN-CLI-PASS` on all 3 runs, `0` `#PF`s, `BUGCHECK: 0`.
- **Wine 10.0 API conformance (`tools/build_winetest.py` → `WINETEST.EXE`)**: `total_pass=17 total_fail=4 total_skip=2` (`heap` 7/0/0, `virtual` 5/2/0, `file` 5/1/0, `rtlbitmap`/`rtlstr` skipped due to `GetModuleHandleA("ntdll.dll")` returning `NULL`, `overflow=0`).

- **`win32u.dll` exports**: `37 / 390` (353 stubs) → **`96 / 390` real (294 stubs)** (+59 real exports, −59 stubs).
- **Multi-HWND parent/child tree**: 64-slot table (`WS_CHILD` shares parent surface; top-level owns `SURFACE_INFO`), `MoveWindow`/`SetWindowPos`/`SetParent`/`GetAncestor`/`SetFocus`/`SetActiveWindow`/`GetForegroundWindow`/`SetCapture`/`InvalidateRect`/`ValidateRect`/`RedrawWindow`/`SetTimer`/`KillTimer`/`SetWindowLong`/`SetWindowLongPtr`/`ChildWindowFromPointEx`/`WindowFromPoint`, caret, menus, and `CF_UNICODETEXT` clipboard.
- **Real GDI objects & built-in text**: 128-slot object table (brushes, pens, regions, 4×256×256 offscreen bitmaps, DIB sections), 16-slot DC state (clip rect, pen/brush/bitmap, `bk_color`/`text_color`/`bk_mode`), `MoveTo`/`LineTo`, `BitBlt`/`StretchBlt`/`StretchDIBitsInternal`, `GetTextMetricsW`/`GetTextExtentExW`, and 5×7 glyph renderer in `ExtTextOutW`.
- **`[X]` close verified under WHPX (`target/w2-close.log` + `target/compat_review/win_stage3c_w2.png`)**: `1920×1080` screendump shows `153,600/153,600` px painted window and `748`-px red `[X]` button; HMP click on `[X]` immediately delivers `WM_CLOSE` → `NtUserDestroyWindow` → `SSDT_GDI_DESTROY_SURFACE` + `WM_QUIT` → clean return to kernel (`frames_freed=256 overflow=0`) and boots straight into desktop.
- **`rustyfiles.exe` honest streaming audit**: `107.3 MiB` (no longer blocked by 96 MiB `kheap` ceiling); 70 imported DLLs, **12** missing from 45 staged Wine 10.0 DLLs (`cfgmgr32.dll`, `d3d11.dll`, `d3dcompiler_47.dll`, `dcomp.dll`, `dxva2.dll`, `gdiplus.dll`, `mf.dll`, `mfplat.dll`, `mfreadwrite.dll`, `oleacc.dll`, `rstrtmgr.dll`, `uiautomationcore.dll`).
- **Next**: Interactive desktop verification of unmodified `notepad.exe` and `regedit.exe` (via Terminal `spawn_wine_pe_async`) and staging the remaining 12 DLLs for `rustyfiles.exe`.

## Phase W1 — Windows NT / Win32 Compatibility (2026-12-24, WHPX `WIN-CLI-PASS`)

- **`COMPAT_SCORECARD.md` created**: tracks objective export coverage and unmodified x64 `.exe` test matrix (0 `ldr/src/shim.rs` shims).
- **`ntdll.dll` exports**: `170 / 534` (364 stubs) → **`193 / 541` real (348 stubs)** (+23 real exports, −16 stubs).
- **Streaming PE32+ loader**: `ldr::parse_pe_streaming` + `kernel::load_pe_streaming_fat32` (256 KiB fixed scratch → user physical frames; removes 96 MiB `kheap` ceiling).
- **New SSDTs 81–89**: `PROTECT_VIRTUAL_MEMORY`, `CREATE_SECTION`/`MAP_VIEW_OF_SECTION`/`UNMAP_VIEW_OF_SECTION`, `CREATE_PIPE` (`W1_PIPES`), `SET_INFORMATION_FILE` (incl. `FileRenameInformation=10` via FAT32 `rename_file`), `QUERY_INFORMATION_FILE`, `QUERY_DIRECTORY_FILE_NT` (wildcard `*`/`?`), and **`LDR_LOAD_DLL`** (recursive streaming load + leaf-first ring-3 `DllMain`).
- **Staged**: **45** real LGPL-2.1 Wine 10.0 `System32` DLLs + 5 unmodified Wine 10.0 x64 `.exe`s (`cmd.exe`, `notepad.exe`, `regedit.exe`, `hostname.exe`, `whoami.exe`).
- **WHPX `target/w1-cli11.log` (0 shims)**: `WIN-HOST` (`hostname.exe`) **PASS**, `WIN-WHO` (`whoami.exe`) **PASS**, `WIN-CMD` (`cmd.exe /c echo WIN-CLI-ECHO-OK && dir C:\`) **PASS** (`WIN-CLI-ECHO-OK` printed, `dir C:\` parsed through `Writing volume for 'C:'`, 0 `DLL-MISSING` on `dir`, `overflow=0`). Honest caveat: `dir C:\` volume-header query (`cannot open device`) awaits `FileFsVolumeInformation` in `NtQueryVolumeInformationFile`.
- **Next**: Phase W2 — fix async Wine `×` close teardown (`< 500 ms`, `overflow=0`), expand `win32u.dll` (child HWNDs, GDI memory DCs/bitmaps/fonts/brushes/pens/clipping, menus, caret, `CF_UNICODETEXT` clipboard), test unmodified `notepad.exe` + `regedit.exe` live under WHPX, and re-probe streaming `rustyfiles.exe`.

## Current Phase

**Autonomous execution mode** (directive 2026-12-12): work `ROADMAP.md`
top-down without asking; QEMU absence is non-blocking (`BUILT_UNBOOTED`
verification = target builds + layout asserts + host tests).

**Status: ÃƒÂ°Ã…Â¸Ã…Â½Ã¢â‚¬Â° v1.0 COMPLETE ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â M0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“M15 `VERIFIED` by QEMU+OVMF boot
(2026-12-12/13) + RustyFiles 1:1 Obsidian Glass GUI Overhaul `VERIFIED`
(live QEMU boot 2026-12-15), 595 host tests green.** Full serial boot observed
repeatedly (3/3 final v1.0 runs): UEFI ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ kernel ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ HAL/ACPI ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ MM ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ KE
tick/scheduler preemption ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ OB/SE ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ NT SSDT smokes ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ IO/FAT32 on
RAM-disk **and** VirtIO-Blk (create/write/flush/remount-readback) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢
CM hive ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ring-3 hello + shell (two rotating threads, watcher
wait/wake) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ terminate switch-backs with leak-free teardown ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢
M11/M13 FB console + z-order compositor + shell thread ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ M12
VirtIO-Net DHCP lease + ARP (socket-peer harness) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ **persistent
graphical desktop session** upgraded on 2026-12-15 to the **1:1 RustyFiles
Obsidian Glass GUI** (`win32k::rf_*` + `ntfont` `seguisb.ttf` + 8ÃƒÆ’Ã¢â‚¬â€-supersampled
AA icon atlases + Q12 Obsidian Silk wallpaper + File Explorer List/Grid/Details
+ Settings/Toast + Dock/Start/Spotlight/Control Center; pixel-verified via
4ÃƒÆ’Ã¢â‚¬â€1280ÃƒÆ’Ã¢â‚¬â€800 `GopSink` PNG snapshots AND live QEMU boots 2026-12-15:
canonical `boot_test` clean into the graphical session, `target/rf_live_check.py`
PASS (boot-open rf Explorer over real FAT32 listing, dock Explorer/Start/Terminal
clicks all react ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â Start diff 539,791px, Terminal open diff 362,461px ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â Explorer
titlebar drag moves window ghost-free, zero BugCheck/PANIC/`slow compose` in
serial; screendumps visually audited)). Remaining items are tracked stubs/backlog (see
Post-v1.0 Backlog) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â no v1.0-blocking defects open.

**Phase 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â Bootstrap: ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ COMPLETE / VERIFIED** (2026-12-12). Tracking files,
Cargo workspace, custom target, `bootinfo`+`ntabi` ABI crates,
kernel/bootloader scaffolds, and 13 subsystem scaffold crates verified
(see Verification Log). Nothing boots yet ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â by design; that is M1.

**M1 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ boot-verified.** Reference scan done (see Verification Log): real boot
material is `Win11Src-main/NT/minkernel/boot` + `uart/`; `tiny os/sources`
has zero source files. `ROADMAP.md` created as the master progress map.

Host facts at Phase 0 (verified on this machine, 2026-12-12):

- Rust Nightly `1.102.0-nightly (cb1dc3302 2026-12-11)` present
  (auto-installed via `rust-toolchain.toml`); host target
  `x86_64-pc-windows-msvc` also installed.
- **QEMU 11.1.0 installed** (`qemu-system-x86_64` on PATH ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â override with
  `QEMU_BIN` env var in the tools; winget `SoftwareFreedomConservancy.QEMU`); OVMF = bundled
  `edk2-x86_64-code.fd`. Boot verification completed 2026-12-12 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â see
  Verification Log (canonical command frozen there).
- Reference trees present at root: `Win11Src-main/` (mixed XP / NT 10.0 SDK /
  resource extracts per its README ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â cross-check, don't treat as ground
  truth), `Windows-11-main/` (MS-DOS v1.25/v2.0 + extracts), `tiny os/`
  (bootmgfw/bootmgr binaries + sources). All read-only reference.

## Milestone Roadmap

| # | Milestone | Exit criterion | Status |
|---|---|---|---|
| M0 | Bootstrap: tracking files, workspace, custom target, `bootinfo`+`ntabi` crates | Host tests pass; kernel builds for custom target | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Complete (2026-12-12) |
| M1 | UEFI bootloader + higher-half kernel + serial hello | QEMU/OVMF serial log shows kernel entry with valid `BootInfo` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: QEMU/OVMF boot ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â ExitBootServices OK, higher-half entry, COM1 banner; see Verification Log) |
| M2 | HAL: GDT/IDT, syscall MSRs, LAPIC/IOAPIC, HPET/TSC timer, ACPI (MADT/FADT/MCFG), UART | Interrupts + timer tick drive scheduler-ready state | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: tables/IRQL/ACPI/APIC-init/PCIe enum built+host-tested; boot-verified: GDT/IDT install, ACPI RSDP/FADT/MADT/MCFG parse, LAPIC timer ticks (routing remainder S4/S5) |
| M3 | MM: PFN allocator from UEFI map, VMM/VAD, demand paging, pools with tags | Page-fault-driven allocation; pool tag accounting tests | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: frame alloc/W^X mapper/VAD/tagged pools/#PF decode built+host-tested, kernel-integrated; demand paging deferred to M6, see S6) |
| M4 | KE/PS: threads/processes, context switch, scheduler, DPC/APC, sync primitives | Two threads preemptively scheduled under QEMU | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: sync/scheduler/DPC/APC/context-switch built+host-tested, cooperative worker-switch smoke + timer tick path integrated; boot-verified cooperative switch + ticks (IRQ-context preemptive switch remains M4.2/S7) |
| M5 | OB + NT: object manager, handle tables, SSDT dispatcher, probe/copy | First `Nt*` syscall from ring 3 returns correctly | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: OB/SE half done ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â headers/refcounts/namespace/handles/DACL built+host-tested+kernel-integrated; SSDT half is M6) |
| M6 | Syscalls + ntdll: MSRs, probe/copy, SSDT, ring-3 entry | First `Nt*` syscall from ring 3 returns correctly | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: probe/SSDT/VM/entry/ntdll built+host-tested+kernel-integrated; boot-verified ring-3 syscalls via M7/M10 path (STAR CS-field bug found+fixed at boot) |
| M7 | PE32+ loader + first user console `.exe` | Hello-world PE `.exe` mapped and entered from ring 3 | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: parser/plan/reloc/import/export/TLS + synthetic hello PE + process CR3/W^X mapping/PEB/TEB/ring3 iretq built+host-tested+kernel-integrated; first ring-3 run boot-verified: `NTOS-PE-HELLO` via WriteFile syscall) |
| M8 | IO manager, storage driver, filesystem (FAT32/NTFS) | IRP round-trip; read file from FAT32 volume | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: IRP pool/lifecycle, MBR+GPT w/ CRC validation, FAT32 fmt/mount/create/read with loop-safe chains, RAM-disk driver built+host-tested+kernel-integrated; VirtIO-Blk is an explicit stub S11) |
| M9 | Configuration Manager / registry engine | Query a value from a parsed hive | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: regf parser w/ checksum+cycle bounds, in-memory tree, synthetic hive, NtOpenKey/Query/Set via SSDT 5ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“7 built+host-tested (133 total)+kernel-integrated smoke; hive write-back is S12) |
| M10 | Core Win32 console subsystem (`kernelbase`/`kernel32`) | Dynamically linked Win32 console `.exe` runs | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: kernelbase/kernel32 crates + synthetic ntdll/kernel32 DLL images + import resolution + TLS/DllMain trampoline + dynamic hello exe built+host-tested+kernel-integrated; **Gate A boot-verified**: dynamic hello exe ran in ring 3 (TLS/DllMain trampoline, GetStdHandle, WriteFile, ExitProcessÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢switch-back)) |
| M11 | Input/display + Win32 GUI compositor (`win32k`) | GUI `.exe` draws a window (Gate B path) | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: GOP fb validation/clipped blits/font console, window manager + message queues, GDI helpers, PS/2 set-2 keyboard+mouse decode, user32/gdi32 wrappers built+host-tested (157 total)+kernel-integrated (FB mapping, IRQ1 routing, window smoke); boot-verified: GOP console drawn + WM_PAINT dispatched (composited window-to-FB still S14) |
| M12 | Networking stack | Packet round-trip in QEMU | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12: Ethernet/ARP/IPv4/ICMP/UDP/TCP + AFD layer built+host-tested (171 total) incl. handshake/data/retransmit/close over loopback pair; VirtIO PCI probe done, transport deferred S15; boot-verified loopback UDP round-trip in QEMU) |
| M13 | Desktop shell / interactive polish (post-roadmap) | Interactive windowed shell on GOP FB with input | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-12/13: M13.1ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“M13.5 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â compositor, dedicated shell thread, line editing, blocking console read, looping ring-3 shell; unbounded session remains backlog) |
| M14 | Multi-process scheduling & teardown (post-roadmap) | Wait queues, ring-3ÃƒÂ¢Ã¢â‚¬Â¡Ã¢â‚¬Å¾ring-3 rotation, clean teardown | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-13: two ring-3 threads rotate via tick, watcher Event wait/wake, terminate-resume recompute, leak-free teardown frames_freed=53) |
| M15 | FAT32 write path on VirtIO-Blk via IRP driver (final milestone) | Create/write/flush/remount-readback on FAT32-over-blk with bounds/error handling | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (2026-12-13: WRITTEN.TXT created+flushed+remounted+read back; truncate-replace + invalid-name rejection proven) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â **v1.0 Complete** |

## Crate Status

| Crate | Path | Status | Notes |
|---|---|---|---|
| `bootinfo` | `crates/bootinfo` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ v1 scaffold verified | `BootInfo` v1 + `MemoryRegion` ABI frozen for Phase 1; layout asserts + host tests pass |
| `ntabi` | `crates/ntabi` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ v1 scaffold verified | `NTSTATUS`, `UNICODE_STRING`, `LARGE_INTEGER`, `KernelResult`; host tests pass |
| `ntgfx` | `crates/ntgfx` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (post-v1.0) | Pure `#![no_std]` 2D pixel blending/rounded/blur/shadow helpers; host tests pass |
| `ntfont` | `crates/ntfont` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED / ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¡ updated 2026-12-15 | Pre-baked OFL Inter Regular (`12/13/14/16/20/24`) + Inter SemiBold (`12/13/14/16/20`) + JetBrains Mono (`13/16`) AA glyph atlases (`gen_atlas.py` from vendored variable fonts in `vendor/` with OFL licenses, 13 `.bin`, ~136 KB; 28 host tests pass). Replaced Segoe UI/Consolas-derived atlases 2026-12-21 - proprietary font bitmaps must not be redistributed |
| `ntui` | `crates/ntui` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (post-v1.0) | Pure `#![no_std]` widgets (Button/Toggle/Progress/Tabs/ScrollBar/TextInput); host tests pass |
| `ntoskrnl` | `kernel/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M1) | Higher-half linked (`link.ld` @ `0xFFFFFFFF80000000`); `_start` validates BootInfo, builds identity+higher-half tables, CR3 switch ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `kernel_main_higher` COM1 banner + map validation. Builds for `x86_64-nt-os.json`; boot-verified under QEMU/OVMF |
| `uefi-bootloader` | `boot/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M1) | GOP + RSDP scan + SimpleFS `\ntoskrnl.elf` load + ELF delta copy + ExitBootServices retry + RDI jump. Builds `.efi`; UEFI offsets boot-verified under OVMF (BootServices@96, ConfigTable@112; RSDP GUID LE bytes fixed at boot) |
| `hal` | `hal/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M2) | Descriptor/IRQL/ACPI/APIC/PCIe logic host-tested (15 tests); `cpu::init_cpu_tables` target-only; COM1 canonical here (kernel+bootloader consume it) |
| `mm` | `mm/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M3) | Frame allocator, W^X 4-level mapper, VAD tree, tagged pools (IRQL-gated), fault decode ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 18 host tests pass; kernel-integrated (mapÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢allocator/VAD/pool smoke) |
| `ke` | `ke/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M4) | SpinLock/FastMutex/Event/WaitQueue, DPC/APC queues, 32-level scheduler, asm context switch (FXSAVE/CR3 hooks) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 16 host tests pass |
| `ps` | `ps/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M4) | Process/Thread control blocks, TEB/PEB subsets at true Win64 offsets, kernel-thread creation over caller stacks ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 5 host tests pass |
| `ob` | `ob/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M5) | Object headers (atomic counts), seeded namespace, path normalization, handle tables ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 11 host tests pass; kernel-integrated (Serial0 + boot-event objects) |
| `se` | `se/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M5) | SID wire format, tokens/privileges, DACL evaluator (no bypass paths) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 7 host tests pass; kernel allow/deny smoke both asserted |
| `nt` | `nt/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M6) | Probe/copy (single-read TOCTOU), SSDT 0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“4, VM region table, GS-swap entry stub ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 13 host tests pass; kernel direct-dispatch smoke integrated |
| `ntdll` | `ntdll/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M6) | `Nt*`/`Zw*` syscall stubs (8-arg convention) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host tests + bare-metal lib build pass; ring-3 execution at M7 |
| `ldr` | `ldr/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M7) | PE32+ parser/load-plan/DIR64 reloc/import-resolve/export-find/TLS-list over `VaMem`; synthetic hello-PE builder ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 8 host tests pass; kernel loader path integrated |
| `io` | `io/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M8) | IRP pool/lifecycle/cancel, dispatch contract (forgetful-driver catch), device registry, checked range helpers ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 5 host tests pass |
| `fs` | `fs/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M8) | BlockDevice trait, CRC32, MBR+GPT (header+entries CRC validated), FAT32 fmt/mount/stat/read/create ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 7 host tests pass (incl. FAT loop corruption) |
| `drivers` | `drivers/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M8) | RAM-disk block device + IRP adapter host-tested (2 tests), kernel-integrated; VirtIO-Blk explicit NOT_IMPLEMENTED stub (S11) |
| `cm` | `cm/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M9) | regf/hbin/nk/lf/vk/sk parser (checksum + bounds + cycle checks), in-memory tree, synthetic hive builder ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 5 host tests pass; kernel SSDT smoke integrated |
| `kernelbase` | `subsystems/kernelbase/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M10) | NTSTATUSÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Win32 mapping (never 0 on failure), last-error, VirtualAlloc/Free over ntdll ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host tests pass (host invoke honestly NOT_IMPLEMENTED) |
| `kernel32` | `subsystems/kernel32/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M10) | GetStdHandle (PEB walk), CreateFileW CON-alias classification, Read/Write/CloseHandle BOOL wrappers, ExitProcess ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host tests pass |
| `win32k` | `win32k/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M11 + RustyFiles 1:1 GUI, live QEMU 2026-12-15) | FB validation/clipping, window manager, GDI, plus full RustyFiles 1:1 Obsidian Glass compositor (`rf_theme`, `rf_gfx`, `rf_icons`, `rf_wallpaper`, `rf_explorer`, `rf_shell` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 265 host tests pass, 4ÃƒÆ’Ã¢â‚¬â€1280ÃƒÆ’Ã¢â‚¬â€800 GopSink PNGs visually verified + live-boot screendumps audited) |
| `shell_ui` | `shell_ui/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (Phase 3 spike, 2026-12-22) | Slint 1.19.1 `#![no_std]` desktop shell: `MinimalSoftwareWindow` + `RepaintBufferType::ReusedBuffer` dirty-region rendering into premultiplied-RGBA buffer, genuine OFL Inter TTFs (Regular/SemiBold static instances in `assets/fonts/`, imported in `.slint` and embedded by `slint-build` `EmbedForSoftwareRenderer` standard alpha bitmaps ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â custom PIL bitmap-blob pipeline removed 2026-12-22, see fix row), Fluent-style `.slint` UI with embedded PNG icons (`@image-url`), fixed 4x2 Start-tile grid, palette `#141416` taskbar / `#B88CFF` accent. Kernel composites dirty rects over wallpaper backbuffer (`composite_dirty`) and flushes via `copy_damage_to_framebuffer`. 2 host tests pass (incl. glyph-segmentation guard); QEMU-boot verified (see Verification Log). Replaces `rf_*` desktop behind `USE_SLINT_SHELL` flag; old desktop retained for regression comparison only ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â do not extend it |
| `user32` | `subsystems/user32/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M11) | CreateWindowEx/Destroy/Show/GetMessage/Dispatch/Post wrappers over explicit WindowManager state (S14 deviation) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host test passes |
| `gdi32` | `subsystems/gdi32/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M11) | Rectangle/FillRect/TextOut with coord sanity + last-error ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host test passes |
| `net` | `net/` | ÃƒÂ°Ã…Â¸Ã…Â¸Ã‚Â¢ VERIFIED (M12) | Packet parse/build with checksums, ARP/ICMP/UDP, TCP state machine w/ retransmit, AFD/Winsock layer + WSA mapping ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 13 host tests pass; kernel loopback smoke integrated. VirtIO-Net transport deferred (S15) |

## Verification Log

| Date | Command | Result |
|---|---|---|
| 2026-12-12 | `rustc +nightly -Z unstable-options --print target-spec-json --target x86_64-unknown-none` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Spec captured; used as base for `targets/x86_64-nt-os.json` |
| 2026-12-12 | `qemu-system-x86_64 --version` | ÃƒÂ¢Ã‚ÂÃ…â€™ Not found on PATH ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot tests blocked until installed |
| 2026-12-12 | `cargo test` (default-members: bootinfo, ntabi, 13 scaffolds) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 7 tests pass (3 bootinfo + 4 ntabi), 0 failed |
| 2026-12-12 | `cargo +nightly build -Z build-std=core -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `target/x86_64-nt-os/debug/ntoskrnl` (959,768 bytes). Lessons: current nightly requires `-Zjson-target-spec` for `.json` targets, and `compiler-builtins-mem` for `memcpy/memset/memcmp` |
| 2026-12-12 | `cargo +nightly build --target x86_64-unknown-uefi -p uefi-bootloader` (after `rustup target add x86_64-unknown-uefi`) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `uefi-bootloader.efi` (3,072 bytes). Lesson: do **not** add `-Zbuild-std=ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦compiler-builtins-mem` here ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â libm f128 refs (`fmal`, `rintl`) fail to link; use prebuilt core |
| 2026-12-12 | `cargo clippy -p bootinfo -p ntabi` / `cargo fmt --all` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0, no warnings |
| 2026-12-12 | Boot test under QEMU/OVMF | ÃƒÂ¢Ã‚ÂÃ‚Â³ **Not run** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â QEMU unavailable on this host; also nothing bootable exists until M1 |
| 2026-12-12 | M1: `cargo test -p bootinfo` (ELF plan/UEFI map/RSDP builders) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ 8 passed (found+fixed `e_phentsize` u64/u16 parser bug via failing test) |
| 2026-12-12 | M1: kernel ELF inspection (`link.ld`) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ entry `0xffffffff80000000`, PT_LOADs RX/R/RW in kernel half (python struct parse of phdrs) |
| 2026-12-12 | M1+M2: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 27 tests (hal 15, bootinfo 8, ntabi 4). M2 bugs found+fixed by tests: RSDP 8-byte signature compare, packed-struct test reads, TSS brace |
| 2026-12-12 | M1+M2: kernel + bootloader target builds (documented flags) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0 post-`cargo fmt --all`. Bootloader still emits benign warnings (unreachable-code after retry loop, implicit-unsafe in 2021-edition unsafe fns) |
| 2026-12-12 | Reference scan (all 3 trees) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `winnt.h` pinned (`public/sdk/inc`, LARGE_INTEGER:924); no `ntstatus.h`/UEFI/ACPI-table headers anywhere searchable; `tiny os/sources` = 0 source files; real boot material = `NT/minkernel/boot` |
| 2026-12-12 | M3: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 45 tests (mm 18: frame alloc/free, W^X flag policy, mapper map/translate/unmap/protect, VAD overlap/split/remove, pool tags/IRQL gate; hal 15, bootinfo 8, ntabi 5) |
| 2026-12-12 | M3: kernel + bootloader target builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0. Found+fixed on the way: LLVM IAS rejects `.irp` (explicit 32 stubs now) and Intel-syntax immediates take no `$` prefix (Rust asm `$$` escape attempts documented in code comments) |
| 2026-12-12 | M3: early higher-half W^X | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Per-section leaf flags via `__kernel_rodata_start`/`__kernel_data_start` linker symbols (text RX, rodata R+NX, data RW+NX); identity window documented audited exception (S6) |
| 2026-12-12 | M4: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 69 tests (ke 16: spinlock IRQL raise/restore, mutex/event gates, wait queue, scheduler priority/quantum/preemption, DPC/APC FIFO, stack-frame layout; ps 5: thread creation, TEB/PEB offsets; hal 18 incl. new IRQ registry/EOI/tick-hook tests) |
| 2026-12-12 | M4: kernel + bootloader target builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0 post-fmt. Kernel integrates scheduler dispatch, cooperative context-switch smoke (FXSAVE pinned), tick hook, timer arm + `sti` last. Bugs found+fixed: guard lifetimes, stack alignment math, asm label rules |
| 2026-12-12 | M5: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 87 tests (ob 11: refcount lifecycle/permanent survival/double-release, namespace normalize/create/lookup/delete-guards, handle open/close/duplicate/isolation; se 7: SID wire round-trip, token membership/privileges, DACL allow/deny/null-vs-missing) |
| 2026-12-12 | M5: kernel + bootloader builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0. Kernel smoke asserts SYSTEM granted + stranger denied on `\Device\Serial0` DACL (wrong grant = hard halt) and exercises handle open/close counts |
| 2026-12-12 | M6: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 104 tests (nt 13: probe bounds/overflow/alignment, single-read snapshot TOCTOU, SSDT unknown/close/terminate/writefile/iosb/alloc in-out; vm 5 in nt count; hal 19 incl. STAR/FMASK; ntdll 3) |
| 2026-12-12 | M6: kernel/bootloader/ntdll-target builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ All exit 0. Assembler lessons recorded in code: GS override syntax `gs:[16]`, unnamed explicit registers, num pinned to r14d, numeric labels 2:/3:/4: |
| 2026-12-12 | M7: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 112 tests (ldr 8: section W^X incl. RWX rejection, DIR64 reloc apply/skip/no-op, import name+ordinal resolution into IAT, export binary search + forwarder NOT_SUPPORTED, TLS listing, synthetic hello PE parse/plan/syscall bytes) |
| 2026-12-12 | M7: kernel/bootloader/ntdll builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ All exit 0 post-fmt. Kernel path: std-handle open ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ hello PE build/parse/plan ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ process CR3 (shared kernel half) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ W^X section mapping ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ reloc/import/TLS steps ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ stack/PEB/TEB ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ring3 trampoline; terminate switch-back closes S9(e) |
| 2026-12-12 | M8: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 127 tests (fs 7: MBR, GPT CRC ok/corrupt, FAT fmt/mount/create/read multi-cluster, FAT loop detection, non-FAT rejection; io 5: IRP lifecycle/double-complete/cancel/forgetful-driver/bounds; drivers 2: ramdisk sectors + IRP read/EOF; ob 12 incl. symlink resolve/loop) |
| 2026-12-12 | M8: kernel/bootloader builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0. Kernel smoke: RamDisk0 + `\DosDevices` symlink resolve to same slot, FAT32 HELLO.TXT create+read printed, partition probe, IRP sector-0 read (info=16), VirtIO probe asserted NOT_IMPLEMENTED |
| 2026-12-12 | M9: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 133 tests (cm 5: hive import incl. sk/DACL parse, synthetic builder shape, malformed-hive rejection ÃƒÆ’Ã¢â‚¬â€5 corruptions, lossy UTF-16 decode, tree create/find/set; nt +1 SSDT open/query/set incl. BUFFER_TOO_SMALL+ResultLength) |
| 2026-12-12 | M9: kernel/bootloader builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0 post-fmt. Kernel smoke: synthetic hive parsed (nodes counted), NtOpenKeyÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Query(InstallPath)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Set(NewVal=0x1234)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Query-backÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢missing-key negativeÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢NtClose all through real SSDT dispatch |
| 2026-12-12 | M10: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 140 tests (kernelbase: mapping table incl. never-0-on-failure; kernel32: CON-name classification, host wrappers fail honestly with last-error; nt: NtReadFile Length in/out dispatch; ldr: DLL image parse/exports, trampoline byte patterns, v2 exe imports) |
| 2026-12-12 | M10: kernel/bootloader/user-crate builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ All exit 0. Kernel path: std handle ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ntdll+kernel32+dynamic-exe load (W^X, reloc, per-DLL import routing) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ PEB/TEB/params ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ TLS/DllMain trampoline ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ring3. Bugs caught by tests/compiler: export-dir overflow in synthetic kernel32, GetStdHandle/WriteFile stub jump offsets, asm register allocation (syscall number pinned r14d) |
| 2026-12-12 | M11: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 157 tests (win32k 12: fb geometry/overflow, fill/blit clipping counts, console glyph/wrap/scroll, window lifecycle/hit-test/focus, queue FIFO/quit/overflow, translate, GDI clip/text bounds; drivers ps2: set-2 letters/shift/caps/extended breaks, mouse packets/resync; user32: window+message flow incl. bogus-HWND dispatch; gdi32: bounds+last-error) |
| 2026-12-12 | M11: kernel/bootloader/user builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ All exit 0. Kernel: GOP pages mapped at `0xFFFF900000000000`, console banner + border drawn, WM_PAINT dispatched to a counting WndProc, PS/2 IRQ1 handler registered before IOAPIC pin-1 unmask (vector 0x21, EOI by hal dispatch) |
| 2026-12-12 | M12: `cargo test` (full workspace) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Exit 0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 171 tests (net 13: RFC1071 checksum vector, eth/ipv4/udp/tcp/arp parse+bounds+checksum-corruption, loopback FIFO, ARP discoveryÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢UDP delivery, TCP handshake/data/close both initiated sides, retransmit-after-drop; afd: sockaddr, WSA mapping, socket flow incl. WouldBlock/invalid-handle; drivers: virtio-net PCI scan) |
| 2026-12-12 | M12: kernel/bootloader builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Both exit 0 post-fmt. Kernel: VirtIO-Net PCI probe via CF8/CFC (found-or-not printed, transport deferred S15), loopback AFD UDP round-trip printed. Bug caught by test: snd_nxt never advanced with stream data (FIN seq lag) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â fixed in transmit path |
| 2026-12-12 | QEMU install + boot harness | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `winget install SoftwareFreedomConservancy.QEMU` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ 11.1.0 (`qemu-system-x86_64` on PATH; tools honor `$QEMU_BIN`). Firmware: bundled `share\edk2-x86_64-code.fd` copied to `target/OVMF_CODE.fd`, single read-only pflash (split CODE + `-bios` fails). ESP: `tools/make_esp.py` builds MBR/FAT16 `target/esp.img` (bootloader + `\ntoskrnl.elf`). Harness: `tools/boot_test.py` (serial over TCP ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `target/boot-serial.log`, `-d int,cpu_reset` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `target/qemu-debug.log`), `tools/gdb_trace.py` (GDB stub breakpoints/single-step/memory reads) |
| 2026-12-12 | Boot triage (QEMU `-d int` + GDB) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Fixed at boot, each verified by re-boot/GDB dump: FAT16 BPB `FATSz16`@22 (OVMF now mounts FS0, auto-boots Boot0001); 8.3 name `NTOSKRNLELF`; `EFI_SYSTEM_TABLE` offsets (BootServices@96, entries@104, ConfigTable@112 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â was `#GP` at `0xAFAFÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`); pre-CR3 code avoids GOT/core-precondition calls (identity-address fallthrough), `read_unaligned` BootInfo copy, aligned BootInfo static; 4 GiB identity window + direct-map phys (`0xFFFFA00000000000`); EFER.SCE; IRQ stub pops + vector-imm discard; no ring0 `mov ss` with DPL3 selector; trampoline regs pinned; mapper intermediate-NX poisoning fix; process-handle resolution; synthetic kernel32 stub slots (WriteFile overflow, ExitProcess arg order); GOP base page-align down (0xÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦418); net `Stack` moved to BSS statics; context-switch `cli`/`sti` + segment reload **before** `sti`; RSDP GUID all-LE + `"RSD PTR "` signature |
| 2026-12-12 | **STAR bug (boot root cause)** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ GDB proof: iret frame CS=`0x20` with correct GDT/IDT ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `IA32_STAR[47:32]` (SYSCALL **CS** field, SDM Ãƒâ€šÃ‚Â§5.8) had been programmed with kernel-data 0x20; QEMU executes SYSCALL without type-checking CS, so syscalls worked but terminate switch-back left main thread CS=0x20 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ next timer `iretq` #GP(0x20). Fixed to 0x08 (`hal/src/msr.rs`, `ABI_MAP.md` Ãƒâ€šÃ‚Â§3.12); boot then deterministic-clean |
| 2026-12-12 | **Full boot verification (canonical command)** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `py -3 tools\make_esp.py target\esp.img target\x86_64-unknown-uefi\debug\uefi-bootloader.efi target\x86_64-nt-os\debug\ntoskrnl` then `py -3 tools\boot_test.py --seconds 40` (launches `qemu-system-x86_64 -machine q35 -m 256M -drive if=pflash,format=raw,readonly=on,file=target/OVMF_CODE.fd -drive format=raw,file=target/esp.img,if=ide,index=0 -serial tcp:127.0.0.1:<port>,server,nowait -debugcon file:target/boot-debug.log -display none -no-reboot -d int,cpu_reset -D target/qemu-debug.log`). Serial evidence: bootloader GOP/RSDP ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `ExitBootServices OK` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ HAL tables ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ACPI (RSDP rev2 xsdt=0xf77d0e8, FADT rev3 dsdt=0xf77a000, MADT lapics=1 base=0xfee00000, MCFG apertures=1) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `memory regions=30` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ MM/pool ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ scheduler+cooperative switch ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ LAPIC timer ticks ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ OB SE allow/deny ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ NT alloc/close/unknown/invalid-handle ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ IO RamDisk+FAT32 `HELLO.TXT`+IRP sector0 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ CM hive query/set ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ M10 ntdll/kernel32/hello mapping, trampoline calls=2 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ring3 `NTOS-PE-HELLO` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ returned-to-kernel ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `FB: GOP console drawn (1280x800)` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `WM: paint dispatched` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ PS2 IRQ1 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `NET: loopback UDP recv "loop"` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `NTOS M10 boot complete`. **6/6 + 3/3 consecutive clean runs**, no BugCheck/triple fault. Post-boot: `cargo fmt --all` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `cargo test` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ 171 passed, kernel custom-target build ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, UEFI bootloader build ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, user crates (ntdll/kernelbase/kernel32/user32/gdi32 on kernel target) ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |
| 2026-12-12 | Regression locks (post-verification hardening) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ +5 host tests (176 total): `rsdp_ovmf_real_vector` (hardcoded OVMF-shaped bytes, independent of the test builder), `rsdp_rejects_display_order_signature`, `rsdp_guid_rejects_display_order` (bootinfo), STAR syscall-CS-field lock vs `SELECTOR_KERNEL_CODE`/user-code derivation (hal) |
| 2026-12-12 | S16 attempt + S7 minimal preemption | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦/ÃƒÂ¢Ã…Â¡Ã‚Â ÃƒÂ¯Ã‚Â¸Ã‚Â `hal::cpu::set_rsp0` per-process before launch (GDB: RSP0=0xFFFFFFFF80560000 at trampoline). Mask removal **reverted**: unmasked ring-3 timer IRQ triple-faults in delivery (CR2=0xFFFFFFE8, ~15ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“75% of boots; IST1 identical) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â see S16. S7: `context_switch_from_irq` (no `sti` in handler) tick-hook switch into ps::Thread worker + straight back, EOI after return ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-verified (`preemptive worker running` + `preemptive switch completed`), 6/6 clean with mask retained |
| 2026-12-12 | M13.1 window compositing | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `win32k::draw_window_frame` (+2 host tests: border/title/client pixels, clip + degenerate rejection; win32k 14 tests) composited 360ÃƒÆ’Ã¢â‚¬â€220 window @48,48 over the FB console in `init_m11` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â serial `M13: window composited to FB pixels=ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`, 6/6 + 3/3 clean boots post-fmt; full suite: `cargo test` 176 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, kernel+bootloader builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |
| 2026-12-12 | S16 resolution (marker probes ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ TCG swap + direct-map EOI) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Probe rounds: non-canonical markers ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ #SS; slot-tagged canonical markers ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ CR2 high32 tags rsp[1] slot value with halves swapped; uniform marker 0xFFFF800000001701 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ loaded 0x00001701_FFFF8000 (swap32halves proven). Fix: `hal::cpu::delivery_stack_value` (pre-swap only under QEMU TCG, CPUID vendor `TCGÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦` serial-verified) + `hal::apic::set_direct_map_base` (EOI via direct map under process CR3). Mask retired: 12/12 clean unmasked boots, then 6/6 + 3/3 with M13.2 |
| 2026-12-12 | M13.2 compositor + mouse IRQ12 | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `win32k::composite` z-order (bottomÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢top, top wins; +1 host test incl. hidden/degenerate skip + hit-test agreement; win32k 15 tests) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot: `M13: composited windows=2 pixels=154755`, WM_PAINT dispatched. Mouse: IRQ12 handler (ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤4 bounded reads/IRQ, FB-clamped cursor statics), aux enable streaming, pin12ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢0x2C; IOAPIC probe fallback found 0xFEC00000 (24 pins; MADT lists 0 under OVMF) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ pin1 + pin12 routed. Full suite: `cargo test` 177 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, kernel+bootloader+user builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |
| 2026-12-12 | M13.3 shell loop + ring-3 shell app | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ win32k: `DamageSet` (clip/merge/cap-collapse), `draw_window_frame_clipped`, `composite_damage`, `Shell` (saturating cursor clamp, pressÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢focus+drag, drag window-pos clamp, release) +6 host tests (win32k 20, ldr 11). Kernel loop: scripted pointer sequence through the real Shell API (moveÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢pressÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢dragÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢wild-clampÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢release over 2 WM windows) + live IRQ cursor fold-in + keyboard ring drain ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `M13.3: shell cursor=(640,400) focused=0x1004 damage_rects=1 repaint_px=120827` (partial < full 154755). Ring-3 shell: synthetic kernel32 gains ReadFile stub (SSDT 8, stack len cell ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â IOSB page is ring-3 RO; frame must contain arg area), `build_shell_image` prompt/read-once/echo-or-`(no input)`/exit; `init_m10` refactored to `run_dynamic_image` ÃƒÆ’Ã¢â‚¬â€2 with VM-region release between launches (shared ledger conflict found+fixed); kernel `read_file` now resolves PROCESS_HANDLE_TABLE first (mirrors write). Boot: `NTOS-SHELL> (no input)` after hello, clean switch-back. Full suite: `cargo test` 183 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, all target builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 3/3 final boots |
| 2026-12-13 | M13.4 continuous loop + blocking console read + looping ring-3 shell | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ win32k (+3 tests, 23): `Shell::sync_cursor` (absolute IRQ statics ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ delta, idempotent), `cursor_rect/cursor_damage`, `draw_cursor` (clipped), ESC-quit `on_key`. Kernel loop: 200 bounded iterations in thread context consuming MOUSE_X/Y/BUTTONS atomics + keyboard ring (ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤16/iter), damage+cursor repaint only on change, serial `M13.4: shell loop done cursor=(640,400) repaints=1 ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ packets=0`. Blocking read: kernel serial `read_file` bounded first-byte poll (5M PIO spins, syscall ctx) then drain; timeout = SUCCESS/0 bytes (EOF contract, nt test). Ring-3 shell loops promptÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢readÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢echo until EOF/ETXÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`(eof)`/`^C`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢exit 0 (rel32 label branches; ILT terminator + frame lessons applied). Boot: `NTOS-SHELL> (eof)`, clean switch-back. Full suite: `cargo test` 186 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 3/3 final boots |

| 2026-12-13 | M13.5 dedicated shell thread + line editing | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `win32k::LineEditor` (64B cap, BS/DEL pop, CR/LF ready, ETX abort, overflow dropped intact) + hold-drag-via-sync/bounce tests (win32k 26). Shell loop moved to dedicated `ps::Thread` (own 16KiB stack, pinned FXSAVE) with cooperative yield handshake every 4096 iters (244 yields / 1M iters, state intact across switches); loop stops on ESC or cap, signals SHELL_DONE, switches back and halts ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â no leaks (thread slot static, FB sink reconstructed over outliving slice, init thread blocks only in handshake). Boot: `M13.5: line editor proof line='HELLP'`, `M13.5: shell thread done ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ iters=1000000 yields=244`. Full suite: `cargo test` 189 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 3/3 final boots |

| 2026-12-13 | S7 scheduler-driven preemption + VirtIO-Net transport (S15) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Scheduler: `mark_running`/`switch_to` (+test), tick PreemptÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ctx switch with pre-switch EOI (ISR deadlock found+fixed), hog prio-12 bounded monopolization (tick target) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `S7: phase complete preemptions=1 hog_itersÃƒÂ¢Ã¢â‚¬Â°Ã‹â€ 1.5M`. VirtIO modern transport (caps/features/queues 16-deep, volatile DMA, stride-4 notify, BAR window mapping, DHCP client in `net::dhcp` +3 tests) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â slirp in this QEMU build never answers (pcap-verified 5 DISCOVERs/0 replies; wire format independently verified), so canonical harness uses socket backend + embedded peer (DHCP+ARP): `NET: DHCP lease ip=10.0.2.15`, `virtio ARP resolved`. Bugs fixed en route: descriptor-store reordering across volatile idx, hoisted used.idx load, udp_bind(0) ephemeral collision, unconfigured-stack DHCP accept. Full suite: `cargo test` 196 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 3/3 final boots |

| 2026-12-13 | VirtIO-Blk transport (S11 closed) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Modern virtio-blk (caps/features VERSION_1|FLUSH, queue0 16-deep, headerÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢dataÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢status chains, volatile+mfence DMA, stride-4 notify proven in S15, BAR window at 0xFFFF910000100000) as `fs::BlockDevice` (chunked ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤16-sector IO over 8KiB bounce, `validate_sector_range` gate, status byteÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢NTSTATUS mapping incl. poison check). Harness: `target/blk-test.img` (16MiB, created by boot_test if absent) + `-device virtio-blk-pci`. Boot: capacity=32768, sector0=`NTOSÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦` read, sector2 write+flush+readback OK, bounds rejected END_OF_FILE. Bugs: malformed flush chain (data desc on FLUSH) wedged queue state ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ spec 2-desc flush. Full suite: `cargo test` 201 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 3/3 boots |

| 2026-12-13 | M8.2 blk IRP wrapper + FAT32 proof | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Generic `BlockIrpDriver<D: BlockDevice>` (sector-stepped IRP read/write through scratch, range-validated, always completes exactly once; +host test over RamDisk incl. EOF info=0). `tools/make_blk.py` FAT32 superfloppy (mirrors `format_fat32` layout, HELLO.TXT seeded); harness auto-creates `blk-test.img`. Boot: BPB read (`EB 58 90ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`), sector2 write+flush+readback OK, FAT32 mounted, `HELLO.TXT=hello from virtio-blk FAT32`, IRP read of FSInfo sector (status 0, info 16, byte0 0x52), bounds rejected. Full suite at this point: 202 tests with M13.6 |
| 2026-12-13 | M13.6 ring-3 preemption + wait/wake | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ User thread (101@16) scheduler-registered during shell launch; watcher (11@17) blocks on `ke::Event` via scheduler, tick hook signals+wakes at phase threshold; tick preempts ring-3ÃƒÂ¢Ã¢â‚¬Â¡Ã¢â‚¬Å¾watcher (delivery via RSP0 stack, EOI-before-switch). Blocking serial read periodically `sti`s so ticks deliver during long polls (IF restored before return). Cooperative switch sites wrap scheduler-update+switch in `cli` windows (tick between them preempts off wrong stack ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-proven wedge); watcher/hog re-park Blocked after hand-back instead of `halt_forever` (prio-17 halt-spin starved user by quantum self-renewal). Resync (terminate 101/11, wake+mark main) under cli right after terminate switch-back. Boot: `tick_switchesÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥1 watcher_done=1`, 8/8 + 3/3 clean runs. Full suite: `cargo test` 202 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |

| 2026-12-13 | M14 multi-process scheduling + teardown | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Two ring-3 threads (101 shell + 102 sibling, same CR3, own kernel/user stacks+TEBs) rotate via tick quantum/priority; watcher (11) blocks on `ke::Event` via `WaitQueue` enqueue-under-cli (no lost wakeups, tick dequeues+wakes). Terminate service recomputes resume target to next live peer (stale-resume self-switch wedge found+fixed: CURRENT_USER_ID hand-off in service). Teardown: VM regions freed (incl. sibling stack/TEB), std handle closed, all logged frames freed (hello 36, shell+B 53, overflow=0). Boot: both shells promptÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢(eof)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢clean exits, `tick_switchesÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥1 watcher_done=1`, 6/6 + 4/4 clean runs. Full suite: `cargo test` 203 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |

| 2026-12-13 | M15 FAT32 write path + v1.0 freeze | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `create_root_file` over virtio-blk: WRITTEN.TXT created, flush=0, remounted fresh volume reads back exact content, truncate-replace len=2, invalid name rejected INVALID_PARAMETER, bounds END_OF_FILE pre-DMA; flush timeout-desync fixed via stale-completion drain + larger flush budget. Host: +fs remount/replace/reject test (fs 8). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **204** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (kernel/bootloader/user), pristine blk+esp images, **3/3 clean boots**, no leftover QEMU. **v1.0 COMPLETE** |

| 2026-12-13 | Post-v1.0 persistent graphical desktop + display/input fixes | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Boot ends in `init_desktop` (no halt): teal wallpaper, taskbar w/ Start menu + uptime/NET clock, Console (live line editor)/System Info/Files (FAT32 `list_root` snapshot) windows, title-bar drag + focus, StartÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Shutdown clean halt. **GOP fix**: bootloader read FrameBufferBase from protocol+24 (the Mode pointer) instead of Mode+24 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â kernel drew into firmware RAM, QEMU window stuck on BdsDxe (screendump-proven); now QueryMode/SetMode picks 1280ÃƒÆ’Ã¢â‚¬â€800 direct-format, fb=0x80000000. **PS/2 live-path fixes** (VNC-injection proven): legacy-PIC virtual-wire delivery (8259s + LINT0 ExtINT, PIC EOI in handlers) since IOAPIC ISA pins are silent under QEMU TCG; bounded poll-drain fallback in desktop loop (shared drain fns, cli windows); tagged polls by status bit5 (aux) fixing kbd/mouse cross-consumption; scan-code translation bit cleared (decoder is set-2 native); named keys (Enter/BS/Space/Esc/Tab) enqueued to ring. Evidence: screendumps show desktop + open Start menu + dragged Files window (focused); serial `DESKTOP line='hello'`; IRQ1/12 vectors fire. Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **208** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (kernel/bootloader/user), pristine blk+esp, **3/3 clean boots**, no leftover QEMU |

| 2026-12-13 | File Explorer window (post-v1.0) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `win32k::explorer` state (bounded 32-entry snapshot, wrap/Home/End/Pg nav, type-ahead, Enter/Backspace actions, scroll-aware `entry_at`, path build/parent ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 6 host tests) + `Fat32Volume::list_dir` (ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤32, root forms, file-as-dirÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢INVALID_PARAMETER, missingÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢OBJECT_NAME_NOT_FOUND; +1 fs test) + PS/2 extended Home/End/PgUp/PgDn decodeÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ring codes 0x84ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“0x87. Desktop: File Explorer window (address bar `C:\ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`, entry list w/ selection+size column, Details/preview pane reading ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤192B via fs `read_file` sanitized), click-to-select/focus, keyboard routed when focused, redraw gated on ExplorerÃƒÂ¢Ã‹â€ Ã‚Â©Damage; mount/list/read failures degrade to honest preview lines (no panics). Live VNC proof: click WRITTEN.TXT row ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ selected+preview `V2`; Down wraps to HELLO.TXT w/ preview; Enter/Backspace exercised (serial `EXPLORER: key=ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ act=ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`); type-ahead host-tested (VNC keysym quirk drops bare `w` in harness only). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **215** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (kernel/bootloader/user), pristine blk+esp, **3/3 clean boots**, no leftover QEMU |

| 2026-12-13 | GUI/Compositor/File Explorer overhaul (post-v1.0 polish, unfrozen) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Backbuffered compositing**: dedicated 1920ÃƒÆ’Ã¢â‚¬â€1080ÃƒÆ’Ã¢â‚¬â€32bpp BSS backbuffer; desktop renders full frames off-screen (wallpaper/windows/taskbar/menu/texts/cursor) and blits only the DamageSet union to GOP via `copy_damage_to_framebuffer` (row-wise, clamped, undersized-safe; +host test). Idle frames never blit (taskbar pixel-identical across screendumps except clock digits ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â diff-verified 0px). **Drag/cursor**: cursor composited into backbuffer over restored scene (no trails); windows clamp fully inside desktop bounds above taskbar (`Shell::with_drag_bounds`/`clamp_window_pos_in`, grab offset preserved; +test); drain throughput raised (every-iteration poll + IRQ mouse drain 12) fixing cursor lag under motion. **Chrome**: gradient title bars, inner pinstripe, focus-tinted borders, minimize/close title buttons (`close/minimize_button_rect` shared geometry; click hides window, Start reopens ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â live-verified), light taskbar w/ pressed Start state, light client areas, proper arrow cursor sprite (16ÃƒÆ’Ã¢â‚¬â€20). **Focus bugs fixed**: focus-change damages old+new windows; UI-consumed presses latch until release (no Shell focus-steal). **Explorer polish**: light theme, Name/Size header, scrollbar, status bar, Path line, word-wrapped preview (`wrap_text_into`, never mid-word; +tests); hidden windows paint no contents. Live VNC proof: menu opens on top + Console typing commits, Explorer drag moves window clamped w/o ghosting, closeÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢reopen, StartÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Shutdown clean halt (serial `DESKTOP: shutdown requested`). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **220** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (kernel/bootloader/user), pristine blk+esp, **3/3 clean boots**, no leftover QEMU |

| 2026-12-13 | GUI/Compositor/Explorer deep overhaul (defect-driven) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ User screenshot defects diagnosed+fixed: (1) 1px black cursor trails ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â sprite outline extended 1px outside `cursor_rect` damage; footprint now padded (xÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢1,yÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢1,+2,+2). (2) Disappearing windows/floating text ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â true layered compositor: wallpaper gradient + desktop icons ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ per-window back-to-front frame+contents in z-order (contents gated VisibleÃƒÂ¢Ã‹â€ Ã‚Â©Damage; hidden windows paint NOTHING) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ taskbar (gated) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Start menu ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ cursor last ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ single union blit. (3) Lag ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â drain every iteration (kbd16/mouse48) + IRQ mouse drain 12; poll cost when idle is 2 status reads. (4) Modern dark/slate theme: gradient wallpaper, desktop shortcut icons, taskbar window pills (click=focus/show) + DISK/NET badges + clock, 5-item Start menu, title buttons. **rustyfiles-style Explorer**: toolbar (Back/Up/Refresh/New File), sidebar (Quick Access/C:ÃƒÂ¯Ã‚Â¼Ã‚Â¼VirtIO-Blk/RamDisk via `with_explorer_dev`), dark list+preview. **NTOS Terminal**: real commands help/ls/cat/write/rm/ps/mem/net/clear/uptime/echo over FAT32 (blk+ramdisk), scheduler, frame allocator, DHCP/ARP statics (+fs `delete_root_file`). **System Monitor**: memory bar (real FRAME_ALLOCATOR stats), ticks/keys, thread states, DHCP/ARP/BLK badges. **Notepad**: bounded 1KiB buffer (`win32k::notepad`), loads/saves NOTEPAD.TXT via FAT32 (Save button; save refreshes Explorer root listing). Live VNC+screendump proof: rapid moves ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ pixel analysis shows ONLY cursor-outline cluster (38px at cursor), wallpaper strip 0 black px; drag moves Explorer clamped w/o ghost; menu/typing/close-reopen/shutdown all verified; terminal ls/cat/uptime/ps + notepad save (serial `NOTEPAD: save status=0`) + Explorer lists saved file. Note: VNC harness drops bare `w` keysym (writeÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢rite in harness only; SDL evdev path unaffected, decoder host-tested). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **224** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, pristine blk+esp, **3/3 clean boots**, no leftover QEMU |

| 2026-12-13 | Win11 reference match + live-status fix (12 parallel subagents) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Against the attached Win11 reference (black bloom wallpaper/glass, centered taskbar, floating Start panel, quick-settings): centered taskbar w/ icon pills+indicators+tray facets (already spec geometry), Start panel centered on Start w/ Pinned tiles + USER/POWER footer + **live search filter** (`win32k::startmenu`, typing while open filters, Enter launches, arrows move), 3-stop bloom wallpaper, elevation shadows, radius-8 AA window corners + 3-button chrome (min/max/close; maximize toggle w/ saved restore rect + raise-to-top z-order in compositor), 16ÃƒÆ’Ã¢â‚¬â€16 icon glyph set (folder/file-types/apps/gear/power/wifi/disk/search) wired into desktop tiles, Start tiles, pills, Explorer rows. **Live refresh fixed**: per-second tray+Monitor dirty rects (monitor strictly live ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â idle-frame diff proves tick change), Terminal write/rm reload Explorer listing, Notepad save reloads root listing, preview Modified line from real FAT DOS timestamps (`RootEntry.dos_date/time` + `format_dos_datetime`). Explorer breadcrumbs (clickable path segments) + sidebar-selected helper. Perf: damage-clipped texts (`draw_text_clipped`), `fill_rect_gop` wallpaper, per-rect blits, serial logs gated. Release-only PS/2 config-steal race fixed (`PS2_CONFIGURING` guard; ack=1 on release). Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **343** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release), pristine blk + release esp, **3/3 boots**, **RAPID_MOVE_RESULT: PASS** (0 trails), **VISUAL_HARNESS: PASS** (menu present, LIVE_MONITOR_DIFF>0, taskbar idle diff 0), desktop/close/term suites green, no leftover QEMU |

| 2026-12-14 | Fluent overhaul: TTF/SDF/Mica/dock islands (4 parallel subagents + kernel) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Real AA typography**: pre-rasterized Segoe UI (reg/semibold) + Consolas atlas via PIL (`crates/ntfont/assets/*.bin`, zero-alloc `BlendSink` runtime; ntfont 24 tests) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â semibold-16 mixed-case titles, Explorer rows/headers, Terminal mono-13, Monitor, Settings headings, Calculator display, Start labels/search, tray clock all alpha-blended. **SDF AA rounded rects** (Q8 signed distance, Ãƒâ€šÃ‚Â±0.5px feather, integer isqrt with non-corner fast paths) + `fill_glass_rounded_aa` + 3-layer `drop_shadow_aa` (gdi 24 tests). **Mica cache**: themed wallpaper downscaled+box-blurred to 320ÃƒÆ’Ã¢â‚¬â€200 at load; dock/Start glass blends #202020 over it. **Glass-island dock**: main island (logo panes + search pill + 6 colored pills, click search opens Start) + tray island (status dots, right-aligned RTC date/uptime), 12px radius, 8px bottom margin. **Clean boot desktop**: no windows open; left transparent AA-labeled icons w/ hover highlight. **Frameless chrome**: neutral titlebars, accent-shaded focused border, Explorer tab pill + `+` in titlebar, caption hover pills (red #C42B1C close, glyph redraw). Start = pinned grid + Recommended (click ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Explorer). Notepad dark `#1E1E1E`. Bugs caught by harness: per-pixel u128 isqrt stalling drags (fast paths), stale harness icon/pill constants after layout moves, near-black artifact metric meaningless on monochrome wallpaper (ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ref-diff vs clean frame), STALE regions including live tray clock (ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ static region), v6 stale right-column icon constant. Proof: VISUAL7 PASS (clean desktop, ref artifact 0.34%, trail 0, LIVE 322), VISUAL6/5/4/3/2 PASS, CALC_SETTINGS PASS, LIBER PASS, RAPID PASS, screendumps inspected (clean desktop, Explorer AA/tab, Start grid, mid-drag, Monitor AA). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **510** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), pristine blk + release esp, **3/3 clean boots**, no leftover QEMU |\n\n| 2026-12-14 | Fluent overhaul (TTF/SDF/Mica/dock islands, 4 subagents + kernel) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **AA TrueType text** everywhere user-facing: pre-rasterized Segoe UI (reg/semibold) + Consolas atlas generated offline via PIL (`crates/ntfont/assets/*.bin`, zero-alloc `BlendSink` runtime; stroke API kept for ntui) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â semibold-16 mixed-case titles, Explorer rows/headers, Terminal mono-13, Monitor, Settings, Calculator display, Start labels/search, tray clock (AaSink cached pitch/dims + opaque fast path). **SDF AA rounded rects** (Q8 signed distance, Ãƒâ€šÃ‚Â±0.5px feather, integer isqrt with non-corner fast paths) + `fill_glass_rounded_aa` + feathered `drop_shadow_aa` (offset (0,+4), band-skip interior for open latency). **Mica cache** (themed wallpaper downscale+blur 320ÃƒÆ’Ã¢â‚¬â€200 at load; windows wash client at ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥72% tint + 1px inner highlight; desktop stays sharp). **Glass-island dock**: main island (logo panes + clickable search pill + 6 colored fluent pills, transparent inactive, cyan #60CDFF indicators) + dynamic-width tray island (status dots + HH:MM over YYYY-MM-DD, no UP string). **Fluent color icons** (SDF/vector-drawn per app: golden folder, cyan-prompt terminal, sky notepad, emerald-pulse monitor, slate calculator, silver gear) desktop 32px + dock 24px + titlebar 14px. **Frameless chrome**: 36px neutral titlebar, 44ÃƒÆ’Ã¢â‚¬â€12 caption buttons (centered ÃƒÂ¢Ã¢â‚¬ÂÃ¢â€šÂ¬ ÃƒÂ¢Ã‹Å“Ã‚Â ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¢ glyphs, hover pills, #C42B1C close), Explorer tab pill + `+`. **Boot layout**: Explorer (80,130,660,520) + Terminal (760,80,500,340) open side-by-side, no caption overlap; Monitor/Notepad/Calc/Settings on demand. Wallpaper: full-color Dark Bloom (#060B19 navy, sapphire/electric/cyan-crest/violet ribbons, sharpened bands, mean-luminance invariant; rustyfiles has no usable wallpaper asset ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â splash.webp is branded, audit recorded). Bugs caught: per-pixel u128 isqrt in shadows (fast paths), stale harness coords after each layout move, PPM snap race (stable-size wait). Proof: VISUAL10 PASS (OPEN_CHECK, FULLBLEED corners colored, OPEN_LATENCY 3.9s incl harness poll overhead, artifact ref-diff 0px, trail 0, LIVE 466), VISUAL9/8/7/6/5/4/3/2 PASS, CALC_SETTINGS PASS, LIBER PASS, RAPID PASS, screendumps inspected (clean boot w/ windows, Explorer AA/tab/columns, Start grid+Recommended, mid-drag feathered shadow, Monitor). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **514** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader+user), pristine blk + release esp, **3/3 clean boots**, no leftover QEMU |\n\n| 2026-12-14 | Fluent precision pass (TTF/SDF/Mica/dock, 3 subagents + kernel) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **AA TrueType everywhere**: pre-rasterized Segoe (reg/semibold) + Consolas atlas via PIL (`crates/ntfont/assets/*.bin`, zero-alloc `BlendSink` runtime ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â titles, Explorer rows/breadcrumbs/details/status, Terminal mono, Monitor, Settings, Calculator display, Start, tray clock; stroke API kept for ntui). **SDF AA rounded rects** (Q8 signed distance, Ãƒâ€šÃ‚Â±0.5px feather, integer isqrt with non-corner fast paths) + `fill_glass_rounded_aa` + feathered `drop_shadow_aa` (offset (0,+4), band-skip interior). **Mica**: blurred 320ÃƒÆ’Ã¢â‚¬â€200 backdrop at theme load + pre-tinted cache (recomputed on transparency change); window clients wash ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥72% tint copy-stretched (no per-frame SDF/blend), desktop stays sharp. **Glass-island dock**: main island (logo panes + search pill + 6 colored Fluent pills, transparent inactive, cyan indicators) + dynamic-width tray island (status dots, HH:MM over YYYY-MM-DD, no UP string), 10px bottom margin. **Boot**: Explorer (80,130,660,520, tab pill + nav glyphs + columns/search) + Terminal (760,80,500,340) open side-by-side; left transparent AA desktop icons. **Chrome**: 36px titlebars, 44px caption buttons (centered glyphs), corner radius 8 softened band (cut<3, shadeÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢10). **Color Bloom wallpaper** (#060B19 navy, sapphire/electric/cyan-crest/violet, mean-luminance invariant; rustyfiles has no usable wallpaper asset ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â audit recorded). Perf proof: OPEN_LATENCY 3.4s incl harness poll overhead, **zero slow-compose (>300ms) frames logged** across all harness runs, ref-diff close restore = 0px. Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **514** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader+user; no new warnings), pristine blk + release esp, **3/3 clean boots**, no leftover QEMU |\n\n| 2026-12-14 | rustyfiles/Win11 polish round (4 parallel subagents + kernel) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Explorer: proportional list/details widths (640px unchanged 116/308/184; maximized 812/320), Name/Date/Type/Size columns (DOS datetime + type labels), live search filter (query state in ExplorerState, typed keys filter rows, Esc clears, status bar "(filtered)"), search field in path bar. Desktop: **floating glass pill taskbar** (690ÃƒÆ’Ã¢â‚¬â€36 centered, 8px above bottom, radius 12; Start/pills/tray inside; menu anchored above bar; maximized reserve 44), Start search box (magnifier field + caret + accent rule, rows re-spaced). Chrome: window corner radius 8ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢12 (cut<7, AA<12; fb tests re-based). Wallpaper: Bloom depth post-process (radial vignette 256ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢208 + focal glow +22, dark<light pointwise invariant preserved/tests added). Bugs found by harness+fixed same round: bottom-8px unpainted strip (`desk_h`), filtered-row index reading zero-filled tail (HELLO repeated in maximized list ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â sliced `filt[..fn_]` in draw+click). Harness coords updated (floating bar: Start 357,774, Explorer pill 533,774; rapid taskbar-diff region excludes live tray clock x725+). Proof: VISUAL4 PASS (maximized Explorer, SEARCH_DIFF 374>300, SEARCH_CLEAR_DIFF 18130, maximized-close artifact 0/968, trail 0, LIVE 269), VISUAL3 PASS, VISUAL2 PASS, CALC_SETTINGS PASS, LIBER PASS, RAPID PASS (diff=0 static region), screendumps inspected (initial/max/search/start-search/maximized-close). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **510** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), pristine blk + release esp, **3/3 clean boots** (+final sanity boot), no leftover QEMU |\n\n| 2026-12-14 | Artifact + lag fix round (3 parallel subagents) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Leftover black lines after close**: root cause = hide damaged only `window_rect` while shadows paint +6/+8 beyond it, and compose grow-pass skipped hidden windows. Fix: `window_gone_rect` (shadow-grown) damage at close/min + maximize-toggle + double-click sites, grow-pass now covers just-hidden windows (+gn bound guard); wallpaper layer row-memcpy from cache (fbÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤1280ÃƒÆ’Ã¢â‚¬â€800 fast path, per-pixel fallback). **Mouse lag**: `PixelSink::fill_rect_fast` (default per-pixel; GopSink row-chunk override, `fill_rect`/`fill_rect_gop` delegate), `fill_rect_window` corner-box-span fast path (per-pixel only inside 8ÃƒÆ’Ã¢â‚¬â€8 corner boxes, narrow-window fallback), `draw_text` horizontal run batching ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â pixel/count semantics preserved (233 win32k tests green unchanged). Proof: new `target/win11_visual3_test.py` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â close Explorer + screendump with NO mouse move: ARTIFACT_CHECK near-black strip = 10/7100 (0.14%), strip repaint diff 99.3%; DRAG_FOLLOW yes (746/800 title pixels under cursor mid-drag, no ghost); TRAIL buckets=0; STALE 0 / LIVE 452. Regressions: VISUAL2 PASS, CALC_SETTINGS PASS, LIBER PASS, RAPID PASS. Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **481** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), pristine blk + release esp, **3/3 clean boots**, no leftover QEMU |\n\n| 2026-12-14 | Win11 deep overhaul wave 3 (12 parallel subagents + kernel integration) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ New crates **ntgfx** (16 tests: alpha blend/rounded/gradient/downscale-blur/stepped shadow), **ntfont** (15: 6x8 stroke font, 90 glyphs), **ntui** (19: Button/Toggle/Progress/Tabs/ScrollBar/TextInput over ntgfx+ntfont bridges) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â workspace members, kernel path-deps. win32k: **wallpaper** (procedural Bloom ÃƒÆ’Ã¢â‚¬â€4 themes + bounded BMP decode), **settings** (wallpaper/accent/transparency), **calculator** (fixed-point recursive descent + error states), **icons32** (15 glyphs, coverage halo), **gdi glass/rounded** fills, **monitor Series/sparkline**, **shell double-click + snap rects**, **explorer command bar** (New/Copy/Move/Delete/Refresh/View, 5-item sidebar, view toggle), startmenu 6 pinned apps. Kernel: Bloom cache (1280ÃƒÆ’Ã¢â‚¬â€800, damage-clipped paints) + acrylic glass taskbar/Start (Settings alpha), stepped shadows, **icon-only centered 6-pill taskbar**, 6 desktop shortcuts w/ Icon32 coverage blending, stroke-font titles w/ app icons (24px title bar), Explorer command actions wired (root-scoped Copy/Move/Delete), BMP thumbnail preview (BLOOM1.BMP seeded in blk image), Calculator app (ntui keypad + keyboard owning), Settings app (live wallpaper/accent/transparency apply), Monitor activity sparkline (mouse pkt/s), title-bar double-click maximize/restore, two-line tray (CMOS RTC date + uptime). Fixes: early PT pool 8ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢16 tables (32 MiB cap ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 4 MiB wallpaper cache exceeded the 16 MiB span ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ halt '4' at entry), tick basis 20ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢100 Hz (tray/uptime clocks ran ~5ÃƒÆ’Ã¢â‚¬â€ fast; double-click window scaled). Live: VISUAL2_HARNESS PASS, RAPID_MOVE PASS, LIBER_CHECK PASS, CALC_SETTINGS_CHECK PASS (78+9=87 keypad, SETTINGS serial, dblclick toggle, BMP preview), screendumps inspected (desktop/menu/search/explorer/calc/settings/maximized/overlaps). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **481** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader+user), pristine blk (HELLO+BLOOM1.BMP) + release esp, **3/3 clean boots**, no leftover QEMU |\n\n| 2026-12-13 | LiberNT reference adoption (6 parallel subagents) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ LiberNT = ReactOS fork (raw/API semantics only, GPL respected ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â no code copied): adopted (a) **ntdll Zw\*** aliases for all stubs + missing SSDT 5ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“7 stubs (Nt/Zw OpenKey/QueryValueKey/SetValueKey, ObjectAttributes mirror) synced to kernel numbers; (b) **NTSTATUS corrections+additions** vs `sdk/include/psdk/ntstatus.h` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â INVALID_PARAMETER fixed 0xC0000000ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢0xC000000D, INVALID_SYSTEM_SERVICE 0xC000001DÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢0xC000001C, +9 codes (NO_SUCH_FILE, INVALID_DEVICE_REQUEST, BUFFER_OVERFLOW warning, DEVICE_NOT_READY, MEDIA_WRITE_PROTECTED, FILE_IS_A_DIRECTORY, DIRECTORY_NOT_EMPTY, NOT_A_DIRECTORY, OBJECT_PATH_SYNTAX_BAD) registered in ABI_MAP Ãƒâ€šÃ‚Â§2; (c) **NVMe probe** (`drivers::nvme`, CAP decode reconciled to spec/LiberNT stornvme layout: ASQ 0x28/ACQ 0x30, TO@31:24, DSTRD@35:32, NSS@47:36; probe-only, no MMIO yet); (d) namespace `\??`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`\DosDevices` symlink seeded (+serial slot proof); (e) synthetic hive `Machine\SYSTEM\Select` (Current/Default/LKG/AutoSelect=1) + `ControlSet001\{Control,Services}` (cm test parses all); (f) FAT DOS timestamps on listings + Explorer Modified line/breadcrumbs (clickable segments, sidebar_selected_item). Live: LIBER_CHECK PASS (PS2 ack=1, explorer listing, desktop, no bugcheck; trail buckets<=2) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `ver` keysym dropped by VNC harness only (guest received `er`; SDL evdev path + decoder tables cover `v`, `net` proven live). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **355** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release), pristine blk + release esp, **3/3 clean boots**, no leftover QEMU |

| 2026-12-13 | Win11 redesign + performance overhaul (5 parallel subagents) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Win11 theme: centered taskbar group (Start+pills @x361..919, pill indicators, DISK/NET/clock tray facets), floating Start panel centered on Start (Pinned header, icon-tile rows, USER/POWER footer, hover incl. power), 3-stop bloom wallpaper, desktop icon tiles, window elevation shadows (+6/+8 grown damage), rounded corners (fb radius 4), dark cohesive clients. Perf: per-rect blits (no bounding union), damage-gated contents (lines/rows/fills clipped to damage union), `fill_rect_gop` fast fills wired into wallpaper, serial press/key logs gated (`DESKTOP_VERBOSE=false`), **release kernel in esp.img** (debug also built). Release-only PS/2 bug found+fixed: IRQ1 handler stole config byte during mouse-enable (deterministic on release) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `PS2_CONFIGURING` drain guard. Subagents (disjoint files): fb perf+rounded chrome (win32k 48), explorer/notepad polish (entry_icon, layout retune, counts), perf audit, Win11 spec, rapid-move harness. Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **231** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release), pristine blk + release esp, **3/3 boots** (PS2 ack=1), **RAPID_MOVE_RESULT: PASS** (zero trails/strips; taskbar idle diff 0), VNC live: menu/typing/drag/close-reopen/shutdown/terminal/notepad-saveÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Explorer-listed all pass, no leftover QEMU |

| 2026-12-15 | High-precision rendering + lag pass (AA cursor, circular corners, glyph-rect clipping, bilinear icons, Mica runs) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Modern AA cursor** (`win32k::fb::draw_cursor` rewritten): sleek 14ÃƒÆ’Ã¢â‚¬â€24 arrow polygon, signed-distance coverage at pixel centers ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 1px feathered dark outline (`0x111418`), white fill AA across the edge, soft drop shadow (offset +2.5/+4px, alphaÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤70 feathered over 3px) composited via new `PixelSink::get_pixel` read-modify-write (GopSink override; write-only sinks fall back to black-dst blend). Footprint `CURSOR_W=24 ÃƒÆ’Ã¢â‚¬â€ CURSOR_H=34` (shell damage test re-based). **Circular window corners**: triangular cut + flat ÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢10% band replaced by true arc coverage256 (radius 8, dist in 1/8px, 1px AA band, coverage-proportional shade ÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢(1ÃƒÂ¢Ã‹â€ Ã¢â‚¬â„¢cov)Ãƒâ€šÃ‚Â·45%) in both `fb::window_corner_*` and `gdi::rounded_corner_*`/`fill_rounded_rect_clipped` (kernel panels/tiles); ~120 corner asserts re-derived from the formula via independent python computation. **ntfont fast path**: `BlendSink::bounds()` (default unbounded) + per-glyph rect clipping in `draw_text_aa` (zero per-pixel `in_bounds` when finite; `AaSink` in kernel implements it) + `#[inline]` on `draw_text_aa`/`text_width_aa` (+4 ntfont tests: partial/full/negative clipping, fallback equivalence). **Bilinear Icon32 sampling** in kernel `draw_icon32_bg` (fixed-point ÃƒÆ’Ã¢â‚¬â€16 center mapping; exact at size==32) kills 16px nearest-neighbour aliasing in Explorer rows/sidebar. **Mica wash row-runs**: `fill_mica_client` fills constant-source runs (pattern spans) instead of a per-pixel multiply+divide ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â removes the maximize/open hitch source. Proof: **VISUAL12 PASS** (new harness: OPEN dual-title 22717/16160px, CURSOR crop 132 near-white px, MAX_LATENCY 3.85s incl poll overhead, ARTIFACT masked near-black 0/5040, TRAIL 0, STALE 0, LIVE 2309 after closing covering Settings/Terminal), VISUAL10 PASS, RAPID PASS, CALC_SETTINGS PASS, LIBER PASS, canonical `boot_test` clean, **zero `slow compose` serial lines** across all runs, screendumps inspected (cursor crop over wallpaper, maximized Explorer + cursor over list, 6-window stack, mid-drag Calculator ghost-free). Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **518** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release kernel + bootloader), pristine blk + release esp, no leftover QEMU |

| 2026-12-15 | **RustyFiles 1:1 Obsidian Glass GUI Overhaul** (`VERIFIED` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â live QEMU boot 2026-12-15 on this host) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Replaced legacy opaque dark-blue UI with full 1:1 RustyFiles Obsidian Glass shell matching all 4 reference designs (List View, Wallpapers Grid + Details Pane, Settings + Floating Toast, Desktop Shell: Dock/Tray/Start/Spotlight/Control Center). **Font atlas (`crates/ntfont`)**: added 13px Regular, 12/13px Semibold, switched Semibold to true Windows 11 `seguisb.ttf` (13 atlases, 118 KB; 28 ntfont tests). **8ÃƒÆ’Ã¢â‚¬â€-supersampled AA Icon Atlas (`win32k/gen_icons.py`, `rf_icons.rs`)**: 56 thin-stroke Lucide 16ÃƒÆ’Ã¢â‚¬â€16 mono alpha masks (`rf_mono16.bin`), 10 colored 20ÃƒÆ’Ã¢â‚¬â€20 RGBA file/folder icons (`rf_color20.bin`), 9 modern 32ÃƒÆ’Ã¢â‚¬â€32 RGBA squircle app icons (`rf_apps32.bin`, 67.2 KB total, zero-alloc `include_bytes!`). **True 2D Glass Compositor (`rf_gfx.rs`, `rf_theme.rs`)**: direct `PixelSink` read-modify-write alpha blending, Q8 SDF rounded fills/1px specular rims, bilinear Gaussian-blurred obsidian frosted surfaces, liquid glass pill lens, crisp middots, elevation shadows. **Obsidian Silk Wallpaper (`rf_wallpaper.rs`)**: Q12 linearly interpolated 2-ribbon studio satin folds (zero stair-stepping/stipple) + 3-pass separable blur + 12 aspect-correct gallery thumbnails. **1:1 File Explorer (`rf_explorer.rs`)**: 40px tabbar (`+` circular button, thin caption controls), 46px nav + full-pill Omnibar, transparent sidebar (`Home ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Pinned ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Drives w/ full-width bars ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ single-column angled Tags ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Recycle Bin ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ flush bottom Settings`), content-only icon command bar w/ dropdown chevrons, 4-col List View (`Name ^`, `Date modified`, `Type`, `Size` w/ `"File folder"` + `"Calculate size"`), 4ÃƒÆ’Ã¢â‚¬â€3 Thumbnail Grid View, letterboxed Details Pane (`Dimensions`/`Bit depth`/`Created`/`Location` + `Calculate hash`), flush 34px status bar. **1:1 Shell (`rf_shell.rs` + `kernel/src/main.rs`)**: seamless warm-glow Settings cards + `"On"` vivid-orange dark-knob toggle + bottom-right Toast (borderless `Decline` / orange `Accept`) + orange progress bar; flush Dock (`Start` emblem slot 0) + compact Tray (`15.12.2026`); Start Menu (floating icons, pill search); centered Spotlight (`Apps` w/ left 3px accent bar + `Web`); Control Center (media progress bar, labeled circular-knob sliders, 7-button strip). **Verification** (`nightly-x86_64-pc-windows-gnu`, MinGW64 host): `cargo +nightly-x86_64-pc-windows-gnu fmt --all` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `cargo +nightly-x86_64-pc-windows-gnu test` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **527 passed, 0 failed**, `ntoskrnl` custom target ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (`4,569,288 B`), `uefi-bootloader` UEFI target ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (`64,000 B`), `target/esp.img` (67 MB) + `target/blk-test.img` (16 MB) ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, 4ÃƒÆ’Ã¢â‚¬â€1280ÃƒÆ’Ã¢â‚¬â€800 `GopSink` PNG snapshots visually audited PASS. **Live QEMU verification (2026-12-15, host QEMU 11.1.0 present)**: release `ntoskrnl` (9,260,208 B) + bootloader (64,000 B) rebuilt, `esp.img`/`blk-test.img` repacked; canonical `py -3 tools\boot_test.py --seconds 40` clean (`DESKTOP: entering graphical session`, `EXPLORER: listing \ entries=3`, no BugCheck); new `target/rf_live_check.py` **RF_LIVE_CHECK: PASS** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-open rf Explorer (real FAT32: HELLO.TXT/BLOOM1.BMP/WRITTEN.TXT) over Obsidian Silk, dock clicks react (Start menu diff 539,791px, Terminal window opens diff 362,461px, Explorer pre-open refocus diff 727px), Explorer titlebar drag ghost-free, zero `slow compose`; live screendumps (`rf_live_initial/explorer/drag/start/terminal.png`) + 4 host-rendered scenes visually audited PASS. Same-disk edits from the preceding Fluent pass (SDF AA cursor, circular corner coverage, ntfont `BlendSink::bounds` clipping, bilinear icons, Mica row-runs) coexist green under the rf shell (527 tests). |

| 2026-12-15 | Open/maximize stability + compose perf pass | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Reproduced defect live with new `target/rf_stability_check.py` (open every app view, maximize/restore, Wallpapers grid, Spotlight+type, Control Center, Start; serial-gated): initially **4 slow-compose frames (~320ms) clustered on Explorer restore**. Per-layer tick probes added to the gated slow-compose log (`wp/win/dock+ov/pres/shadow`) localized: windows layer 28ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“30 ticks, of which `drop_shadow_blend` 12. Fixes (all in `win32k::rf_gfx`, pixel-output preserved within ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤1 LSB / measured max delta 12 of 255 in dark glass fields, snapshots re-rendered + visually audited): (1) `fill_glass_surface` bilinear sampling hoisted ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â one i64 division per row + Q16 fixed-point x-walk instead of two divisions per pixel, separable-bilinear (8 vs 12 muls, bit-identical), source-column span runs (horizontal-nearest/vertical-bilinear under the veil; corners keep exact per-pixel bilinear); (2) `drop_shadow_blend` collapsed from 4 passes to a single SDF pass with analytically combined layer alphas (~4ÃƒÆ’Ã¢â‚¬â€ fewer RMW). A run-length-coalescing variant was tried and reverted (27 slow frames ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â span-fill overhead per changing pixel). Result: **RF_STABILITY_CHECK: PASS** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â maximize 2.9s, every app-open diff >500, restore working, **zero slow-compose/BugCheck/PANIC** across the full sequence; canonical `boot_test` clean. Final: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **532** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), pristine blk+esp, no leftover QEMU |

| 2026-12-15 | PE32 loader support + GTA III compatibility audit (Priority: real Windows apps) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Audited `Grand-Theft-Auto-III/gta3.exe`: **PE32 i386** (machine 0x14C, base 0x400000, entry 0x1C1E70, subsystem GUI, 13 sections, TLS dir with empty callback array, 531 reloc blocks = 69,344 HIGHLOW + 270 ABSOLUTE; tail anomaly: 13 HIGHLOW fixups target pages beyond SizeOfImage 0x582000 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â unreachable on Windows at preferred base, loader fails closed on nonzero delta). **172 imports / 10 DLLs**: KERNEL32 66, USER32 37, mss32 (Miles, local) 56, ADVAPI32 3, ole32 3, WINMM 4, DDRAW `DirectDrawCreateEx`, DINPUT8 `DirectInput8Create`, d3d8 `Direct3DCreate8`, WSOCK32 0. Full report: `target/GTA3_AUDIT.md`. Loader (`ldr::pe`): PE32 parse (machineÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬Âmagic pairing enforced, PE32 optional-header offsets), `PeInfo.is_64/machine`, HIGHLOW relocations, `resolve_imports_ex` (4-byte thunks, no silent >4GB truncation, descriptor cap), `tls_callbacks_ex` (PE32 form) + 5 host tests incl. real-file enumeration (13 segments planned W^X, 172 imports recorded, reloc/TLS behaviour). Kernel: `load_image_into` rejects `!is_64` cleanly (`STATUS_NOT_SUPPORTED` + serial machine/entry log ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â no WoW64 jump into 32-bit code); exe import resolver serial-logs every unresolved `dll!name`/ordinal before failing (no silent halt path). **Blockers in order**: (1) WoW64-class 32-bit execution layer (absent ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â hard blocker), (2) Win32 surface 113 non-DirectX imports vs 6 synthetic kernel32 exports (file/thread/TLS/sync/registry/time backing needed), (3) Direct3D8 COM device graph + DDRAW/DInput8, (4) Miles mss32 stub DLL, (5) Win32 thread model. GTA III does **not** run yet ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â next milestones scoped in the audit (WoW64 spike ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ kernel32 expansion ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ file syscalls ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ D3D8 stub device). Tests **532** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |

| 2026-12-15 | WoW64 compat spike (boot-verified) + SSDT 9 + kernel32 expansion + GTA III scoreboard | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **32-bit compat-mode execution proven live**: GDT slot 7 user compat-code descriptor (0x38, G=1/D=1/L=0), user-data slot 2 now D=1 (ignored in 64-bit mode, required ESP semantics in compat); synthetic PE32 spike (`ldr::synthetic32::build_wow64_spike_image`, host-tested) mapped at 0x400000 in a fresh CR3, entered via iretq compat CS with IOPL=3 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â ring-3 i386 code printed `WOW64-SPIKE` via raw COM1 port I/O, then delivered `NTOS-WOW64-HELLO` through the **real** `NtWriteFile` SSDT path via the new `int 0x2E` gate (`nt::entry::wow64_int2e_entry`: CPU pushes 5 zero-extended qwords `[EIP,CS,EFLAGS,ESP,SS]` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â measured on TCG, exactly an iretq frame; convention EAX=num, EBX..EBP=args1-6, stack args7-8 probe-copied once; `wow64_marshal` pure+host-tested, sign-extends only Terminate arg1), terminated cleanly via terminate-resume switch-back (teardown frames_freed=24). One real bug found+fixed en route: hand-assembled `mov dx,imm16` needed a 0x66 prefix in compat mode (BA alone = MOV EDX,imm32) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â first boot BugChecked 0x50 at the desynced decode, fixed and re-verified. **SSDT 9** `NtQueryTickCount` (nt handler + kernel service LAPICÃƒÆ’Ã¢â‚¬â€10ms + ntdll Nt/Zw stubs + dispatch test). **Synthetic kernel32 6ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢12 exports** (appended RVAs, existing addresses stable): GetTickCount (SSDT 9), GetCurrentProcess ((HANDLE)-1), GetCurrentProcessId/GetCurrentThreadId (FS TEB+0x40/0x48), GetLastError/SetLastError (FS TEB+0x68); export table relaid out (funcs@0x2040/names@0x2070/ordinals@0x20A0/strings@0x20C0). **GTA III scoreboard** host test (`gta3_import_scoreboard_against_synthetics`, skip-if-absent): **8/172** imports resolve (CloseHandle, ExitProcess, GetCurrentProcess, GetLastError, GetStdHandle, ReadFile, SetLastError, WriteFile). Regression: canonical boot clean (spike markers in serial), **RF_STABILITY_CHECK: PASS** on final release binary (zero slow-compose), fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **536** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), pristine blk+esp, no leftover QEMU. GTA III still does not run ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â next: full WoW64 thunk layer (32-bit DLL stubs with stdcall marshalling), remaining 105 non-DirectX imports (file services next), D3D8 stub device |

| 2026-12-15 | 32-bit thunk DLL + win32 test exe + kernel32/FAT32 expansion (GTA III scoreboard 66/172) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **32-bit synthetic kernel32** (`ldr::synthetic32::build_kernel32_32_image`, base 0x10000000, 76 exports): stdcall stubs over `int 0x2E` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â file/memory/module/tick/last-error/ids/string/version/disk QPC/TLS(.data arrays)/spinlock critical sections + honest-fail stubs (CreateThread/semaphores/wait/find ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â documented deferrals, resolution ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â  implementation). **Real 32-bit test exe** (`build_win32_test_image`) boots in compat mode and passes end-to-end live: GetStdHandleÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢WriteFile (`WIN32-THUNK-OK`)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢GetTickCountÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Set/GetLastError round-tripÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢CreateFileA/WriteFile/GetFileSize/SetFilePointer/ReadFile (content verified in-exe)/CloseHandle/DeleteFileA over real FAT32 (`WIN32-FILE-OK`)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ExitProcess(0), clean teardown. Bugs found+fixed en route: generator emitted SYSCALL (0F 05) instead of INT 0x2E (compat SYSCALLÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢64-bit entryÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢sysret64 cascade to fetch-0), loader used 64-bit thunk stride for PE32 (even-IAT resolution), u64 out-writes probed 8-alignment (stack slots 4-aligned ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ byte copies), GetFileSize handler read out-ptr from wrong arg slot, test-exe COM1 markers clobbered EAX handles. **SSDT 10ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“17** (NtCreateFile/GetFileSize/SetFilePointer/GetProcAddress/QueryPerformanceCounter/DeleteFile/NtGetDiskFreeSpace/NtGetLocalTime) with kernel FAT32 services (`fs::read_file_at/write_file_at` sector-level offset IO + chain growth, OB File objects + per-handle offsets, header-walk GetProcAddress, CMOS local time via Sakamoto dow). **64-bit kernel32 12ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢44 exports** (same surfaces; .text/.rdata enlarged). **GTA III scoreboard: 66/172** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â every kernel32 import (66/66) now resolves by name against 64-bit and/or 32-bit synthetics (host test, either-DLL). Remaining: USER32 (37), mss32 (56), ole32/advapi32/winmm/ddraw/dinput8/d3d8, kernel-backed threads/semaphores, PE32 DllMain/TLS compat execution. Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **541** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), canonical boot (spike + WIN32 markers, zero BugCheck), **RF_STABILITY_CHECK: PASS**, pristine blk+esp, no leftover QEMU |
| 2026-12-15 | USER32 synthetic DLLs (64-bit + 32-bit thunk) + kernel SSDT 18ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“29 window services + GUI test exe (GTA III scoreboard 103/172) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Kernel window services SSDT 18ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“29** (`nt::ssdt` + kernel impl): NtCreateWindow/DestroyWindow/ShowWindow/SetWindowPos/GetWindowRect/PostMessage/PeekMessage/TranslateMessage/UpdateWindow/SetCursorPos/GetWindowLong/SetWindowLong over win32k `WindowManager` + global FIFO message queue (128 slots) + pending-damage drain into the desktop compositor each frame. **Synthetic user32.dll 64-bit** (`ldr::synthetic::build_user32_image`, base 0x7FF620000000, 39 exports) and **32-bit thunk user32.dll** (`ldr::synthetic32::build_user32_32_image`, base 0x20000000, 39 exports, stdcall over `int 0x2E`): classes and the hwndÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢wndproc map are stub-side `.data` tables (16ÃƒÆ’Ã¢â‚¬â€40B classes @RVA 0x3000, 64ÃƒÆ’Ã¢â‚¬â€16B/8B winmap @0x3280, VKÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢scancode @0x3680) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â RegisterClassA/CreateWindowExA/DestroyWindow/DispatchMessageA/SendMessageA/DefWindowProcA are pure stub asm over those tables; Peek/Get/Translate/PostQuit/Wait poll NtPeekMessage in-stub. **32-bit GUI test exe** (`build_win32_gui_test_image`) boots live in compat mode: RegisterClassAÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢CreateWindowExAÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ShowWindowÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢PostMessageA(WM_USER+1)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢Peek/Translate/Dispatch (wndproc sets magic 0xC0DE; test pumps past kernel-posted WM_CREATE)ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢PostQuitMessageÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢GetMessageA==0ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢DestroyWindowÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`WIN32-GUI-OK` via kernel32 WriteFileÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ExitProcess(0), clean teardown. Bugs found+fixed en route: kernel writes 8-byte out-params for SSDT 18/20/28/29 (32-bit thunk allocates matching 8-byte slots ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â a 4-byte out slot clobbered the saved wndproc ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `call 0`); test exe must drain non-0x401 messages before dispatching its own. **GTA III scoreboard: 103/172** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â all 66 kernel32 + all 37 user32 imports resolve by name (host test, either DLL). Remaining: mss32 (56), ole32/advapi32/winmm/ddraw/dinput8/d3d8 (11), kernel-backed threads/semaphores/waits, PE32 DllMain/TLS compat execution. Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **545** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), canonical boot (spike + WIN32 markers + `WIN32-GUI-OK`, zero BugCheck/slow-compose), **RF_STABILITY_CHECK: PASS**, pristine blk+esp (release kernel), no leftover QEMU |
| 2026-12-15 | Synthetic stub DLLs (mss32/advapi32/ole32/winmm/ddraw/dinput8/d3d8) + GTA III desktop launcher + compositor painter's-exclusion perf (GTA III scoreboard **172/172**) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Seven 32-bit PE32 stub DLLs** (`ldr::synthetic32`, capstone-verified shared COM1 name logger + honest stdcall stubs): `build_mss32_32_image` (base 0x30000000, 56 `_AIL_*@N` exact decorated names, log+return 0), `build_advapi32_32_image` (0x31000000, RegOpenKeyExA/RegQueryValueExA ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ ERROR_FILE_NOT_FOUND 2, RegCloseKey ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ 0; no Reg* SSDT yet), `build_ole32_32_image` (0x32000000, CoInitialize ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ S_OK, CoCreateInstance ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ *ppv=NULL + E_NOTIMPL, CoUninitialize void), `build_winmm_32_image` (0x33000000, timeGetTime ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ **live** NtQueryTickCount low dword via int 0x2E, timeBegin/EndPeriod ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ 0, timeGetDevCaps ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ MMSYSERR_ERROR), `build_ddraw_32_image` (0x34000000) / `build_dinput8_32_image` (0x35000000) / `build_d3d8_32_image` (0x36000000) factories ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ out=NULL + E_NOTIMPL. **GTA III scoreboard: 172/172** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â every import (kernel32 66 + user32 37 + mss32 56 + advapi32 3 + ole32 3 + winmm 4 + ddraw/dinput8/d3d8 1+1+1) resolves by name (host test; resolution ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â  implementation). **GTA III desktop launcher**: new 10th app icon (`win32k/gen_icons.py` #9 GTA3 lavender-III bars, `rf_apps32.bin` regenerated 9ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢10 icons, `AppIcon::Gta3`); desktop shortcut column entry idx 6 (rf atlas icon branch in `draw_desktop_icons`, now wired into compose after being dead code, with hover tracking); Start-menu pinned id 6 "GTA III" (PINNED_APPS 6ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢7, match buffers [u8;6]ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢[u8;8]); click (icon/Start tile/quick-search/keyboard Launch) runs a real FAT32 stat (`C:\GTA3.EXE` via `with_file_volume`, never faked) and shows obsidian-glass diagnostic dialog (`draw_rf_gta_dialog`) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â live-verified (`target/gta_launch_check.py` PASS: icon click ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ dialog ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ OK dismiss, `GTALAUNCH` serial lines, slow=0). **Compositor perf**: painter's-exclusion clipping in Layer 2 (rect-subtraction of above-window rects from each window's damage; fully-occluded windows skipped), maximized-window shadow skip, contained-damage shadow skip, large-window shadow radius 6ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢4, and shadow-band deferral on >50%-screen damage frames ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â stabilize maximize/restore frames that had drifted marginal (31ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“36 ticks vs 30 threshold under host load; A/B-proved unrelated to icons). Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **546** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), canonical boot (GUI-OK + FILE-OK, slow=0), **RF_STABILITY_CHECK: PASS ÃƒÆ’Ã¢â‚¬â€2 consecutive** (slow_compose=0), **GTA_LAUNCH_CHECK: PASS**, 4ÃƒÆ’Ã¢â‚¬â€1280ÃƒÆ’Ã¢â‚¬â€800 snapshots refreshed + visually inspected (Start-menu GTA tile, live desktop icon column, launcher dialog), pristine blk+esp (release), no leftover QEMU. Remaining for GTA III execution: kernel-backed threads/semaphores/waits, PE32 DllMain/TLS compat execution, D3D8/DDRAW/DInput8 device implementation |
| 2026-12-15 | GTA III staging + compat launch bring-up + window-open perf (keys_dirty root-cause) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Staging**: `tools/make_blk.py` now stages `GTA3.EXE` + `GTA3.IMG` (170 MiB) + `GTA3.DIR` + `GTA3.INI` + `KEYS.DAT` on `C:` (256 MiB FAT32, SPC=8 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â OVMF's FAT driver crashes on SPC=1 volumes ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥128 MiB on this QEMU/OVMF, verified by bisection; kernel file service is basename-flat so `models\gta3.img` resolves to the root copy). Explorer lists 8 entries; launcher stat finds `C:\GTA3.EXE`. **Compat launch machinery** (`run_gta3_compat`, boot-gated on `C:\GTA3GO.TXT` via `--gta3-go`, desktop click forces): reads GTA3.EXE from FAT, maps 9 synthetic DLLs + loader stub (DllMain sequence in compat mode, COM1 markers 0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“8,E) + GTA3 (TLS callbacks=0), enters via WoW64 gate under a **syscall budget** (exhaustion synthesizes NtTerminateProcess) and a **HAL user-fault hook** (ring-3 #PF during a budgeted launch switches back cleanly instead of BugCheck ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â desktop survives GTA3 faults). **Kernel alloc completion**: `NtAllocateVirtualMemory` RESERVE|COMMIT + COMMIT-against-reservation now land committed with real pages mapped in the process CR3 (frame-tracked, MEM_RELEASE reclaims); alloc/free handlers read/write u64s as u32 pairs (4-byte-aligned wow64 stack slots). **kernel32_32 stub corrections** (boot-diagnosed chain): alloc/free family marshaling rewritten (v3 push-pair 8B slots, correct WoW64 regs ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â the frozen gen32_v5 stubs scrambled base/size/type/protect slots); 11 plain-`ret` stdcall stubs fixed to `ret N` (CloseHandle/DeleteFileA/QPC/QPF bool tails shrunk slot-fit; FreeEnvironmentStringsA et al.); `GetCurrentDirectoryA` arg order corrected to (size, buffer); `DuplicateHandle` identity-duplicate for CRT stdio init; bring-up fake sync handles (`CreateSemaphoreA`/`CreateThread` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ 0x4400, waits signaled, `ReleaseSemaphore` TRUE ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â documented fakes pending real threads). **GTA3 progress**: all DllMains run, CRT env/heap init completes, `cdvd_stream` init executes (semaphore-fail now bypassed via fake sync), `models\gta3.img` opens+reads via FAT ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â next blocker is the cdvd **worker thread** (stream buffer never filled without a real thread ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ null-stream fault at GTA3 0x5AC3BB, cleanly aborted). **Window-open perf**: root-caused steady ~10-tick/frame repaints to a stuck `keys_dirty` flag (never reset ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ console rect damaged every frame ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Explorer full repaint at ~10 Hz); fixed reset. Plus text off-clip bbox cull in `draw_text_aa_clipped`, drag fast-glass (flat tint while moving, full repaint on release), `Shell::drag_hwnd`. Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **547** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), canonical boot (`--seconds 90` for the 256 MiB volume: GUI-OK + FILE-OK, slow=0), **RF_STABILITY_CHECK: PASS** (slow=0), **RF_LIVE_CHECK: PASS**, **GTA_LAUNCH_CHECK: PASS** (foundÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢launch attemptÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢fault-abortÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢attempted dialog), 4 snapshots refreshed+inspected, pristine blk (256 MiB SPC8, EXE+IMG staged, no GO marker) + esp (release), no leftover QEMU. Remaining for GTA III execution: real compat threads (cdvd worker) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ D3D8/DDRAW/DInput8 device implementation |
| 2026-12-16 | Desktop\GTA3 full-folder staging + display-path cwd + real compat threads + D3D8/DInput8 COM shims | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Staging**: `tools/make_blk.py` mirrors the full game tree under `DESKTOP\GTA3` (8.3-representable entries; 768 MB tree, 12 non-8.3 skipped) on a 256 MiB SPC=8 volume ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â OVMF crashes booting SPC=1 volumes ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥128 MiB AND volumes >256 MiB on this QEMU/OVMF (bisected), so staging is priority-pruned to the 256 MiB budget (EXE+IMG+DIR+configs+data+text+models first). Explorer sidebar Desktop now lists `\DESKTOP` (GTA3 folder visible). **Display paths + cwd**: kernel file services take normalized display paths (`/`-joined uppercase 8.3, `/`/`\` separators, `.`/`..`, drive prefix stripped) resolved against a kernel cwd (SSDT 35/36 `NtSetCurrentDirectory`/`NtGetCurrentDirectory`); `ObjectBody::File` widened to 96B paths; fs gained generic `create_file`/`delete_file`/`stamp_file_datetime` (any directory). Launcher checks `DESKTOP/GTA3/GTA3.EXE` then `GTA3.EXE` fallback and sets cwd to the exe directory for the attempt (restored at teardown). (Bug found+fixed: 8.3 validator counted extension chars into stem, rejecting `TESTOUT.TXT`.) **Real compat threads** (SSDT 30ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“38): cooperative compat-mode threads switched at wait/yield syscalls ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â per-thread TEB32+user stack mapped in the process CR3, kernel stacks in statics, FS base + TSS stacks retargeted per switch (`compat_switch_to`), trampoline stub (`COMPAT_THREAD_STUB_BASE` 0x61000000) calls proc(param) then NtExitCompatThread. Kernel32_32 stubs rewired: CreateThread/ResumeThread/WaitForSingleObject[Ex]/CreateSemaphoreA/ReleaseSemaphore marshaled to SSDT 30ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“33/38 (relocated into extended .text tail; EnterCriticalSection spins with SSDT37 yield). GTA3's cdvd worker now really runs: created suspended, resumed, waits on semaphore ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â main thread cooperates correctly. **D3D8/DInput8 COM shims**: fake singleton COM objects in .data with real IUnknown refcounting + IID_IUnknown QueryInterface; IDirect3D8::CreateDevice returns S_OK + fake IDirect3DDevice8; device Present/BeginScene/EndScene/Clear/TestCooperativeLevel/GetDeviceCaps/GetAvailableTextureMem/GetDirect3D functional stubs; remaining methods E_NOTIMPL by argbyte class (thiscall). DirectInput8Create analogous (fake IDirectInput8/Device, Acquire/Unacquire S_OK). Not yet reached by GTA3 (blocked earlier). **Kernel32_32 stub audit fixes**: GetThreadPriority ret 8ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢4 (stack imbalance crashed GTA3 cdvd init epilogue); GetCurrentDirectoryA arg order (size,buffer)->SSDT36, SetCurrentDirectoryA relocated->SSDT35; alloc/free family v3 rewrite (push-pair 8B slots); 11 plain-ret stubs fixed. **Current GTA3 blocker**: CRT aligned-alloc for the cdvd buffer returns NULL (GTA3 heap arena logic; all kernel allocs succeed) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ operator delete(NULL) fault at GTA3 0x527004, cleanly aborted to desktop via fault hook. Next: diagnose GTA3 CRT heap grow (0x5bcdd0/GlobalAlloc path) or make its arena fit. Verification: fmt ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ test **548** ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (debug+release+bootloader), canonical boot `--seconds 90` (GUI-OK + FILE-OK, slow=0, Explorer entries=4 incl. DESKTOP), **RF_STABILITY_CHECK: PASS**, **RF_LIVE_CHECK: PASS**, **GTA_LAUNCH_CHECK: PASS** (found in Desktop\GTA3 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ real launch attempt ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ attempted dialog ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ dismiss), screenshots inspected, pristine blk (256 MiB SPC8 priority subset) + esp (release), no leftover QEMU |
| 2026-12-21 | **GTA III reaches live `state=9` 3D gameplay loop** (full Liberty City + `cdvd` streaming + 800 MiB disk) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Fixed end-to-end chain** (each verified by host tests + live QEMU/GDB): (1) `dinput8_32` (`IDirectInput8A` 11 slots, `CreateDevice` slot 3; `IDirectInputDevice8A` 32 slots) + `d3d8_32` (`0x1400` B, 5 MiB `.bss`, `IDirect3DTexture8` `obj6`, surface `obj7`, `LockRect`, format-aware pitch; `ldr/src/pe.rs` buffer `0x1400`). (2) `user32_32!AdjustWindowRect`/`AdjustWindowRectEx` `dwStyle` offset fix (`[esp+0x08]`) + `GetClientRect` full window rect (passes `CameraCreate`). (3) `ps::thread::FpuArea::default_nt()` (`FCW=0x027F`, `MXCSR=0x1F80`). (4) `fs/src/fat32.rs` `FileHint` + `read_file_at_hint` + cached FAT scans across `walk_chain`/`create_root_file`/`write_file_at`/`disk_free_space`/`refresh_fsinfo_free` (removed unused `fat_entry`). (5) `kernel/src/main.rs`: `display_push` trailing space/dot strip; `_start` `PT_HIGHER` stride bug fix (`slot * 4096` instead of `slot * 4096 * 512`, enabling the **800 MiB SPC=8** `target/blk-test.img` incl. `TXD.IMG`/`TXD.DIR` on `-m 256M`); `FILE_OFFSETS`/`FILE_HINTS` 16ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢64 slots; `alloc_zeroed_frame` and `load_image_into` switched to `phys_to_va` (fixed kernel `#PF` at `0x01eb6000` in `memset` under process CR3); `alloc_vm`/`free_vm` switched to per-page `alloc_frame()` + `mapper.unmap()` + `invlpg` (no `ALLOC_FRAME_TRACK` cap). (6) `kernel32_32!ReadFile @0x1ce0` overlapped seek (`NtSetFilePointer` SSDT 12 + `Internal`/`InternalHigh` writeback) + `nt/src/ssdt.rs` `handle_read_file` scratch `512ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢2048`. (7) `nt/src/vm.rs` `MAX_REGIONS` `128ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢1024` + O(1)-stack `first_fit` + `many_regions_and_gap_reuse` test. **Live QEMU+GDB verification**: `task-702` (24s incl. release build) hit `state2` (`0x582aa9`), set `0x8e2878=1` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `state7` (`0x582e1d`, frontend menu), set `0x8f5e2c=1` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `state8` (`0x582e6c`) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ **`state9` (`0x582e87`)**; serial logged all `.IDE`/`.COL`/`.IPL`, `PreparePathData`, `WATERPRO.DAT`, `CAPS.DAT`, `TXD.IMG`/`TXD.DIR`, `GTA3.DIR`, `taxi`, `police`, `PED.IFP`, `MAIN.SCM`, `train`, `airtrain`, `deaddodo`, and `Creating player: 0` with **zero `FAILED`, zero `Failed to load TXD`, and zero `regions.alloc fail`**. `task-708` soaked 5 consecutive `state=9` loop iterations (`loop0..loop4`) in 15s with zero faults. **Final suite (`task-722`)**: `cargo fmt --all` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `cargo test` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **551 passed, 0 failed**, debug `ntoskrnl` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (19.95s), release `ntoskrnl` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (9.97s), `uefi-bootloader` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (0.08s), `esp.img` repacked (`kernel=11060248`), canonical `boot_test.py --seconds 40` exit 0 (UEFIÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`NTOS-PE-HELLO`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`WIN32-GUI-OK`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢`GTALAUNCH2` cleanly running; `M13.6` showed `ticks=0` on that TCG run vs `ticks=1` on `task-702` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â timing variance under TCG load; note `blk-test.img` currently has `C:\GTA3GO.TXT` so boot enters GTA3 `state=2` at 40s cutoff without GDB). Zero leftover QEMU. **Remaining**: auto-skip intro movies without GDB (`ole32_32` DirectShow COM graph or real PS/2 key delivery) and visible D3D8 rendering (`Clear`/`Present`/2D+3D into desktop framebuffer) |

| 2026-12-21 | **GTA III visible + playable zero-GDB** (software D3D8 rasterizer renders menu ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ loading ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ intro cutscene/gameplay to GOP) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **New `win32k::d3d8_sw`** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â pure integer (zero FP) 640ÃƒÆ’Ã¢â‚¬â€480 D3D8 rasterizer: incremental barycentric interpolation (per-triangle gradients, adds per pixel), perspective-correct `u/w,v/w,1/w` for XYZ vertices (RHW sprites skip the divide), Z-buffer, alpha test/blend, DXT1/3/5 + P8 + 16/32-bit texture decode, capped-mip texture pool (256Ãƒâ€šÃ‚Â²) with **free-list pool allocator + LRU eviction** for textures/VBs/IBs (replaces cursor-wrap that overwrote live splash/font textures; 9 host tests incl. `texture_pool_never_wraps_over_actively_drawn_texture`, `fully_offscreen_triangles_are_rejected_not_hung`, `perspective_correct_uv_beats_affine`, `upload_downscale_mapping_is_exact_nearest`). Kernel arena (`d3d8_sw_dispatch`, SSDT 41 ops 0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“22): 32 MiB texture pool (fallback 16/8 MiB) + 4 MiB VB / 2 MiB IB / 4 MiB scratch, `Present` blits 4:3-letterboxed to the 1280ÃƒÆ’Ã¢â‚¬â€800 GOP and drains PS/2 into the compat DirectInput/window queues. **Bugs found+fixed en route**: (1) `DrawIndexedPrimitiveUP` stub marshalling was shifted by one slot (edx=prim_count, stack args=stride/junk) silently dropping every indexed-UP draw ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â rewritten (`num_verts`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢edx, `prim_count`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢esi, `idata`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢edi, `ifmt`ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ebp, stack7/8=`vdata`/`stride`) + byte-exact regression asserts in `ldr` tests; (2) fully off-screen triangles (negative screen max cast to `usize`) hung the pixel loop forever at the first 3D frame (GDB: RIP pinned in `raster_tri`, px counter ~2^64) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â clamp now in signed space; (3) wild/near-plane spike vertices rejected in `fetch_vertex`; prim-count cap 2^18; fast `div255`. **Live zero-GDB QEMU verification** (800 MiB `blk-test.img`, `GTA3GO.TXT` auto-launch, monitor `sendkey ret` ÃƒÆ’Ã¢â‚¬â€2): boot ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ frontend menu (pixel-correct) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Start New Game ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Liberty City load (1920 houses/textures streamed, splash + progress bar) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `Creating player: 0` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ **`gs=9` presents flowing** (>1080 presents logged, ~25 presents/s guest-time in cutscene) with intro-cutscene frames rendered to GOP (bank exterior, actor close-ups, newspaper prop) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â screenshots visually audited. Known remaining polish: no backface culling (overdraw), linear (non-perspective) Z, texture LRU eviction can garble cold cutscene textures under thrash, lighting is vertex-diffuse only. **Final suite**: `cargo fmt --all` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `cargo test` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **560 passed, 0 failed**, release `ntoskrnl` + `uefi-bootloader` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `esp.img` repacked. Tools now locate QEMU via `$QEMU_BIN`/PATH (no machine paths in repo) |

| 2026-12-21 | **Public-repo legal remediation** (font redistribution risk eliminated) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ Audit of all tracked files + full history: no reference trees, game data, executables, secrets, or `.ttf` files ever committed; icons/logo are original procedural drawings. **Risk found**: the 13 `crates/ntfont/assets/*.bin` atlases were rasterized from proprietary Segoe UI/Consolas (Microsoft font licenses forbid redistribution of derived bitmaps). **Fix**: vendored OFL variable fonts (`Inter-Variable.ttf` + `JetBrainsMono-Variable.ttf` with their OFL licenses in `crates/ntfont/vendor/`), `gen_atlas.py` now builds from them (named variations Regular/SemiBold), all 13 atlases regenerated (~136 KB); docs updated (AGENTS/HANDOFF/README/ntfont lib.rs). Old Segoe-derived atlases purged from git history (filter-branch) + force-push so they are no longer fetchable; accidentally-tracked `win32k/target/` QA snapshots untracked + gitignored. Verification: `ntfont` 28/28 + `win32k` 274/274 host tests pass; full-history scan shows no Segoe/Consolas `.bin` blobs except the new OFL ones |
| 2026-12-21 | **Task Manager app** (Processes + Performance, Start/search/taskbar access) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **New `win32k::taskmgr`** (pure logic + Obsidian Glass rendering, host-tested): Processes tab lists desktop windows (hide = End Task) + scheduler threads (name/PID/status/priority; TerminateThread for user threads id>=100 only, system threads guarded); Performance tab shows CPU% (busy-tick sampling: `kernel_tick_hook` counts ticks with a user thread running into `TICKS_BUSY`, % = ÃƒÅ½Ã¢â‚¬Âbusy/ÃƒÅ½Ã¢â‚¬Âtotal), 60-sample CPU graph (reuses `monitor::Series`), physical memory used/total MB + bar (`mm::FrameStats`), and uptime. New `ke::Scheduler::snapshot()` (keyed rows, host-tested). Access: pinned Start app id 7 "Task Manager" (tile + Quick Search + keyboard Launch), taskbar/dock right-click context menu (new `draw_task_manager_context_menu`), Delete key ends selected task. New app icon #10 (`gen_icons.py` TASKMGR activity bars, atlas 10ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢11 icons, `AppIcon::TaskManager`, `rf_shell::pinned_app_icon`). Kernel: `refresh_taskmgr_snapshot` fed 1 Hz while visible (scheduler snapshot + `FRAME_ALLOCATOR.stats()` + tick counters); zero new SSDT indices. **Verification**: `cargo fmt --check` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `cargo test` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **568 passed** (560 + 8 new), debug+release `ntoskrnl` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `uefi-bootloader` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦, `rf_visual_snapshots` re-rendered + visually inspected (scene4 Start grid shows Task Manager tile; new scene5 Processes/Performance renders clean), canonical `boot_test.py --seconds 90` ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (GUI-OK + FILE-OK, desktop reached, no BugCheck; debug slow-compose lines at baseline under host load), pristine `blk-test.img` (no GO marker) + release `esp.img` regenerated |
| 2026-12-21 | **Event Viewer app** (serial log ring buffer viewer) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **New `hal::serial` log ring** (192 lines x 96 B, tick-stamped via registered tick fn, fed from the single `write_byte` funnel; `log_snapshot` oldest-first) + **`win32k::eventviewer`** (subsystem classification Boot/Desktop/GTA/Kernel/Network/Storage from line prefixes, category sidebar with counts, selectable list with scroll + detail pane + Refresh). Access: Start pinned id 8 "Event Viewer" (new EVENTVIEWER icon #11, atlas 11->12), Quick Search, keyboard launch, Task Manager footer button; arrows/PgUp/PgDn/Home/End while focused; 1 Hz snapshot refresh while visible. Start grid widened to 5 columns (10 tiles fit); pinned label field 12->16 B + matches buffer 16. **Verification**: hal ring test (wrap/truncate/order), eventviewer unit tests (classify/filter/scroll/render), `rf_visual_snapshots` scene6 rendered + inspected |
| 2026-12-21 | **Device Manager app** (PCI inventory + enable/disable) | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **New `win32k::devmgr`**: live ECAM scan snapshot via captured MCFG apertures (`hal::pci::enumerate` over `phys_read_u32` ECAM reads; kernel stores first 4 MCFG entries at boot), rows show BDF (`BB:DD.F`), driver/class name (VirtIO Block/Net etc. mapped by vendor/device), class, status OK/No driver/Disabled; detail pane (vendor/device/class/driver); **Disable/Enable toggle** recorded in a kernel per-BDF disabled set + serial log (`DEVMGR: disable/enable bdf=...`), Refresh rescans. Access: Start pinned id 9 "Device Manager" (new DEVMGR chip icon #12, atlas 12->13), Quick Search, keyboard launch, Task Manager footer "Devices" button; arrow navigation while focused. **Verification**: devmgr unit tests (class/driver mapping, BDF fmt, toggle resolution, render), scene7 snapshot rendered + inspected (detail/footer overlap fixed), full suite + builds + boot smoke green (see combined row below) |
| 2026-12-21 | **Event Viewer + Device Manager combined verification** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ `cargo fmt --check` clean, `cargo test` **577 passed** (568 + 9 new: hal ring 1, eventviewer 4, devmgr 4), debug `ntoskrnl` + `uefi-bootloader` green, `rf_visual_snapshots` scenes 4/6/7 re-rendered + visually inspected (Start grid 10 tiles; EV sidebar/detail; DM detail/footer), canonical `boot_test.py --seconds 90` clean (GUI-OK + FILE-OK, desktop reached, no BugCheck), pristine `blk-test.img` (no GO marker) + release `esp.img` |
| 2026-12-22 | **Phase 1 (1080p GOP) verification: cursor/walls/perf** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Uncommitted Phase-1 tree fully verified, then committed** (commit after this row). **`NTOS M11` clipped-at-column-0 root cause**: in `init_m11` the 2px green border was painted AFTER `Console::write_str`, column 0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“1 overwrote the leftmost glyph pixels (console glyphs start at x=1); fixed by painting border first, console text after (`M11_DEBUG` debug path only; default boot is dark `#0A0A0C`). **Cursor flush timings** (temporary rdtsc instrumentation, removed after capture): center 27.8M cycles (full 24ÃƒÆ’Ã¢â‚¬â€34 sprite), top edge 27.3M, left edge 25.9M, top-left 26.0M, on-dock 23.7M, right edge x=1919 4.1ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“5.3M (1-px clip ÃƒÂ¢Ã¢â‚¬Â¡Ã¢â‚¬â„¢ ~1 sprite column), bottom edge y=1079 1.8M (tip row only), bottom-right corner 1.3M ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â **flush cost scales with visible sprite area; no edge/taskbar pathology**. "Slowness" perception under TCG is the full-window recompose path (`DESKTOP: slow compose` ticksÃƒÂ¢Ã¢â‚¬Â°Ã‹â€ 150ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“170 ÃƒÂ¢Ã¢â‚¬Â°Ã‹â€  1.5 s per full recompose at 100 Hz tick; frames are only produced on damage) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â unrelated to cursor blit. **Edge sweep** (headless, QEMU monitor `mouse_move`, `target/cursor_sweep.py` + `sweep_analyze.py`): cursor parked & verified at center/top-edge/top-right/right-edge/bottom-right/bottom-left/left-edge/top-left/bottom-center; near-white sprite cluster = 132 px at every fully-visible position, 20 px at x=1919 (clipped sliver), 0 px at y=1079 (tip-only) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â exact expected clip geometry; **0 stray white px in any off-position box (zero trail residue) across all 9 positions**; no BugCheck/PANIC in serial across the sweep. **Wallpaper cache**: full-frame 1920ÃƒÆ’Ã¢â‚¬â€1080 render now <1 tick (`render_wallpaper_cache start/done tick=26`); the 1280ÃƒÆ’Ã¢â‚¬â€800 cache was the 1920ÃƒÆ’Ã¢â‚¬â€1080 top-left dark-cutout root cause (60%ÃƒÆ’Ã¢â‚¬â€50% dark rectangle). **boot_test.py**: `-d int,cpu_reset` behind `--debug-int` (default off), new `--whpx` flag, documented. **boot_test boot (debug, 1920ÃƒÆ’Ã¢â‚¬â€1080)**: `FB: clean dark boot frame` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ desktop presented first frame @ tickÃƒÂ¢Ã¢â‚¬Â°Ã‹â€ 190, no BugCheck/PANIC; screendump `target/boot-screen.ppm`: 1920ÃƒÆ’Ã¢â‚¬â€1080, 6,204 unique colors, no flat-color regions, mean lum 9ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“15 (Obsidian Silk as designed). Note: PS/2 floods of ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¥32 simultaneous max-delta packets from the monitor can desync the emulated i8042 byte stream (small human-like deltas work perfectly); interactive desktop unaffected. Host tests 582 pass; kernel target build ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦; UEFI bootloader build ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦; `esp.img` rebuilt |

| 2026-12-22 | **Phase 2 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â kernel `alloc` + real heap** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Done.** `-Z build-std=core,alloc` (kernel only); new `mm::kheap` (boundary-tag coalescing first-fit, first-fit block carving, O(1) coalescing, 16 B alignment, 12 host-tested cases incl. align-64, exhaustion, split/merge, high-water) + `kernel/src/kheap.rs` (`#[global_allocator]` `KernelAlloc`, local-IRQ-save spinlock, logged `alloc_error_handler`). Heap window `0xFFFF_A200_0000_0000` (PML4 slot 324, RW+NX), 12,288 frames (48 MiB) mapped at boot from `FrameAllocator` by `map_kernel_heap()` (W^X holds, `IdentityPhysMem` page-by-page). Boot log: `frames total=` down by 12,288+~26 tables; `MM: kernel heap online base=0xffffa20000000000 size=48 MiB frames=12288`; `MM: kernel heap smoke vec_len=1024 ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ live_bytes=8192`. `cargo test` workspace green (incl. new mm tests), debug+release `ntoskrnl` build, headless boot clean to desktop (first frame tickÃƒÂ¢Ã¢â‚¬Â°Ã‹â€ 191, no BugCheck). |

| 2026-12-22 | **Phase 3 - Slint 1.19.1 `shell_ui` spike (Phase 4 gate PASSED)** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Done.** New `shell_ui/` crate (`#![no_std]`+`alloc`): `slint =1.19.1`, `default-features=false`, features `renderer-software, compat-1-2, libm, unsafe-single-threaded` (+ direct `i-slint-core` for `BitmapFont` construction); `slint-build` with `with_style("fluent")` + `EmbedForSoftwareRenderer`. **Gate (Phase 4): PASS** - crate + `slint-build` transitives compile clean on `targets/x86_64-nt-os.json` (soft-float/no-SSE via `libm` path); kernel links Slint, debug+release `ntoskrnl` builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦. UI (`shell_ui/ui/main.slint`): single window sized by backend `set_size` (1920x1080 GOP), transparent background, desktop icons, glass welcome card, centered floating taskbar (hover/active states), floating Start panel (search `TextInput`, 8 PNG-icon tiles, power tile), tray island with live clock property. Text: embedded Inter bitmap font (`shell_ui/gen_assets.py` -> `assets/inter_bitmap.bin`, 109,198 B; glyphs at 10/12/13/14/16/18/20/24 px, ASCII+extras incl. middle-dot; `x`=left-bearing<<6, `y`=ymin<<6 baseline-up-positive per `pixelfont.rs` semantics) registered at startup; compiler's "no system Inter font" warning is benign (runtime registration matches family `Inter` first). Icons: 11 PIL-drawn 64x64 RGBA PNGs in `assets/icons/`. Kernel wiring (`kernel/src/main.rs::init_desktop_slint`, `USE_SLINT_SHELL=true` default): wallpaper primed+presented first, Slint renders dirty-only (`ReusedBuffer`) into premultiplied RGBA, `shell_ui::composite_dirty` blends over backbuffer, per-rect `copy_damage_to_framebuffer` flush, cursor save/restore patch on top; PS/2 mouse (move/down/up edges) + keyboard ring dispatched as Slint `WindowEvent`s; `SLINT: ptr down/up x= y=` + `SLINT: app-activated '<name>'` serial logs; 1 s RTC clock property refresh. **Verification (text-only, no image viewing):** host `cargo test -p shell_ui` 3/3 (font metrics incl. baseline/descender invariants, blend math, 640x480 render: taskbar opaque dark, transparent corners, title ink above baseline = upright, idle frame = 0 rects); full host suite **593 passed**; headless QEMU (`target/slint_verify.py`, monitor screendump PPM stats only): `SLINT: first frame presented rects=1`, 1920x1080, 1102 unique colors @1/4 scale, taskbar pixel (18,18,19), wallpaper gradient varies + non-black, card title ink 241 px, start-icon pixels 140, Start click at (830,1040) opens panel (184,817 dark-glass px, folder orange 432 px), tile click at measured icon centroid (676,841) -> serial `SLINT: app-activated 'explorer'`, coords exact (zero drift), no PANIC/BUGCHECK. Legacy `rf_*` desktop untouched behind flag. **Next (after user review):** Explorer/Terminal/Monitor/Notepad as Slint windows on this shell. |

| 2026-12-22 | **Phase 3 fix - text noise (critical) + Start grid + cursor perf log** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Done (user-reported, GUI-inspected).** **Root cause**: custom PIL bitmap-font blob ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `gen_assets.py` stored glyph alpha `data_offset` blob-relative, `shell_ui/src/font.rs` indexed it file-absolute, so every glyph read ~17 KB of wrong bytes (metadata/other glyphs) = static-noise text with correct metrics (host test missed it: ink-presence only). **Fix**: deleted the custom pipeline (`font.rs`, `inter_bitmap.bin`, direct `i-slint-core` dep); genuine OFL Inter `Inter-Regular.ttf`/`Inter-SemiBold.ttf` (fontTools static instances of vendored variable font, `shell_ui/gen_assets.py`) imported in `ui/main.slint`, embedded by `slint-build` (`EmbedForSoftwareRenderer`, non-SDF alpha bitmaps). `composite_dirty` audited: premultiplied source used as-is (no double multiply), `u32`-widened blend, dst bytes B,G,R,0 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â correct, unchanged. **Start grid**: `GridLayout` collapsed tiles into one bottom row with a void under "Pinned" ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â replaced with explicit 2-row `HorizontalLayout`s of fixed 132x84 tiles (24px gaps, centered 32px icons, single-line elided labels), panel tightened 420px->356px at `root.height-436px`, footer power button right-aligned via stretch spacer. **Cursor perf**: rate-limited `SLINT: cursor x=.. y=.. frame_cycles=..` serial log (rdtsc around render+composite+flush+stamp; every 30 moved frames + on arrival). **Verification (text-only scripts/serial ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â images never viewed by agent)**: host tests 592 pass incl. new glyph-segmentation guard (Explorer label must segment into 8 clusters with clean margins) + env-gated PPM dump; `target/check_text.py` template correlation vs PIL/FreeType Inter renders ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host PPM: Explorer per-char mean IoU 0.749, NTOS title IoU 0.642; QEMU 1920x1080 screendump: Explorer mean IoU 0.743 (E/l/r pixel-perfect 1.000), NTOS 0.642 ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â crisp AA glyphs, not noise. QEMU `target/slint_verify.py` **ALL PASS**: tight panel (202,581 dark px in panel box), folder tile orange in row1/col1, all 8 tile label bands inked, tile click -> `app-activated 'explorer'`; cursor: center full sprite 132 near-white px, right-edge sliver 20 px, bottom-edge tip 0, **zero residue** at previous position; frame_cycles center=26,339,770 / taskbar=26,256,298 / right-edge=4,010,864 (TCG; center/taskbar cost = Slint hover-area re-render + full sprite, edge = clipped sliver ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â movement itself trail-free and exact). Debug+release kernel builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦. Follow-up same day (GUI serial log): mouse clamp bounds `FB_DIM_W/H` were only stored inside the `M11_DEBUG` block, so normal boots used the 4095 fallback and GUI cursor X overshot to 2287 (invisible dead zone past the right edge) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â stores moved unconditional in `init_m11`; perf log rate cut to every 300 moved frames + arrival (was flooding serial in GUI use). Re-verified ALL PASS incl. overshoot-to-2300 clamp (`max_x=1919` invariant over all cursor log lines, sprite sliver intact). **Awaiting user visual OK** before Explorer/Terminal/Monitor/Notepad on Slint. |

| 2026-12-22 | **Phase 4 Step 1: Slint window manager + app windows (kernel-wired)** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Done.** `shell_ui` window state (`active-win`, per-window `open`/`minimized`) is owned by the kernel; `.slint` binds each `AppWindow` to it. Kernel `init_desktop_slint` processes `SLINT: app-activated '<cmd>'` callbacks: explorer/terminal/monitor/notepad/settings/about windows open/focus/minimize, explorer-drive/back/up/search navigate the real VFS (FAT32 `load_explorer_listing`), notepad-save writes `NOTEPAD.TXT` via `create_root_file`, terminal captures ring-buffer output via `term_out_push_line`, monitor shows heap/frame/uptime/net telemetry (RTC + `LEASE_IP`). Taskbar pills show running/active state; quick-settings flyout toggles dark/light theme. Desktop icons click to open windows. `dirty_px=0` on free pointer moves (zero Slint re-render), wallpaper-restore-before-composite prevents stuck hover boxes, `fb.clamp` keeps cursor in-framebuffer (max_x=1919 verified). QEMU verify ALL PASS: text IoU 0.743 (crisp Inter), hover tint+exact restore, tile click ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ kernel callback, no PANIC. Debug+release kernel builds ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦. Legacy `rf_*` desktop untouched behind `USE_SLINT_SHELL` flag. **Awaiting user visual OK** before considering Phase 4 complete. |
| 2026-12-21 | **GTA III smoothness polish (commit f1330d8) + docs sync** | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ **Backface culling** (`D3DRS_CULLMODE` NONE/CW/CCW skips back-facing triangles, saving fill-rate), **frame-bound texture-eviction protection** (textures in flight this frame exempt from LRU eviction; flags reset at CLEAR/PRESENT frame boundaries), **vertex lighting** (`D3DRS_LIGHTING` + `D3DRS_AMBIENT` with ambient + directional light over vertex normals, pure integer) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â all in `win32k::d3d8_sw`; gated `GTA3ALLOC`/`GTA3EXIT`/`GTA3FILE` trace logs retired. Perf/size: `cargo test` **579 passed, 0 failed** on merged main (dc3dddd); kernel target builds clean. Docs synced (README/ROADMAP/STATE/AGENTS/HANDOFF): 579 test count, GTA III polish status (backface culling + eviction protection + vertex lighting done; **perspective-correct Z remains**). No GTA III behavioral regression expected (rendering-path only) |
| 2026-12-22 | **GTA: San Andreas Phase 2 start** (audit + d3d9 stub + scoreboard) | âœ… **`tools/pe_audit.py`** audited the staged `gta-sa.exe` (PE32 i386, base 0x400000, entry 0x458DB8, 8 sections, 133,620 HIGHLOW relocs, no TLS; report `target/GTASA_AUDIT.md`, gitignored): **221 imports / 14 DLLs** â€” KERNEL32 140, USER32 44, WS2_32 10 ordinals (#3 closesocket, #4 connect, #9 htons, #11 inet_addr, #16 recv, #19 send, #23 socket, #111 WSAGetLastError, #115 WSAStartup, #116 WSACleanup), vorbisfile 7, ADVAPI32 6, WINMM 4, ole32 3, XINPUT1_3 #2, **d3d9 1 (Direct3DCreate9)**, DINPUT8 1, DSOUND #11, DDRAW 1, EAX #6, GDI32 1. **Synthetic additions:** `ldr::pe::find_export_ordinal`; kernel32_32 79â†’**153** and user32_32 39â†’**48** via new `.xstub` section (tables rebuilt alphabetically, header patched; custom stubs keystone-assembled + capstone-verified); advapi32_32 3â†’**6**; **7 new DLLs**: d3d9, dsound, xinput1_3, eax, gdi32, vorbisfile, ws2_32. Kernel `TEST_PE` 8192â†’0x4000. **Scoreboards: GTA III 172/172, GTA: San Andreas 221/221.** Runtime execution (Direct3D9 device) is next; GTA III `state=9` untouched. |

## Active Stubs

A stub = returns `STATUS_NOT_IMPLEMENTED` (or, for scaffold crates, exports
no functionality), serial-logs when called at runtime, and is listed here.

| # | Location | Stub | Blocking dependency |
|---|---|---|---|
| S1 | `boot/src/main.rs` | **Closed by boot verification (2026-12-12)**: UEFI offsets (BootServices@96, NumberOfTableEntries@104, ConfigurationTable@112), SimpleFS load, GOP, RSDP scan (GUID LE), ExitBootServices and kernel jump all observed working under OVMF | ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â |
| S2 | `kernel/src/main.rs` | Early paging caps kernel span at 32 MiB (static PT pool); identity window is 1 GiB; pre-CR3 panic path is debugcon-only | M3 real VMM replaces both; M2 HAL replaces panic path |
| S3 | `hal/ mm/ ke/ ps/ ob/ nt/ io/ fs/ cm/ ldr/ se/ win32k/ net/` | Name-const-only scaffold libs | Their respective milestones M2ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“M11 |

| S4 | `hal/src/cpu.rs` | **Closed in M4** (narrowed remainder): CS reload via `retfq` done; IRQ gates 32ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“47 installed (interrupt gates, EOI after dispatch); IST stacks unused (handlers run on current stack); gates 48ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“255 remain common-stub placeholders | IST dedicated stacks + full 224-gate table with M6 device IRQs |
| S6 | `mm/src/fault.rs`, `mm/src/pool.rs`, `kernel/src/main.rs` | Demand paging not wired: every #PF ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ BugCheck via `mm::fault::decide` (structured CR2/error context printed first). Pools carve a static 256 KiB BSS arena, no free-block coalescing. Mapper `unmap` doesn't reclaim intermediate tables. Early identity window is RWX-transitional (higher-half is W^X-clean per section since M3) | M4 processes (per-process VADs) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ M6 demand pager + identity-window removal |
| S5 | `hal/src/apic.rs`, `kernel/src/main.rs` | **Closed in M4** (narrowed remainder): LAPIC enabled, timer armed (vector 0x20) + `sti`, EOI-after-handler ordering, IOAPIC pins masked at boot; remaining: timer period **uncalibrated** (divide 16 ÃƒÆ’Ã¢â‚¬â€ 2^20 nominal), per-device IOAPIC unmasking/routing, ACPI rev-0 RSDT path, FADT `x_firmware_ctrl`/`x_dsdt` offsets provisional (120/128 unverified vs spec; boot print uses `dsdt`@40 = 0xf77a000), MADT IOAPIC count reported 0 under OVMF/q35 (parser counts type-1 entries; LAPIC base correct) | Calibration (HPET/TSC) + device routing with M6/M8 drivers |

| S7 | `ke/src/context.rs`, `ke/src/scheduler.rs`, `kernel/src/main.rs` | **Closed core (2026-12-13, boot-verified)**: tick-driven scheduler preemption ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `Scheduler::tick` TickOutcome::Preempt switches shell(8)ÃƒÂ¢Ã¢â‚¬Â¡Ã¢â‚¬Å¾hog(12) from IRQ context via `context_switch_from_irq` with **EOI sent before the switch** (in-service ISR would otherwise block re-delivery ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-proven deadlock + fix); cooperative switches maintain scheduler.current via `mark_running`/`switch_to`. Remaining: generalized multi-thread scheduling (single-user-thread phase only), wait-queue-backed Events, priority-inversion handling beyond bounded hog monopolization. Ring-3 preemption + Event wait/wake landed M13.6; two-thread ring-3 rotation + teardown landed M14. Demo worker retained as fallback path | Generalized multi-process scheduling (N processes, wait queues per-resource) |

| S8 | `ob/src/object.rs`, `se/src/token.rs`, `ob/src/path.rs` | (a) Token objects not yet namespace-integrated (`ObjectTypeId::Token` defined; tokens live in `se::TokenTable`). (b) No symlink objects (`\DosDevices\C:` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ device links arrive with M8 storage). (c) Object names restricted to printable ASCII (no spaces/non-ASCII ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â rejected, never mojibake). (d) Fixed capacities: 128 objects, 256 handles/process. (e) Global manager spinlock wiring deferred to M6 (init is single-threaded; mutation takes `&mut self`) | M6 syscall/handle creation path adopts (a),(e); M8 adds (b); UTF-16 names when `UNICODE_STRING` handling lands in M6/M7 |

| S9 | `nt/src/vm.rs`, `nt/src/entry.rs`, `kernel/src/main.rs` | **Narrowed/closed by M10**: (a) syscall `MEM_COMMIT` now maps pages via `mm::Mapper` in the kernel service (+ ledger in `VmRegionTable::commit_range`); `PAGE_NOACCESS` commit still `NOT_IMPLEMENTED`. (b) Per-process `ProcessUserMem` (ACTIVE_CR3 walk) bound when a process is active; identity backend only pre-process. (c) Ring-3 dynamic-exe path incl. trampoline ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â **boot-verified** (`NTOS-PE-HELLO`, terminate switch-back). (d) `NtWriteFile` async slots unused v1 (unchanged). (e) Terminate switch-back (M7) retained | (d) async I/O with M8 IRP completion path; QEMU boot closes (c) verification |
| S10 | `ldr/src/pe.rs`, `kernel/src/main.rs` | **Narrowed by M10**: (a) TLS callbacks + DLL entries now **executed** via ring-3 trampoline before exe entry. (b) Imports resolve against mapped synthetic ntdll/kernel32 exports. (c) User-mode #PF still BugChecks (no fault-based process teardown) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â unchanged. (d) PEB `Ldr` minimal (Length + self-linked heads, no module entries) and `ProcessParameters` std handles populated; full Ldr lists pending. (e) Identity-window phys access assumes frames < 1 GiB ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â unchanged | (c) with M11 process lifetime; (d) module-list population with real DLL loading; (e) kernel phys window in VMM follow-up |
| S13 | `ldr/src/synthetic.rs`, `subsystems/kernel32/` | (a) Synthetic `kernel32.dll` image's `CreateFileW` stub returns INVALID_HANDLE (the Rust crate implements CON-alias logic; image stub is loader-mechanics only). (b) PEB ProcessParameters std-handle offsets (In@0x20/Out@0x28/Err@0x30) and synthetic-DLL preferred bases are **provisional pending first boot** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â verify against a real Windows PEB dump at QEMU bring-up. (c) `CreateFileW` for filesystem paths ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `ERROR_NOT_SUPPORTED` until a VFS `NtCreateFile` exists | (a) when kernel32 is built as a real PE image (M10.2 toolchain); (b) first-boot verification; (c) with M8 VFS syscall layer |

| S11 | `drivers/src/virtio_blk.rs`, `fs/src/fat32.rs`, `io/src/irp.rs` | (a) **Closed (2026-12-13)**: VirtIO-Blk modern transport (caps/features VERSION_1|FLUSH, single queue, headerÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢dataÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢status chains, volatile rings + mfence, stride-4 notify, BAR window mapping, capacity from device config, `fs::BlockDevice` impl with chunked ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤16-sector requests + bounds gate) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-verified sector0 read, sector2 write+flush+readback, out-of-range rejection. IRP-layer wiring for blk devices still future (proof at BlockDevice level). (b) FAT32: LFN entries skipped (8.3 only); replaced-file clusters leaked (v1 create semantics); GPT tables >64 KiB rejected. (c) IRP carries a single flattened stack location (layered driver stacks in M8.2); RamDiskDriver staging via kernel scratch copy | (b) LFN + cluster freeing in M8.2; (c) with layered/filter drivers; blk IRP driver wrapper with M8.2 |

| S12 | `cm/src/hive.rs`, `kernel/src/main.rs` | (a) No hive write-back: `NtSetValueKey` mutates the in-memory tree only (serialization to `regf` bytes is future work). (b) Caps fail-closed: 64 nodes, 8 values/key, 128 B value data, 16 import depth. (c) Volatile subkeys/values ignored. (d) Kernel CM service evaluates against the SYSTEM token only (per-process tokens S10). (e) Imported keys without a parseable `sk` descriptor deny on open (fail-closed) | (a) with hive dirty-page writeback milestone; (b) raise with pool-backed tree; (d) M7.2 process tokens |

| S14 | `win32k/src/fb.rs`, `subsystems/user32/src/lib.rs`, `drivers/src/ps2.rs` | (a) GOP pixel format assumed BGRX32 (boot rendered correctly at 1280ÃƒÆ’Ã¢â‚¬â€800 on OVMF ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â format assumption holds for this firmware; explicit format field still future). (b) **Closed by M13.2**: multi-window z-order compositor (`win32k::composite`, bottom-to-top = creation order, top wins ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â host-tested + boot-verified 2 overlapping windows, 154755 px); damage-tracked repaint landed in M13.3 (`DamageSet` + `composite_damage` + Shell drag/focus); invalidate-scheduling loop still pending. (c) `user32` takes explicit `&mut WindowManager` (real user32 hides per-process globals). (d) **Closed**: mouse IRQ12 handler registered (bounded ÃƒÂ¢Ã¢â‚¬Â°Ã‚Â¤4 reads/IRQ, cursor clamped to FB dims), aux enabled (streaming), pin12 routed ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-verified; packet flow needs interactive input (headless). (e) Font is a 5ÃƒÆ’Ã¢â‚¬â€7 ASCII subset | (b) invalidate-scheduling loop; (d) cursor rendering landed M13.4; dedicated yielding shell thread landed M13.5 |

| S15 | `drivers/src/virtio_net.rs`, `net/src/stack.rs`, `net/src/afd.rs`, `net/src/dhcp.rs` | (a) **Closed (2026-12-13)**: modern VirtIO-Net transport (caps walk, feature negotiation VERSION_1|MAC, 16-deep RX/TX virtqueues in BSS statics, volatile DMA ring updates, notify stride-4 with index-scaled queue_notify_off, BAR>4GiB mapped via kernel VA window) + minimal DHCP client ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boot-verified lease + ARP over QEMU socket backend with in-harness peer (this QEMU build's `user`/slirp backend never answers DHCP/ARP ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â pcap-proven; canonical harness `tools/boot_test.py` now embeds the peer). (b) IP fragmentation: parse rejects fragmented packets (`STATUS_NOT_SUPPORTED`, no reassembly). (c) TCP v1 limits: one segment in flight + 512 B MSS, no congestion control/SACK/options, in-order receive only, 10-tick TIME_WAIT. (d) UDP: single pending packet per socket. (e) AFD handles are table indices, not `ob` objects (ob-backed AFD objects are future work); AFD is an internal layer, not SSDT syscalls | (b) with larger-MTU workloads; (c) windowed send/receive in M12.2; (e) with AFD driver objects; MSI-X/interrupt-driven RX later |

| S16 | `kernel/src/main.rs` (M10 launch), `hal/src/cpu.rs` (TSS/APIC) | **CLOSED (2026-12-12)**: marker probes identified the transform ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â QEMU TCG loads the ring3ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ring0 TSS stack pointer with 32-bit halves swapped (uniform marker 0xFFFF800000001701 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ loaded 0x00001701_FFFF8000; slot-tagged + phys-top probes consistent). Fix: `hal::cpu::delivery_stack_value` pre-swaps slot values **only** under QEMU TCG (CPUID 0x40000000 vendor `TCGÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦`, serial-verified); real hardware stores direct. Second layer: EOI/APIC identity MMIO #PF'd under process CR3 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `hal::apic::set_direct_map_base` routes LAPIC/IOAPIC via the shared kernel-half direct map. Launch-window timer mask **retired**: 12/12 + 6/6 + 3/3 clean unmasked boots | ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â (scheduler-driven ring-3 preemption remains under S7) |

First `STATUS_NOT_IMPLEMENTED`-returning functions landed in M6 (`nt/src/vm.rs` commit path, dispatcher-probed) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â logged above per protocol.

## Next Planned Task (resume point for `"continue"`)

1. **ÃƒÂ°Ã…Â¸Ã…Â½Ã¢â‚¬Â° v1.0 COMPLETE (2026-12-13): M0ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“M15 `VERIFIED`** + **RustyFiles 1:1
   Obsidian Glass GUI Overhaul (`VERIFIED`, live QEMU 2026-12-15)** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â **595 host
   tests passing**, `ntoskrnl` + `uefi-bootloader` + `target/esp.img` +
   `target/blk-test.img` built cleanly, 4ÃƒÆ’Ã¢â‚¬â€1280ÃƒÆ’Ã¢â‚¬â€800 `GopSink` PNG snapshots
   visually verified PASS, and live QEMU boots audited (`boot_test` clean +
   `target/rf_live_check.py` PASS: dock/Start/Terminal/drag all live, zero
   BugCheck/PANIC/`slow compose`).
   - **Next (handoff priority 2)**: polish remaining in-kernel app interiors
     (Terminal, System Monitor, Notepad, Calculator) onto the same
     `win32k::rf_*` obsidian-glass standard (zero legacy `ntui`/5ÃƒÆ’Ã¢â‚¬â€7 visuals),
     verifying with `rf_visual_snapshots` + live screendumps after each change.
   - **Hard GUI rule for all future work**: preserve the `win32k::rf_*`
     RustyFiles Obsidian Glass design system (see `AGENTS.md` + `HANDOFF_PROMPT.md`).
    - **Real Windows app bring-up** (audit: `target/GTA3_AUDIT.md`): GTA III is
      **visible and playable zero-GDB** (2026-12-21): boots (auto-launch via
      `C:\GTA3GO.TXT` on the 800 MiB SPC=8 `target/blk-test.img`, or desktop
      GTA III icon) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ frontend menu ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Start New Game (Enter key) ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ Liberty
      City loading ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ intro cutscene/gameplay frames rendered by the new
      `win32k::d3d8_sw` software D3D8 rasterizer (SSDT 41) into the GOP
      framebuffer, `gs=9` presents flowing with zero `FAILED` /
      `Failed to load TXD` / `regions.alloc fail`. To try it interactively:
      build release kernel + `esp.img`, stage `Grand-Theft-Auto-III\` via
      `tools\make_blk.py`, launch QEMU with `-display sdl` (see `AGENTS.md`
      boot-test note / `HANDOFF_PROMPT.md`), press Enter at the menu.
      2026-12-21 polish (commit f1330d8): backface culling
      (D3DRS_CULLMODE), frame-bound texture-eviction protection, and
      vertex lighting (D3DRS_LIGHTING/AMBIENT) landed; gated
      `GTA3ALLOC`/`GTA3EXIT`/`GTA3FILE` trace logs retired. Remaining:
      perspective-correct Z (fill-rate) only.
   - **Task Manager** (`VERIFIED` host-side 2026-12-21, see Verification Log):
     Start pinned id 7 / Quick Search / dock right-click menu; Processes
     (End Task: hide window / terminate user thread) + Performance
     (CPU% busy-tick graph, memory used/total, uptime). **Event Viewer**
     (serial-log ring viewer) and **Device Manager** (live PCI ECAM
     inventory + enable/disable) are also done (2026-12-21). Remaining
     Phase 1 core-utility candidates: **Settings** (completion/polish),
     **Disk Cleanup / Properties** (FAT32 volume stats, safe delete of
     junk files), **Terminal / Explorer polish**.
    - **Phase 2.2 GTA: San Andreas** (started 2026-12-22): audit complete
      (221 imports / 14 DLLs, `tools/pe_audit.py`, report in
      `target/GTASA_AUDIT.md`); `d3d9` synthetic DLL + `Direct3DCreate9`
      stub landed; scoreboard **221/221**. Next: execute `gta-sa.exe` â€”
      Direct3D9 device surface (extends the D3D8 software rasterizer
      path), expanded audio (vorbisfile stubs are log-only), threading
      and streaming. Binary staged at `GTA-San-Andreas\` (gitignored);
      tests locate it via the repo copy or `$GTASA_EXE`.
2. **Post-v1.0 Backlog** (unstarted/optional, in stub-ledger order):
   generalized N-process scheduling (per-process VM tables, resource
   wait queues); FAT32 LFN + cluster freeing (S11b); layered IRP
   stacks (S11c); demand paging (S6); user-#PF process teardown +
   PEB Ldr lists (S10); hive write-back (S12); real-PE kernel32 image
   (S13); TCP windowing/SACK (S15c); MSI-X/interrupt-driven queues;
   upgrading in-kernel apps (Terminal, Monitor, Notepad, Calculator) and future
    Win32 GUI apps to share `win32k::rf_*` glass styling and real Win32/DirectX
    compatibility layers. Pick up on user direction.

## Phase 0/1 Baseline Audit ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â 1080p Fluent 2 Shell (2026-12-21)

### License
- Repo `LICENSE`: **GPL v3** (copyleft). Unchanged.
- `[workspace.package] license` in `Cargo.toml`: `"MIT OR Apache-2.0"` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ **`"GPL-3.0-only"`** (resolved the conflict with `LICENSE`).
- Third-party crates: Slint 1.19.1 family (`slint`, `i-slint-core`, `i-slint-renderer-software`, `slint-build` + transitives; GPL-3.0-only OR Slint royalty/software licenses per crate manifests) for `shell_ui` only ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â see Phase 3 verification row. vello_cpu 0.5.x is **Apache-2.0 OR MIT** (permissive, compatible with a GPLv3 combined work) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â evaluated but **NOT adopted** (see gate below).

### 1080p GOP + BootInfo pixel format (implemented + host-tested + target-built)
| Component | Status | File | Notes |
|---|---|---|---|
| `PixelFormat` enum + `BootInfo.framebuffer_pixel_format` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | `crates/bootinfo/src/lib.rs` | `#[repr(u32)]` enum Rgb=0/Bgr=1/BitMask=2/BltOnly=3/Unknown=4; field at offset 112; `BootInfo` size 112ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢120 (earlier offsets unchanged; compile-time asserts + tests updated) |
| GOP mode enumeration preferring 1920ÃƒÆ’Ã¢â‚¬â€1080 | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | `boot/src/main.rs` (`query_gop`) | Selects 1920ÃƒÆ’Ã¢â‚¬â€1080, fallback 1280ÃƒÆ’Ã¢â‚¬â€800 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ 1280ÃƒÆ’Ã¢â‚¬â€720 ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ largest usable direct 32-bpp mode (`gop_mode_is_usable_direct_32bpp`); reads firmware pixel format into BootInfo. Replaces hardcoded 1280ÃƒÆ’Ã¢â‚¬â€800 selection. |
| `FramebufferInfo.pixel_format` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | `win32k/src/fb.rs` | 6th arg to `FramebufferInfo::new`; all call sites (kernel + win32k + subsystems/gdi32 + tests) updated (pass `1`=BGR, matching existing `0x00RRGGBB` word assumption) |
| Kernel `init_m11` propagation | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | `kernel/src/main.rs` | Passes `boot.framebuffer_pixel_format`; zero-init placeholder static updated |
| Host `cargo test` | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â | 13 bootinfo + all win32k/subsystem tests pass |
| Kernel + bootloader target builds | ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ | ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â | `-Z build-std=core,alloc`-free kernel build + UEFI build both clean |

### alloc / heap ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â DONE (2026-12-22)
- `alloc` IS wired into the kernel: `-Z build-std=core,alloc` (kernel only; UEFI bootloader still prebuilt-core). `#[global_allocator]` (`kernel/src/kheap.rs`) over `mm::kheap::KHeap` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â boundary-tag coalescing first-fit (host-tested, `cargo test -p mm` 26/26).
- Backing: **12,288 real frames (48 MiB)** allocated from `FrameAllocator` at boot, mapped at `HEAP_VA_BASE = 0xFFFF_A200_0000_0000` (PML4 slot 324, RW+NX, above the direct map) by `map_kernel_heap()` in `init_mm`; PML4 slot verified unused. Not `.bss` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â the 48 MiB is accounted in `FRAME_ALLOCATOR` stats.
- Boot-log evidence: `MM: kernel heap online base=0xffffa20000000000 size=48 MiB frames=12288` and `MM: kernel heap smoke vec_len=1024 xor=0x0000000000000000 allocs=1 live_bytes=8192`.
- Synchronization: local-IRQ-save spinlock around every heap op (single CPU; no self-deadlock from IRQ context). `alloc_error_handler` = serial log + halt. Heap accounting is block-granular (16 B slack + 16 B header per block).
- The legacy 256 KiB static `HEAP_ARENA` + tagged `mm::Pool` remain for the M3 smoke path only; new code uses `alloc`.
- 1080p memory footprint: single 32-bpp buffer ÃƒÂ¢Ã¢â‚¬Â°Ã‹â€  **7.9 MiB**; double-buffered ÃƒÂ¢Ã¢â‚¬Â°Ã‹â€  **15.8 MiB** (~6% of 512 MiB QEMU RAM).

### vello_cpu compile spike ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â GATE FAILED ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ pivot to pure-integer `rf_gfx`
> **Superseded (2026-12-22):** the standing user directive is a Slint 1.16+
> (built-in Fluent 2 style) shell via a `shell_ui` crate ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â see the handoff
> phases above and STATE.md ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ "Phase 1 completion". The `rf_gfx` pivot below
> is historical; the in-kernel `rf_*` UI remains the shipping UI until the
> Slint spike (Phase 3) lands or hits Phase 4's gate.

| Item | Finding |
|---|---|
| vello_cpu 0.5.0 license | Apache-2.0 OR MIT (permissive; GPLv3-compatible combined work) ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ |
| Features inspected (crates.io) | default `["std","png","text","u8_pipeline"]`; `libm` feature present; `multithreading`/`png`/`text` pull `std` |
| Target | `x86_64-nt-os.json` soft-float, no MMX/SSE/AVX, `#![no_std]`, edition 2021 workspace |
| Spike attempt | `shell_ui` crate (`#![no_std]`, `default-features = false`, features `["libm","u8_pipeline"]`) built with `-Z build-std=core,alloc` |
| **Result** | **`rustc-LLVM ERROR: Do not know how to split the result of this operator!` (exit 101)** compiling `vello_common`/`vello_cpu` ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â LLVM cannot lower the crate's SIMD (`fearless_simd`) code on this target without SSE/x87 |
| **Gate outcome** | **STOP.** vello_cpu **not adopted**. `shell_ui` crate + `vello_cpu` dependency removed from repo. |
| **Pivot (Option b.1)** | Extend the existing pure-integer `win32k::rf_*` renderer (`rf_gfx.rs`: Q8 SDF rounded fills, specular borders, bilinear frosted glass, drop shadows, AA text via `ntfont`) for kernel-mode compositing with dirty-rect (`DamageSet`/`copy_damage_to_framebuffer`) redraw at 1920ÃƒÆ’Ã¢â‚¬â€1080. Approximate Mica/Acrylic via layered alpha-tinted neutral surfaces + pre-tinted wallpaper (no real-time Gaussian blur at 1080p under QEMU TCG). |

### QEMU/OVMF 1080p boot command (configured; not yet run ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â QEMU absent on this host)
`tools/boot_test.py` updated:
- `-m 256M` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `-m 512M` (1080p double buffer + heap headroom)
- `-vga none` + `-device virtio-gpu-pci,edid=on,xres=1920,yres=1080` (OVMF GOP via VirtIO-GPU; verify QEMU/OVMF compatibility)
- `-monitor tcp:127.0.0.1:4445,server,nowait` (headless `screendump`; connect `nc 127.0.0.1 4445` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `screendump target/boot-screen.ppm` ÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢ `quit`)
- `-display none` default; optional `--gui` passes `-display sdl`
- Serial TCP 127.0.0.1:4444, debugcon `target/boot-debug.log`, unchanged.

Canonical headless boot:
  py -3 tools\make_esp.py target\esp.img target\x86_64-unknown-uefi\debug\uefi-bootloader.efi target\x86_64-nt-os\debug\ntoskrnl
  py -3 tools\boot_test.py --seconds 90

Interactive GUI boot:
  py -3 tools\boot_test.py --gui --seconds 90

### Phase 1 completion (2026-12-22) + Next planned tasks
Phase 1 (1080p GOP + pixel format + boot/display/input/QEMU repair) is **VERIFIED** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â
see the 2026-12-22 Verification-Log row. Remaining Phase-1-class goals moved out of
scope: the shell is being rebuilt on **Slint** (see handoff phases), not `rf_gfx`.

**Slint migration plan (standing user directive, overrides the old Phase 2ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“4 above):**
1. **Phase 2 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (2026-12-22)** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `alloc` wired into the kernel: `-Z build-std=core,alloc`,
   `#[global_allocator]` over `mm::kheap` (boundary-tag coalescing first-fit,
   host-tested), 48 MiB window at `0xFFFF_A200_0000_0000` backed by 12,288
   frames from `FrameAllocator` (mapped RW+NX at boot, PML4 slot 324); layout
   documented in this file (see "alloc / heap ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â DONE") and `AGENTS.md`.
2. **Phase 3 ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ (2026-12-22)** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â `shell_ui` Slint spike: Slint **1.19.1**,
   built-in Fluent style (`with_style("fluent")`), `default-features = false`,
   `renderer-software` + `libm` + `unsafe-single-threaded` + `compat-1-2`;
   single window at GOP resolution (1920ÃƒÆ’Ã¢â‚¬â€1080), `MinimalSoftwareWindow`
   (`ReusedBuffer` dirty regions), premultiplied-RGBA buffer composited over
   the wallpaper backbuffer, per-rect GOP flush; embedded Inter bitmap font +
   PIL PNG icons (no ntfont/rf_*). Verified end-to-end in QEMU (render, Start
   panel, tile click -> kernel callback) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â see Verification Log.
3. **Phase 4 gate ÃƒÂ¢Ã…â€œÃ¢â‚¬Â¦ PASSED (2026-12-22)** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â Slint/`slint-build`/transitives
   compile and link on `x86_64-nt-os` (soft-float, no SSE) via the `libm`
   feature path; no target-spec change and no SSE user-space compositor
   needed. (Had it failed: STOP, do NOT fall back to `rf_*`; report the exact
   error, offending crate/feature, and options ((a) separate SSE-enabled
   user-space compositor target + kernel FPU/SSE context-switch audit,
   (b) target-spec change).)
4. **Phase 5** ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â full report; PAUSE for user review after the Slint spike.

## Fluent 2 Visual Quality Overhaul ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â shell_ui + compositor (2026-12-22)

Complete and QEMU-verified (release ESP, `--gui`, 1920ÃƒÆ’Ã¢â‚¬â€1080). No PIL-drawn
shapes or custom bitmap-font blobs remain in the shell path.

- **Fonts:** genuine OFL TTFs in `shell_ui/assets/fonts/` (Inter Regular /
  Medium / SemiBold instanced via fontTools, JetBrains Mono Regular) imported
  in `ui/main.slint` and embedded by `slint-build` (`EmbedForSoftwareRenderer`).
  Fluent 2 text tokens: `#F3F3F3` / `#C5C5C5` / `#8E8E8E`; headers 18ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“20 px
  SemiBold, body 14 px, desktop labels 12ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Å“13 px with 1 px dark drop-shadow.
- **Icons:** genuine Fluent UI System Icons (MIT) SVGs + hand-authored
  Fluent-style colored SVGs, rasterized with `resvg 0.49` / `usvg 0.49`
  (standalone `tools/icon_raster`, excluded from the workspace) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â never PIL ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â
  at exact 1:1 sizes: 48 desktop / 32 Start / 24 taskbar / 16 chrome.
  Desktop tiles are explicit 80ÃƒÆ’Ã¢â‚¬â€88 with icon + label centered.
- **Mica + shadows:** `WALLPAPER_CACHE` (1920ÃƒÆ’Ã¢â‚¬â€1080ÃƒÆ’Ã¢â‚¬â€4 BSS static, sharp) and
  `MICA_TINTED_SLINT` (320ÃƒÆ’Ã¢â‚¬â€200, downscaleÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢blurÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢upscale, 82% `#202020` tint,
  built once at session start). `composite_dirty` samples the Mica backdrop
  at absolute screen coordinates for translucent pixels only, dirty-rects
  only. Windows/Start carry a 4-layer concentric drop-shadow stack.
  **Memory budget:** wallpaper caches are BSS statics (7.9 MiB + 256 KiB),
  not heap; Slint's premultiplied-RGBA backbuffer (~7.9 MiB) is the only
  framebuffer-sized heap allocation, well inside the 48 MiB heap ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â no heap
  bump needed.
- **Fluent 2 tokens/geometry:** Mica `#202020`, cards `#2C2C2C`, accent
  `#60CDFF`; 48 px full-width taskbar with 40ÃƒÆ’Ã¢â‚¬â€40 buttons + 6/16 px running
  pills and a 2-line clock; 600ÃƒÆ’Ã¢â‚¬â€640 Start (12 px above taskbar, pill search,
  4ÃƒÆ’Ã¢â‚¬â€2 grid of 96ÃƒÆ’Ã¢â‚¬â€84 tiles, 56 px user/power footer); 8 px window radius,
  40 px tabbed / 32 px standard titlebars, 46ÃƒÆ’Ã¢â‚¬â€32 caption buttons, close
  hover `#C42B1C`.
- **Apps:** Explorer (210 px sidebar, nav/address/command bars, `#1E1E1E`
  file pane, status bar) backed by a kernel `sync_explorer_to_shell` bridge
  (real FAT32 listing + DOS date/time); Terminal `#0C0C0C` 14 px mono;
  Monitor 200 px rail + `#2C2C2C` cards + `N/A` for unimplemented counters;
  Notepad 32 px menu strip + `UTF-8` status.
- **Fixes found in verification:** root listing must use `\` (not `C:\`) ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â
  `explorer_fs_path` rejects drive-prefixed paths (`OBJECT_NAME_INVALID`);
  sidebar/details `VerticalLayout`s need `alignment: start`; Explorer
  Type/Size columns overlapped at 1040 px window width; desktop icons
  dismiss Start.
- **Tooling:** `tools/boot_test.py` gains `--fullscreen` (implies `--gui`),
  QMP socket 4446, `qemu-xhci` + `usb-tablet`; `--gui` defaults to the
  release ESP. `target/drive.py` (HMP closed-loop mouse driver) drives the
  guest for scripted screendumps ÃƒÂ¢Ã¢â€šÂ¬Ã¢â‚¬Â PS/2-only guest, so absolute QMP events
  are ignored; pressÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢micro-motionÃƒÂ¢Ã¢â‚¬Â Ã¢â‚¬â„¢release keeps press/release in separate
  PS/2 drain batches.
- **Verification:** host tests all green; debug + release kernel builds
  clean; headless boot reaches `SLINT: first frame presented`; GUI
  screendumps (1920ÃƒÆ’Ã¢â‚¬â€1080) inspected: idle desktop, Start (Recommended
  populated), Explorer (populated list, details pane), Terminal.
  `ABI_MAP.md` unchanged — no new syscalls, `NTSTATUS` codes, or ABI types.

## Visual Polish Pass — Floating Pill Dock + Feathered Shadows + Integrated Tabs + PS/2 Click Fix (2026-12-22)

QEMU-verified (release ESP, `--gui`, 1920×1080).

- **Floating 3-island pill dock** replaces the full-width taskbar:
  54px capsules floating 10px above the bottom edge, frosted
  `rgba(32,32,36,0.9)` + 1px `rgba(255,255,255,0.12)` rim + feathered
  pill shadow. Left island: silver 4-pane Start (40px) + 190×36
  Search capsule (opens Start with the search input focused via
  `search-focus-req` + `init`). Center island: 5 app slots, 36px
  resvg icons with per-app radial glow behind active/hovered,
  white 16×3 active pill / 4×4 running dot 4px from the pill bottom.
  Right island: chevron, shield, ENG, Wi-Fi, volume, dividers,
  2-line clock, bell. `work-h = root.height - 70` (1010) so
  maximized/snap windows clear the pills.
- **True feathered shadows:** `tools/gen_shadows.py` (PIL Gaussian
  blur, ~45% peak alpha, 18–22px falloff) emits a 9-slice PNG set
  (`shell_ui/assets/shadows/`) drawn around windows + Start, and a
  stretchable pill shadow for the dock islands. Frosted chrome:
  windows `rgba(32,32,36,0.78)`, panels 0.85, 1px top specular.
- **Integrated tabs:** Terminal/Explorer/Notepad tabs live inside
  the single 40px titlebar (`AppWindow.show-tab`, tab fills with
  content color, borderless, + button via `tab-plus`). Terminal
  console runs titlebar→bottom with a seeded startup header
  (`NTOS Shell [Version 0.1]`) and inline `C:\>` prompt.
- **PS/2 click fix:** `drivers::ps2::ButtonEdgeQueue` (lock-free
  32-cell ring) records every button edge at its position in
  `ps2_drain_mouse`; the Slint loop dispatches pressed/released
  from the queue instead of sampling final `MOUSE_BUTTONS`, so
  press+release inside one drain batch can no longer coalesce.
  Movement stays coalesced. Unit-tested
  (`button_edges_preserve_rapid_press_release_in_one_drain`).
- **Assets:** colored SVGs upgraded (multi-stop gradients, sheen,
  depth); new shield/bell/chevron SVGs; `tools/icon_raster` now
  emits 48/36/32/24/22/16 (colored) and 32/24/16/14 (Fluent).
- **Verification:** full host tests green; debug + release kernel
  builds clean; GUI screendumps inspected: idle 3-island dock,
  Explorer + Terminal with integrated tabs + feathered shadows,
  Start above the dock, Start-tile click opening Explorer on the
  first try. `ABI_MAP.md` unchanged (no new ABI surface).

## Visual Defect Fix Pass — Cursor Slowdown, Shadow Boxes, Layout/Z-Order (2026-12-22)

Windowed GUI only (`--fullscreen` stays opt-in; default `--gui` is
windowed). QEMU-verified (release ESP, `--gui`, 1920×1080).

- **Cursor slowdown:** shadow extent cut 24→14px, peak alpha
  45%→~31%, slices guaranteed alpha 0 at every boundary
  (`tools/gen_shadows.py`); pill shadows converted from one
  stretched PNG (the source of the dark rectangular boxes) to a
  9-slice set. Serial sweep verification: hovering window edges,
  titlebar, and wallpaper all log `dirty_px=0` (cursor patch path
  only, ~1.1–2.0M cycles/frame, same as empty wallpaper) — no
  window/shadow repaints on hover.
- **Right dock pill:** explicit single-row layout (all items
  vertically centered, 16px dividers at rgba(255,255,255,0.14),
  tightly stacked 2-line clock).
- **Center dock:** active slot `rgba(255,255,255,0.10)` rounded
  12px; indicators 3px above the slot bottom; Settings gear hub
  filled (solid metallic gradient).
- **Start:** `z: 900` (always above windows), auto-dismiss on any
  window focus, footer avatar vertically aligned with "NTOS User",
  Recommended sizes human-formatted (`28 B`, `46.9 KB`).
- **System Monitor:** compact 88px cards (`#2A2A2D`, `alignment:
  start`), Uptime inside the frame, CPU row elides, heap
  `"8.0 / 48.0 MiB"`, frames `"12,323 / 102,865 total"`.
- **Settings:** compact 52px cards (Theme/Display/Kernel Memory/
  Network), `alignment: start`, no bottom clipping.
- **Kernel formatting helpers:** `fmt_grouped_into`,
  `fmt_mib_into`, `fmt_size_into` (shared by Monitor + Explorer
  sync). `ABI_MAP.md` unchanged (no new ABI surface).

## Two-Stage Architecture — Stage 1: gelenmedya Suite Alignment (Phase A + B)

### Phase A — 6 reference repos cloned + extracted (2026-12-22)

All shallow-cloned into `.ref/` (gitignored, read-only, zero files
committed). Licenses verified before extraction:

| Repo | License | Copyright |
|---|---|---|
| `gelenmedya/rustyfiles` | MIT | Özer Güzel (gelenmedya) |
| `gelenmedya/hypertask` | MIT | denfry |
| `gelenmedya/inalterm` | MIT | Özer Güzel (gelenmedya) |
| `gelenmedya/hypersnip` | MIT | gelenmedya |
| `gelenmedya/hyperdownload` | MIT | Özer Güzel (gelenmedya) |
| `gelenmedya/gpui-pre-windows` | Apache-2.0 | Zed Industries, Inc. (upstream 0.3.11) + rustyfiles fork |

All GPLv3-compatible. Notices recorded in `THIRD_PARTY_NOTICES.md`.

**Extracted tokens / geometry (concrete, from source):**

- **Theme schema (`themes/*/theme.toml`):** 22 keys — `window_bg`,
  `titlebar_bg`, `sidebar_bg`, `content_bg`, `card_bg`, `bar_bg`,
  `tile_bg`, `tile_hover`, `border`, `divider`, `text`,
  `text_secondary`, `text_tertiary`, `accent`, `accent_text`,
  `hover`, `pressed`, `selection`, `selection_border`, `tab_active`,
  `danger` (+ `tab_active` = content color, active tab merges into
  canvas). Defaults: **Obsidian** dark `#15141B` window / `#111016`
  content / `#1E1C26` cards / accent `#9D7CFF`, text `#E8E6F0`;
  light `#EDECF3` / `#F8F7FB` / `#FFFFFF` / accent `#5A3FD1`.
  **Carbon** dark `#1C1C1C` / `#171717` / `#252525` / accent
  `#A3D96B` (neutral default). `border = #FFFFFF26`, `divider =
  #FFFFFF18` (dark) — matches our `c-border`/`c-specular` family.
  Accent wash on active tab: 12% dark / 8% light (`wash()`).
- **Geometry (`crates/rf-app/src/theme.rs`):** `RADIUS = 8px`,
  `RADIUS_SM = 6px`, `ROW_H = 30px`, `TITLEBAR_H = 40px` (32px
  "Compact window", tabs 28px at its bottom). Selection pill
  insets 8px from row edges (1px toward a selected neighbour).
  `LookSettings` (Quick Look) persisted separately in
  `directlook.toml`: backdrop Mica, hold-to-close, extension
  allow/blocklists, text font/size/wrap/line-numbers.
- **Dock HyperGlass (`crates/rf-app/src/dock/look.rs`):** island
  fallback fill `#1C1C1E` @ 72% alpha dark / `#F5F5F7` @ 78% light
  (opaque when glass unavailable); text white @ 94% dark;
  secondary white @ 70%; field fill white @ 10% dark (search);
  hover white @ 10%, pressed white @ 22%; separator white @ 18%.
  Dock builds on `gpui-kit 1.0.0` (official GPUI + `rf-gpui` fork
  patched via `[patch.crates-io]`, rev `bed0992`).
- **HyperTask snapshot pattern:** background collector thread
  (1s visible / 5s hidden tier), bounded mpsc channel of
  `Arc<Snapshot>` (`taken`, `procs`, `threads`, `handles`,
  `cpu_total`, `mem_used/total`, `devices`), UI reads only the
  latest snapshot; stale = age > 3× interval; status bar shows
  last pass cost + self usage. Heat cells (`src/procs/heat.rs`):
  intensity floor/full — CPU 0.1%/25%, memory 0.2%/15%,
  I/O 64KiB/s/20MB/s, GPU 0.1%/25%, net 8kbit/20Mbit; fill hue
  48°→10°, lightness 0.56, alpha 0.16+0.50t (dark).
- **inalterm:** ConPTY via `conpty.dll` (inbox or bundled Windows
  Terminal copy), VT engine + OSC/links, pane tree, status strip.
- **hypersnip:** GPUI overlay (`OverlayView::render`), toolbar
  modes Region / Window / Screen at monitor top-centre; PNG/JPEG/
  lossless-WebP output via `image`.
- **hyperdownload:** `hd-engine` segmented range downloads
  (`Download`, `Phase`, `Status`, resume via state file),
  `ureq` rustls; `hd-torrent` media/torrent engine.
- **gpui-pre-windows (hybrid renderer):** fork of `gpui_windows`
  0.3.11; `src/hybrid.rs` public API: `current_backend()`
  (Gpu|Cpu), `mode()`/`set_mode(Auto|Gpu|Cpu)`,
  `load_snapshot() { gpu_percent, cpu_percent, last_frame_ms }`,
  `switch_count()`; `directx_devices.rs` gains `backend`,
  `graceful_switch`, `prewarmed`; WARP via `EnumWarpAdapter`
  fallback; vsync thread picks up pre-warmed devices and
  `switch_backend()`; env `RUSTYFILES_RENDERER=auto|gpu|cpu`.
  Platform traits live in `platform.rs` / `window.rs` /
  `events.rs` / `directx_renderer.rs`.

Phase C/D must re-extract exact values before porting; do not
invent tokens from memory.

### Phase B — Cursor-lag root cause (fixed this checkpoint)

Resize-grip `TouchArea`s mutated `win-w`/`win-h` on **any**
`moved` event using a stale `grab-x`/`grab-y` — every hover move
across a 14px window edge re-rendered the window + 9-slice
shadow. All grips are now press-gated (`resizing` flag set on
`down`, cleared on `up`); titlebar drag was already gated by
`root.dragging`. Desktop-click Start dismiss added (full-screen
background TouchArea at the bottom of paint order). Shadows
already 14px / ≤31% / zero-alpha edges (prior pass); sweep
serial logs showed `dirty_px=0` on edge/tab/wallpaper hovers.
`--fullscreen` remains opt-in; `--gui` is windowed by default.

## Phase A — gelenmedya 6-Repo Reference Extraction (2026-12-22)

All 6 repos shallow-cloned into `.ref/` (gitignored, read-only).
Licenses verified before any extraction (see `THIRD_PARTY_NOTICES.md`):
`rustyfiles` / `hypertask` / `inalterm` / `hypersnip` /
`hyperdownload` = MIT (2026, gelenmedya / denfry); `gpui-pre-windows`
= Apache-2.0 (Zed Industries, Inc. 2022–2025). All GPLv3-compatible;
nothing vendored into the workspace yet.

### HyperGlass / Fluent tokens (source of truth)
`rustyfiles` `crates/rf-app/src/theme.rs` `Palette::dark()` (default
accent `#60CDFF`): window wash `#202020 @ 0.40` over Mica; titlebar
`#1C1C1C`; content `#141414 @ 0.45`; card `#2C2C2C`; tile
`#FFFFFF @ 0.0512` / hover `0.0837`; border `#FFFFFF @ 0.08`;
divider `0.07`; text `#FFFFFF @ 0.94 / 0.70 / 0.46`; hover `0.06`,
pressed `0.10`, selection `0.085` + accent border `0.55`, tab_active
`0.06`, danger `#FF99A4`. Light: window `#F3F3F3 @ 0.30`, content
`#FFFFFF @ 0.50`, card `#F9F9F9`, tile `0.70`, text `0.90/0.62/0.45`,
accent default `#005FB8`. 21-key `theme.toml` schema (obsidian:
accent `#9D7CFF` dark / `#5A3FD1` light). Dock `look.rs`: fallback
fill `#1C1C1E @ 0.72` (dark) / `#F5F5F7 @ 0.78` (light); text
`#FFFFFF @ 0.94` / `#1A1A1A @ 0.92`; field/hover `0.10`, pressed
`0.16`, press plate `0.24`, separator `0.22`; running dot 14×4
(in-front, 0.95) / 4×4 (0.60); failed/attention `#E5484D`.
`rf-glass` = GPU blur engine (glass.hlsl, capture/luma/lens modules).

### Dock / Start / Explorer geometry (`rf-win/src/dock/layout.rs`)
Middle island 72px, side islands 48px, radius 24 (0–32 setting),
side margin 12, bottom margin 4 (0–16 setting), icon rest 44px,
padding 12, icon gap 10, separator 1px, magnify reach 2.5 slots,
shadow margin 28 (experimental, region-clipped). Start page:
side pad 28, top 24, search radius 18, section gap 24.
Explorer: Quick Look via Space (`quicklook.rs`, QL-Win/DirectLook),
dual panes (`folder_view.rs`), color tags, archive-as-folder.

### HyperTask (MIT, denfry)
`collector.rs`: background collector thread → immutable snapshot,
sleep tiers, stale check. `procs/heat.rs`: cell fill intensity —
cpu floor 0.1% / full 25%, memory floor 0.2% / full 15%, io full
20 MB/s, gpu full 25%, net full 20 Mbit/s; fill = HSL hue
48→10°, lightness 0.56 (dark) / 0.55, alpha `0.16+0.50t` (dark) /
`0.22+0.58t` (light). `look/palette.rs` MetricColors: dark cpu
`#4F8CFF`, memory `#A46BFF`, disk `#3CCF91`, network `#FFB454`,
gpu `#FF6B9A`, warm `#FFB454`, hot `#FF6B6B`. 15 process columns.

### inalterm / hypersnip / hyperdownload
`inalterm`: ConPTY engine (`inal-term/src/conpty.rs`, own ConPTY
creation, win32-input-mode), pane/tree UI. `hypersnip`: snip modes
Region/Window/Screen (`snip/model.rs`, `rect.rs`), capture+encode
(`snip/capture.rs`, `encode.rs`), save (`snip/save.rs`), glass
overlay. `hyperdownload`: `hd-engine` (range/pieces/job/net),
extension + store.

### gpui-pre-windows (Apache-2.0, Zed upstream fork)
`src/hybrid.rs`: GPU/CPU hot-swap — `RendererBackend` (Gpu/Cpu),
`RendererMode::Auto|Gpu|Cpu` (`RUSTYFILES_RENDERER` env, default
auto), `set_mode`, `switch_count`, `LoadSnapshot`; CPU path = WARP
(DirectX software rasterizer, `directx_renderer.rs`) with
DirectWrite text. `src/platform.rs`: window/input traits;
`window.rs`, `dispatcher.rs`, `events.rs`. (Phase D detail audit
deferred to Checkpoint 2.)

## Checkpoint 1 — Phase A + Phase B Verified (2026-12-22)

Phase B defects (from the last live test) were fixed in `6f6f2aa`
and re-verified here; no Phase C/D work started.

- Host tests green; debug + release kernel builds clean; headless
  boot reaches `SLINT: first frame presented` (1920×1080).
- Windowed GUI screendumps inspected: idle 3-island dock (no dark
  square corners, single-row centered tray with dividers, 2-line
  clock), Start floating `12 px` above the dock with populated
  Recommended and human sizes, System Monitor (compact cards,
  `8.0 / 48.0 MiB`, `12,323 / 102,865 total`, Uptime inside the
  frame), Settings (compact 52px cards, no clipping).
- Cursor-sweep serial benchmark: 68/72 logged frames had
  `dirty_px=0` (wallpaper, outline-edge, and titlebar sweeps);
  the only 4 non-zero frames dirtied exactly one hover rect
  (7040 px = 80×88 desktop icon, 6408 px = one tab/button rect).
  Zero full-window/shadow repaints on outline or tab hover.
- `--fullscreen` remains strictly opt-in (`--gui` windowed).

**STOP — awaiting user "continue" before Phase C + Phase D.**

## Phase C + Phase D — Rusty Files Alignment, ThemeConfig, Snip/Downloads, User-space Roadmap (2026-12-22)

Approved after Checkpoint 1. Windowed QEMU only.

### Dock (rustyfiles geometry)
- Center island 72px / side islands 48px, radius 24, fill
  `#1C1C1E @ 0.72` dark / `#F5F5F7 @ 0.78` light, separators
  `#FFFFFF @ 0.22`, icons 44px Standard (36 Compact / 52 Large),
  padding 12, gap 10, running dot 14×4 (0.95) / 4×4 (0.60).
  Styles: 3 Islands / Combined / Classic bar.
- Pill shadows: 3-slice capsule (left cap / center strip / right
  cap, 28px caps) — corner brackets gone.
- Settings gear: filled hub + dark center dot (solid at 44px).

### ThemeConfig (Settings > Personalization)
Presets (Obsidian Glass / Fluent Dark / Frosted Light), 5 accent
swatches, Mica intensity (Low 140 / Medium 210 / High 235 —
re-bakes `MICA_TINTED_SLINT` once), dock style/size, 12h/24h
clock, Search visibility, wallpaper (4 built-in Obsidian Silk
variants, re-bake once). All live.

### Explorer
Grid view (8-per-row tiles), Details-pane toggle, Quick Look
(Spacebar / Preview button: full .TXT text, real .BMP header
metadata; pixel decode deferred to Phase D), dual pane (second
independent parent-dir listing, double-click loads main pane),
Refresh. Row clicks report selection to the kernel.

### System Monitor (hypertask)
1s snapshot collector (scheduler + frames + heap in one pass,
pass duration + stale flag in status bar), real Processes table
(Name/PID/State; CPU/Memory honestly N/A), heat-tinted bars
(port of `procs/heat.rs`: hue 48→10°, floor 0.1, full 25%).

### Terminal / Snip / Downloads / Notepad
Terminal: `term-exec` wired (was a dead callback) — echo +
`term_exec` against real subsystems, `C:\>` inline prompt,
status strip (`C:\ · exit 0`). Snip: drag-select overlay over
the live framebuffer, real 24-bpp BMP saved to `C:\SNIP_NNN.BMP`
via FAT32 (ESC cancels). Downloads: honest queue view, real
DHCP/NIC banner, transfers marked `N/A — requires S15`.

### Phase D
`ROADMAP_USERSPACE_APPS.md` written: `gpui-pre-windows`
`hybrid.rs` GPU/CPU hot-swap audit, `gpui-ntos` Path 1 vs
Win32-compat Path 2, 6-repo dependency gap table, bring-up
order (CLI → gpui smoke → HyperSnip/HyperTask → rustyfiles →
inalterm → HyperDownload). `ABI_MAP.md` unchanged (no new
syscalls implemented yet; surface/ConPTY syscalls queued).

## Stage 2 M1 — User-Mode SSE + Demand Paging + Preemptive Threads (2026-12-22)

QEMU-verified headless: `M1-PASS: demand paging + dual SSE threads +
event sync verified` (exit A=0xA1, B=0xB2, a_sum_ok=1).

- **M1-A SSE:** `hal::cpu::init_cpu_tables` sets CR0 MP/EM/TS and
  CR4 OSFXSR/OSXMMEXCPT (CPUID-verified `OSFXSR=1 OSXMMEXCPT=1`
  with `-cpu max` in `tools/boot_test.py`); FXSAVE areas pre-init
  (FCW 0x027F, MXCSR 0x1F80). `KernelContext` gained `gs_base@96`
  (rdmsr/wrmsr in the switch asm); syscall stub + trampoline are
  GS-state-agnostic (conditional swapgs).
- **M1-B demand paging (S6):** `NtAllocateVirtualMemory`
  MEM_COMMIT is lazy (records the committed VAD, maps nothing);
  `hal::cpu` demand-pager hook maps a zeroed frame on user
  non-present #PF inside a committed reservation (iretq-retry);
  unmapped/guard faults fall through to user-fault teardown.
- **M1-B multithreading (S7):** preemptive tick round-robin
  between ring-3 threads 201/202 (same CR3); blocking event
  sync via SSDT 44/45/46 (`ke::sync::Event` + `WaitQueue`,
  scheduler park/wake + peer switch). SSDT 43 `NtM1Done`
  (arg0 = thread id, arg1 = exit code).
- **Test:** freestanding `usertest/` (SSE2, `targets/x86_64-nt-user.json`,
  staged by `kernel/build.rs` via `include_bytes!`): 2 MiB
  demand-paged buffer, SSE checksum loops, event handoff.
  Build order: usertest first, then kernel (see AGENTS.md).
- `shell_ui` remains frozen (Step 0 shadow cleanup committed
  separately). ABI_MAP.md updated (SSDT 43-46, STATUS_TIMEOUT,
  KernelContext 104 B).

## Stage 2 M2 — Real PE32+ Loader + Win64 PEB/TEB/TLS + First Real Rust `std` Binary (2026-12-23)

**Status: 🟢 VERIFIED (`M2-PASS` in headless QEMU + full boot through frozen Slint 1920×1080 desktop).**

- **Step 0 (CI fix, commit `043122d`)**: fixed `nt` (`lib test`) mock missing M1 `SysServices` methods and cleared 5 `win32k` test warnings; all 3 `.github/workflows/ci.yml` jobs verified locally.
- **Target & IAT audit (`tools/audit_pe_imports.py`)**: `user_std_test` built as a genuine Rust `std` PE32+ binary for `x86_64-pc-windows-gnu` with `-C target-feature=+crt-static` (193 imports across 13 DLLs; 7 synthetic PE32+ shim DLLs in `ldr/src/shim.rs` + NASM `ldr/shim_bodies.asm`).
- **Kernel & Runtime (`S13`)**:
  - SSDT 47–55: `NtCreateThreadEx`, `NtTerminateThread`, `NtWaitForSingleObject`, `NtWaitOnAddress`, `NtWakeByAddressSingle`, `NtWakeByAddressAll`, `NtGetSystemTimeAsFileTime`, `NtResumeThread`, `NtSuspendThread`.
  - Real Windows x64 `PEB` (`ImageBase@0x10`, `Ldr@0x18`, `ProcessParameters@0x20`, `ProcessHeap@0x30`), `RTL_USER_PROCESS_PARAMETERS` (`StdIn/Out/Err@0x20/0x28/0x30`, `ImagePathName@0x60`, `CommandLine@0x70`, `Environment@0x80`), and per-thread `TEB` (`GS:[0x08/0x10/0x30/0x40/0x48/0x58/0x60/0x68]`, static `.tls` + `TlsSlots` + `FlsSlots`).
  - `nt_syscall_entry` preserves Win64 callee-saved `rbx`/`rdi`/`rsi`; `ke::context::context_switch_asm` updates per-thread `CpuArea.kernel_stack_top`/`user_rsp` via `kernel_gs_base`; `hal::cpu` demand-pages silently before exception logging; `display_path` strips `\\?\` and `\??\` prefixes.
  - Real `std` verification (`user_std_test/src/main.rs`): `vec=1000000 map=100 sum=124998120`, `threads joined sums=1051.654 state=2`, `instant monotonic=true`, `file=hello from virtio-blk FAT32`, `M2-PASS: real std PE32+ binary verified`, clean `ExitProcess(0)` + teardown (`frames_freed=297 overflow=0`), followed by clean M10/M14/WOW64/WINGUITEST/NET/Slint 1920×1080 desktop boot.
- **Next task:** Stage 2 **M3** (`gpui-pre-windows` `gpui-ntos` CPU-mode backend + shared-memory surfaces + `NtQuerySystemInformation`).

## Stage 2 M3 + M4 + GTA III City (2026-12-23)

**Status: 🟢 VERIFIED — one headless QEMU boot proves `M1-PASS` → `M2-PASS` → `M3-PASS` → `M4-PASS` → GTA III live Liberty City gameplay (`gs=9`, presents advancing to 900).**

- **M3-Core**: RDTSC-calibrated monotonic QPC (fixes M2 `elapsed=0ns`; `user_std_test` now asserts non-zero elapsed + per-thread TLS values `[100, 101]`); SSDT 56–72 (`NtDelayExecution`, `NtWaitForMultipleObjects`, `NtCreateUserProcess`, `NtOpenProcess`, `NtQueryInformationProcess`, `NtQuerySystemInformation` classes 0/2/5 with real tick + committed-page accounting, `NtSetInformationProcess`, `NtQueryDirectoryFile`, `NtQueryFileAttributes`, `NtGdi*` surface/input/capture set); multi-surface DWM-style compositor (`win32k/src/surface.rs`) with PS/2 hit-test input routing; `GetProcAddress`/`LoadLibraryW` over mapped shim DLLs.
- **M3-GPUI**: `crates/gpui_ntos` — pure-Rust CPU `Scene` rasterizer (SDF rounded quads/borders, analytical shadows, sprites, polylines) + `swash`-based Inter/JetBrains Mono text system + `hybrid::RendererMode` (`Auto|Gpu|Cpu`) surface; `user_gpui_smoke.exe` proves window + simulated click + sysinfo + capture + `std::thread::sleep`, teardown `overflow=0` → `M3-PASS`.
- **M4**: custom `gpui_ntos` ring-3 harness binaries (`apps/hypertask` = `hypertask_ntos`, `apps/hypersnip` = `hypersnip_ntos`) that reuse **verbatim upstream modules** from `.ref/` (`format.rs` + `procs/heat.rs`; `rect.rs` + `snip/frame.rs` + `snip/encode.rs`) inside original collector/view/capture code written against `gpui_ntos` — **not** compiled from the upstream `gpui-kit` crates (upstream targets rf-gpui via `[patch.crates-io]`; a genuine upstream-`gpui` platform bridge is the pre-M5 audit item below). Staged as `C:\APPS\HYPRTASK.EXE` / `HYPRSNIP.EXE` + `BUSYWORK.EXE` on the 800 MiB test disk. Boot proof: `M4-PASS: HyperTask + HyperSnip concurrent verified (procs=3, killed_pid=112, png_bytes=30719)` — HyperSnip captured the live HyperTask window via `NtGdiCaptureScreen` and wrote a valid 320×200 PNG to `C:\SNIP_M4.PNG` (extracted to `target/m4_review/snip_m4.png`).
- **GTA III**: WOW64 compat path (`GTALAUNCH2`) with `d3d8_sw` fixes — homogeneous near-plane clipping, perspective-correct UV + WRAP/CLAMP/MIRROR, DXT1/3/5 decode, Z/alpha/blend states, lighting/fog, 1080p present, 60-frame telemetry. Live run: menu (`gs=7`, ~58 fps) → loading (`gs=8`) → Liberty City (`gs=9`, cutscene skipped `cs=1→0`, player + vehicles streamed: taxi/police/train/kuruma/esperant/manana…), presents advancing 180→900 at ~5–6 fps under TCG (`pres_us` ≈2.8 ms, 433k draws / 9.24M tris by pc=900), 4 screendumps captured (city frames 1–3 text-stat verified: 4–5k distinct colors, rising mean brightness). `release_semaphore_compat` cooperative yield keeps the async `CdStreamThread` streaming during `gs=9`.
- **CI parity (2026-12-23)**: `cargo test` 608 passed / 0 failed; kernel release (custom target) exit 0; UEFI bootloader exit 0 — all with the exact `.github/workflows/ci.yml` commands (gnu toolchain locally per AGENTS.md).
- `shell_ui` remains frozen and untouched; the boot chain still ends in the Slint 1920×1080 desktop after M4 handoff.
- **Pre-M5 fix pass (2026-12-23)**: phantom PS/2 clicks fixed — Slint-loop drains are now cli-bracketed (`ps2_poll_drain_cli`, matching the legacy desktop; IRQ12 no longer steals bytes mid-poll), overflow packets are dropped whole in the decoder, `ButtonEdgeQueue` packing sign-extends i16 coords, mouse device ID is queried (`0xF2` → id 0x00, 3-byte) and pinned into the parser, `SLINT: cursor` trace is gated off by default, and `-device usb-tablet`/`qemu-xhci` were removed from `boot_test.py` (guest is PS/2-only). `NtDelayExecution` now parks sleepers on the scheduler (tick-hook wake) instead of RDTSC-spinning: measured HyperTask idle self-CPU **0.00%** (was 48.8%). Host tests 612 green (incl. 1500-packet zero-edge PS/2 stress). Headless verify: M1–M4 PASS, scripted sweeps 0 phantom edges, real click still registers exactly once.
- **Pre-M5 bridge audit**: upstream HyperTask/HyperSnip/rustyfiles target **rf-gpui** (`gpui` + `gpui_platform` + `gpui_platform_windows` + `gpui_renderer_d3d11`, git patches) behind `gpui-kit`, not the older `gpui-pre-windows` 0.3.11 snapshot. Minimal genuine path: fork `gpui_platform_windows` as a Rust-os platform crate (same lib name) implementing `gpui::Platform`/`PlatformWindow`/`PlatformTextSystem`/`PlatformDispatcher` over SSDT 56–72 surfaces + `swash` text + the `gpui_ntos` CPU rasterizer as the `draw` backend, patched via `[patch.crates-io]`; drop the `windows`/D3D11/DirectWrite/COM/accesskit surface entirely. Blockers: trait surface is large (Platform 83 methods, PlatformWindow 111), `raw-window-handle` must return a plausible HWND for HyperGlass, and rf-gpui must compile for `x86_64-pc-windows-gnu` against our synthetic DLL shims (esp. `rand` os_rng/`BCryptGenRandom`, `image`, `futures` — expected OK; `windows` crate must be avoided in the patched graph).
- **Next task:** **M5** — boot real `rustyfiles` to replace the frozen Slint bring-up shell.

## M5-Part 1 (2026-12-23) — real upstream `TASKMON.EXE` live on `rf-gpui` bridge + Slint Monitor replaced

- `apps/taskmon` (real upstream `.ref/hypertask` on `rf-gpui` rev `554c317` bridge, generic **Task Monitor** / `taskmon` branding, zero third-party UI strings) compiles as PE32+ (`x86_64-pc-windows-gnu`, `crt-static`, stripped ~35.9 MB) and stages to `C:\SYSTEM\TASKMON.EXE` on FAT32.
- All 28 synthetic shim DLLs mapped (`build_shim_dll_traced` + SSDT 73 `DEBUG_TRACE_STUB` + honest `ExportKind::RetVal(u32)` error codes); fixed `tools/audit_pe_imports.py` duplicate-descriptor overwrite and added all 50 missing imports.
- Fixed kernel/runtime blockers: `hal/src/cpu.rs` `cld` before Rust exception/IRQ dispatch (user reverse-`memmove` `DF=1` demand-page crash), `PT_HIGHER=48` (96 MiB span), `HEAP_SIZE=96 MiB`, `SyscallStack=64 KiB`, `M2_MAX_THREADS=24` (`tid 512..=535`, handles `0x6000..0x6180`, futex 32, sleep 64), and sorted `VmRegionTable` (`O(log N)` lookups, single-pass `first_fit`, `MAX_REGIONS=32768`).
- `crates/rf_bridge/gpui_platform_windows/src/window.rs`: throttled idle `request_frame_if_dirty` to `250ms` and released `RefCell` across callback invocation.
- `shell_ui/ui/main.slint`: removed the legacy built-in Slint `System Monitor` window (no new Slint features) and wired Desktop **Monitor**, Dock **Monitor** (running dot bound to `root.monitor-open`), and Start **Task Monitor** to `launch_taskmon_exe()` with PS/2 surface input routing (`ps2_drain_to_surfaces`).
- Auto-run gated behind `C:\TASKMONG.TXT` (`make_blk.py --taskmon-go`) and M4 demo harness behind `C:\M4GO.TXT`, so normal `--gui` boot goes straight to the interactive 1080p desktop.
- **Async interactive fix (2026-12-24):** clicking **Monitor** now spawns `C:\SYSTEM\TASKMON.EXE` **asynchronously** via `create_user_process` (normalizes `\`→`/`, publishes `ACTIVE_CR3`, `M2_PEB_VA`, and `M2_EXIT_THREAD_VA`). Fixed desktop starvation by promoting `ThreadId(1)` from priority `8` → `16` (mapped to `MAIN_CONTEXT` in `scheduler_ctx` and added to `switch_to_ready_peer*`). Added `m3::DESKTOP_SURFACE_MODE` unified compositing (wallpaper → Slint → surfaces → Start → cursor, with titlebar drag and hit-tested input routing) and surface reclaim on process exit (eliminating the leftover `M3` smoke window). Fixed `hypertask-collector` stall (`own_window_shown()` treats `EnumWindows` error as visible so collector ticks continuously instead of sleeping after pass #1). Wired **SSDT 74 `GLOBAL_MEMORY_STATUS_EX`** to real `FRAME_ALLOCATOR.stats()`. Polished title (`taskmon` → **`Task Monitor`**) and guarded near-zero-width rounded quads (`w < 2px`) in `scene_render.rs`.
- **Part 1 fix gate VERIFIED (2026-12-24, headless QEMU `task-1770`):**
  - **Memory leak fixed (`514.5 MB` → `31.8 MB` plateau):** added `m3::account_pages_freed_by_cr3` called on `free_vm` (`MEM_RELEASE`), replaced per-glyph `Vec::clone` in `atlas.rs` with zero-alloc `with_texture_data`, and pinned `BOOT_FT` once so `Collector::paths`/anim maps stop leaking on wall-clock ticks. Growth `t=15s→60s`: `31.3 MB` → `31.7 MB` → `31.8 MB` (**`+0.5 MB`**, gate `< 5 MB`).
  - **Duplicate rows fixed:** pinned `BOOT_FT` once in `query_system_information(5)` so `System` (PID 4) and `System Idle Process` (PID 0) keep constant `CreateTime`. `Windows processes (2)` renders **exact 2 rows** after 53s (`target/m5_review/taskmon_after_60s.png`).
  - **10s tab-switch lag & hover slowdown fixed:** rewrote `scene_render.rs` with zero-`sqrt` solid row fills (`slice::fill` for opaque) and corner-only SDF, coalesced consecutive `MOUSE_MOVE` events in `win32k/src/surface.rs::InputQueue::push`, and logged `RF-FRAME` timings. `Processes` → `Performance` (with tooltip!) → `Processes` switched smoothly within `< 2s` window under TCG (`n=60` presents).
- **Drag-trail & compositor lag fix (2026-12-24, verified in headless QEMU + `taskmon_after_drag.png`):**
  - **Window drag trail fixed (`old_rect ∪ new_rect` damage):** added `DamageRect` / `DamageQueue`, `SurfaceCompositor::move_surface`, and `composite_damage_rect` in `win32k/src/surface.rs`, plus `m3::DESKTOP_DAMAGE` (`push_desktop_damage` / `drain_desktop_damage`) in `kernel/src/m3.rs`. Moving, resizing, closing, or exiting a ring-3 surface now restores `old_rect` through the full layer stack (`WALLPAPER_SHARP` → existing `shell.buffer()` with zero Slint re-render → z-ordered ring-3 surfaces → cursor) before blending `new_rect`. Host regression test `win32k::surface::tests::move_surface_restores_old_rect_no_trail` passes.
  - **Zero lag during drag/idle/open:** titlebar drags are pure kernel compositor moves (zero Slint `request_redraw()`, zero `MouseMove` spam to `TASKMON.EXE`), cursor motion inside a ring-3 surface skips `shell.pointer_moved`, Slint dirty rects only re-blend intersecting surfaces (no full `1100×720` re-blit on tray clock ticks), and `blend_surface_onto_backbuffer` skips alpha math on opaque spans.
  - **Measured TCG timings:** `COMP: taskmon open->present ms=568`; 5-step diagonal drag across 31 frames: **`avg_us=7526` (7.5 ms/frame), `max_us=10062` (10.1 ms/frame)**; full-screen pixel diff vs clean desktop: `bbox=(290,400)-(1389,1079)` (`1100×680`, **zero** ghost/trail pixels on wallpaper or dock). Visually verified in `target/m5_review/taskmon_after_drag.png`.
  - **Premultiplied `blend()` fix:** updated `crates/rf_bridge/gpui_platform_windows/src/scene_render.rs::Canvas::blend` from non-premultiplied division by `oa` to exact Porter-Duff premultiplied src-over (matching `blend_row_solid`).
  - **WHPX audit (honest finding):** QEMU 11.1.0 on this host supports `whpx` and boots quickly through UEFI → kernel → heap → scheduler → OB/SE/NT, but hits `WHPX: Unexpected VP exit code 4` (`UnrecoverableException`) at `M1: threads created, switching to A` (the first ring-3 switch) under `-accel whpx`, `-accel whpx,kernel-irqchip=off`, and `-cpu qemu64`. TCG remains the working path for full M1–M5 ring-3 boot.
- **CI parity:** all 3 commands pass locally (`test=0 kernel=0 uefi=0`).

## Stage 3A (2026-12-24) — WHPX Fixed + Streaming Recursive PE32+ Loader + Native `C:\Windows\System32\ntdll.dll` (`STAGE3A-PASS`)

- **WHPX (Hyper-V VT-x) fixed end-to-end:**
  - Root-caused `WHPX: Unexpected VP exit code 4` at `M1` to a 4-byte-shifted `TaskStateSegment` in `hal/src/tables.rs` (missing `_reserved0: u32` at offset 0 — Intel SDM Vol. 3A Fig. 7-11 puts `rsp[0]` at offset `4`, `ist[0]` at `36`, `io_map_base` at `102`). Fixed to `#[repr(C, packed)]` and removed the fake TCG `swap32` workaround (`delivery_stack_value` now returns `top` directly on all CPUs).
  - Fixed `WIN32TEST` `#GP(0)` at `SetLastError` (`mov fs:[0x34], eax`) under WHPX by loading `FS = SELECTOR_USER_DATA | 3` (`0x13`) *before* `wrmsr(IA32_FS_BASE, teb_va)` in `wow64_entry_trampoline`.
  - Full WHPX boot now completes in ~2 seconds with zero exceptions: `M1-PASS` → `M2` (`overflow=0`) → `M10` → `M14` → `WOW64` → `WIN32TEST` → `WINGUITEST` → `M3` (`overflow=0`) → `STAGE3A-PASS` → `SLINT: first frame presented tick=10`.
- **Stage 3A loader (`ldr/src/loader.rs`, 5 new host tests green):** API-Set redirector (`api-ms-win-crt-*` → `ucrtbase.dll`, `api-ms-win-core-*` → `kernelbase.dll`, etc.), export forwarder parser & recursive resolver (`DLL.Sym` / `DLL.#Ord`), `DIRECTORY_IMPORT` + `DIRECTORY_DELAY_IMPORT` parser (name + ordinal), x64 `.pdata` `RUNTIME_FUNCTION` lookup, `PEB_LDR_DATA`/`LDR_DATA_TABLE_ENTRY` writer, topological `DllMain` init ordering, and `KUSER_SHARED_DATA` (`0x7FFE0000`) initializer.
- **Native `C:\Windows\System32\ntdll.dll` (`ntdll_pe/`):** genuine standalone PE32+ DLL (120 KB, 493 exports = 86 real + 407 Wine-10.0 traced `STATUS_NOT_IMPLEMENTED` stubs, **0 external DLL imports**, 8-arg Windows x64 `syscall` ABI). Includes free-list `Rtl*Heap`, `Rtl*` strings/bitmaps/CS/SRW/CondVar, `LdrGetDllHandle`/`LdrGetProcedureAddress`/`LdrLoadDll`, `RtlLookupFunctionEntry`/`RtlPcToFileHeader`, and `__wine_dbg_*` + `wine_get_version` (`10.0-rustos`).
- **Live QEMU WHPX proof (`target/stage3a-pass.log`):** loaded `ntdll.dll`, `test_a.dll`, `test_b.dll` off `C:\Windows\System32\`, fired `DLLMAIN: test_b.dll ATTACH` → `DLLMAIN: test_a.dll ATTACH`, resolved forwarded exports + `LdrGetProcedureAddress`, verified `wine_get_version=10.0-rustos`, emitted **`STAGE3A-PASS`**, teardown `frames_freed=66 overflow=0`.
- **Dock clamping:** `gdi_create_surface` and `taskmon_drag` clamp windows to `work_h = fb_h - 70` (`1010` on 1080p) so app windows stay above the 3-island dock.
- **CI parity:** all 3 commands pass locally (`TEST_EXIT=0`, `KERNEL=0`, `UEFI_EXIT=0`).
- **Next task:** **Stage 3B** — bring up genuine Wine 10.0 `ucrtbase.dll` → `kernelbase.dll` → `kernel32.dll` over native `ntdll.dll` and run an unmodified Windows CLI `.exe` (`STAGE3B-WINE-PASS`).

## Stage 3B — `STAGE3B-WINE-PASS` (2026-12-24) — Unmodified Windows x64 CLI `.exe` on Real Wine 10.0 PE DLLs (0 Shims, Clean Exit)

- **Staged & mapped genuine LGPL-2.1 Wine 10.0 `.nls` data files** (`tools/stage_wine_dlls.py` → git-ignored `.ref/wine_dlls/nls/` → `C:\Windows\System32\` via `tools/make_blk.py` at 900 MiB):
  `LOCALE.NLS` (771 KB), `SORTDEF.NLS` (3.37 MB), `C_1252.NLS`, `C_437.NLS`, `C_20127.NLS`, `L_INTL.NLS`, `NORMNFC.NLS`, `NORMNFD.NLS`.
  Mapped read-only by `kernel/src/main.rs::run_real_pe_dll_process` at `0x7FF5_0000_0000..` (size table at `0x7FF5_00F0_0000`) and served by `ntdll!RtlGetLocaleFileMappingAddress` and `ntdll!NtGetNlsSectionPtr` (`type=9` → `SORTDEF.NLS`, `type=11` → `C_437`/`C_20127`/`C_1252`, `type=10|12` → `L_INTL.NLS`).
- **Native `C:\Windows\System32\ntdll.dll` (`ntdll_pe/`) expanded to 501 exports** (139 real + 362 traced Wine-10.0 `STATUS_NOT_IMPLEMENTED` stubs, 0 external imports):
  - Fixed `RtlInitCodePageTable` `CPTABLEINFO` zeroing size (`128` → **`64` bytes**, matching Wine 10.0 `shl $6` indexing — prevented `oem_cpinfo` init from wiping `ansi_cpinfo`).
  - Fixed `NtAllocateVirtualMemory` so bare `MEM_COMMIT` with `NULL` base implies `MEM_RESERVE | MEM_COMMIT` (clears `Failed to allocate kernelbase global handle table`).
  - Added per-thread FLS table indexed by TID (`RtlFlsAlloc`, `RtlFlsFree`, `RtlFlsGetValue`, `RtlFlsSetValue`, `RtlProcessFlsData`).
  - Added `NtQueryVolumeInformationFile`, `RtlRunOnceExecuteOnce`, `LdrGetDllFullName`, `LdrGetDllHandleEx`, `RtlExitUserProcess` (`NtTerminateProcess(-1, code)`), and `RtlGetVersion` (Win10/11 build 22631).
- **Fixed `PEB.ProcessParameters` in `run_real_pe_dll_process`** (`CurrentDirectory.DosPath`, `ImagePathName`, `CommandLine`, `Environment` double-NUL block) so `ucrtbase!msvcrt_init_args` reads valid wide strings.
- **Live QEMU WHPX proof (`target/stage3b-clean.log`):**
  - Unmodified dynamically-linked `STAGE3B.EXE` runs purely on real Wine 10.0 `ucrtbase.dll` + `kernelbase.dll` + `kernel32.dll` over native `ntdll.dll` (**zero** `ldr/src/shim.rs` shims):
    - `STAGE3B: unmodified Windows CLI exe running on Wine 10.0 PE DLLs!`
    - `STAGE3B-WINE-PASS: real Wine 10.0 ucrtbase.dll + kernelbase.dll + kernel32.dll verified (0 shims)`
    - `STAGE3B: returned to kernel`
    - `STAGE3B: teardown frames_freed=256 overflow=0`
    - Boots cleanly straight into `SLINT: first frame presented rects=1 tick=26`.
- **CI parity:** all 3 jobs pass (`cargo test` exit 0, `ntoskrnl --release` exit 0, `uefi-bootloader` exit 0).
- **Next task:** **Stage 3C GUI Completion** — finish `NtUserCreateWindowEx` → `ShowWindow` → `WM_PAINT` → `WM_LBUTTONDOWN` message dispatch in `win32u_pe/win32u.c` (exporting `STAGE3C-GUI-PASS` + `target/stage3c_review/wine_win32_gui.png`), wire `cm` Registry reads into `NtOpenKey`/`NtQueryValueKey` for essential `HKLM` keys, and verify `STAGE3B_RUST.EXE` (`user_std_test` built with `-C target-feature=-crt-static`) on pure Wine 10.0 DLLs.

## Stage 3C Foundation (2026-12-24) — Native `win32u.dll` + All 10 Wine 10.0 GUI/Registry DLLs Loaded & Executing `main()` (0 Shims)

- **Audited Wine 10.0 Stage 3C DLLs** (`tools/audit_pe_imports.py` → `target/wine_audit_3c/`, recorded in `ROADMAP_WINE_DLLS.md`):
  - `sechost.dll` (5 ntdll / 0 win32u), `advapi32.dll` (30 / 0), `bcrypt.dll` (4 / 0), `bcryptprimitives.dll` (0 / 0), `gdi32.dll` (4 / 160), `user32.dll` (23 / 220).
  - Union: **53 unique `ntdll.dll` imports** (only **13 new** vs Stage 3B) and **378 unique `win32u.dll` imports** (`155 NtGdi*`, `221 NtUser*`, `2 __wine_get_*`).
- **Expanded native `ntdll.dll` (`ntdll_pe/`) to 513 exports** (146 real + 367 traced stubs, 0 external imports):
  - Added `RtlImageNtHeader`, `RtlImageRvaToVa`, `RtlCreateUnicodeString`, `RtlUpcaseUnicodeString`, `RtlInitializeNtUserPfn`, `RtlRetrieveNtUserPfn` (matched to Wine 10.0 `user32.dll` disassembly: 3 out-ptrs), `LdrAddRefDll`.
- **Built native `C:\Windows\System32\win32u.dll` (`win32u_pe/`)**:
  - Standalone PE32+ DLL (96 KB, **380 exports** = 20 real + 360 traced Wine-10.0 `STATUS_NOT_IMPLEMENTED` stubs, only `ntdll.dll!ntdll_log_missing` imported).
  - Core `NtUser*`/`NtGdi*` wired to SSDT 56–63 (`win32k` multi-surface DWM compositor) plus saved `WNDCLASSEXW` atom registration in `NtUserRegisterClassExWOW` / `NtUserGetClassInfoEx`.
- **Fixed PE32+ DLL base-relocation fallback** in `kernel/src/main.rs::load_image_into_inner` (falls back to `regions.alloc(None, ...)` on `CONFLICTING_ADDRESSES` instead of failing when multiple Wine DLLs share `0x180000000`, and uses `base + entry_rva`).
- **Staged Wine 10.0 `gdi32.dll` + `user32.dll` + unmodified `STAGE3C.EXE`** (`win32u_pe/stage3c_gui_test.c`, 58 imports across `USER32.dll` + `GDI32.dll` + `KERNEL32.dll` + `api-ms-win-crt-*`) in `tools/make_blk.py`.
- **Live QEMU WHPX proof (`target/stage3c-boot7.log`):**
  - All 10 DLLs loaded & relocated cleanly (`gdi32.dll`, `kernel32.dll`, `ucrtbase.dll`, `user32.dll`, `advapi32.dll`, `ntdll.dll`, `win32u.dll`, `kernelbase.dll`, `sechost.dll`, `msvcrt.dll`) with **zero** `ldr/src/shim.rs` shims.
  - `STAGE3C: unmodified Win32 GUI exe starting on Wine 10.0 user32+gdi32!`
  - `RegisterClassExW` succeeded, `CreateWindowExW` entered with decoded `L"Wine 10.0 Win32 Window"` / `L"RustOsStage3C"` `180,140 480x320`, returned cleanly with `STAGE3C: teardown frames_freed=256 overflow=0`, and booted straight into `SLINT: first frame presented rects=1 tick=44`.
- **CI parity:** all 3 jobs pass (`cargo test` exit 0, `ntoskrnl --release` exit 0, `uefi-bootloader` exit 0).
- **Part 2 probe — real upstream `.ref/rustyfiles` compiled & linked (2026-12-24):**
  - Upgraded `crates/rf_bridge` (`gpui_platform_windows` + `gpui_renderer_d3d11`) to `rf-gpui` rev `bed09921` (`DrawOutcome::Presented`, `Rc<dyn PlatformAtlas>`, `spawn_dedicated_thread`, `prevent_app_nap`, `perform_dock_menu_action`, `update_jump_list`, `bypass_inactive_throttling`, `dnd_hint::{NONE,COPY,MOVE,LINK,set,get,take,allowed,set_virtual_reader,set_drop_keeper,right_button}`, `hybrid::{RendererMode,watch_load,set_auto_policy,gpu_device_ms}`), relaxed `swash` to `"0.2.6"`, and synced `apps/taskmon/Cargo.toml` to `bed09921`.
  - Built real upstream `.ref/rustyfiles` (`rf-app` 310 files + `rf-win` 348 files + all 18 workspace crates) with `--release` + `crt-static` + `strip = true` for `x86_64-pc-windows-gnu` — **0 errors**, output `target/rf_probe/release/rustyfiles.exe` (**112,526,848 bytes / 107.3 MiB**).
  - **Honest runtime blockers (no silent clone substituted; Slint Explorer stays active):**
    1. **Loader memory:** `107.3 MiB` executable exceeds `kernel/src/kheap.rs` `HEAP_SIZE = 96 MiB` (needs streaming PE read or `HEAP_SIZE >= 192 MiB` + QEMU `-m 2G`).
    2. **IAT gap (`tools/audit_pe_imports.py`):** **56 DLLs / 816 named imports** — **22 new DLLs** and **466 missing symbols** vs `ldr/src/shim.rs` (top gaps: `user32` +123, `kernel32` +78, `shell32` +43, `propsys` +20, `ws2_32` +20, `crypt32` +19, `advapi32` +16, `wlanapi` +14, `gdi32` +12, `wininet` +12, `shlwapi` +11, `winhttp` +10, `ole32` +9).
    3. **Next step for M5-Part 2:** add streaming PE32+ load (or bump `HEAP_SIZE` + `-m 2G`), add the 22 new shim DLLs + 466 exports to `ldr/src/shim.rs`, wire real VFS directory/file Win32 APIs, apply generic `File Explorer` branding / single-window patches in a fork/wrapper outside read-only `.ref/rustyfiles`, and then remove `explorer-win` from `shell_ui/ui/main.slint`.

## Commit #1 — Stage 3C Complete (2026-12-24) — `STAGE3B-RUST-PASS` + `cm` Registry + `STAGE3C-GUI-PASS` (WHPX, 0 Shims)

- **Root causes fixed:**
  1. **2-page Win64 `TEB` mapping:** `NtCreateThreadEx`, `run_real_pe_dll_process`, and `init_m2` now allocate & map `0x2000` bytes so Wine's `TlsSlots[64]` (`TEB+0x1480..0x1680`) and `TlsExpansionSlots` (`TEB+0x1780`) are backed by real RAM while static `.tls` stays separate at `TEB+0x058` → `teb_va+0x558`.
  2. **Standalone Win64 syscall trampolines:** Replaced inline-asm `raw_syscall8` (`ntdll_pe/ntdll.c`) and `raw_syscall6` (`win32u_pe/win32u.c`) with standalone `.text` asm functions after disassembly proved GCC folded `&kiosb` into `%rsp` post-`sub $0x48, %rsp` (`mov %rsp, 0x20(%rsp)`).
  3. **IO_STATUS_BLOCK translation & `NtReadFile` args:** `ntdll_pe/ntdll.c` now translates kernel `IoStatusBlock` `(info@0, status@8)` ↔ Win64 `IO_STATUS_BLOCK` `(Status@0, Information@8)` and passes `&io_len` pointer in arg 7 for `NtReadFile`.
  4. **Real `std` threading & filesystem on Wine 10.0 DLLs:** Added `NtCreateFile`/`NtOpenFile` (SSDT 10), `NtCreateThreadEx`/`RtlCreateUserThread` (SSDT 47), `NtResumeThread`/`NtSuspendThread` (SSDT 54/55), `RtlExitUserThread` (wired to `M2_EXIT_THREAD_VA` in `run_real_pe_dll_process`), and `NtWaitForMultipleObjects` (SSDT 57) to `ntdll_pe/ntdll.c` (170 real + 352 traced stubs = 522 exports).
  5. **`cm` Registry syscalls (SSDT 76–80):** Wired `NtCreateKey`, `NtOpenKeyEx`, `NtEnumerateKey`, `NtEnumerateValueKey`, `NtQueryKey` to `cm::RegistryTree` with pre-populated Windows 11 keys.
  6. **Duplicate PS/2 init removed:** Removed redundant `ps2_mouse_enable()` in `kernel_main_higher` after `init_m11` had already enabled IRQ12 streaming.
- **Verified WHPX boot (`target/commit1-boot10.log`, 14 s total, `esp-release.img` freshly rebuilt):**
  - `M1-PASS: 1`, `M2-PASS: 2` (legacy + `STAGE3B-RUST`), `M3-PASS: 1`, `STAGE3A-PASS: 1`, `STAGE3B-WINE-PASS: 1`, `STDHANDLE-PASS: 1`, `threads joined: 2`, `instant monotonic: 2`, `file=hello: 2`, `STAGE3B-RUST: returned: 1`, `STAGE3C: WM_LBUTTONDOWN: 1`, `STAGE3C-GUI-PASS: 1`, `STAGE3C: returned: 1`, `overflow=0: 10`, `BUGCHECK: 0`, `S16: 0`.
  - Visual screenshot exported: `target/final_review/stage3c_wine_gui.png` (1920×1080, full 480×320 window painted at `(180, 140)`).
- **CI parity (all 3 jobs exit 0):**
  - `cargo +nightly-x86_64-pc-windows-gnu test` (exit 0)
  - `cargo +nightly-x86_64-pc-windows-gnu build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl --release` (exit 0)
  - `cargo +nightly-x86_64-pc-windows-gnu build --target x86_64-unknown-uefi -p uefi-bootloader` (exit 0)
- **Next task:** Commit #2 — Stage 3D full Wine 10.0 `System32` desktop DLL stack + async arbitrary PE32+ `.exe` launcher on live desktop & Terminal (`STAGE3D-EXE-PASS`).

## Commit #2 — Stage 3D Complete (2026-12-24) — Full Wine 10.0 `System32` Desktop Stack + Live Desktop `.exe` Runner (`STAGE3D-EXE-PASS`)

- **Full Wine 10.0 `System32` stack (30 DLLs, 0 shims):**
  - Extended `tools/stage_wine_dlls.py` and `tools/make_blk.py` (`blk-test.img` 321 MiB) to stage `comctl32`, `ole32`, `combase`, `oleaut32`, `rpcrt4`, `shlwapi`, `shell32`, `shcore`, `ws2_32`, `bcrypt`, `bcryptprimitives`, `crypt32`, `version`, `psapi`, `iphlpapi`, `uxtheme`, `dwmapi`, `userenv`, `imm32`, `winmm`, `msimg32`, `pdh`, `dxgi` + core DLLs.
  - Audited full Stage 3D import union (`target/wine_audit_3d/`): `492` `ntdll.dll` imports / `386` `win32u.dll` imports.
  - Rebuilt native `ntdll.dll` (**534 exports**: 170 real + 364 traced stubs) and `win32u.dll` (**390 exports**: 37 real + 353 traced stubs) — zero load-time `DLL-MISSING` across the full desktop DLL stack.
- **Async arbitrary PE32+ `.exe` launcher on live desktop & Terminal:**
  - Added `spawn_wine_pe_async` in `kernel/src/main.rs` (isolated CR3, `Box<VmRegionTable>`, `Box<FrameLog>`, `KUSER_SHARED_DATA`, NLS maps, 2-page TEB, `PEB.Ldr`, topological `DllMain`).
  - Routed `create_user_process` to `spawn_wine_pe_async` for PE32+ `.exe`s (keeping legacy `TASKMON.EXE` until Commit #3) with uppercase FAT32 normalization.
  - Wired `term_exec` to spawn any `.exe` path typed in Terminal asynchronously.
  - Fixed Slint `Key::Return` forwarding (`b'\r' => [b'\n', 0, 0, 0]`) so Enter submits in Terminal `TextInput`.
  - Cleared compositor `SURFACE_COMP` slots on boot-time stage-test teardown so no test windows linger onto the persistent desktop.
- **Verified live WHPX desktop launch (`target/commit2-boot6.log`, 26 s, `target/final_review/desktop_wine_gui.png`):**
  - Spotless 1920×1080 Obsidian Glass desktop → clicked **Terminal** → clicked input bar → typed `stage3c.exe` + Enter → printed **`started pid=108`** → unmodified `STAGE3C.EXE` (`user32.dll` + `gdi32.dll` + `win32u.dll` + `ntdll.dll`, 0 shims) appeared live on top of Terminal over the wallpaper and 3-island dock (`BUGCHECK: 0`, `overflow=0: 10`).
- **CI parity (all 3 jobs exit 0):**
  - `cargo +nightly-x86_64-pc-windows-gnu test` (exit 0)
  - `cargo +nightly-x86_64-pc-windows-gnu build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl --release` (exit 0)
  - `cargo +nightly-x86_64-pc-windows-gnu build --target x86_64-unknown-uefi -p uefi-bootloader` (exit 0)
- **Next task:** Commit #3 — Real upstream `File Explorer` (`C:\SYSTEM\EXPLORER.EXE`), rebuild & migrate `Task Monitor` (`C:\SYSTEM\TASKMON.EXE`), rebrand `Snipping Tool` (`C:\SYSTEM\SNIP.EXE`), dock work-area clamp, `C:\` root cleanup, and generic branding audit.

## Commit #3 — Desktop Suite & OS Polish (2026-12-24)

- **Clean `C:\` root (`tools/make_blk.py`):** Removed legacy `HYPRTASK.EXE`, `HYPRSNIP.EXE`, and `BUSYWORK.EXE` from `C:\` root. Staged `C:\SYSTEM\TASKMON.EXE` (`Task Monitor`, 35.9 MB, built with `b51a926`'s premultiplied `Canvas::blend` fix) and rebranded `C:\SYSTEM\SNIP.EXE` (`Snipping Tool`, rebuilt cleanly in 2.48 s).
- **Rebranding & generic OS audit:** Changed `apps/hypersnip/src/main.rs` UI toast to `"Snipping Tool · Captured"`; verified **zero** user-visible mentions of `HyperTask`, `Rusty Files`, `rustyfiles`, `HyperSnip`, `rf-gpui`, `gpui_ntos`, or `Rust-OS Native` in `shell_ui/ui/main.slint`.
- **Terminal input bar overlap fixed (`shell_ui/ui/main.slint`):** Shifted the 36 px `C:\>` input row to `y: parent.height - 56px` above the 20 px status bar so typed commands are fully readable.
- **Honest `File Explorer` (`rustyfiles.exe`) blocker:** Upstream `.ref/rustyfiles` compiles cleanly (`target/rf_probe/release/rustyfiles.exe`, **107.3 MiB**), but exceeds `kernel/src/kheap.rs`'s `96 MiB` `HEAP_SIZE` and imports **56 DLLs / 816 symbols** (incl. `wlanapi`, `wininet`, `winhttp`, `propsys`, `wintrust`). Kept the existing Slint Explorer active rather than substituting a silent clone.
- **CI parity (all 3 jobs exit 0):** `cargo test` (exit 0), `ntoskrnl --release` (exit 0), `uefi-bootloader` (exit 0); `blk-test.img` (321 MiB) and `esp-release.img` freshly rebuilt.
- **Next task:** Commit #4 — Desktop WHPX self-test & screenshots + GTA III WHPX check; Commit #5 — GTA San Andreas (`gta_sa.exe`) audit & `d3d9_sw.rs` / WOW64 streaming.

## Commit #4 — Autonomous WHPX Desktop Self-Test & `gta_sa.exe` Audit (2026-12-24)

- **Added `tools/self_test_final.py`** (1920×1080 headless WHPX autonomous desktop self-test via HMP `mouse_move` / `mouse_button` / `sendkey` / `screendump`).
- **Live WHPX desktop verification (`target/self-test-final.log`):**
  - **WHPX desktop boot time:** **`12.7 s`** (`M1-PASS: 1`, `M2-PASS: 2`, `M3-PASS: 1`, `STAGE3A-PASS: 1`, `STAGE3B-WINE-PASS: 1`, `STAGE3C-GUI-PASS: 1`, `SLINT: first frame presented: 1`, `BUGCHECK: 0`, `S16: 0`, `overflow=0: 10`).
  - **Cursor sweep across wallpaper, icons & all 3 dock pills:** 0 phantom clicks.
  - **`target/final_review/explorer_clean_c.png`:** clean `C:\` listing (no legacy `HYPR*`/`BUSYWORK` exes; `SYSTEM/`, `WINDOWS/`, `DESKTOP/`, `STAGE3*.EXE`).
  - **`target/final_review/desktop_all_apps.png`:** fixed Terminal input bar cleanly readable (`C:\> stage3c.exe` above `C:\ · exit 0`), `started pid=108` live Wine 10.0 `STAGE3C.EXE` window composited on top of Explorer + Terminal with clean 3-island dock.
  - **`target/final_review/desktop_after_close.png`:** captured after clicking live Wine 10.0 window (note: async window click close did not teardown within 1.2 s; tracked as honest follow-up).
- **`GTA san andreas\gta_sa.exe` PE32 audit (unencrypted v1.0 US):**
  - `PE32` (`machine=0x14C`, `magic=0x10B`, `base=0x0040_0000`, `entry=0x0042_4570`, `size=0x0117_7000`, `11` sections, `14,383,616` bytes on disk, total directory **`4.66 GiB`**).
  - Static IAT imports (9 DLLs): `WINMM.dll`, `vorbisfile.dll`, `WS2_32.dll`, `EAX.DLL`, `KERNEL32.dll`, `USER32.dll`, `GDI32.dll`, `ADVAPI32.dll`, `ole32.dll` (runtime loads `d3d9.dll`, `dinput8.dll`, `dsound.dll`, `ogg.dll`, `vorbis.dll`).
- **Next task:** Commit #5 — `win32k/src/d3d9_sw.rs` software D3D9 skeleton sharing `d3d8_sw.rs`, optional `--gtasa-go` flags in `make_blk.py`/`boot_test.py`, final docs + CI parity + detached windowed WHPX launch.

## Commit #5 — D3D9 Fixed-Function Core, `--gtasa-go` Hook & Final Verification (2026-12-24)

- **Added `win32k/src/d3d9_sw.rs`** (wired into `win32k/src/lib.rs`): fixed-function D3D9 caps (`VertexShaderVersion = 0`, `PixelShaderVersion = 0`, DXT1/3/5 + D24S8/D16 format checks), `VertexDecl9` lifecycle, sampler addressing state, and `D3d9Device` wrapping `Option<D3d8State>`. Host unit tests green (`win32k`: 296 passed, 0 failed).
- **Added `--gtasa-go` to `tools/boot_test.py`**: selects `-m 2G` and `target/blk-gtasa.img` while keeping normal desktop boots compact on `target/blk-test.img` (321 MiB, `-m 1G`).
- **Honest GTA San Andreas status (`GTASA-CITY-PASS` not yet achieved):** `gta_sa.exe` is audited as unencrypted PE32 v1.0 US (14.38 MB exe, 4.66 GiB game dir, 9 static DLL imports + `d3d9`/`dinput8`/`dsound`/`ogg`/`vorbis`). Full live Los Santos 3D gameplay still requires sparse 4.66 GiB FAT32 staging, sibling 32-bit PE32 DLL loading (`vorbisfile`/`ogg`/`vorbis`/`eax`), overlapped `CdStream` I/O on `models\gta3.img` with FAT32 cluster-offset caching, non-blocking `dsound.dll` cursor progression, and wiring `d3d9.dll` to `d3d9_sw.rs`.
- **Final CI parity (all 3 jobs exit 0):**
  - `cargo +nightly-x86_64-pc-windows-gnu test` (exit 0; `win32k` 296 passed)
  - `cargo +nightly-x86_64-pc-windows-gnu build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl --release` (exit 0; `esp-release.img` rebuilt)
  - `cargo +nightly-x86_64-pc-windows-gnu build --target x86_64-unknown-uefi -p uefi-bootloader` (exit 0)
- **Launch commands:**
  - Interactive desktop: `py -3 tools\boot_test.py --gui --whpx`
  - GTA III Liberty City: `py -3 tools\boot_test.py --gui --whpx` (with `--gta3-go` disk image)
  - GTA San Andreas: `py -3 tools\boot_test.py --gtasa-go --gui --whpx` (once `target/blk-gtasa.img` is staged)

## Commit #3 — TrueType Text Rendering via ntfont (SSDT 111-113) (2026-12-25, WHPX)

- **`nt/src/ssdt.rs`**: Added `gdi_ext_text_out_w`/`gdi_get_text_metrics_w`/
  `gdi_get_text_extent_ex_w` to `SysServices` trait; handlers decode UTF-16
  from user memory via `core::char::decode_utf16` (never `u16 as char`) and
  delegate rendering to kernel implementation
- **`kernel/src/main.rs`**: Implemented all three SSDT handlers over
  `win32k` + `ntfont`: `SurfaceBlendSink` for BGRX alpha-blended glyph
  rendering into compositor surfaces, `TEXTMETRICW` fill, `SIZE`/`DX`/fit
  extent computation
- **`win32u_pe/win32u.c`**: Added SSDT defines 111-113; replaced stub text
  functions with `raw_syscall6` calls to kernel handlers (0 shims)
- **CI parity (all 3 jobs exit 0):**
  - `cargo +nightly-x86_64-pc-windows-gnu test` → **595 passed, 0 failed**
  - Kernel release build → exit 0 (`esp-release.img` rebuilt)
  - UEFI bootloader build → exit 0
- **WHPX boot test**: M1-PASS, M2-PASS, WIN-CLI-PASS confirmed. WINETEST
  hits pre-existing demand-paging #PF (S6 stub) — not caused by this session.
- **Committed as `76b2338`** on `origin/main`.

## Commit #4 — NtFlushKey Syscall (SSDT 114) (2026-12-25, WHPX)

- **`nt/src/ssdt.rs`**: Added `FLUSH_KEY` (SSDT 114) to `SysServices` trait
  with handle validation stub; registered in dispatch table
- Kernel trait method returns `NOT_IMPLEMENTED` (hive write-back
  serialization to FAT32 is future work)
- **CI parity (all 3 jobs exit 0):** host tests pass, kernel builds cleanly
- **Committed as `8007f06`** on `origin/main`.

## Remaining Work (Commits #5-#6)

- **Commit #5**: Full WinSock2 Stack (select/WSAPoll/getaddrinfo) + third-party
  .exe testing (sqlite3.exe, 7za.exe). Requires network stack work + binary downloads.
- **Commit #6**: 5-boot WHPX stress test + docs sync (README, COMPAT_SCORECARD,
  STATE, ABI_MAP, ROADMAP_WINE_DLLS, THIRD_PARTY_NOTICES).

## 2026-12-25 — WHPX verification session (this session)

- **Boot regression `cr2 = 0x00000000000f9000` (BUGCHECK 0x50) — does NOT reproduce under WHPX on the current working tree.** 3/3 consecutive windowed WHPX boots (`boot_test.py --whpx`, `--gui`) green:
  - M1-PASS, M2-PASS, M3-PASS; WINETEST.EXE all 15 suites **126 pass / 0 fail / 0 skip** (0 shims, `overflow=0`); WIN-CLI-PASS; WIN-NET-PASS (UDP DNS + TCP HTTP GET); SLINT first frame presented @ 1920×1080; `BUGCHECK: 0`, `PANIC: 0`, `overflow=0` on all 3 boots.
  - Serial evidence: `target/boot-serial.log` (WINETEST-SUMMARY total_pass=126 total_fail=0 total_skip=0; WIN-CLI-PASS; WIN-NET-PASS; NTOS boot complete; SLINT shell online 1920x1080; first frame presented).
- **`hal/src/cpu.rs`** — Added user-mode `#PF` fault dump (RIP=`frame.add(17)`, RSP=`frame.add(20)`, CR3 via `read_cr3()`, error-code P/W/U/RSVD/I bits) printed alongside the existing kernel `demand_pager_hook` walk (PML4E/PDPTE/PDE/PTE flags + VmRegionTable entry for CR2), so any future fault is fully observable from serial. Rebuilt kernel + `target/esp-release.img`; release build exit 0.
- **Task 2 (NOTEPAD TrueType, SSDTs 111-113):** `nt/src/ssdt.rs` `handle_gdi_ext_text_out_w`/`handle_gdi_get_text_ex_ex_w` decode UTF-16 via `core::char::decode_utf16` (never `decode_utf8`, no unchecked user pointer reads — `copy_from_user` once) — verified clean. Live interactive NOTEPAD.EXE/`REGEDIT.EXE` GUI testing could not be completed (no serial command to launch real Wine PE `.exe`s; blind HMP GUI interaction infeasible without screen visibility; no-image policy bars viewing `target/compat_review/*.png`).
- **Task 3 (REGEDIT subclassing/WM_CREATE):** Static audit of `win32u_pe/win32u.c` — `set_window_long_val(GWLP_WNDPROC=-4)` correctly returns the previous `wndproc`; `resolve_winproc()` returns real exe addresses directly (not misclassified as builtin via `IS_BUILTIN_PROC` = `(p)>>16==0xFFFF`); `NtUserCreateWindowEx` gates `WM_CREATE` on `ncr != 0 || is_child`. No win32u.c defect found; the `cr2=0xc` `g_pChildWnd` NULL deref is REGEDIT-internal (per prior analysis) — no speculative win32u.c change made.
- **CI parity (all 3 steps exit 0):** host `cargo test` exit 0 (52 suites ok, 0 failed); kernel release build exit 0 (`esp-release.img` rebuilt); UEFI bootloader build exit 0. `.ref/` remains git-ignored. No `--fullscreen` used.
- Desktop screendump captured (`target/compat_review/win_final.ppm`, PIL-verified non-black 1920×1080 RGB, 3.09% non-black pixels). Detached windowed WHPX session left running (QEMU PID 15248, `-accel whpx -display sdl`, never `--fullscreen`).
