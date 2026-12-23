# ROADMAP_USERSPACE_APPS.md — Running the Real gelenmedya Suite on Rust-os

Stage 2 blueprint (Phase D). All audits are from the local `.ref/`
shallow clones (gitignored, read-only). Licenses: 5× MIT,
`gpui-pre-windows` Apache-2.0 — all GPLv3-compatible (see
`THIRD_PARTY_NOTICES.md`).

## 1. gpui-pre-windows: the GPU/CPU hot-swap renderer

Upstream: Zed `gpui` Windows platform layer, forked by gelenmedya
(`gpui-pre-windows` 0.3.11, Apache-2.0). The 5 GUI apps do not depend
on it directly: `rustyfiles`, `hypertask`, `hypersnip`, `inalterm`
depend on `gelenmedya/rf-gpui` (a gpui fork pinned by rev in each
app's `Cargo.toml`); `hyperdownload` is **headless** (ureq + rustls,
`hd-engine`/`hd-torrent` crates, no GUI toolkit).

### Hot-swap core (`src/hybrid.rs`)
- `RendererBackend::{Gpu, Cpu}` — hardware D3D11 device vs. WARP
  software rasterizer. `RendererMode::{Auto, Gpu, Cpu}` parsed from
  `RUSTYFILES_RENDERER` (default `auto`).
- Background load monitor (PDH GPU 3D utilization + `GetSystemTimes`
  CPU + renderer frame times) feeding a hysteresis `Policy` that
  decides switches; a hand-off slot passes a pre-warmed
  `DirectXDevices` to the vsync thread, which performs the actual
  window-level swap. Counters: `switch_count()`, `LoadSnapshot`.
- `RUSTYFILES_FAST_START=1`: open on WARP, let the GPU device take
  over when it exists.

### Rendering stack (`src/directx_devices.rs`, `directx_renderer.rs`)
- `DirectXDevices::new(...)`: tries a hardware adapter
  (`D3D_DRIVER_TYPE_HARDWARE`), falls back to WARP
  (`D3D_DRIVER_TYPE_WARP` via DXGI WARP adapter or
  `D3D11CreateDevice(None, D3D_DRIVER_TYPE_WARP, ..)`).
- Text: **DirectWrite** (`IDWriteFactory`, `direct_write.rs`);
  glyph atlas via `directx_atlas.rs`. Software path is therefore
  *not* a tiny-skia rasterizer: it is a full D3D11 pipeline on a
  software driver, plus DirectWrite shaping/hinting.

### Platform layer (`src/platform.rs`, `gpui_windows.rs`, `window.rs`)
- `WindowsPlatform: Platform` (`impl Platform for WindowsPlatform`
  at `platform.rs:607`): window creation (HWND), Win32 message
  pump, input (keyboard/mouse/touch), display enumeration, timers,
  clipboard, notifications. `window.rs` owns per-window state and
  the vsync-thread render loop; `dispatcher.rs` routes events.

## 2. Path 1 (fastest native bring-up): `gpui-ntos` platform backend

Goal: run all 5 real apps in user space *before* any iGPU/D3D11
driver exists, by implementing a thin Rust-os backend behind the
same `Platform` trait, reusing the CPU (WARP-equivalent) render
path only as a *fallback target* — in practice the first backend
renders via our existing software rasterizer:

1. **Window surface**: `gpui-ntos` creates a window by mapping a
   shared-memory framebuffer surface from the kernel compositor
   (new syscall family `NtCreateSurface` / `NtPresentSurface`, see
   §3). GPUI's `Window` paints into the surface; the kernel blits
   it into the GOP framebuffer at the window rect (replacing the
   Slint backbuffer path for user windows).
2. **CPU renderer**: implement the renderer trait over a
   pure-integer software rasterizer (extend `win32k::rf_gfx` /
   `d3d8_sw` primitives or a tiny-skia-class crate, no SSE — the
   `x86_64-nt-os` target is soft-float). Text via a DirectWrite
   substitute: FreeType + Inter/JetBrains Mono TTFs (already
   vendored in `crates/ntfont/vendor/`).
3. **Input**: PS/2 keyboard/mouse edges (already decoded in
   `drivers::ps2` + `ButtonEdgeQueue`) → `Platform` key/pointer
   events via the event dispatcher; timers via the KE tick.
4. **GPU slot**: once an iGPU driver exists, plug a D3D11-style
   device into the `DirectXDevices` hand-off slot; the
   `hybrid.rs` Policy then auto-switches per `RendererMode` with
   no app changes.

This is the same shape as the existing Slint bring-up shell
(`shell_ui` + `composite_dirty`), generalized: one platform
backend, five apps.

## 3. Path 2: unmodified Windows `.exe` compatibility

