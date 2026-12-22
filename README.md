<p align="center">
  <img src="assets/icon-192.png" width="120" alt="Rust-OS logo">
</p>

<h1 align="center">Rust-OS</h1>

<p align="center">
  <b>A Windows NT-compatible operating system written in Rust</b><br>
  UEFI bootloader → higher-half kernel → Obsidian Glass desktop → WoW64 Win32 compatibility
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-nightly-0C0C0D?logo=rust&logoColor=FF6B1A" alt="Rust nightly">
  <img src="https://img.shields.io/badge/platform-x86_64%20UEFI-B88CFF" alt="x86_64 UEFI">
  <img src="https://img.shields.io/badge/boot-QEMU%2FOVMF%20verified-2ea043" alt="Boot verified under QEMU/OVMF">
  <img src="https://img.shields.io/badge/host%20tests-595%20passing-2ea043" alt="Host tests passing">
  <img src="https://img.shields.io/badge/status-v1.0%20complete%20·%20GTA%20III%20playable-2ea043" alt="Status">
</p>

Rust-OS is a from-scratch, `#![no_std]` Rust reimplementation of a Windows NT-compatible
operating system for x86_64. It boots from UEFI firmware into a higher-half kernel with
real hardware drivers, a preemptive scheduler, FAT32 storage, a TCP/IP stack, and a
persistent graphical desktop — and includes a compatibility layer that already executes
real 32-bit Windows binaries in WoW64 compatibility mode.

## Highlights

- **Full boot chain** — custom UEFI bootloader (memory map, RSDP, GOP framebuffer) hands
  off a `BootInfo` contract to the kernel; boots headless or interactively under QEMU/OVMF.
- **NT-style kernel** — HAL (GDT/IDT, LAPIC/IOAPIC, ACPI, PCIe, UART), memory manager
  (frame allocator, VMM/VADs, tagged pools), scheduler with DPC/APC and preemption,
  object manager + security (SIDs/tokens/DACLs), SSDT syscall dispatcher (0–40+) with
  TOCTOU-safe probe/copy, I/O manager, registry (CM) hives, and a PE32/PE32+ loader
  (sections, relocations, imports/exports, TLS, DllMain sequencing).
- **Devices & storage** — VirtIO-Blk (modern transport) and VirtIO-Net with a full
  Ethernet/ARP/IPv4/ICMP/UDP/TCP/DHCP stack, PS/2 keyboard/mouse, RAM-disk, and
  FAT32 read/write over sector-level I/O.
- **RustyFiles Obsidian Glass desktop** — a 1:1 implementation of the RustyFiles design
  system: dark glass windows with alpha-blended composited shadows, blurred wallpaper,
  Inter (true SemiBold, OFL) anti-aliased text, 8×-supersampled icon atlases, Explorer
  (List/Grid/Details), Settings, Terminal, Start menu, Dock, live widgets, and a
  **Task Manager** (Processes with working End Task; Performance with live CPU graph,
  physical memory usage, and uptime — from Start, search, or taskbar right-click),
  **Event Viewer** (filterable kernel event log), and **Device Manager** (live PCI
  device/driver inventory with enable/disable).
- **Win32/WoW64 compatibility** — compatibility-mode execution via an `int 0x2E` gate,
  synthetic 32/64-bit `ntdll`/`kernel32`/`user32` thunk DLLs, window services
  (SSDT 18–29), file/memory/time services, and real cooperative compat-mode threads.
  Real 32-bit PE test executables run end-to-end over FAT32, including a GUI test that
  pumps window messages. **Grand Theft Auto III scoreboard: 172/172 imports resolve.**
  GTA III is playable zero-GDB in QEMU: it boots through DllMain/CRT init, cdvd
  streaming, and Direct3D 8 initialization into its frontend menu, Liberty City
  loading screen, and intro cutscene/gameplay — rendered by an in-kernel
  pure-integer software D3D8 rasterizer (`win32k::d3d8_sw`, SSDT 41) presenting
  to the GOP framebuffer.

## Progress

**v1.0 complete** — milestones M0–M15 (UEFI boot → kernel → HAL/MM/KE/PS/OB/SE →
syscalls → PE loader → IO/FAT32/VirtIO-Blk → registry → Win32 subsystems →
GUI compositor → networking → multi-process scheduling → FAT32 write path)
are all ✅ verified by live QEMU+OVMF boots. Post-v1.0 work continues below;
`STATE.md` holds the full verification log and `ROADMAP.md` the master map.

