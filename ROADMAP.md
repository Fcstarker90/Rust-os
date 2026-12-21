# ROADMAP.md — Master Milestone Progress Map

Live status table for the autonomous execution loop (see `AGENTS.md` →
"Autonomous Execution"). Statuses: `NOT_STARTED` | `IN_PROGRESS` |
`BUILT_UNBOOTED` (compiles + host tests pass, QEMU boot not yet run) |
`VERIFIED` (boot-tested under QEMU/OVMF or equivalent hardware evidence).

Verification: full workspace builds with documented flags
(`-Zjson-target-spec`; `compiler-builtins-mem` for the kernel target
only, **not** for the UEFI target), compile-time ABI layout
assertions, host `cargo test`, **and QEMU+OVMF boot** (installed
2026-12-12; canonical command frozen in `STATE.md` Verification Log).
All M1–M12 converted to `VERIFIED` on 2026-12-12 after repeated
clean full boots (caveats tracked as stubs in `STATE.md`).

**🎉 v1.0 COMPLETE (2026-12-13): M0–M15 all `VERIFIED`** + **RustyFiles 1:1
Obsidian Glass GUI Overhaul `VERIFIED` (live QEMU 2026-12-15)** — final milestone
M15 (FAT32 write path on VirtIO-Blk) closed the v1.0 roadmap; **560 host tests
green**, `esp.img` + 800 MiB SPC=8 `blk-test.img` built. No M16: remaining items
live in the Post-v1.0 Backlog (`STATE.md` → Next Planned Task), picked up on
direction. Post-v1.0 desktop shell now implements the 1:1 RustyFiles Obsidian
Glass UI (`win32k::rf_*`, `ntfont` `seguisb.ttf`, 8×-supersampled AA icon
atlases, Q12 Obsidian Silk wallpaper, Explorer List/Grid/Details, Settings +
Toast, Dock/Tray/Start/Spotlight/Control Center) — `VERIFIED` via live QEMU
boots (2026-12-15). As of 2026-12-21, GTA III (`gta3.exe`) is **visible and
playable zero-GDB**: menu → Start New Game → Liberty City loading → intro
cutscene/gameplay rendered by the `win32k::d3d8_sw` software D3D8 rasterizer
(SSDT 41) into the GOP framebuffer at `state=9`, zero `FAILED` /
`regions.alloc fail` (remaining polish: culling/Z-perspective fill-rate,
texture-eviction artifacts — see `STATE.md`).

