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
| `gelenmedya/rustyfiles` | MIT | Copyright (c) 2026 Özer Güzel (gelenmedya) | Design reference: HyperGlass / Fluent tokens, dock/Start/Explorer geometry, Quick Look + dual-pane UX. |
| `gelenmedya/hypertask` | MIT | Copyright (c) 2026 denfry | Design reference: snapshot-collector telemetry, heat-tinted busy cells, status-bar pass-time indicator. |
| `gelenmedya/inalterm` | MIT | Copyright (c) 2026 Özer Güzel (gelenmedya) | Design reference: terminal chrome, ConPTY status strip, agent-friendly layout. |
| `gelenmedya/hypersnip` | MIT | Copyright (c) 2026 gelenmedya | Design reference: snip selection overlay + toolbar modes (Region/Window/Screen). |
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

## Rendering crates

- **Slint** — GPL-3.0-only (compatible with this repository's
  license). Used for the `shell_ui` bring-up shell.
- **resvg / usvg / tiny-skia** (via `tools/icon_raster`) —
  Apache-2.0 / MIT, build-time only.
