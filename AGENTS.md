# AGENTS.md — Agent Operating Rules & Repo Guide

Rust reimplementation of a Windows NT-compatible OS. Original C/C++ sources in
this workspace (`Win11Src-main/`, `Windows-11-main/`, `tiny os/`) and the UI
design reference (`rustyfiles-main/`) are **read-only architectural/ABI/design
references only** — never build, patch, or delete them, and never copy code
line-by-line. Extract semantics, layouts, state machines, IRQL/locking rules,
and visual design tokens, then implement idiomatic safe Rust.

> Provenance caution: `Win11Src-main/README.md` states that tree is a mix of
> resource-extracted files, XP/Server-2003 sources, and leaked NT 10.0 SDK
> parts. Treat it as a reference to cross-check, not ground truth. Record the
> exact reference file path for every ABI type in `ABI_MAP.md`.

## Read First, Every Session

1. `STATE.md` — phase, completed work, active stubs, next task.
2. `ABI_MAP.md` — syscall SSDT indices, `NTSTATUS` codes, `#[repr(C)]` layouts.
   **Check before defining any ABI type** to avoid duplicate/conflicting layouts.
3. This file.

Update all three at the end of every finished module (checklist at bottom).
A module is not complete until the tracking files are updated.

## Autonomous Execution (standing directive)

Do not stop to ask which reference directory or milestone is next. Work the
loop in `ROADMAP.md`: pick the first milestone not `BUILT_UNBOOTED`/`VERIFIED`
(User-space app suite: `ROADMAP_USERSPACE_APPS.md` — Stage 2 plan
for running the real gelenmedya 5-app suite via a `gpui-ntos`
backend.)
→ audit reference → implement → build + host-test + layout-assert → update
`ABI_MAP.md`/`STATE.md`/`ROADMAP.md` (+ this file if commands/layout changed)
→ next milestone.

Reference discovery order (all trees read-only, never modify):

0. **Authoritative clean open-source refs in git-ignored `.ref/` (MANDATORY first lookup, pulled via `py -3 tools/fetch_refs.py`)**:
   - **`.ref/phnt/`** (`winsiderss/phnt`, MIT) — authoritative Windows 10/11 internal NT headers (`ntpebteb.h`, `ntpsapi.h`, `ntmmapi.h`, `ntioapi.h`, `ntregapi.h`, `ntexapi.h`, `ntldr.h`, `ntrtl.h`).
   - **`.ref/wine-10.0/`** (`wine-mirror/wine` tag `wine-10.0`, LGPL-2.1-or-later) — `include/`, `dlls/{ntdll,win32u,kernelbase,kernel32,user32,gdi32,ws2_32}/` + conformance `tests/`.
   - **`.ref/reactos/`** (`reactos/reactos`, GPL-2.0-or-later / LGPL-2.1) — `ntoskrnl/{mm,ob,ps,config,io}/`, `win32ss/{user/ntuser,gdi/ntgdi}/`, `drivers/network/afd/`.
   - **`.ref/ms-terminal/`** (`microsoft/terminal`, MIT) — `src/host/` (`conhost`/ConDrv semantics).
   - **Rule:** *Before implementing or debugging any NT struct, syscall, `ntdll.dll`/`win32u.dll` export, or Wine DLL failure, read the exact definition in `.ref/phnt`, `.ref/wine-10.0`, or `.ref/reactos` first instead of guessing.* Never submit or copy leaked proprietary Windows source code; `Rust-os` is clean-room `GPL-3.0-only`.
1. `Win11Src-main/NT/public` (SDK/DDK headers), `Win11Src-main/NT/mincore`,
   and — found by the Phase-0 scan — `Win11Src-main/NT/minkernel`
   (`boot/`, `ntos/init`, `uart/`) for kernel/boot/serial material.
   `Win11Src-main` is a mixed XP/NT10 tree: where XP-era definitions conflict
   with x86_64 NT 10.0/Win64 ABI, **x86_64 wins** and the discrepancy is
   documented in `ABI_MAP.md`.
2. `tiny os/sources` — note: on disk this is a component-store dump with no
   `.c`/`.h` sources (binaries/manifests only); treat accordingly.
