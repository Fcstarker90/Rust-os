<p align="center">
  <img src="assets/icon-192.png" width="120" alt="Rust-OS logo">
</p>

<h1 align="center">Rust-OS</h1>

<p align="center">
  <b>A clean-room Windows NT-compatible operating system written in Rust</b><br>
  UEFI bootloader → higher-half <code>no_std</code> kernel → native <code>ntdll.dll</code> &amp; <code>win32u.dll</code> → real Wine 10.0 PE32+ DLLs → 1080p graphical desktop
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-nightly%20no__std-0C0C0D?logo=rust&logoColor=FF6B1A" alt="Rust nightly no_std">
  <img src="https://img.shields.io/badge/license-GPL--3.0--only-blue" alt="GPL-3.0-only">
  <img src="https://img.shields.io/badge/platform-x86__64%20UEFI-B88CFF" alt="x86_64 UEFI">
  <img src="https://img.shields.io/badge/accel-WHPX%20%2F%20TCG-2ea043" alt="WHPX accelerated">
  <img src="https://img.shields.io/badge/Wine%2010.0-60%20System32%20DLLs-2ea043" alt="60 Wine 10.0 System32 DLLs">
  <img src="https://img.shields.io/badge/ntdll-205%20%2F%20544%20real-informational" alt="ntdll 205 / 544 real">
  <img src="https://img.shields.io/badge/win32u-98%20%2F%20390%20real-informational" alt="win32u 98 / 390 real">
</p>

Rust-OS is a from-scratch, clean-room `#![no_std]` Rust reimplementation of a Windows NT-compatible
operating system for x86_64. It boots from UEFI firmware into a higher-half kernel with
real hardware drivers, demand paging, a preemptive scheduler with user-mode SSE, FAT32
storage, a TCP/IP stack, a persistent 1080p graphical desktop, a WoW64 32-bit compatibility
layer (running GTA III zero-GDB), and a **ReactOS-style split architecture running real,
unmodified LGPL-2.1 Wine 10.0 PE32+ user-mode DLLs directly on top of our native
`ntdll.dll` and `win32u.dll` gateways** — with **no Linux kernel, no `wineserver`, and no `ntdll.so`**.

## Architecture

```mermaid
flowchart TB
    APPS["Unmodified Windows x64 PE32+ Apps<br/>hostname.exe · whoami.exe · cmd.exe · notepad.exe · regedit.exe · Rust std"]
    WINE["Real Wine 10.0 User-Mode PE32+ DLLs (LGPL-2.1, C:\Windows\System32)<br/>60 staged DLLs: kernel32 · kernelbase · ucrtbase · user32 · gdi32 · advapi32 · ws2_32 · d3d11 · gdiplus"]
    GATE["Native Rust-OS Gateways (GPL-3.0-only, 0 external deps)<br/>ntdll.dll (205 / 544 real) · win32u.dll (98 / 390 real)"]
    KERN["Rust-OS NT Kernel (ntoskrnl, #![no_std], SSDT 0..96)<br/>hal · mm (PFN/VMM/kheap/streaming PE) · ke · ps (PEB/TEB/TLS) · ob · se · cm · io · fs (FAT32) · net (AFD) · win32k"]
    BOOT["UEFI Bootloader (x86_64-unknown-uefi) · QEMU (WHPX / TCG)"]

    APPS --> WINE --> GATE --> KERN --> BOOT
```

## Highlights

- **Real Wine 10.0 `System32` DLL stack (Stages 3A–3D, Phases W1–W3)** — 60 real LGPL-2.1
  Wine 10.0 PE32+ DLLs (`63` total incl. native `ntdll.dll`, `test_a.dll`, `test_b.dll`) loaded
  directly from FAT32 by a **true streaming PE32+ loader** (256 KiB fixed scratch → user physical
  frames, eliminating the old 96 MiB `kheap` ceiling), with recursive dependency loading,
  `.reloc`, forwarders, API-Set redirection, `.pdata` SEH unwinding, and runtime **`NtLdrLoadDll`
  (SSDT 89)** with leaf-first ring-3 `DllMain` invocation. **Zero `ldr/src/shim.rs` shims** on System32 processes.
