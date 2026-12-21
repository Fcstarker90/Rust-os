# Project Handoff Prompt — Custom Rust NT-Compatible OS (`osama os rusty`)

> Copy-paste everything below this line directly into your next AI agent session so it inherits the exact architecture, toolchain, 1:1 RustyFiles Obsidian Glass design system, and hard anti-regression rules.

---

```markdown
You are taking over development of a custom **Windows NT-compatible Operating System written in safe `#![no_std]` Rust** (this repository) whose long-term goal is running real Windows 11 applications and games with native Rust speed and a **1:1 RustyFiles Obsidian Glass modern desktop GUI**.

## 1. Read First (Mandatory Before Any Edit)
1. `STATE.md` — full milestone status (v1.0 M0–M15 VERIFIED + 2026-12-15 RustyFiles 1:1 GUI overhaul `BUILT_UNBOOTED`), crate status, verification log, active stubs (`S1–S16`).
2. `AGENTS.md` — hard Rust safety/IRQL rules, toolchain commands, **RustyFiles 1:1 GUI Design System rules**, and end-of-module checklist.
3. `ABI_MAP.md` — frozen SSDT indices (0–8), `NTSTATUS` codes, `#[repr(C)]` kernel/UEFI/Win64 layouts, and the RustyFiles binary font/icon atlas contracts.
4. `ROADMAP.md` — milestone map & read-only reference directory guide.

Read-only reference trees at workspace root (NEVER modify, build, format, or copy code line-by-line):
- `Win11Src-main/`, `Windows-11-main/`, `tiny os/` — NT architectural/ABI references
- `rustyfiles-main/` — **canonical 1:1 UI/UX design reference** (`crates/rf-app/src/{theme.rs,liquid.rs,dock/look.rs}`, `docs/design/*.md`)

---

## 2. Current Project State (as of 2026-12-21)
- **OS Kernel v1.0 (M0–M15): `VERIFIED`** by repeated QEMU+OVMF boots (UEFI GOP + RSDP → higher-half x86_64 kernel → HAL/GDT/IDT/APIC/ACPI → MM PFN/W^X/VAD/pools → KE 32-level preemptive scheduler + context switch → OB/SE handles/DACL → NT SSDT 0–8 + `ntdll` → PE32+ loader + ring-3 dynamic `.exe` with synthetic `ntdll`/`kernel32` → IO IRPs + VirtIO-Blk + FAT32 read/write/flush → CM registry hive → `win32k` GOP compositor + PS/2 kbd/mouse → VirtIO-Net + TCP/IP/DHCP/ARP → persistent graphical desktop).
- **RustyFiles 1:1 Obsidian Glass GUI Overhaul (2026-12-15): `VERIFIED`** (live QEMU boots 2026-12-15; subsequent passes released 2026-12-15..21).
- **GTA III (2026-12-21): playable zero-GDB** — menu → Liberty City → intro cutscene/gameplay at `state=9` via `win32k::d3d8_sw` (SSDT 41). Smoothness polish landed 2026-12-21 (commit `f1330d8`): backface culling, frame-bound texture-eviction protection, vertex lighting; remaining: perspective-correct Z. Utility apps done: **Task Manager**, **Event Viewer**, **Device Manager** (all 2026-12-21).
  - **579 host unit tests passing** (0 failed).
  - Bare-metal `ntoskrnl` (`targets/x86_64-nt-os.json`) and `uefi-bootloader` (`x86_64-unknown-uefi`) build cleanly; `esp.img` + `blk-test.img` (800 MiB SPC=8, GTA III staged) pack cleanly.
  - QEMU 11.1.0 is installed and used for live boots (canonical `tools/boot_test.py`; GTA III runs with `-display sdl`, `GTA3GO.TXT` on the FAT32 image).

---

## 3. The New RustyFiles 1:1 Design System (Architecture Map)
All modern GUI code lives in `crates/ntfont` + `win32k/src/rf_*.rs` and is wired into `kernel/src/main.rs`:

1. **True Windows 11 Typography (`crates/ntfont`)**
   - `crates/ntfont/gen_atlas.py` + `crates/ntfont/src/lib.rs` (13 pre-baked `.bin` AA glyph atlases, 118 KB total, zero runtime allocation):
     - Inter Regular (vendored OFL `Inter-Variable.ttf`): `12, 13, 14, 16, 20, 24` px
     - **Inter SemiBold** (same variable font): `12, 13, 14, 16, 20` px
     - JetBrains Mono (vendored OFL `JetBrainsMono-Variable.ttf`): `13, 16` px
   - Note: `aa_size_fallback_uses_nearest_atlas_without_panic` asserts `FontFace(Regular, 1)` clamps to `12`; keep `12` as the smallest Regular size.