| Workstream | Status | Highlights |
|---|---|---|
| M0–M15 core OS | ✅ Complete | Higher-half kernel, GDT/IDT/APIC/ACPI, PFN/VMM/pools, scheduler + preemption, object manager + security, SSDT/syscall entry, PE32/PE32+ loader, FAT32 read/write on RAM-disk **and** VirtIO-Blk, registry (CM), Networking (DHCP/ARP/TCP/UDP over VirtIO-Net) |
| Desktop shell & GUI | ✅ Complete | Persistent graphical desktop: 1:1 RustyFiles Obsidian Glass UI (Explorer List/Grid/Details, Settings, Start/Dock/Spotlight/Control Center), Inter AA text, 8×-supersampled icon atlases, live input (PS/2 keyboard + mouse) |
| Win32/WoW64 compat | ✅ Complete | 32-bit compat-mode execution (`int 0x2E` gate), synthetic 32/64-bit thunk DLLs, window services (SSDT 18–29), real cooperative compat threads, FAT32 file services |
| Essential utilities (Phase 1) | ✅ Complete (utilities) | **Task Manager** (Processes + Performance, End Task, live CPU graph/uptime), **Event Viewer** (serial-log ring with subsystem filters), **Device Manager** (live PCI ECAM inventory, enable/disable) — all three in Start / Quick Search / taskbar right-click |
| GTA III (Phase 2.1) | ✅ Playable | Zero-GDB boot → menu → Liberty City loading → intro cutscene/gameplay (`state=9`); software D3D8 rasterizer (SSDT 41) presents to GOP; 172/172 imports resolve |
| GTA III polish | ✅ Mostly done | Backface culling, frame-bound texture-eviction protection, vertex lighting (ambient + directional), bring-up trace logs retired (2026-12-21); perspective-correct Z (fill-rate) remains |
| Phases 2–4 (compat → emulation → Android) | 📋 Planned | GTA: San Andreas → GTA IV → GTA V → popular desktop apps; one-click emulation hub (NES/PS1/PS2/ANYPS5); native APK support — see Roadmap below |
| Backlog | 📋 Planned | Generalized multi-process scheduling, FAT32 LFN + cluster freeing, layered IRPs, demand paging, hive write-back, TCP windowing/SACK, app-interior UI polish |

**Current focus:** Phase 2 — GTA: San Andreas compatibility (Direct3D9 + expanded
audio/threading/streaming), with perspective-correct Z as the remaining GTA III
rendering polish item — keeping the full host test suite and live QEMU boots green.
**How to follow along:** watch the repo, open an issue, or fork and send a
pull request — owner review is requested automatically via `CODEOWNERS`,
and CI (host tests + kernel/bootloader builds) runs on every change.

## Roadmap

Rust-OS follows four official phases (details and per-item status in
[`ROADMAP.md`](ROADMAP.md)):

### Phase 1 — Ultra-Light Core OS & Essential Utilities

Keep the OS the lightest and fastest possible — minimal RAM/CPU overhead and a
zero-lag compositor — while rounding out built-in daily-driver utilities.

- ✅ **Task Manager** — Processes (End Task) + Performance (live CPU graph, memory, uptime)
- ✅ **Event Viewer** — kernel serial-log ring with subsystem filtering
- ✅ **Device Manager** — live PCI device/driver inventory with enable/disable
- 📋 **Settings** — completion/polish pass
- 📋 **Disk Cleanup / Disk Properties**
- 📋 **Terminal / Explorer polish**
- 🚧 Lightness & zero-lag compositor — a standing requirement applied in every phase

### Phase 2 — Progressive Windows Compatibility (Game-Driven)

1. ✅ **Grand Theft Auto III** — playing zero-GDB (`state=9`) via the `win32k::d3d8_sw`
   software D3D8 rasterizer (Direct3D8, SSDT 41)
2. 📋 **GTA: San Andreas** — Direct3D9, expanded audio/threading/streaming
3. 📋 **GTA IV** — multi-core scheduling, advanced Win32 sync, Direct3D9Ex / shaders
4. 📋 **GTA V** — x86_64 PE32+, Direct3D11, full virtual memory & modern NT parity
5. 📋 **Popular Windows desktop apps** — browsers, editors, productivity tools