3. `Windows-11-main/` (MS-DOS-era + extracts; limited modern NT value).
4. Auto-fallback: ripgrep/glob all three trees; log the exact file used in
   `ABI_MAP.md`. Tree-wide searches may time out — narrow by subdirectory.

Missing QEMU is **non-blocking**: verify by target builds (documented flags;
`compiler-builtins-mem` for the kernel target only, never the UEFI target),
compile-time layout assertions, and host `cargo test`. Mark such milestones
`BUILT_UNBOOTED` in `STATE.md`/`ROADMAP.md` with the exact QEMU command
recorded for later. Pause only for: a toolchain/environment fix that needs
the user, an ABI conflict unresolvable by standard x86_64 NT 10.0 rules, or a
natural turn checkpoint (leave all trackers fully current for `"continue"`).

## Repo Layout

Reference (read-only, do not modify): `Win11Src-main/`, `Windows-11-main/`,
`tiny os/`, `rustyfiles-main/` (canonical 1:1 UI/UX visual design reference).

Ours (Cargo workspace at root):

| Path | Crate(s) | Role |
|---|---|---|
| `boot/` | `uefi-bootloader` | UEFI app: memory map, RSDP, GOP, `BootInfo` handoff (Phase 1) |
| `crates/bootinfo/` | `bootinfo` | Shared bootloader↔kernel `#[repr(C)] BootInfo` contract |
| `crates/ntabi/` | `ntabi` | `NTSTATUS`, `UNICODE_STRING`, `LARGE_INTEGER`, `KernelResult` |
| `crates/ntgfx/` | `ntgfx` | Pure `#![no_std]` 2D pixel helpers (alpha blend, rounded/blur/shadow primitives) |
| `crates/ntfont/` | `ntfont` | Pre-baked Inter (Regular/SemiBold) + JetBrains Mono AA glyph atlases (`gen_atlas.py` from OFL variable fonts vendored in `crates/ntfont/vendor/`, 13 `.bin` atlases, zero-alloc `BlendSink`) — **never** redistribute Segoe UI/Consolas-derived bitmaps (proprietary fonts) |
| `crates/ntui/` | `ntui` | Pure widget primitives (Button/Toggle/Progress/Tabs/ScrollBar/TextInput) |
| `kernel/` | `ntoskrnl` | Kernel binary (`#![no_std]`, `#![no_main]`, panic → BugCheck, persistent RustyFiles desktop shell) |
| `hal/` | `hal` | GDT/IDT/MSRs/APIC/IOAPIC/ACPI/PCIe/UART, IRQL abstraction |
| `mm/` | `mm` | PFN allocator, VMM/VADs, pools (`ExAllocatePool*` equivalents) |
| `ke/` | `ke` | Scheduler, context switch, DPC/APC, sync primitives |
| `ps/` | `ps` | `EPROCESS`/`ETHREAD`/`KTHREAD`/TEB/PEB equivalents |
| `ob/` | `ob` | Object headers, types, handle tables, `\Device` namespace |
| `nt/` | `nt` | Syscall dispatcher, SSDT, `ProbeForRead/Write` equivalents |
| `ntdll/` | `ntdll` | User-mode `Nt*`/`Zw*` syscall stubs (SSDT 0–8) |
| `io/` | `io` | IRP lifecycle, driver/device objects, I/O stacks |
| `drivers/` | `drivers` | PS/2 kbd/mouse, RAM-disk, VirtIO-Blk, VirtIO-Net, NVMe probe |
| `fs/` | `fs` | VFS/IFS; MBR/GPT + FAT32 read/write |
| `cm/` | `cm` | Registry hives (binary parse + in-memory tree) |
| `ldr/` | `ldr` | PE32/PE32+ loader: sections, reloc, IAT/EAT, TLS, synthetic system DLLs |
| `se/` | `se` | SIDs, tokens, ACLs, access checks |
| `win32k/` | `win32k` | Window manager, GDI, GOP framebuffer compositor, **1:1 RustyFiles Obsidian Glass UI** (`rf_theme`, `rf_gfx`, `rf_icons` + `gen_icons.py`, `rf_wallpaper`, `rf_explorer`, `rf_shell`), and the pure-integer software D3D8 rasterizer (`d3d8_sw`, SSDT 41) that renders GTA III to GOP. **Legacy desktop — do not extend** (replaced by `shell_ui`; retained behind `USE_SLINT_SHELL=false` for regression comparison) |
| `usertest/` | `usertest` | **M1 ring-3 verification binary** (freestanding, SSE2, `targets/x86_64-nt-user.json`): demand-paged 2 MiB buffer + dual-thread SSE checksums + blocking event sync; staged into the kernel by `kernel/build.rs`. |
| `user_std_test/` | `user_std_test` | **M2 real Rust `std` PE32+ verification binary** (`x86_64-pc-windows-gnu` + `crt-static`): 1 MiB demand-paged `Vec` + `HashMap` + `println!` + dual `std::thread` (`Mutex`/`Condvar`/`thread_local!`/SSE) + `Instant` + `std::fs::read_to_string(C:\HELLO.TXT)` + clean `ExitProcess(0)`; staged into the kernel by `kernel/build.rs`. |
| `shell_ui/` | `shell_ui` | **Active desktop shell (Phase 3+)** — **FROZEN (Step 0, 2026-12-22): temporary bring-up shell only; do not extend**: Slint 1.19.1 `#![no_std]` Fluent 2 UI (`ui/main.slint`, `slint-build` + `EmbedForSoftwareRenderer`), `MinimalSoftwareWindow` dirty-region rendering into premultiplied RGBA, genuine OFL Inter (Regular/Medium/SemiBold) + JetBrains Mono TTFs imported in `.slint` (fonts-only `gen_assets.py` via fonttools instancer), Fluent UI System Icons + Fluent-style colored SVGs in `assets/svg/` pre-rasterized by the standalone `tools/icon_raster` (resvg/usvg — **never PIL**) to exact 1:1 PNGs at 48/32/24/16 in `assets/icons/`. Kernel wiring: `kernel/src/main.rs::init_desktop_slint` |
| `crates/gpui_ntos/` | `gpui_ntos` | Pure-Rust CPU GPUI platform + `Scene` rasterizer (`swash` OFL Inter/JetBrains Mono text, SDF/shadow/sprite raster, `hybrid::RendererMode`) over SSDT 56–72 surfaces/sysinfo (`ntos_sys`); `user_gpui_smoke/` proves `M3-PASS` in ring 3 |
| `apps/` | `hypertask_ntos`, `hypersnip_ntos`, `user_busy_worker` | Real upstream HyperTask/HyperSnip (MIT, from `.ref/`, module-included) built against `gpui_ntos` for `x86_64-pc-windows-gnu`; staged to `C:\APPS\` on the test disk (`M4-PASS`) |
| `subsystems/` | `kernelbase`, `kernel32`, `user32`, `gdi32` | Win32 API subsystem crates over `ntdll`/`win32k` |
| `net/` | `net` | Ethernet/ARP/IPv4/ICMP/UDP/TCP/DHCP stack behind AFD/Winsock |
| `targets/` | — | Custom target JSON (`x86_64-nt-os.json`) |
| `tools/` | — | `make_esp.py`, `make_blk.py`, `boot_test.py`, `gdb_trace.py`, `net_peer.py` |

## Toolchain & Build Commands

Rust **Nightly** is pinned in `rust-toolchain.toml` (components: `rust-src`).
All commands run from repo root.

```powershell
# NOTE: On Windows hosts with MinGW64 (no MSVC link.exe), use `+nightly-x86_64-pc-windows-gnu`
# (installed with `rust-src`, `rustfmt`, and `x86_64-unknown-uefi`). Replace with `+nightly` on MSVC hosts.

