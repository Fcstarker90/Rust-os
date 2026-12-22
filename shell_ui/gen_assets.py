#!/usr/bin/env python3
r"""Generate shell_ui embedded assets (offline, PIL + fontTools).

Run from repo root:  py -3 shell_ui\gen_assets.py

Outputs:
  shell_ui/assets/fonts/Inter-Regular.ttf / Inter-SemiBold.ttf
      Static instances (wght 400 / 600) of the OFL variable font
      vendored in crates/ntfont/vendor/Inter-Variable.ttf, created
      with fontTools' instancer. Imported by ui/main.slint and
      embedded by slint-build (EmbedForSoftwareRenderer: standard
      pre-rasterized alpha bitmaps, no SDF).
  shell_ui/assets/icons/*.png
      64x64 RGBA icons for @image-url.

Requires: Pillow, fonttools (pip install fonttools).
History: a custom PIL-rasterized BitmapFont blob was used first; it
shipped corrupted glyphs (blob-relative alpha offsets indexed from
file start in the Rust parser) and was replaced by these genuine
TTFs embedded by slint-build (2026-12-22, user-reported text noise).
"""

from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"
ICONS = ASSETS / "icons"
FONTS = ASSETS / "fonts"
VENDOR_FONT = HERE.parent / "crates" / "ntfont" / "vendor" / "Inter-Variable.ttf"


MONO_VENDOR_FONT = HERE.parent / "crates" / "ntfont" / "vendor" / "JetBrainsMono-Variable.ttf"


def gen_fonts() -> None:
    """Instantiate static Inter + JetBrains Mono weights from vendored fonts."""
    try:
        from fontTools.ttLib import TTFont
        from fontTools.varLib.instancer import instantiateVariableFont
    except ImportError:
        print("fonttools missing: keeping committed TTFs in assets/fonts/")
        return
    FONTS.mkdir(parents=True, exist_ok=True)
    jobs = [
        (VENDOR_FONT, 400, "Inter-Regular.ttf"),
        (VENDOR_FONT, 600, "Inter-SemiBold.ttf"),
        (MONO_VENDOR_FONT, 400, "JetBrainsMono-Regular.ttf"),
    ]
    for src, weight, name in jobs:
        font = TTFont(str(src))
        instantiateVariableFont(font, {"wght": weight}, inplace=True)
        dest = FONTS / name
        font.save(str(dest))
        print(f"font -> {dest} ({dest.stat().st_size} bytes)")


SS = 4  # supersample factor for icon drawing


def canvas():
    return Image.new("RGBA", (64 * SS, 64 * SS), (0, 0, 0, 0))


def finish(img: Image.Image, name: str) -> None:
    img = img.resize((64, 64), Image.LANCZOS)
    ICONS.mkdir(parents=True, exist_ok=True)
    img.save(ICONS / f"{name}.png")
    print(f"icon -> {name}.png")


def rr(d, box, r, **kw):
    d.rounded_rectangle([v * SS for v in box], radius=r * SS, **kw)