| ID | Milestone | Target Crates | Status | Exit Criteria |
|---|---|---|---|---|
| M0 | Bootstrap | root, `bootinfo`, `ntabi` | VERIFIED | Host tests pass; kernel + bootloader build for their targets (2026-12-12) |
| M1 | UEFI Boot → Higher-Half Kernel → Serial Hello | `boot/`, `kernel/`, `crates/bootinfo` | VERIFIED | UEFI loader parses memory map + ACPI RSDP + GOP FB into `#[repr(C)] BootInfo`, maps higher-half kernel, jumps to kernel entry, initializes COM1 UART, prints boot banner |
| M2 | HAL, CPU Tables, Interrupts, IRQL & Timers | `hal/` | VERIFIED | GDT/TSS/IDT, exception handlers + `KeBugCheckEx` panic dump, IRQL state machine, ACPI RSDP/MADT/FADT/MCFG parser, Local APIC + IOAPIC + timer, PCIe enumeration |
| M3 | Physical & Virtual Memory Manager + Kernel Heap | `mm/` | VERIFIED | Frame allocator from UEFI map, 4-level page-table mapper (W^X), page fault handler, VAD tree, `NonPagedPool` & `PagedPool` allocators with NT pool tags and IRQL checks |
| M4 | Kernel Core, Sync Primitives, Processes & Scheduler | `ke/`, `ps/` | VERIFIED | IRQL-safe Spinlocks, Events, Mutexes, Wait Blocks, DPC/APC queues, 32-level preemptive priority scheduler, asm context switch (GPRs + FPU/SSE + CR3), kernel threads |
| M5 | Object Manager & Security Basics | `ob/`, `se/` | VERIFIED | Unified object header + refcounting, object types, namespace (`\Device`, `\DosDevices`, `\BaseNamedObjects`), handle tables, basic SID/Token/DACL access checks |
| M6 | Syscall Dispatcher & Native API (`ntdll`) | `nt/`, `ntdll/` | VERIFIED | `STAR`/`LSTAR`/`SFMASK` MSR setup, safe user-pointer probing/copying, SSDT dispatcher, Ring 3 `sysretq`, minimal `ntdll` (`NtWriteFile`, `NtAllocateVirtualMemory`, `NtClose`, `NtTerminateProcess`) |
| M7 | PE32+ Loader & First User-Mode Console `.exe` | `ldr/` | VERIFIED | PE32+ parser/mapper with W^X, relocations, IAT/EAT resolution, user stack/PEB/TEB setup, statically linked Win64 console `.exe` harness |
| M8 | I/O Manager, Storage Driver & Filesystem | `io/`, `drivers/`, `fs/` | VERIFIED | IRP lifecycle, VirtIO-Blk + AHCI/NVMe block driver, GPT/MBR parser, FAT32 read/write, read-only NTFS groundwork (VirtIO-Blk transport + block IRP driver + FAT32 mount/read boot-verified 2026-12-13, S11 closed) |
| M9 | Configuration Manager / Registry Engine | `cm/` | VERIFIED | Binary hive parser (`SYSTEM`, `SOFTWARE`), in-memory key/value tree, `NtOpenKey`/`NtQueryValueKey`/`NtSetValueKey` |
| M10 | Core Win32 Console Subsystem | `subsystems/kernelbase`, `subsystems/kernel32` | VERIFIED | `kernelbase`/`kernel32` over `ntdll` syscalls; dynamically linked Win32 console `.exe` runs |
| M11 | Input, Display & Win32 GUI Compositor | `win32k/`, `subsystems/user32`, `subsystems/gdi32` | VERIFIED | PS/2 keyboard/mouse + GOP/VirtIO-GPU framebuffer, window manager, message queues, basic GDI 2D + font rendering |
| M12 | Networking Stack | `net/` | VERIFIED | VirtIO-Net / e1000 NIC driver, TCP/IP (`smoltcp` or native) behind NT AFD/Winsock interfaces (transport + DHCP boot-verified 2026-12-13 over socket-peer harness; this build's slirp never answers — pcap-proven) |
| M13 | Desktop Shell / Interactive Polish (post-roadmap) | `win32k/`, `crates/ntfont/`, `subsystems/user32`, `drivers/` (PS/2 mouse) | VERIFIED (v1.0 + RustyFiles 1:1 GUI, live QEMU 2026-12-15) | Interactive windowed shell on GOP FB: multi-window compositor (z-order), mouse+keyboard input; M13.1–M13.5 + persistent graphical desktop boot-verified 2026-12-13..15. On 2026-12-15, GUI rebuilt 1:1 to RustyFiles Obsidian Glass (`win32k::rf_*`, 56 mono + 10 file + 10 app (incl. GTA III) 8×-AA icons, true `seguisb.ttf` atlases, Q12 Obsidian Silk wallpaper, Explorer List/Grid/Details, Settings + Toast, Dock/Tray/Start/Spotlight/Control Center) — 541 tests green + 4×1280×800 GopSink PNGs verified PASS + live QEMU boots audited 2026-12-15 (`boot_test` clean, `rf_live_check` PASS, `rf_stability_check` PASS zero slow-compose; PE32 loader + WoW64 compat spike + 32-bit thunk DLL + synthetic USER32 (64-bit + 32-bit thunk, SSDT 18–29 window services, GUI test exe `WIN32-GUI-OK`) + synthetic stub DLLs (mss32/advapi32/ole32/winmm/ddraw/dinput8/d3d8, COM1-logging honest stubs) + GTA III desktop/Start launcher (real FAT32 check + diagnostic dialog) + compositor painter's-exclusion perf pass + GTA III scoreboard **172/172** same day; GTA III staged at Desktop\GTA3 on C: (256 MiB SPC8 priority subset, display-path cwd) + compat launch machinery (DllMain sequence, syscall budget + fault-abort hook) + real compat threads (SSDT 30-38 cooperative; cdvd worker runs) + D3D8/DInput8 COM shims + window-open perf root-cause (`keys_dirty` stuck-flag fix, text clip cull, drag fast-glass) same day; GTA III visible+playable via software D3D8 rasterizer (`d3d8_sw`, SSDT 41) 2026-12-21; Task Manager app (Processes/Performance, End Task, Start/search/taskbar access) added 2026-12-21; Event Viewer (serial log ring, subsystem filters) + Device Manager (live PCIe ECAM inventory, enable/disable) added 2026-12-21 |
| M14 | Multi-Process Scheduling & Teardown (post-roadmap) | `ke/`, `ps/`, `kernel/`, `nt/` | VERIFIED | Wait queues, ring-3⇄ring-3 rotation (two threads, one CR3), clean teardown (VM regions, handles, logged frames) — boot-verified 2026-12-13 |
| M15 | FAT32 Write Path on VirtIO-Blk (final milestone) | `fs/`, `drivers/`, `io/` | VERIFIED | Create/write/flush/remount-readback on FAT32-over-blk via BlockIrpDriver transport, bounds/error handling — boot-verified 2026-12-13. **v1.0 Complete** |

## Reference Map (auto-discovery order)

Full rules in `AGENTS.md`. Summary of what the 2026-12-12 scan actually found:

| Priority | Tree | Reality on disk |
|---|---|---|
| 1 | `Win11Src-main/NT/public` | `sdk/inc` = Win32 SDK headers (incl. `winnt.h`); `ddk/inc` = only `wdf/`; no local `ntstatus.h` there |
| 1 | `Win11Src-main/NT/mincore` | `kernelbase`, `apiset`, `textinput` (user-mode side) |
| 1 (found by scan) | `Win11Src-main/NT/minkernel` | `boot/` (startrom, kdserial), `ntos/init`, `uart/` — use for M1/M2 boot + serial audit |
| 2 | `tiny os/sources` | Component-store dump (DLLs/manifests); **zero `.c`/`.h` files** — binaries only, not source cross-check |
| 3 | `Windows-11-main/` | MS-DOS v1.25/v2.0 sources + `v4.0` extracts; limited modern NT relevance |
| 4 | Auto-fallback | ripgrep/glob across all three trees; exact path logged in `ABI_MAP.md` |
| UI | `rustyfiles-main/` | Canonical 1:1 UI/UX design reference (`crates/rf-app/src/{theme.rs,liquid.rs,dock/look.rs}`, `docs/design/*.md`) — read-only reference for obsidian glass tokens, geometry, and layout |

## Session Resume

`"continue"` resumes at the first milestone not `BUILT_UNBOOTED`/`VERIFIED`.
`STATE.md` holds stub ledger + verification evidence; `ABI_MAP.md` holds all
frozen ABI contracts. Keep all three in sync at every milestone boundary.