# Host-testable pure crates (all 595 tests, incl. shell_ui + GTA:SA scoreboard tests)
cargo +nightly-x86_64-pc-windows-gnu test

# Kernel for the custom bare-metal target (add `--release` for smooth QEMU TCG speed)
# (-Zjson-target-spec: current nightly gates .json targets behind it;
#  compiler-builtins-mem: provides memcpy/memset/memcmp that core references)
cargo +nightly-x86_64-pc-windows-gnu build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl

# UEFI bootloader (prebuilt core for this target; do NOT add -Zbuild-std here —
#   rebuilding core with compiler-builtins-mem pulls libm f128 refs that fail to link)
rustup target add x86_64-unknown-uefi   # once per toolchain
cargo +nightly-x86_64-pc-windows-gnu build --target x86_64-unknown-uefi -p uefi-bootloader

# M1 ring-3 test binary (SSE2 user target; build BEFORE the kernel so
# kernel/build.rs stages it for include_bytes!; RUSTFLAGS="" clears
# the root config's kernel link script)
RUSTFLAGS="" cargo +nightly-x86_64-pc-windows-gnu build --release -Z build-std=core -Zjson-target-spec --target targets/x86_64-nt-user.json --manifest-path usertest/Cargo.toml

# M2 real Rust std PE32+ binary (staged by kernel/build.rs)
RUSTFLAGS="-C target-feature=+crt-static" cargo +nightly-x86_64-pc-windows-gnu build --release --target x86_64-pc-windows-gnu --manifest-path user_std_test/Cargo.toml

