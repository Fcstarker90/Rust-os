#!/usr/bin/env python3
"""Generate pre-rasterized AA glyph atlases for ntfont (offline, PIL/FreeType).

Run from repo root:  py -3 crates\\ntfont\\gen_atlas.py

Source fonts are the OFL-licensed variable fonts vendored in
``crates/ntfont/vendor/`` (Inter for UI text, JetBrains Mono for mono),
so the generated atlases may be redistributed with this repository.
(Previously generated from system Segoe UI / Consolas, whose licenses do
not permit redistribution of derived bitmaps.)

Output per (font, size): crates/ntfont/assets/{reg,semi,mono}{size}.bin
Format (all little-endian):
  header:  ascent u16le, descent u16le            (font.getmetrics())
  then 95 records in ASCII order 32..=126:
    advance i16le   (round(font.getlength(chr(c))))
    w       u8
    h       u8
    xoff    i8    } offset from font.getmask2(ch, anchor="la"), relative
    yoff    i8    } to the anchor at line-top-left
    alpha   w*h bytes, row-major (bytes(mask)); space may have h == 0
Runtime (crates/ntfont/src/lib.rs) parses this with zero alloc / no TTF parsing.
"""

import struct
import sys
from pathlib import Path

from PIL import ImageFont

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"

VENDOR = HERE / "vendor"
# (prefix, variable-font file, named variation or None, sizes)
FONTS = [
    ("reg", VENDOR / "Inter-Variable.ttf", "Regular", [12, 13, 14, 16, 20, 24]),
    ("semi", VENDOR / "Inter-Variable.ttf", "SemiBold", [12, 13, 14, 16, 20]),
    ("mono", VENDOR / "JetBrainsMono-Variable.ttf", None, [13, 16]),
]

FIRST, LAST = 32, 126  # inclusive; 95 glyphs


def check_range(name, value, lo, hi):
    if not (lo <= value <= hi):
        raise ValueError(f"{name}={value} out of range [{lo}, {hi}]")
    return value


def main() -> int:
    ASSETS.mkdir(parents=True, exist_ok=True)
    total_bytes = 0
    print(f"Pillow atlas generation -> {ASSETS}")
    for prefix, path, variation, sizes in FONTS:
        for size in sizes:
            font = ImageFont.truetype(path, size)
            if variation is not None:
                font.set_variation_by_name(variation)
            ascent, descent = font.getmetrics()
            check_range("ascent", ascent, 0, 0xFFFF)
            check_range("descent", descent, 0, 0xFFFF)
            out = bytearray(struct.pack("<HH", ascent, descent))
            for code in range(FIRST, LAST + 1):
                ch = chr(code)
                advance = round(font.getlength(ch))
                mask, (xoff, yoff) = font.getmask2(ch, anchor="la")
                w, h = mask.size
                alpha = bytes(mask)  # row-major L-mode bytes, len == w*h
                if len(alpha) != w * h:
                    raise ValueError(
                        f"{prefix}{size} U+{code:04X}: mask len {len(alpha)} != {w}*{h}"
                    )
                check_range("advance", advance, -0x8000, 0x7FFF)
                check_range("w", w, 0, 0xFF)
                check_range("h", h, 0, 0xFF)
                check_range("xoff", xoff, -0x80, 0x7F)
                check_range("yoff", yoff, -0x80, 0x7F)
                out += struct.pack("<hBBbb", advance, w, h, xoff, yoff)
                out += alpha
            dest = ASSETS / f"{prefix}{size}.bin"
            dest.write_bytes(out)
            total_bytes += len(out)
            print(
                f"{dest.name:12s} {len(out):6d} bytes  "
                f"ascent={ascent} descent={descent} line={ascent + descent}  "
                f"font={Path(path).name} size={size}"
            )
    print(f"summary: {sum(len(s) for _, _, _, s in FONTS)} files, {total_bytes} bytes total")
    return 0


if __name__ == "__main__":
    sys.exit(main())