def gen_icons() -> None:
    # folder: amber folder silhouette
    img = canvas(); d = ImageDraw.Draw(img)
    rr(d, (6, 18, 58, 50), 4, fill=(255, 184, 77, 255))
    rr(d, (6, 14, 26, 24), 3, fill=(255, 199, 106, 255))
    rr(d, (6, 22, 58, 50), 4, fill=(255, 170, 60, 255))
    finish(img, "folder")

    # file: white page,folded corner, lines
    img = canvas(); d = ImageDraw.Draw(img)
    d.rounded_rectangle([16*SS, 6*SS, 48*SS, 58*SS], radius=3*SS, fill=(232, 236, 242, 255))
    d.polygon([(48*SS, 6*SS), (48*SS, 20*SS), (34*SS, 6*SS)], fill=(180, 188, 202, 255))
    for i, y in enumerate((34, 42, 50)):
        d.rectangle([23*SS, y*SS, (41 if i < 2 else 36)*SS, (y+3)*SS], fill=(120, 130, 148, 255))
    finish(img, "file")

    # terminal: dark rounded square + prompt chevron + cursor bar
    img = canvas(); d = ImageDraw.Draw(img)
    rr(d, (7, 10, 57, 54), 5, fill=(24, 26, 31, 255), outline=(150, 158, 172, 255), width=1*SS)
    d.line([(16*SS, 24*SS), (27*SS, 32*SS), (16*SS, 40*SS)], fill=(125, 211, 252, 255), width=3*SS)
    d.line([(32*SS, 25*SS), (48*SS, 25*SS)], fill=(186, 230, 255, 255), width=3*SS)
    d.line([(32*SS, 39*SS), (42*SS, 39*SS)], fill=(125, 211, 252, 255), width=3*SS)
    finish(img, "terminal")

    # monitor: screen + stand
    img = canvas(); d = ImageDraw.Draw(img)
    rr(d, (8, 12, 56, 44), 3, fill=(38, 44, 54, 255), outline=(148, 163, 184, 255), width=1*SS)
    d.rectangle([14*SS, 18*SS, 50*SS, 38*SS], fill=(56, 189, 248, 255))
    d.rectangle([29*SS, 44*SS, 35*SS, 50*SS], fill=(148, 163, 184, 255))
    d.rectangle([20*SS, 50*SS, 44*SS, 53*SS], fill=(148, 163, 184, 255))
    finish(img, "monitor")

    # notepad: lined page with pencil header band
    img = canvas(); d = ImageDraw.Draw(img)
    rr(d, (16, 6, 48, 58), 3, fill=(250, 250, 247, 255))
    d.rectangle([16*SS, 6*SS, 48*SS, 16*SS], fill=(184, 140, 255, 255))
    for y in (26, 34, 42, 50):
        d.rectangle([22*SS, y*SS, 42*SS, (y+2)*SS], fill=(148, 150, 158, 255))
    finish(img, "notepad")

    # settings gear: disc + 8 teeth + hub hole
    img = canvas(); d = ImageDraw.Draw(img)
    import math
    cx = cy = 32 * SS
    for k in range(8):
        a = k * math.pi / 4
        x1 = cx + 17*SS*math.cos(a) - 4*SS*math.sin(a); y1 = cy + 17*SS*math.sin(a) - 4*SS*math.cos(a)
        x2 = cx + 17*SS*math.cos(a) + 4*SS*math.sin(a); y2 = cy + 17*SS*math.sin(a) + 4*SS*math.cos(a)
        x3 = cx + 25*SS*math.cos(a) + 4*SS*math.sin(a); y3 = cy + 25*SS*math.sin(a) + 4*SS*math.cos(a)
        x4 = cx + 25*SS*math.cos(a) - 4*SS*math.sin(a); y4 = cy + 25*SS*math.sin(a) - 4*SS*math.cos(a)
        d.polygon([(x1, y1), (x2, y2), (x3, y3), (x4, y4)], fill=(203, 213, 225, 255))
    d.ellipse([(cx-18*SS, cy-18*SS), (cx+18*SS, cy+18*SS)], fill=(203, 213, 225, 255))
    d.ellipse([(cx-8*SS, cy-8*SS), (cx+8*SS, cy+8*SS)], fill=(0, 0, 0, 0))
    finish(img, "settings")

    # power: ring arc + stem
    img = canvas(); d = ImageDraw.Draw(img)
    d.arc([14*SS, 14*SS, 50*SS, 50*SS], start=300, end=240+360, fill=(248, 250, 252, 255), width=5*SS)
    d.line([(32*SS, 10*SS), (32*SS, 30*SS)], fill=(248, 250, 252, 255), width=5*SS)
    finish(img, "power")

    # search: magnifier
    img = canvas(); d = ImageDraw.Draw(img)
    d.ellipse([14*SS, 14*SS, 42*SS, 42*SS], outline=(230, 236, 245, 255), width=5*SS)
    d.line([(38*SS, 38*SS), (52*SS, 52*SS)], fill=(230, 236, 245, 255), width=6*SS)
    finish(img, "search")

    # start: four rounded squares (generic launcher mark, lavender)
    img = canvas(); d = ImageDraw.Draw(img)
    for (x, y, c) in [(12, 12, (184, 140, 255, 255)), (36, 12, (255, 107, 26, 255)),
                      (12, 36, (255, 107, 26, 255)), (36, 36, (184, 140, 255, 255))]:
        rr(d, (x, y, x+16, y+16), 3, fill=c)
    finish(img, "start")

    # wifi: arcs + dot
    img = canvas(); d = ImageDraw.Draw(img)
    for r in (34, 24, 14):
        d.arc([(32-r)*SS, (44-r*2)*SS, (32+r)*SS, (44)*SS], start=200, end=340,
              fill=(230, 236, 245, 255), width=4*SS)
    d.ellipse([28*SS, 42*SS, 36*SS, 50*SS], fill=(230, 236, 245, 255))
    finish(img, "wifi")

    # cpu: square + pins
    img = canvas(); d = ImageDraw.Draw(img)
    rr(d, (20, 20, 44, 44), 3, fill=(56, 189, 248, 255))
    rr(d, (27, 27, 37, 37), 2, fill=(12, 14, 18, 255))
    for p in (24, 32, 40):
        d.rectangle([p*SS, 12*SS, (p+3)*SS, 20*SS], fill=(148, 163, 184, 255))
        d.rectangle([p*SS, 44*SS, (p+3)*SS, 52*SS], fill=(148, 163, 184, 255))
        d.rectangle([12*SS, p*SS, 20*SS, (p+3)*SS], fill=(148, 163, 184, 255))
        d.rectangle([44*SS, p*SS, 52*SS, (p+3)*SS], fill=(148, 163, 184, 255))
    finish(img, "cpu")




def main() -> int:
    gen_fonts()
    gen_icons()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