### Phase 3 — One-Click Built-In Emulation & Recompilation Hub

Zero-setup cores built directly into the OS, starting with **NES**, **PS1**, and
**PS2**, plus **ANYPS5 / binary recompilation** layers — games from other platforms
launch with one click, with no external downloads and no setup.

### Phase 4 — Native Android App Support

A lightweight compatibility/execution layer to run **Android apps (APKs)**
directly inside the desktop, with minimal RAM/CPU usage.

## Repository layout

| Path | Role |
|---|---|
| `boot/` | UEFI bootloader (`uefi-bootloader`) |
| `kernel/` | Kernel binary (`ntoskrnl`, higher-half, BugCheck-on-panic) |
| `hal/ mm/ ke/ ps/ ob/ se/` | HAL, memory manager, scheduler/sync, processes, objects, security |
| `nt/ ntdll/` | Syscall dispatcher (SSDT) and user-mode `Nt*` stubs |
| `io/ fs/ cm/` | I/O manager, FAT32 VFS, registry hives |
| `ldr/` | PE loader + synthetic system DLL images (32/64-bit) |
| `drivers/` | PS/2, RAM-disk, VirtIO-Blk/Net, NVMe probe |
| `win32k/` | Window manager, GDI, GOP compositor, RustyFiles `rf_*` UI, Task Manager (`taskmgr`), Event Viewer (`eventviewer`), Device Manager (`devmgr`), software D3D8 rasterizer (`d3d8_sw`) |
| `crates/` | Shared ABI (`bootinfo`, `ntabi`), graphics/font/widget crates |
| `subsystems/` | `kernelbase`, `kernel32`, `user32`, `gdi32` Win32 crates |
| `net/` | TCP/IP stack (Ethernet → TCP, DHCP) + AFD/Winsock layer |
| `tools/` | Disk-image builders and QEMU boot/GDB harnesses |

Design/ABI references used during development (Windows SDK/DDK headers and the
RustyFiles UI reference) are **not** included in this repository.

## Building

Requires **Rust Nightly** (pinned in `rust-toolchain.toml`, with `rust-src`) on Windows.
On MinGW64 hosts without MSVC `link.exe`, use the
`nightly-x86_64-pc-windows-gnu` toolchain; on MSVC hosts use plain `nightly`.

```powershell
# Host tests (pure crates)
cargo +nightly-x86_64-pc-windows-gnu test

# Kernel (custom bare-metal target; compiler-builtins-mem is kernel-only)
cargo +nightly build -Z build-std=core -Z build-std-features=compiler-builtins-mem `
  -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl

# UEFI bootloader (prebuilt core — do NOT add -Zbuild-std here)
cargo +nightly build --target x86_64-unknown-uefi -p uefi-bootloader

# Boot images + headless boot test (QEMU 11 + bundled OVMF)
py -3 tools\make_blk.py target\blk-test.img
py -3 tools\make_esp.py target\esp.img `
  target\x86_64-unknown-uefi\debug\uefi-bootloader.efi `
  target\x86_64-nt-os\debug\ntoskrnl
py -3 tools\boot_test.py --seconds 90
```

## Grand Theft Auto III note

Game files are **not** included in this repository (copyrighted assets). To try the
compat bring-up yourself, place your own GTA III (1.0) folder at
`Grand-Theft-Auto-III\` next to the repo root; `tools\make_blk.py` stages it onto the
FAT32 system disk under `Desktop\GTA3`, and the desktop's **GTA III** icon/Start tile
launches it in compat mode.

## Documentation

- [`STATE.md`](STATE.md) — milestone status, verification log, active stubs
- [`ROADMAP.md`](ROADMAP.md) — official phase plan (Phases 1–4) + milestone map (M0–M15 complete)
- [`ABI_MAP.md`](ABI_MAP.md) — frozen ABI contracts (SSDT indices, `#[repr(C)]` layouts)
- [`AGENTS.md`](AGENTS.md) — build commands, IRQL/safety rules, contribution protocol
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — how both maintainers work directly on this repo (clone, commit, push, PRs)

## License

This project is licensed under the **GNU General Public License v3.0** —
see [LICENSE](LICENSE) for the full text. You may use, study, share, and
modify the software under the terms of the GPLv3; distributed copies and
derivative works must remain under the same license.
