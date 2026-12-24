# Rust-os

A clean-room, **64-bit Windows NT-compatible operating system** written in Rust (`#![no_std]`, `GPL-3.0-only`).

`Rust-os` takes a **ReactOS-style split architecture**: our own native Rust NT kernel (`ntoskrnl`, `win32k`, `cm`, `fs`, `net`, `hal`) plus our own native **`C:\Windows\System32\ntdll.dll`** and **`win32u.dll`** gateways — running **real, unmodified LGPL-2.1 Wine 10.0 PE32+ user-mode DLLs** directly on top, with **no Linux kernel, no `wineserver`, and no `ntdll.so`**.

---

## Architecture

```
+----------------------------------------------------------------------+
|  Unmodified Windows x64 PE32+ Executables (.exe)                     |
|  hostname.exe · whoami.exe · cmd.exe · notepad.exe · regedit.exe     |
|  Rust std binaries · Task Monitor · Win32 GUI apps                   |
+----------------------------------------------------------------------+
|  Real Wine 10.0 User-Mode PE32+ DLLs (LGPL-2.1, C:\Windows\System32) |
|  60 staged DLLs: kernel32, kernelbase, ucrtbase, user32, gdi32,      |
|  advapi32, combase, ole32, shell32, ws2_32, d3d11, gdiplus, ...      |
+----------------------------------------------------------------------+
|  Native Rust-os Gateways (GPL-3.0-only, 0 external deps)             |
|  ntdll.dll (193 / 541 real)  ·  win32u.dll (96 / 390 real)           |
+------------------------ SYSCALL (SSDT 0..89) ------------------------+
|  Rust-os NT Kernel (ntoskrnl, #![no_std], x86_64-nt-os)              |
|  hal (GDT/IDT/APIC/ACPI/PCIe) · mm (PFN/VMM/kheap/streaming PE)      |
|  ke (scheduler/DPC/futex) · ps (PEB/TEB/TLS) · ob · se · cm (hive)   |
|  io · fs (FAT32) · net (VirtIO-Net/DHCP/ARP/TCP/UDP) · win32k        |
+----------------------------------------------------------------------+
|  UEFI Bootloader (x86_64-unknown-uefi) · QEMU (WHPX / TCG)           |
+----------------------------------------------------------------------+
```

---

## Live Project Progression & Scorecard

Numbers are synced directly with [COMPAT_SCORECARD.md](COMPAT_SCORECARD.md) and verified under **WHPX** (Windows Hypervisor Platform, `BUGCHECK: 0`, `overflow=0`, **0 `ldr/src/shim.rs` shims** on System32 processes):

| Metric | Baseline (2026-12-24) | Current | Remaining Stubs |
|---|---:|---:|---:|
| `C:\Windows\System32\ntdll.dll` | 170 / 534 real | **193 / 541 real** | **348** |
| `C:\Windows\System32\win32u.dll` | 37 / 390 real | **96 / 390 real** | **294** |
| Staged Wine 10.0 `System32` DLLs | 32 | **60** (+ native `ntdll`, `test_a`, `test_b` = 63 total) | — |
| Staged Wine 10.0 x64 `.exe`s | 0 | **5** (`cmd`, `notepad`, `regedit`, `hostname`, `whoami`) | — |
| `rustyfiles.exe` (107.3 MiB) missing DLLs | 12 missing + 96 MiB ceiling | **0 missing DLLs** (streaming loader) | Runtime stubs TBD |