- **Real Rust `std` PE32+ execution in Ring-3 (Stage 2 M1 + M2 — `M2-PASS`, Stage 3B — `STAGE3B-RUST-PASS`)** —
  genuine `std` Windows x64 binaries (`user_std_test.exe`, no `#![no_std]` cheat) run with real
  Windows x64 `PEB`, `TEB`, `RTL_USER_PROCESS_PARAMETERS`, static `.tls`/`TlsSlots`/`FlsSlots`,
  demand-paged virtual memory (`S6`), user-mode SSE (`FXSAVE`), preemptive multithreading,
  futex synchronization (`NtWaitOnAddress`), monotonic `Instant`, and `std::fs::read_to_string(r"C:\HELLO.TXT")`
  over VirtIO-Blk FAT32, exiting cleanly with `overflow=0`.
- **Full boot chain & NT-style kernel** — custom UEFI bootloader (memory map, RSDP, GOP 1920×1080
  framebuffer), HAL (GDT/IDT, LAPIC/IOAPIC, ACPI, PCIe, UART), memory manager (frame allocator,
  48 MiB `alloc` kernel heap, demand-paged VMM/VADs), scheduler with DPC/APC and preemption,
  OB/SE (SIDs/tokens/DACLs), SSDT dispatcher (`0..=89`) with TOCTOU-safe probe/copy, CM registry,
  VirtIO-Blk/Net, FAT32 read/write, and an Ethernet/ARP/IPv4/ICMP/UDP/TCP/DHCP stack.
- **1080p Obsidian Glass desktop** — dark glass windows with composited shadows, blurred wallpaper,
  OFL Inter / JetBrains Mono anti-aliased text, 8×-supersampled icons, Explorer, Terminal, Monitor,
  Start menu, Search, 3-island Dock, and a multi-surface `win32k` compositor (`[X]` close teardown verified).
- **Win32/WoW64 compatibility & GTA III** — `int 0x2E` compat gate, synthetic 32-bit thunk DLLs,
  and an in-kernel pure-integer software D3D8 rasterizer (`win32k::d3d8_sw`, SSDT 41).
  **Grand Theft Auto III scoreboard: 172/172 imports resolve** and boots zero-GDB into Liberty City (`state=9`).

## Live Compatibility Scorecard & Progression

Numbers are synced directly with [`COMPAT_SCORECARD.md`](COMPAT_SCORECARD.md) and verified under
**WHPX** (`BUGCHECK: 0`, `overflow=0`, `0` shims on System32 processes):

| Metric | Baseline (2026-12-24) | Current | Remaining Stubs |
|---|---:|---:|---:|
| `C:\Windows\System32\ntdll.dll` | 170 / 534 real | **205 / 544 real** | **339** |
| `C:\Windows\System32\win32u.dll` | 37 / 390 real | **98 / 390 real** | **292** |
| Staged Wine 10.0 `System32` DLLs | 32 | **60** (63 total incl. native `ntdll`, `test_a`, `test_b`) | — |
| Staged Wine 10.0 x64 `.exe`s | 0 | **5** (`cmd`, `notepad`, `regedit`, `hostname`, `whoami`) | — |
| `rustyfiles.exe` (107.3 MiB) missing DLLs | 12 missing + 96 MiB cap | **0 missing DLLs** (streaming loader) | Runtime bring-up next |

