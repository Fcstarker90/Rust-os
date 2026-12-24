# Third-Party Notices

`Rust-os` is licensed **GPL-3.0-only** (`[workspace.package] license`).
All upstream material referenced in this file was inspected for
license compatibility before any reuse or adaptation. MIT,
Apache-2.0, BSD, and OFL licenses are all compatible with GPLv3
distribution. Incompatible files are never copied.

## Reference repositories (read-only, gitignored)

The following public repositories were shallow-cloned into `.ref/`
(gitignored — no upstream source is committed to `Rust-os`) purely
as design/ABI references. Nothing from them is vendored or built
by `Rust-os` yet; Phase C/D (see `STATE.md`) may adapt small,
license-clean snippets with attribution recorded here.

| Repository | License | Copyright | Use in Rust-os |
|---|---|---|---|
| `winsiderss/phnt` | MIT | System Informer contributors | **`.ref/phnt`** (3.7 MiB, `tools/fetch_refs.py`): Authoritative Windows 10/11 internal NT headers (`ntpebteb.h`, `ntpsapi.h`, `ntmmapi.h`, `ntioapi.h`, `ntregapi.h`, `ntexapi.h`, `ntldr.h`, `ntrtl.h`). |
| `wine-mirror/wine` (`wine-10.0`) | LGPL-2.1-or-later | Wine Project | **`.ref/wine-10.0`** (55.8 MiB, sparse): `include/`, `dlls/{ntdll,win32u,kernelbase,kernel32,user32,gdi32,ws2_32}/` + conformance `tests/`. |
| `reactos/reactos` | GPL-2.0-or-later / LGPL-2.1 | ReactOS Foundation | **`.ref/reactos`** (14.6 MiB, sparse): `ntoskrnl/{mm,ob,ps,config,io}/`, `win32ss/{user/ntuser,gdi/ntgdi}/`, `drivers/network/afd/`. |
| `microsoft/terminal` | MIT | Microsoft Corporation | **`.ref/ms-terminal`** (5.8 MiB, sparse): `src/host/` (`conhost` / ConDrv semantics reference). |
| `gelenmedya/rustyfiles` | MIT | Copyright (c) 2026 Özer Güzel (gelenmedya) | Design reference: HyperGlass / Fluent tokens, dock/Start/Explorer geometry, Quick Look + dual-pane UX. |
| `gelenmedya/hypertask` | MIT | Copyright (c) 2026 denfry | **Built (M4 + M5-Part 1)**: `apps/taskmon` compiles the full upstream `hypertask` crate against the `rf-gpui` rev `554c317` bridge (`crates/rf_bridge/`) with generic **Task Monitor** branding and stages to `C:\SYSTEM\TASKMON.EXE`; `apps/hypertask` (M4) compiles `src/format.rs` + `src/procs/heat.rs` directly via `gpui_ntos`. |
| `gelenmedya/inalterm` | MIT | Copyright (c) 2026 Özer Güzel (gelenmedya) | Design reference: terminal chrome, ConPTY status strip, agent-friendly layout. |
| `gelenmedya/hypersnip` | MIT | Copyright (c) 2026 gelenmedya | **Built (M4)**: `apps/hypersnip` compiles real upstream capture/encode modules against `gpui_ntos` + `NtGdiCaptureScreen`, writing real PNGs to `C:\SNIP_M4.PNG`. Design reference: snip selection overlay + toolbar modes (Region/Window/Screen). |
| `gelenmedya/hyperdownload` | MIT | Copyright (c) 2026 Özer Güzel (gelenmedya) | Design reference: download queue tabs, range-based segmented engine model. |
| `gelenmedya/gpui-pre-windows` | Apache-2.0 | Copyright 2022–2025 Zed Industries, Inc. (upstream `gpui-pre-windows` 0.3.11), fork by rustyfiles | Architecture reference only: GPU/CPU hot-swap renderer (`hybrid` module), platform window/input traits. |

License texts: each repository's root `LICENSE` (or
`LICENSE-APACHE` for `gpui-pre-windows`) was read before
extraction. The full MIT license text and Apache License 2.0 are
available at the respective repository URLs above.

## Fonts (shell_ui)

- **Inter** — OFL-1.1, copyright The Inter UI project contributors.
  Vendored variable font in `crates/ntfont/vendor/`, instanced
  (Regular/Medium/SemiBold) into `shell_ui/assets/fonts/`.
- **JetBrains Mono** — OFL-1.1, copyright JetBrains s.r.o.
  Vendored variable font in `crates/ntfont/vendor/`, instanced
  into `shell_ui/assets/fonts/`.

## Icons (shell_ui)

- **Fluent UI System Icons** — MIT, Microsoft. SVG sources in
  `shell_ui/assets/svg/fluent/`, rasterized to exact 1:1 PNGs by
  `tools/icon_raster` (resvg/usvg).
- Hand-authored Fluent-style colored SVGs in
  `shell_ui/assets/svg/colored/` (Rust-os originals, GPL-3.0-only
  with the repository).

## Built user-space apps (M3/M4)

- **gpui_ntos** (`crates/gpui_ntos`, Rust-os original, Apache-2.0) — pure-Rust
  CPU GPUI platform/`Scene` rasterizer matching the `gpui-pre-windows`
  `hybrid::RendererMode` surface; no upstream GPUI code is vendored.
- **swash** 0.2.11 (MIT OR Apache-2.0) — pure-Rust TrueType shaping/rasterization
  for `gpui_ntos` text (no DirectWrite).
- **image** 0.25 (MIT OR Apache-2.0) — PNG/JPEG/WebP encode for `hypersnip_ntos`.

## Rendering crates

- **Slint** — GPL-3.0-only (compatible with this repository's
  license). Used for the `shell_ui` bring-up shell.
- **resvg / usvg / tiny-skia** (via `tools/icon_raster`) —
  Apache-2.0 / MIT, build-time only.

## Wine PE32+ DLLs (Stage 3A/3B, gitignored)

- **Wine 10.0** (`wine-10.0-amd64.tar.xz`, Kron4ek/Wine-Builds,
  `https://github.com/Kron4ek/Wine-Builds/releases/tag/10.0`) —
  **LGPL-2.1-or-later** (compatible with `GPL-3.0-only`).
  Only user-mode `lib/wine/x86_64-windows/*.dll` PE32+ binaries are
  staged into git-ignored `.ref/wine_dlls/system32/` by
  `tools/stage_wine_dlls.py` and copied into `C:\Windows\System32\`
  on `blk-test.img` by `tools/make_blk.py`. No `wineserver` or
  `ntdll.so` is used; `Rust-os` provides its own native GPL-3.0
  `ntdll.dll` (`ntdll_pe/`).
