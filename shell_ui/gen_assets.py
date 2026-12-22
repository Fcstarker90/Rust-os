#!/usr/bin/env python3
r"""Generate shell_ui embedded font assets (offline, fontTools).

Run from repo root:  py -3 shell_ui/gen_assets.py

Outputs:
  shell_ui/assets/fonts/Inter-Regular.ttf / Inter-Medium.ttf /
  Inter-SemiBold.ttf
      Static instances (wght 400 / 500 / 600) of the OFL variable
      font vendored in crates/ntfont/vendor/Inter-Variable.ttf,
      created with fontTools' instancer. Imported by ui/main.slint
      and embedded by slint-build (EmbedForSoftwareRenderer:
      standard pre-rasterized alpha bitmaps, no SDF).
  shell_ui/assets/fonts/JetBrainsMono-Regular.ttf
      Static wght 400 instance of the OFL JetBrains Mono variable
      font (terminal).

Icons are NOT generated here: they are vector SVGs in
shell_ui/assets/svg/{colored,fluent}/ (colored app icons are
hand-authored Fluent-style; monochrome icons are genuine Microsoft
Fluent UI System Icons, MIT) rasterized to exact 1:1 PNG sizes by
tools/icon_raster (resvg) into shell_ui/assets/icons/.

Requires: fonttools (pip install fonttools).
History: a custom PIL-rasterized BitmapFont blob was used first; it
shipped corrupted glyphs (blob-relative alpha offsets indexed from
file start in the Rust parser) and was replaced by these genuine
TTFs embedded by slint-build (2026-12-22, user-reported text noise).
PIL-drawn icon shapes were replaced by the SVG/resvg pipeline
(2026-12-22 Fluent 2 visual overhaul).
"""

from pathlib import Path

HERE = Path(__file__).resolve().parent
FONTS = HERE / "assets" / "fonts"
VENDOR_FONT = HERE.parent / "crates" / "ntfont" / "vendor" / "Inter-Variable.ttf"
MONO_VENDOR_FONT = HERE.parent / "crates" / "ntfont" / "vendor" / "JetBrainsMono-Variable.ttf"


def gen_fonts() -> None:
    """Instantiate static Inter + JetBrains Mono weights from vendored fonts."""
    try:
        # Optional dependency: guarded below; Pyright env may lack fonttools.
        from fontTools.ttLib import TTFont  # pyright: ignore[reportMissingImports]
        from fontTools.varLib.instancer import instantiateVariableFont  # pyright: ignore[reportMissingImports]
    except ImportError:
        print("fonttools missing: keeping committed TTFs in assets/fonts/")
        return
    FONTS.mkdir(parents=True, exist_ok=True)
    jobs = [
        (VENDOR_FONT, 400, "Inter-Regular.ttf"),
        (VENDOR_FONT, 500, "Inter-Medium.ttf"),
        (VENDOR_FONT, 600, "Inter-SemiBold.ttf"),
        (MONO_VENDOR_FONT, 400, "JetBrainsMono-Regular.ttf"),
    ]
    for src, weight, name in jobs:
        font = TTFont(str(src))
        instantiateVariableFont(font, {"wght": weight}, inplace=True)
        dest = FONTS / name
        font.save(str(dest))
        print(f"font -> {dest} ({dest.stat().st_size} bytes)")


def main() -> int:
    gen_fonts()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