| Unmodified `.exe` / Suite | Status | Notes |
|---|---|---|
| `STAGE3B_RUST.EXE` | ✅ **PASS** | Real Rust `std` (`-crt-static`), `overflow=0`, 0 shims |
| `STAGE3C_GUI.EXE` | ✅ **PASS** | Wine 10.0 `user32`+`gdi32`, `[X]` close verified (`overflow=0`) |
| `hostname.exe` | ✅ **PASS** | Delay-loads `user32.dll` + deps via SSDT 89 (`overflow=0`) |
| `whoami.exe` | ✅ **PASS** | `secur32.dll` + 7 DLLs (`overflow=0`) |
| `cmd.exe` | ✅ **PASS (partial `dir`)** | Prints `WIN-CLI-ECHO-OK`, parses `dir C:\` cleanly (`overflow=0`) |
| `WINETEST.EXE` | ✅ **126 pass / 0 fail / 0 skip** | All 15 suites green under WHPX (`rtlbitmap`, `rtlstr`, `heap`, `virtual`, `file`, `path`, `sync`, `sync_ext`, `thread_tls`, `reg`, `pipe_proc`, `section_mmap`, `time_sysinfo`, `user32`, `user32_ext`, `overflow=0`); 3/3 consecutive WHPX boots green (`BUGCHECK: 0`, `PANIC: 0`, `overflow=0`) |
| `WINNET.EXE` | ✅ **AFD-PASS** (partial TCP) | Wine 10.0 `ws2_32.dll` → SSDT 96 `\Device\Afd`: `WSAStartup`/`socket(UDP,TCP)`/`bind` all pass (`overflow=0`) |
| `notepad.exe` | 🚧 **WINDOW LIVE** | Real `1026×769` compositor surface live on desktop (`WM_PAINT`/`EDIT` dispatch next) |
| `regedit.exe` | 🚧 **WINDOW LIVE (partial)** | Loads `comctl32`+`gdi32`+`user32`+`uxtheme`, opens live `480×320` window (reaches `SetupStatusBar`) |
| `rustyfiles.exe` (107.3 MiB) | 📋 **0 MISSING DLLs** | All 70 imported DLLs satisfied by 60 staged Wine DLLs; runtime bring-up next |

### Milestone Checklist

- ✅ **M0–M15** — UEFI boot, higher-half kernel, HAL/MM/KE/PS/OB/SE, SSDT, FAT32/VirtIO-Blk, CM registry, VirtIO-Net, 1080p desktop
- ✅ **Stage 2 M1–M2** — Ring-3 demand paging + SSE + Win64 `PEB`/`TEB`/TLS + real Rust `std` (`M1-PASS`, `M2-PASS`)
- ✅ **Stage 2 M3–M5** — `gpui_ntos` CPU platform, shared compositor surfaces, `Task Monitor` (`M3-PASS`, `M4-PASS`)
- ✅ **Stage 3A–3C** — Native `ntdll.dll` + `win32u.dll` + real Wine 10.0 `ucrtbase`/`kernelbase`/`kernel32`/`user32`/`gdi32` (`STAGE3A-PASS`, `STAGE3B-RUST-PASS`, `STAGE3C-GUI-PASS`)
- ✅ **Phase W1** — True streaming PE32+ loader, SSDTs `81..=89`, `FileFsVolume/Size/AttributeInformation`, 30 `_Static_assert` Win64 ABI checks, 3/3 consecutive WHPX boots green (`WIN-CLI-PASS`)
- ✅ **Phase W2** — `win32u.dll` `37` → **`96 / 390` real** (64-slot HWND tree, GDI objects/bitmaps/regions/clipping, 5×7 text, caret, menus, `CF_UNICODETEXT` clipboard, `[X]` close teardown with `overflow=0`)
- ✅ **Phase W3 (DLLs & `.ref/`)** — 60 Wine 10.0 `System32` DLLs staged (0 missing for `rustyfiles.exe`), 4 clean open-source `.ref/` checkouts (80.0 MiB), `M2_MAIN_IRQ_STACK` `#PF` fix (**5/5** WHPX boots green), `TEB.StaticUnicodeString` fix (`GetModuleHandleA` fixed!), `WINETEST.EXE` (**50 pass / 1 fail / 1 skip** across 8 suites), non-blocking desktop boot (`SLINT: first frame presented`)
- 🚧 **Phase W3 (next)** — Wire `\Device\Afd` `NtDeviceIoControlFile` onto `net/src/stack.rs` (TCP/UDP/DNS) for `WIN-NET-PASS`
- 📋 **Phase W4+** — Interactive `notepad.exe`/`regedit.exe` HMP verification, `rustyfiles.exe` runtime bring-up, burn down remaining `ntdll`/`win32u` stubs

## Progress