2. **8×-Supersampled Anti-Aliased Icon Atlases (`win32k/gen_icons.py`, `win32k/src/rf_icons.rs`)**
   - Offline Python/Pillow generator renders vector paths at 8× (`128→16`, `160→20`, `256→32`) with Lanczos downsampling into embedded `include_bytes!` `.bin` files (`67,200 B` total, zero runtime allocation):
     - `win32k/assets/rf_mono16.bin`: **56** thin-stroke Lucide 16×16 alpha masks (`MonoIcon`, incl. `TagAngled`, `Mic`, hollow `Settings` gear, hollow `PlusCircle`, split-cursor `Rename`, open-jaw `Wrench`, 70/30 `PanelRight`)
     - `win32k/assets/rf_color20.bin`: **10** full-color 20×20 RGBA file/folder icons (`FileIcon`: warm gold Folder, PSD Image, media Video, white+red PDF page, Sheet, Code, etc.)
     - `win32k/assets/rf_apps32.bin`: **9** full-color 32×32 RGBA squircle app icons (`AppIcon`: Terminal, Monitor, Explorer, Notepad, Calculator, Settings, Search, Ferry, Start 4-pane emblem)
   - Need a new icon? Add it to `win32k/gen_icons.py`, run `py -3 win32k\gen_icons.py`, and add the enum variant in `win32k/src/rf_icons.rs`.

3. **True Read-Modify-Write 2D Obsidian Glass Compositor (`win32k/src/rf_theme.rs`, `win32k/src/rf_gfx.rs`)**
   - **Neutral obsidian glass tokens** (`RfPalette::obsidian`): `window_tint = #0C0C0D`, `content_tint = #080809`, `popup_tint = #101012`, `dock_tint = #141416` (pure neutral dark charcoal — zero plum/blue cast!), Lavender accent `#B88CFF`, Ferry orange `#FF6B1A`, 7 Tag colors (`Red..Gray`).
   - **Direct `PixelSink::get_pixel` / `put_pixel` alpha primitives**:
     - `fill_rounded_rect_blend` (Q8 SDF anti-aliased rounded fills with fast interior spans)
     - `stroke_rounded_rect_blend` & `stroke_rounded_rect_specular` (1px Q8 SDF catch-light glass rims)
     - `sample_blur_bilinear` + `fill_glass_surface` (bilinear-sampled 3-pass Gaussian blurred wallpaper + dark obsidian tint + specular rim)
     - `fill_glass_pill_lens` (brushed top-down white glass sheen pill for active sidebar item)
     - `drop_shadow_blend` (4-layer feathered pure-black elevation shadow skipping interior)
     - `draw_mono_icon`, `draw_mono_icon_scaled`, `draw_file_icon`, `draw_app_icon`
     - `draw_text_aa_clipped`, `draw_text_vcenter`, `draw_text_ellipsis`, `draw_middot` (`·` crisp 2×2 dot separator)

4. **Photorealistic Obsidian Silk Wallpaper (`win32k/src/rf_wallpaper.rs`)**
   - `obsidian_ribbon_pixel`: Q12 (`0..=4096`) linearly interpolated sine math (`sin_q12`) rendering 2 sculptural sweeping dark monochrome satin ribbons with velvety cylindrical shading and anti-aliased silver specular crests — zero stair-stepping, zero stipple noise.
   - `blur_wallpaper_3pass`: zero-alloc 3-pass separable box blur (`320×200`) for frosted glass backdrops.
   - `gallery_thumb_pixel`: 12 aspect-ratio-correct procedural artworks for the Wallpapers gallery (`Screen-img100.jpg`..`Obsidian-silk.jpg`).

5. **1:1 File Explorer (`win32k/src/rf_explorer.rs`)**
   - Shared layout geometry (`sidebar_toggle_rect`, `tab_rect`, `nav_btn_rect`, `omnibar_rect`, `sidebar_row_rect`, `cmd_btn_rect`, `list_row_rect`, `grid_card_rect`, `details_hash_btn_rect`, `hit_test_explorer`) guarantees 0px drift between rendering and mouse clicks.
   - 40px tabbar (sidebar toggle + active tab pill + circular `+` + thin min/max/close); 46px nav row (`← → ↑ ↻` + full-pill Omnibar `Home > C: > Folder >` + cmd/search + right sliders); transparent 196px sidebar (`Home → Pinned → Drives w/ full-width accent bars → single-column angled Tags → Recycle Bin → Settings` aligned on the exact same Y hairline as the 34px status bar); content-only 42px Lucide command bar (`+ New v`, icon tools, `... v`, Filter, `Sort v`, `View v`, `Details`); 4-column List View (`Name ^`, `Date modified`, `Type`, `Size` with `"File folder"` + `"Calculate size"`); 4×3 Thumbnail Grid View (airy tall selected card); letterboxed Details Pane (`Type`, `Size` with exact byte count, `Dimensions`, `Bit depth`, `Modified`, `Created`, `Location`, `Calculate hash`).