# Regenerate M2 NASM shim bodies when editing ldr/shim_bodies.asm
py -3 ldr/gen_shim_bodies.py

# Rebuild offline font/icon atlases (only when changing fonts or icons; requires Python Pillow)
py -3 crates\ntfont\gen_atlas.py
py -3 win32k\gen_icons.py
py -3 shell_ui\gen_assets.py   # Slint Inter bitmap-font blob + PNG icons

# Render 4 pixel-exact 1280x800 GopSink visual QA snapshots (List, Grid+Details, Settings+Toast, Desktop Shell)
$env:RF_RENDER_DIR = "target\rf_snapshots"
cargo +nightly-x86_64-pc-windows-gnu test -p win32k rf_visual_snapshots -- --nocapture

# Format / lint (host crates always; do not format reference trees)
cargo +nightly-x86_64-pc-windows-gnu fmt --all
cargo +nightly-x86_64-pc-windows-gnu clippy -p bootinfo -p ntabi
```

### 1080p Display & shell_ui baseline (Phase 0/1 — in progress)
- **Active resolution:** `1920×1080` (16:9, 100% scale); fallback order `1280×800` → `1280×720` → largest usable direct 32-bpp GOP mode. Never hardcode `800×600`/`1024×768` or assume `stride == width`.
- **Pixel format:** kernel draws `0x00RRGGBB` little-endian words → bytes B,G,R,0 on screen (UEFI `Bgr` = `1`). `BootInfo.framebuffer_pixel_format` (offset 112, `BootInfo` size now 120) and `win32k::FramebufferInfo.pixel_format` carry the firmware format; stride = `pitch_bytes` (not necessarily width×4).
- **Framebuffer memory:** single 32-bpp 1080p buffer ≈ **7.9 MiB**; double-buffered ≈ **15.8 MiB**. QEMU RAM bumped to `512M` in `tools/boot_test.py`.
- **`alloc`:** wired in (2026-12-22). Kernel builds with `-Z build-std=core,alloc`; `#[global_allocator]` (`kernel/src/kheap.rs`) over `mm::kheap::KHeap` (boundary-tag coalescing first-fit, host-tested) backed by 12,288 real frames (48 MiB) mapped at `HEAP_VA_BASE = 0xFFFF_A200_0000_0000` (PML4 slot 324, RW+NX) at boot from `FrameAllocator`. Irq-save spinlock guards the heap; `alloc_error_handler` = logged BugCheck. Sizing rationale: 1920×1080 RGBA buffers (~7.9 MiB each) + wallpaper cache + Slint scene headroom, ~9% of 512 MiB RAM. The old 256 KiB static `HEAP_ARENA` pool remains for the tagged `mm::Pool` smoke path only.
- **vello_cpu gate (FAILED → pivot):** vello_cpu 0.5.0 (Apache-2.0 OR MIT) fails to compile on the soft-float, no-SSE `x86_64-nt-os` target: `rustc-LLVM ERROR: Do not know how to split the result of this operator!` (exit 101) on its SIMD (`fearless_simd`) code. **Not adopted.** `shell_ui` will be built on the existing pure-integer `win32k::rf_*` renderer (`rf_gfx` Q8 SDF glass/SDF borders/bilinear blur + `ntfont` AA text) with dirty-rect `DamageSet`/`copy_damage_to_framebuffer` compositing at 1080p; Mica/Acrylic approximated via layered alpha-tinted surfaces + pre-tinted wallpaper.
- **QEMU/OVMF 1080p boot (verified 2026-12-22 on this host, 1920×1080):**
  `py -3 tools\make_esp.py target\esp.img target\x86_64-unknown-uefi\debug\uefi-bootloader.efi target\x86_64-nt-os\debug\ntoskrnl`
  `py -3 tools\boot_test.py --seconds 90` (headless, `-display none`, `-m 512M`, default QEMU VGA — OVMF passes 1920×1080 to the GOP; monitor TCP `127.0.0.1:4445` for `screendump`; `--gui` → `-display sdl`; `--whpx` → `-accel whpx`; `--debug-int` → `-d int,cpu_reset`).
  QEMU 11.1.0 + bundled OVMF (`share\edk2-x86_64-code.fd` → `target/OVMF_CODE.fd`, single read-only pflash); `$QEMU_BIN` or PATH.