### Milestone Checklist
- [x] **M0–M15** — UEFI boot, GDT/IDT/APIC, PFN/VMM/kheap, scheduler, OB/SE, FAT32 on VirtIO-Blk, CM registry, VirtIO-Net DHCP/ARP, graphical desktop shell
- [x] **M1** — Ring-3 demand paging + dual-thread SSE + blocking event sync (`M1-PASS`)
- [x] **M2** — Real PE32+ loader + Win64 `PEB`/`TEB`/TLS + real Rust `std` binary (`M2-PASS`)
- [x] **M3–M5** — `gpui_ntos` CPU platform, shared compositor surfaces, `Task Monitor` (`M3-PASS`, `M4-PASS`)
- [x] **Stage 3A** — Native `ntdll.dll` + recursive PE32+ DLL loader + forwarders + API-Sets (`STAGE3A-PASS`)
- [x] **Stage 3B** — Real Wine 10.0 `ucrtbase`/`kernelbase`/`kernel32` running Rust `std` (`STAGE3B-RUST-PASS`, 0 shims)
- [x] **Stage 3C** — Native `win32u.dll` + `cm` Registry + Wine `user32`/`gdi32` GUI (`STAGE3C-GUI-PASS`, `[X]` close verified)
- [x] **Phase W1** — True streaming PE32+ loader (removes 96 MiB `kheap` ceiling), SSDTs `81..=89` (incl. `NtLdrLoadDll`, sections, pipes, `FileRenameInformation`), `FileFsVolume/Size/AttributeInformation`, `_Static_assert` Win64 ABI audit, 3/3 consecutive WHPX boots green (`WIN-CLI-PASS`)
- [x] **Phase W2** — `win32u.dll` expanded `37` → **`96 / 390` real** (64-slot HWND tree, GDI objects/bitmaps/regions/clipping, 5×7 text, caret, menus, `CF_UNICODETEXT` clipboard, `[X]` close teardown with `overflow=0`)
- [x] **Phase W3 (DLLs & Docs)** — All 60 Wine 10.0 `System32` DLLs staged (`dnsapi`, `mswsock`, `nsi` + 12 `rustyfiles.exe` DLLs — **0 missing DLLs**); 4 clean open-source `.ref/` checkouts (80.0 MiB); `WINETEST.EXE` conformance harness live
- [ ] **Phase W3 (next)** — Wire `\Device\Afd` `NtDeviceIoControlFile` onto `net/src/stack.rs` (TCP/UDP/DNS) for `WIN-NET-PASS`
- [ ] **Phase W4+** — Fix `WINETEST` failures (`LdrGetDllHandle`/`PEB.Ldr`, `VirtualQuery` `MEM_COMMIT`, `GetVolumeInformationW`), interactive HMP verification of `notepad.exe` / `regedit.exe`, burn down remaining `ntdll`/`win32u` stubs