| Workstream | Status | Highlights |
|---|---|---|
| M0–M15 core OS | ✅ Complete | Higher-half kernel, GDT/IDT/APIC/ACPI, PFN/VMM/pools, scheduler + preemption, OB/SE, SSDT, PE32/PE32+ loader, FAT32 on RAM-disk **and** VirtIO-Blk, CM registry, DHCP/ARP/TCP/UDP over VirtIO-Net |
| Stage 2 M1–M2 | ✅ Verified | `M1-PASS` + `M2-PASS` (demand paging, SSE, Win64 `PEB`/`TEB`/TLS, genuine Rust `std` PE32+ binary in ring-3) |
| Stage 3A–3C & W1–W3 | ✅ Verified | Native `ntdll.dll` (205/544) + `win32u.dll` (98/390) + 60 Wine 10.0 PE DLLs + streaming PE loader + SSDTs 81–96 (`Nt*Event`, `NtDeviceIoControlFile` `\Device\Afd`) + `WINETEST` **126/126** + `WINNET-AFD-PASS` + `WIN-CLI-PASS` |
| Desktop shell & GUI | ✅ Complete | Persistent 1920×1080 graphical desktop (`SLINT: first frame presented` verified via screendump) |
| GTA III (Phase 2.1) | ✅ Playable | Zero-GDB boot → Liberty City (`state=9`); software D3D8 rasterizer (SSDT 41); 172/172 imports resolve |
| Phases 2–4 | 📋 Planned | Full Win32/desktop apps, GTA: San Andreas → GTA IV → GTA V, one-click emulation hub (NES/PS1/PS2/ANYPS5), native APK support |

## Open-Source Projects & References

Every dependency and reference used by `Rust-OS` is clean, public open source. Local reference clones live in git-ignored `.ref/` (**80.0 MiB** total via `tools/fetch_refs.py`). See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) for full copyright notices.