Notes:

- No default target in `.cargo/config.toml` — host crates must keep building
  on the host. Kernel/bootloader always take an explicit `--target`.
- `rust-toolchain.toml` auto-installs nightly + `rust-src` on first cargo use.
  On MinGW64 hosts without MSVC `link.exe`, use `nightly-x86_64-pc-windows-gnu`
  (`rustup toolchain install nightly-x86_64-pc-windows-gnu --component rust-src rustfmt --target x86_64-unknown-uefi`).
- **Boot test**: QEMU 11.1.0 + bundled OVMF (`share\edk2-x86_64-code.fd` →
  `target/OVMF_CODE.fd`, single read-only pflash; tools locate QEMU via
  `$QEMU_BIN` or PATH — no machine-specific paths in the repo). Canonical flow:
  `py -3 tools\make_esp.py target\esp.img target\x86_64-unknown-uefi\debug\uefi-bootloader.efi target\x86_64-nt-os\debug\ntoskrnl`,
  then headless `py -3 tools\boot_test.py --seconds 40` (serial TCP →
  `target/boot-serial.log`, `-d int,cpu_reset` → `target/qemu-debug.log`) or
  interactive GUI with `-display sdl`; `tools/gdb_trace.py` for GDB-stub
  triage. Exact QEMU argv frozen in `STATE.md` Verification Log. Never claim
  a boot you did not run.

## RustyFiles 1:1 GUI Design System (Hard UI Rules)

All desktop shell, Explorer, Settings, and app visuals **MUST** use the
RustyFiles 1:1 Obsidian Glass design system (`win32k/src/rf_*.rs` + `ntfont`).
**Never** regress to legacy opaque rectangles, blue bloom wallpaper, harsh blue
selection fills, 5×7 bitmap text, or raw binary 16×16 dot-array icons:

- **Palette & glass (`win32k/src/rf_theme.rs`, `rf_gfx.rs`)**: Neutral obsidian
  dark glass (`window_tint = #0C0C0D`, `content_tint = #080809`, `popup_tint = #101012`,
  `dock_tint = #141416`, zero purple/blue cast), Lavender accent (`#B88CFF`) +
  Ferry orange (`#FF6B1A`). Every window/popup/dock paints via direct
  read-modify-write alpha blending (`fill_glass_surface`, `fill_rounded_rect_blend`,
  `stroke_rounded_rect_specular`, `fill_glass_pill_lens`, `drop_shadow_blend`)
  over the 3-pass Gaussian-blurred `Obsidian Silk` wallpaper — **never** cover
  glass with opaque `fill_rect` panels.
