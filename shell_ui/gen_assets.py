#!/usr/bin/env python3
"""Generate shell_ui embedded assets (offline, PIL/FreeType).

Run from repo root:  py -3 shell_ui\\gen_assets.py

Outputs:
  shell_ui/assets/inter_bitmap.bin  -- Slint BitmapFont blob (parsed at
      startup by shell_ui::font). Format (all little-endian):
        header: magic "NTFT", version u32 (=1),
                units_per_em f32, ascent f32, descent f32,
                x_height f32, cap_height f32, weight u16, italic u8,
                reserved u8, family_len u16, num_chars u16, num_sets u16
                (38-byte header total)
        family: family_len bytes (UTF-8, no NUL)
        char_map: num_chars * u32 code points, strictly increasing
        per set: pixel_size i16, reserved i16,
                 num_chars records {x i16, y i16, width i16, height i16,
                                    x_advance i16, reserved i16,
                                    data_offset u32, data_len u32}
                 (x/y/x_advance are 26.6 fixed point; y is the glyph-box
                 bottom offset from the baseline, up-positive, matching
                 i-slint BitmapGlyph semantics -- see pixelfont.rs)
        blob: concatenated 8-bit coverage alpha maps, row-major
  shell_ui/assets/icons/*.png       -- 64x64 RGBA icons for @image-url

Source font: OFL Inter variable font vendored in crates/ntfont/vendor/
(same source as crates/ntfont/gen_atlas.py).
"""

import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"
ICONS = ASSETS / "icons"
VENDOR_FONT = HERE.parent / "crates" / "ntfont" / "vendor" / "Inter-Variable.ttf"

FAMILY = b"Inter"
WEIGHT = 400
SIZES = [10, 12, 13, 14, 16, 18, 20, 24]
# Printable ASCII plus a few shell extras (UI text avoids everything else).
EXTRA = [0x00B7, 0x00A9, 0x2014, 0x2013, 0x2026, 0x2022, 0x2190, 0x2191, 0x2192, 0x2193, 0x2713]
CHARS = sorted(set(list(range(32, 127)) + EXTRA))


def tt_metrics(path: Path):
    """Read unitsPerEm / hhea ascent+descent / OS/2 x+cap height by hand."""
    data = path.read_bytes()
    num_tables = struct.unpack_from(">H", data, 4)[0]
    tables = {}
    for i in range(num_tables):
        off = 12 + i * 16
        tag = data[off:off + 4].decode("latin1")
        _, toff, tlen = struct.unpack_from(">III", data, off + 4)
        tables[tag] = (toff, tlen)

    def u16(tag, at):
        return struct.unpack_from(">H", data, tables[tag][0] + at)[0]

    def i16(tag, at):
        return struct.unpack_from(">h", data, tables[tag][0] + at)[0]

    upem = u16("head", 18)
    ascent = float(i16("hhea", 4))
    descent = float(i16("hhea", 6))
    x_height = float(i16("OS/2", 86)) if tables["OS/2"][1] >= 88 else upem * 0.52
    cap_height = float(i16("OS/2", 88)) if tables["OS/2"][1] >= 90 else upem * 0.71
    if x_height <= 0:
        x_height = upem * 0.52
    if cap_height <= 0:
        cap_height = upem * 0.71
    return float(upem), ascent, descent, x_height, cap_height


def q6(px_float: float) -> int:
    return int(round(px_float * 64.0))


def gen_font_bin() -> int:
    upem, ascent, descent, x_height, cap_height = tt_metrics(VENDOR_FONT)
    print(f"Inter metrics: upem={upem} ascent={ascent} descent={descent} "
          f"x_height={x_height} cap_height={cap_height}")
    blob = bytearray()
    sets = []
    for size in SIZES:
        font = ImageFont.truetype(str(VENDOR_FONT), size)
        font.set_variation_by_name("Regular")
        asc_px, _desc_px = font.getmetrics()
        records = []
        for code in CHARS:
            ch = chr(code)
            advance = font.getlength(ch)  # fractional px at this size
            mask, (xoff, yoff) = font.getmask2(ch, anchor="la")
            w, h = mask.size
            alpha = bytes(mask)
            if len(alpha) != w * h:
                raise ValueError(f"size {size} U+{code:04X}: mask {len(alpha)} != {w}*{h}")
            # bitmap_left = xoff; ymin (up-positive from baseline)
            # = (ascent_px - yoff) - h  [top offset minus height]
            ymin = asc_px - yoff - h
            offset = len(blob)
            blob += alpha
            records.append((q6(xoff), q6(ymin), w, h, q6(advance), offset, len(alpha)))
        sets.append((size, records))

    out = bytearray()
    out += b"NTFT"
    out += struct.pack("<I", 1)
    out += struct.pack("<fffff", upem, ascent, descent, x_height, cap_height)
    out += struct.pack("<HBBHHH", WEIGHT, 0, 0, len(FAMILY), len(CHARS), len(sets))
    out += FAMILY
    for code in CHARS:
        out += struct.pack("<I", code)
    for size, records in sets:
        out += struct.pack("<hh", size, 0)
        for (x, y, w, h, adv, off, ln) in records:
            out += struct.pack("<hhhhhhII", x, y, w, h, adv, 0, off, ln)
    out += blob
    ASSETS.mkdir(parents=True, exist_ok=True)
    dest = ASSETS / "inter_bitmap.bin"
    dest.write_bytes(out)
    print(f"font blob -> {dest} ({len(out)} bytes, blob {len(blob)})")
    return len(out)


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
    gen_font_bin()
    gen_icons()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