| Project | Repository | License | How `Rust-OS` Uses It |
|---|---|---|---|
| **Wine 10.0** | [wine-mirror/wine](https://github.com/wine-mirror/wine) (`wine-10.0`) | LGPL-2.1-or-later | Staged PE32+ `System32` DLLs & `.nls` files (`tools/stage_wine_dlls.py`) + `.ref/wine-10.0` source & conformance tests |
| **System Informer `phnt`** | [winsiderss/phnt](https://github.com/winsiderss/phnt) | MIT | Authoritative Windows 10/11 internal NT headers & struct layouts (`.ref/phnt`) |
| **ReactOS** | [reactos/reactos](https://github.com/reactos/reactos) | GPL-2.0-or-later / LGPL-2.1 | NT kernel (`mm`/`ob`/`ps`/`config`/`io`), `win32ss`, and `AFD` networking reference (`.ref/reactos`) |
| **Microsoft Terminal** | [microsoft/terminal](https://github.com/microsoft/terminal) | MIT | `conhost` / ConDrv console semantics reference (`.ref/ms-terminal`) |
| **Desktop Apps & Rendering** | `HyperTask`, `rustyfiles`, `HyperSnip`, Slint, `swash` | MIT / Apache-2.0 / GPL-3.0 | User-space apps, UI shell, and OFL Inter / JetBrains Mono text shaping (see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)) |

> **Clean-Room Rule for Contributors:** `Rust-OS` is **GPL-3.0-only** clean-room open source. Never use, copy, or submit leaked proprietary Windows source code — rely only on clean open-source specifications (Wine 10.0, `phnt`, ReactOS, Microsoft's MIT repositories).

## Follow Our Path — Contributor Quickstart

### 1. Prerequisites
- **Rust Nightly** (pinned via `rust-toolchain.toml`, with `rust-src`, `rustfmt`, and `x86_64-unknown-uefi`)
- **MinGW-w64** (`x86_64-w64-mingw32-gcc` for building native `ntdll.dll`, `win32u.dll`, and conformance tests)
- **Python 3** (`py -3`) and **QEMU** + bundled OVMF (`$QEMU_BIN` or on `PATH`)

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
1. Pick an unimplemented export from [`COMPAT_SCORECARD.md`](COMPAT_SCORECARD.md) or a `DLL-MISSING:` line in the QEMU serial log.
2. Read the exact struct layout and behavior in `.ref/phnt/`, `.ref/wine-10.0/`, or `.ref/reactos/` first (never guess).
3. Implement it in `kernel/` + `ntdll_pe/ntdll.c` or `win32u_pe/win32u.c` (add `_Static_assert` for any ABI struct).
4. Add/run checks in `tools/build_winetest.py` + run all 3 CI checks + update [`COMPAT_SCORECARD.md`](COMPAT_SCORECARD.md), [`ABI_MAP.md`](ABI_MAP.md), and [`STATE.md`](STATE.md).
5. Open a PR — owner review is requested automatically via `CODEOWNERS`!

## Repository layout

| Path | Role |
|---|---|
| `boot/` | UEFI bootloader (`uefi-bootloader`) |
| `kernel/` | Kernel binary (`ntoskrnl`, higher-half, BugCheck-on-panic) |
| `hal/ mm/ ke/ ps/ ob/ se/` | HAL, memory manager, scheduler/sync, processes, objects, security |
| `nt/ ntdll/` | Syscall dispatcher (SSDT 0–89) and user-mode `Nt*` stubs |
| `ntdll_pe/ win32u_pe/` | Native PE32+ `C:\Windows\System32\ntdll.dll` and `win32u.dll` gateways |
| `io/ fs/ cm/` | I/O manager, FAT32 VFS, registry hives |
| `ldr/` | Streaming PE32/PE32+ loader + legacy synthetic shims |
| `usertest/ user_std_test/` | M1 SSE2 & M2 genuine Rust `std` ring-3 verification binaries |
| `shell_ui/` | Frozen Slint 1.19.1 `#![no_std]` bring-up desktop shell (1920×1080) |
| `drivers/` | PS/2, RAM-disk, VirtIO-Blk/Net, NVMe probe |
| `win32k/` | Window manager, GDI, GOP compositor, software D3D8 rasterizer (`d3d8_sw`) |
| `crates/ subsystems/` | Shared ABI (`bootinfo`, `ntabi`), `gpui_ntos`, graphics/font crates |
| `net/` | TCP/IP stack (Ethernet → TCP, DHCP) + AFD/Winsock layer |
| `tools/` | `fetch_refs.py`, `stage_wine_dlls.py`, `build_winetest.py`, `make_blk.py`, `make_esp.py`, `boot_test.py` |

## Grand Theft Auto III note

Game files are **not** included in this repository (copyrighted assets). To try the
compat bring-up yourself, place your own GTA III (1.0) folder at
`Grand-Theft-Auto-III\` next to the repo root; `tools\make_blk.py` stages it onto the
FAT32 system disk under `Desktop\GTA3`, and the desktop's **GTA III** icon/Start tile
launches it in compat mode.

## Documentation

- [`COMPAT_SCORECARD.md`](COMPAT_SCORECARD.md) — objective `ntdll`/`win32u` export counts, binary matrix, and `WINETEST` results
- [`ROADMAP_WINE_DLLS.md`](ROADMAP_WINE_DLLS.md) — ReactOS-style `ntdll`/`win32u` + Wine 10.0 DLL roadmap
- [`STATE.md`](STATE.md) — milestone status, verification log, active stubs
- [`ROADMAP.md`](ROADMAP.md) — official phase plan (Phases 1–4) + Stage 2 + milestone map (M0–M15 complete)
- [`ROADMAP_USERSPACE_APPS.md`](ROADMAP_USERSPACE_APPS.md) — Stage 2 native user-space app suite plan
- [`ABI_MAP.md`](ABI_MAP.md) — frozen ABI contracts (SSDT 0–89, `#[repr(C)]` layouts)
- [`AGENTS.md`](AGENTS.md) — build commands, IRQL/safety rules, `.ref/` lookup workflow
- [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) — complete upstream licenses and attributions
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — how maintainers work directly on this repo

## License

This project is licensed under the **GNU General Public License v3.0** —
see [LICENSE](LICENSE) for the full text. You may use, study, share, and
modify the software under the terms of the GPLv3; distributed copies and
derivative works must remain under the same license.