6. **1:1 Settings, Toast, Dock, Tray, Start Menu, Spotlight, Control Center (`win32k/src/rf_shell.rs`)**
   - `draw_rf_window_chrome`: unified obsidian glass frame for all apps.
   - `draw_rf_settings` + `draw_liquid_switch` + `draw_rf_toast`: seamless cubic-falloff warm upper-right ambient glow (zero rectangular edge), breadcrumb pill, `Experimental` badge, translucent rounded setting cards with dynamic zero-truncation subtitles, `"On"` + vivid orange toggle w/ dark charcoal circular knob, middot-separated device cards, elevated bottom-right Toast (borderless dark `Decline` + orange `Accept`), bottom transfer status bar with orange progress bar + bright white `%`.
   - `draw_rf_dock`: flush centered floating glass Dock (`DOCK_H=46`, Start 4-pane emblem in slot 0, Search, Explorer, Terminal, Monitor, Notepad, Calc, Settings, white focused bar / subtle running dot) + compact System Tray Pill (`TRAY_H=44`, bright icons + `HH:MM` / `15.12.2026`).
   - `draw_rf_start_menu`: floating obsidian panel, clean floating Pinned icons (zero highlight boxes at rest!), 2-col Recommended w/ relative timestamps, elevated full-pill bottom Search.
   - `draw_rf_quick_search`: centered Spotlight overlay with index status line, `Apps` (borderless glass highlight + 3px left accent bar + `Enter`), `Web` section, shortcut hints footer.
   - `draw_rf_control_center`: Wi-Fi/BT/Ethernet circular-badge tiles w/ bright `v` chevrons, Media Player card w/ album art + timestamps + progress bar, labeled Volume & Brightness sliders w/ circular white knobs + Mic/Sliders/`2` badges, full-width 7-button bottom quick strip.

7. **Kernel Wiring (`kernel/src/main.rs`)**
   - Uses `rf_wallpaper` + 3-pass blur cache, 12-item `load_wallpapers_gallery`, and routes all desktop rendering, clicks, hovers, and keyboard inputs to `rf_explorer` & `rf_shell` (`rf_exp_ui`, `rf_cc`, `quick_search_open`, `toast_visible`).
   - Legacy `win32k::{theme,wallpaper,explorer,settings}` modules remain untouched so all existing unit tests stay green — **do NOT use them for new UI rendering**.

---

## 4. STRICT ANTI-REGRESSION RULES (DO NOT REPEAT PREVIOUS AI MISTAKES!)

The user explicitly replaced the previous UI because an earlier AI kept recreating an ugly, crude design despite having `rustyfiles-main/`. **NEVER violate any of these rules:**

1. **NEVER paint opaque flat `fill_rect` backgrounds inside windows, sidebars, or popups.** That was the #1 bug that destroyed frosted glass. Always alpha-blend over `fill_glass_surface` using `rf_gfx::*` (`blend_rect`, `fill_rounded_rect_blend`, `fill_glass_pill_lens`).
2. **NEVER revert to the bright blue bloom wallpaper, harsh `#2F6FDE` blue sidebar pills, or blue/purple tinted window chrome.** Keep neutral obsidian dark glass (`#0C0C0D`..`#141416`) + monochrome Obsidian Silk ribbons + subtle white glass pill lens + Lavender `#B88CFF` / Ferry Orange `#FF6B1A` accents only where RustyFiles uses them.
3. **NEVER draw 5×7 bitmap text, stroke-font UI labels, or raw 16×16 binary dot-array icons.** Every UI glyph MUST use `ntfont` Inter (`Regular`/`Semibold`) and every UI icon MUST come from the 8×-supersampled `win32k/gen_icons.py` atlases (`rf_icons.rs`).
4. **NEVER ship Segoe UI/Consolas-derived glyph bitmaps** (proprietary Microsoft fonts - takedown risk). Atlases come only from the vendored OFL Inter/JetBrains Mono variable fonts.
5. **NEVER use hyphens (`-`) as UI metadata separators** — use `rf_gfx::draw_middot` (`·`).
6. **NEVER clip radial glows to a tight rectangle** (creates a visible rectangular edge) and **NEVER pass a sibling control's rect as the clip rect to `draw_text_vcenter`** (silently clips labels drawn outside that rect, like `"On"` beside a switch).
7. **NEVER double-add `mv.x` when computing column X offsets** in tables, and **NEVER draw two highlight boxes at once** in menus/toolbars at rest.
8. **NEVER declare any UI change "done" without rendering and VISUALLY INSPECTING the 4 `1280×800` `GopSink` PNG snapshots!** Always verify pixel-by-pixel against `rustyfiles-main/` design quality.
9. **NEVER break `#![no_std]` or zero-alloc guarantees** inside `win32k`, `ntfont`, or `kernel`, and keep `// SAFETY:` comments on every `unsafe` block.