### Verified Unmodified `.exe` Matrix (0 Shims)
| Binary | Status | Notes |
|---|---|---|
| `STAGE3B_RUST.EXE` | **PASS** | Real Rust `std` (`-crt-static`), `overflow=0` |
| `STAGE3C_GUI.EXE` | **PASS** | Wine 10.0 `user32`+`gdi32`, `[X]` close verified (`overflow=0`) |
| `hostname.exe` | **PASS** | Delay-loads `user32.dll` + deps via SSDT 89 (`overflow=0`) |
| `whoami.exe` | **PASS** | `secur32.dll` + 7 DLLs (`overflow=0`) |
| `cmd.exe` | **PASS (partial `dir`)** | Prints `WIN-CLI-ECHO-OK`, parses `dir C:\` cleanly (`overflow=0`) |
| `WINETEST.EXE` | **17 pass / 4 fail / 2 skip** | `heap` 7/0/0, `virtual` 5/2/0, `file` 5/1/0 (`rtlbitmap`/`rtlstr` skipped on `GetModuleHandleA("ntdll.dll")`) |
| `notepad.exe` / `regedit.exe` | **STAGED** | Present in `C:\Windows\System32\`; ready for interactive desktop launch |
| `rustyfiles.exe` (107.3 MiB) | **0 MISSING DLLs** | All 70 imported DLLs satisfied by 60 staged Wine DLLs; runtime bring-up next |

---

## Open-Source Projects & References

Every dependency and reference used by `Rust-os` is clean, public open source. Local reference clones live in git-ignored `.ref/` (**80.0 MiB** total via `tools/fetch_refs.py`). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for full copyright notices.

| Project | Repository | License | How `Rust-os` Uses It |
|---|---|---|---|
| **Wine 10.0** | [wine-mirror/wine](https://github.com/wine-mirror/wine) (`wine-10.0`) | LGPL-2.1-or-later | Staged PE32+ `System32` DLLs & `.nls` files (`tools/stage_wine_dlls.py`) + `.ref/wine-10.0` source & conformance tests |
| **System Informer `phnt`** | [winsiderss/phnt](https://github.com/winsiderss/phnt) | MIT | Authoritative Windows 10/11 internal NT headers & struct layouts (`.ref/phnt`) |
| **ReactOS** | [reactos/reactos](https://github.com/reactos/reactos) | GPL-2.0-or-later / LGPL-2.1 | NT kernel (`mm`/`ob`/`ps`/`config`/`io`), `win32ss`, and `AFD` networking reference (`.ref/reactos`) |
| **Microsoft Terminal** | [microsoft/terminal](https://github.com/microsoft/terminal) | MIT | `conhost` / ConDrv console semantics reference (`.ref/ms-terminal`) |
| **Desktop Apps & Rendering** | `HyperTask`, `rustyfiles`, `HyperSnip`, Slint, `swash` | MIT / Apache-2.0 / GPL-3.0 | User-space apps, UI shell, and OFL Inter / JetBrains Mono text shaping (see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)) |

> **Clean-Room Rule for Contributors:** `Rust-os` is **GPL-3.0-only** clean-room open source. Never use, copy, or submit leaked proprietary Windows source code — rely only on clean open-source specifications (Wine 10.0, `phnt`, ReactOS, Microsoft's MIT repositories).

---

## Follow Our Path — Contributor Quickstart

### 1. Prerequisites
- **Rust Nightly** (pinned via `rust-toolchain.toml`, with `rust-src`, `rustfmt`, and `x86_64-unknown-uefi`)
- **MinGW-w64** (`x86_64-w64-mingw32-gcc` for building native `ntdll.dll`, `win32u.dll`, and conformance tests)
- **Python 3** (`py -3`)
- **QEMU** + bundled OVMF (`$QEMU_BIN` or on `PATH`)

### 2. Pull Open-Source References (80 MiB, Git-Ignored)
```powershell
py -3 tools/fetch_refs.py
```

### 3. Build Native Gateways, Stage 60 Wine 10.0 DLLs & Disk Image
```powershell
py -3 ntdll_pe/build.py
py -3 win32u_pe/build.py
py -3 tools/build_winetest.py
py -3 tools/stage_wine_dlls.py
py -3 tools/make_blk.py
```

### 4. Run All 3 CI Checks Locally
These match [`.github/workflows/ci.yml`](.github/workflows/ci.yml) (on Windows MinGW hosts, use `+nightly-x86_64-pc-windows-gnu`):
```powershell
cargo +nightly test
cargo +nightly build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl --release
cargo +nightly build --target x86_64-unknown-uefi -p uefi-bootloader
```

### 5. Build Release ESP & Boot Interactive QEMU (Windowed)
```powershell
py -3 tools/make_esp.py target/esp-release.img target/x86_64-unknown-uefi/debug/uefi-bootloader.efi target/x86_64-nt-os/release/ntoskrnl
py -3 tools/boot_test.py --gui --whpx   # drop --whpx for TCG fallback
```

### 6. Fix Your First Windows API Stub
1. Pick an unimplemented export from [COMPAT_SCORECARD.md](COMPAT_SCORECARD.md) or a `DLL-MISSING:` line in the QEMU serial log.
2. Read the exact struct layout and behavior in `.ref/phnt/`, `.ref/wine-10.0/`, or `.ref/reactos/` first (never guess).
3. Implement it in `kernel/` + `ntdll_pe/ntdll.c` or `win32u_pe/win32u.c` (add `_Static_assert` for any ABI struct).
4. Add/run checks in `tools/build_winetest.py` + run all 3 CI checks + update [COMPAT_SCORECARD.md](COMPAT_SCORECARD.md), [ABI_MAP.md](ABI_MAP.md), and [STATE.md](STATE.md).
5. Open a PR!

---

## Key Documentation
- [COMPAT_SCORECARD.md](COMPAT_SCORECARD.md) — objective `ntdll`/`win32u` export counts, binary matrix, and `WINETEST` results
- [ROADMAP_WINE_DLLS.md](ROADMAP_WINE_DLLS.md) — ReactOS-style `ntdll`/`win32u` + Wine 10.0 DLL roadmap
- [ABI_MAP.md](ABI_MAP.md) — SSDT indices (`0..=89`), `NTSTATUS` codes, and `#[repr(C)]` layouts
- [STATE.md](STATE.md) — running milestone log and active stubs
- [AGENTS.md](AGENTS.md) — engineering, safety, IRQL, and `.ref/` lookup rules
- [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) — complete upstream licenses and attributions