- **Typography (`crates/ntfont`)**: Use Inter Regular (`12/13/14/16/20/24`)
  and Inter SemiBold (`12/13/14/16/20`) from the vendored OFL variable fonts
  (Segoe UI/Consolas are proprietary — never ship their glyph bitmaps)
  via `rf_gfx::draw_text_aa_clipped` / `draw_text_vcenter` / `draw_text_ellipsis`
  and `draw_middot` for `·` separators (never ASCII `-`).
- **Icons (`win32k/gen_icons.py`, `rf_icons.rs`)**: Add new icons to the
  8×-supersampled Python generator (`rf_mono16.bin`, `rf_color20.bin`,
  `rf_apps32.bin`) — never hand-code crude pixel arrays in Rust.
- **Visual verification gate**: After any UI change, run
  `RF_RENDER_DIR=... cargo +nightly-x86_64-pc-windows-gnu test -p win32k rf_visual_snapshots`,
  convert the 4 `1280×800` PPMs to PNG, and **visually inspect them** against
  `rustyfiles-main/` design tokens before finishing. Keep legacy `win32k::{theme,
  wallpaper,explorer,settings}` APIs intact so legacy unit tests stay green.

## Rust Safety & IRQL Rules (Hard Rules)

- `#![no_std]`, `#![no_main]` (bins), `panic = "abort"` for kernel profiles.
  Kernel panics route to a structured BugCheck (`KeBugCheckEx` equivalent):
  registers + stack + stop code to serial and framebuffer. No unwinding.
- `unsafe` only at: MMIO/port I/O, `asm!`, page-table manipulation, context
  switch, FFI/ABI boundaries, allocator internals. **Every** `unsafe` block/
  fn carries a `// SAFETY:` comment proving memory safety, aliasing,
  alignment, and IRQL constraints.
- IRQL levels: `PASSIVE_LEVEL(0) < APC_LEVEL(1) < DISPATCH_LEVEL(2) < DIRQL < HIGH_LEVEL(31)`.
  Never allocate paged pool or take a sleeping lock at ≥ `DISPATCH_LEVEL`.
  Zero hidden allocations in IRQ/DPC paths.
- User pointers: never dereference directly. Go through `nt` probe/copy
  helpers (no TOCTOU — probe once, copy to kernel buffer, operate on the copy).
- ABI types shared with user mode, hardware, or PE images:
  `#[repr(C)]` (or `packed` only where the C layout is truly packed), exact
  sizes/alignment, `extern "win64"`/`extern "system"` at FFI boundaries, and
  compile-time asserts (`size_of`, `align_of`, `offset_of!`). Register each
  type in `ABI_MAP.md` with size/offsets + reference `.h`/`.c` path.
- Idiomatic translation: `goto cleanup` → `Result<T, NtStatus>` + RAII;
  ptr+len → slices at internal boundaries; manual refcount → handle wrappers;
  macros → `const fn`/`bitflags!`/generics.
- Unimplemented dependency → return `STATUS_NOT_IMPLEMENTED`, serial-log the
  call, add a row to `STATE.md` Active Stubs. **Never fake success** for
  security or memory checks.

## Reference Translation Protocol

1. Read `STATE.md` + `ABI_MAP.md`; confirm target subsystem + reference files.
2. Audit reference first: structs, constants, flags, IRQL, lock order, errors.
3. Define crate layout, safe public API, `#[repr(C)]` types, `Result` types.
4. Implement completely — no `// ...`, no `todo!()` in core logic except a
   tracked cross-subsystem stub (logged in `STATE.md`, serial-logged).
5. Verify: exact build command, QEMU command if bootable, tests/assertions.
6. Update tracking files (below) before calling the module done.

## End-of-Module Checklist (Mandatory)

- [ ] `ABI_MAP.md`: append new syscalls (SSDT index/signature/crate),
      `NTSTATUS` codes (value/meaning), `#[repr(C)]` types (Rust def,
      size, align, offsets, C reference file).
- [ ] `STATE.md`: milestone/crate status, verification evidence (commands +
      actual results), active stubs (`STATUS_NOT_IMPLEMENTED` + path + blocker),
      next task.
- [ ] `AGENTS.md`: only if layout, target flags, toolchain, or commands changed.
- [ ] `cargo test` (host crates) and the target build command actually run.