---

## 5. Exact Toolchain, Build, Visual QA & Boot Commands (Windows PowerShell 5.1)

This Windows host uses **MinGW64 `gcc.exe`** (no MSVC `link.exe`), so ALWAYS use `+nightly-x86_64-pc-windows-gnu` (already installed with `rust-src`, `rustfmt`, and `x86_64-unknown-uefi`):

```powershell
# 1. Run all 579 host unit tests
cargo +nightly-x86_64-pc-windows-gnu test

# 2. Render 4 pixel-exact 1280x800 GopSink visual QA snapshots & convert to PNG
$env:RF_RENDER_DIR = "target\rf_snapshots"
cargo +nightly-x86_64-pc-windows-gnu test -p win32k rf_visual_snapshots -- --nocapture
py -3 -c "from pathlib import Path; from PIL import Image; d=Path('target/rf_snapshots'); [Image.open(p).save(d/(p.stem+'.png')) for p in sorted(d.glob('scene*.ppm'))]"

# 3. Build bare-metal kernel (add --release for smooth interactive QEMU TCG speed) + UEFI bootloader
cargo +nightly-x86_64-pc-windows-gnu build -Z build-std=core -Z build-std-features=compiler-builtins-mem -Zjson-target-spec --target targets/x86_64-nt-os.json -p ntoskrnl
cargo +nightly-x86_64-pc-windows-gnu build --target x86_64-unknown-uefi -p uefi-bootloader

# 4. Pack bootable ESP + FAT32 VirtIO-Blk disk images
py -3 tools\make_esp.py target\esp.img target\x86_64-unknown-uefi\debug\uefi-bootloader.efi target\x86_64-nt-os\debug\ntoskrnl
py -3 tools\make_blk.py target\blk-test.img

# 5. Format workspace
cargo +nightly-x86_64-pc-windows-gnu fmt --all

# 6. Boot live in QEMU (once installed via `winget install SoftwareFreedomConservancy.QEMU`)
# Interactive GUI window:
qemu-system-x86_64 -machine q35 -m 256M -drive if=pflash,format=raw,readonly=on,file=target/OVMF_CODE.fd -drive format=raw,file=target/esp.img,if=ide,index=0 -drive format=raw,file=target/blk-test.img,if=none,id=blk0 -device virtio-blk-pci,drive=blk0 -serial stdio -display sdl
# Automated headless boot + DHCP/ARP verification:
py -3 tools\boot_test.py --seconds 40
```

*(Note: Never pass `-Z build-std` to `uefi-bootloader` — it pulls `f128` libm refs that fail to link. Always pass `-Z build-std=core -Z build-std-features=compiler-builtins-mem -Zjson-target-spec` to `ntoskrnl`.)*

---

## 6. Suggested Next Priorities
1. **Keep `STATE.md`/`ROADMAP.md` current**: QEMU 11.1.0 is installed and the GUI overhaul is `VERIFIED` (live boots 2026-12-15..21). Phase 2 is under way: GTA III playable (`state=9`); the next target is **GTA: San Andreas** (Direct3D9 + expanded audio/threading/streaming). Keep boot verification green after each change.
2. **Polish remaining in-kernel app interiors onto `win32k::rf_*`**: Bring Terminal, System Monitor, Notepad, and Calculator interiors up to the exact same obsidian glass + Inter/JetBrains Mono + `rf_gfx` standard (zero legacy `ntui`/`5×7` visuals).
3. **Advance Windows 11 App / Game Compatibility Roadmap** (from `STATE.md` Backlog): real Win32 PE/DLL loader & API coverage (`kernel32`/`user32`/`gdi32`/NT syscalls), per-process VM/demand paging (`S6`), FAT32 LFN + cluster freeing (`S11b`), VirtIO-GPU hardware-accelerated display path, and full N-process scheduling (`S7`).
```