Running stock Windows releases untouched additionally requires:
`user32` windowing + GDI/DirectWrite shims, D3D11 + WARP
(`d3d11.dll`, `dxgi.dll`, software driver), COM/RPC, and the full
ntdll/kernel32 surface. This is a multi-year compatibility layer
and is **not** the Phase C/D target; Path 1 is.

## 4. 6-repo OS dependency gap table

| Need | Repos | Rust-os status |
|---|---|---|
| Demand paging (S6) | all | ✅ **Done (M1, 2026-12-22)** — lazy `MEM_COMMIT` + silent `#PF` demand pager |
| Preemptive threads + sync (S7) | all | ✅ **Done (M1/M2, 2026-12-23)** — `NtCreateThreadEx`/`NtTerminateThread`/`NtWaitForSingleObject` + `NtWaitOnAddress`/`NtWakeByAddress*` futex |
| FPU/SSE/AVX ctx (`FXSAVE`/`XSAVE`) + SSE user target | gpui, inalterm | ✅ **Done (M1/M2)** — CR0/CR4 `OSFXSR`/`OSXMMEXCPT`, `FXSAVE`/`FXRSTOR`, `x86_64-nt-user.json` + `x86_64-pc-windows-gnu` |
| Async I/O, pipes, ConPTY (S9) | inalterm | **Gap** — ConPTY is inalterm's core |
| LFN, metadata, watchers, archives (S11) | rustyfiles | FAT32 8.3 only; LFN pending |
| Real PE loader + `ProcessParameters` + std (S13) | all | ✅ **Done (M2, 2026-12-23, `M2-PASS`)** — 7 synthetic PE32+ shim DLLs, real Win64 `PEB`/`TEB`/`RTL_USER_PROCESS_PARAMETERS`/TLS, real Rust `std` PE32+ binary verified in QEMU |
| TCP windowing, TLS/HTTP, AFD (S15) | hyperdownload, inalterm | VirtIO-Net + DHCP + UDP only |
| `NtQuerySystemInformation(SystemProcessInformation)` + `#[repr(C)]` structs | hypertask | ✅ **Done (M3, 2026-12-23)** — SSDT 61 classes 0/2/5, real tick/page accounting, `STATUS_INFO_LENGTH_MISMATCH` negotiation (see `ABI_MAP.md` §3.18) |
| Shared-memory compositor surface + capture syscall | gpui, hypersnip | ✅ **Done (M3/M4, 2026-12-23)** — SSDT 65–72 `NtGdi*` surfaces/input/capture; real HyperTask + HyperSnip run concurrently (`M4-PASS`) |

## 5. Recommended bring-up order

1. ✅ **Done (`M1-PASS` 2026-12-22, `M2-PASS` 2026-12-23)** — Minimal `std` + SSE
   user-space PE32+ binary (`user_std_test.exe`) verified end-to-end in QEMU:
   1 MiB demand-paged `Vec`, `HashMap` + `ProcessPrng`, `println!`, dual
   `std::thread` + `Mutex`/`Condvar` + `thread_local!` + SSE + `.join()`,
   monotonic `Instant`, `std::fs::read_to_string(C:\HELLO.TXT)`, clean
   `ExitProcess(0)` + leak-free teardown.
2. ✅ **Done (M3, 2026-12-23, `M3-PASS`)** — `gpui-ntos` pure-Rust CPU backend
   (`crates/gpui_ntos`: `swash` Inter/JetBrains Mono text, SDF/shadow/sprite
   `Scene` rasterizer, `hybrid::RendererMode`) + shared-memory surfaces,
   input, timers, `NtQuerySystemInformation`; proven by `user_gpui_smoke.exe`.
3. ✅ **Done (M4, 2026-12-23, `M4-PASS`)** — real HyperSnip + HyperTask compiled
   from `.ref/` against `gpui_ntos`, run concurrently in ring 3; HyperSnip
   captured the live HyperTask window to `C:\SNIP_M4.PNG`.
4. **rustyfiles** — Explorer + Dock + Start replace the kernel
   Slint bring-up shell.
5. **inalterm** — once ConPTY/pipes land.
6. **HyperDownload** — once S15 TCP/HTTP/sockets mature
   (headless engine first; UI shell later).

## 6. ABI additions queued for Phase D

- ✅ `SYSTEM_PROCESS_INFORMATION` + SSDT 61 `NtQuerySystemInformation` —
  implemented (M3), registered in `ABI_MAP.md` §3.18.
- ✅ Surface syscalls (SSDT 65–72 `NtGdi*`) + screen capture (SSDT 71) —
  implemented (M3), registered in `ABI_MAP.md`.
- ConPTY pipe pair + `NtReadFile`/`NtWriteFile` on pipe handles.

M1 (`M1-PASS`), M2 (`M2-PASS`), M3 (`M3-PASS`), and M4 (`M4-PASS`) are
complete and boot-verified; M5 (real `rustyfiles` replacing the frozen Slint
shell) is next (see `STATE.md`).
