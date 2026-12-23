#!/usr/bin/env python3
"""Generate 8x-supersampled anti-aliased RustyFiles icon atlases for win32k.

Run from repo root:  py -3 win32k\\gen_icons.py

Outputs in win32k/assets/:
  - rf_mono16.bin  : N * 16*16 8-bit alpha masks (thin Lucide-style vector strokes)
  - rf_color20.bin : 10 * 20*20*4 RGBA8888 file/folder icons
  - rf_apps32.bin  : 8 * 32*32*4 RGBA8888 modern squircle app icons
"""

import math
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
ASSETS = HERE / "assets"


# ---------------------------------------------------------------------------
# Helpers for 8x supersampled smooth drawing (128x128 -> 16x16 etc.)
# ---------------------------------------------------------------------------

def new_mono(sz=128):
    img = Image.new("L", (sz, sz), 0)
    return img, ImageDraw.Draw(img)


def finish_mono(img, out_sz=16):
    small = img.resize((out_sz, out_sz), Image.Resampling.LANCZOS)
    return small.tobytes()


def seg(draw, x0, y0, x1, y1, w=10, fill: int | tuple[int, ...] = 255):
    """Smooth line segment with round end-caps."""
    draw.line([(x0, y0), (x1, y1)], fill=fill, width=w)
    r = w / 2.0
    draw.ellipse([x0 - r, y0 - r, x0 + r, y0 + r], fill=fill)
    draw.ellipse([x1 - r, y1 - r, x1 + r, y1 + r], fill=fill)


def poly(draw, pts, w=10, fill: int | tuple[int, ...] = 255, closed=False):
    for i in range(len(pts) - 1):
        seg(draw, pts[i][0], pts[i][1], pts[i + 1][0], pts[i + 1][1], w=w, fill=fill)
    if closed and len(pts) > 2:
        seg(draw, pts[-1][0], pts[-1][1], pts[0][0], pts[0][1], w=w, fill=fill)


def rrect(draw, box, r, w=10, fill=None, outline=255):
    draw.rounded_rectangle(box, radius=r, fill=fill, outline=outline, width=w if outline is not None else 0)


def arc_smooth(draw, cx, cy, rad, a0_deg, a1_deg, w=10, fill: int | tuple[int, ...] = 255, steps=48):
    pts = []
    for i in range(steps + 1):
        t = a0_deg + (a1_deg - a0_deg) * (i / steps)
        rad_t = math.radians(t)
        pts.append((cx + rad * math.cos(rad_t), cy + rad * math.sin(rad_t)))
    poly(draw, pts, w=w, fill=fill, closed=False)


# ---------------------------------------------------------------------------
# 54 Monochrome Lucide-style thin-stroke icons (16x16 alpha)
# ---------------------------------------------------------------------------

def build_mono_icons():
    icons = []
    S = 10  # stroke width at 128x128 (~1.25px crisp thin stroke at 16px)

    # 0: PANEL_LEFT (sidebar toggle)
    im, d = new_mono()
    rrect(d, [16, 20, 112, 108], r=16, w=S)
    seg(d, 48, 22, 48, 106, w=S)
    icons.append(("PANEL_LEFT", finish_mono(im)))

    # 1: PLUS
    im, d = new_mono()
    seg(d, 64, 26, 64, 102, w=S)
    seg(d, 26, 64, 102, 64, w=S)
    icons.append(("PLUS", finish_mono(im)))

    # 2: CLOSE
    im, d = new_mono()
    seg(d, 32, 32, 96, 96, w=S)
    seg(d, 96, 32, 32, 96, w=S)
    icons.append(("CLOSE", finish_mono(im)))

    # 3: MINIMIZE
    im, d = new_mono()
    seg(d, 28, 64, 100, 64, w=S)
    icons.append(("MINIMIZE", finish_mono(im)))

    # 4: MAXIMIZE
    im, d = new_mono()
    rrect(d, [26, 26, 102, 102], r=10, w=S)
    icons.append(("MAXIMIZE", finish_mono(im)))

    # 5: ARROW_LEFT
    im, d = new_mono()
    seg(d, 98, 64, 30, 64, w=S)
    poly(d, [(58, 34), (28, 64), (58, 94)], w=S)
    icons.append(("ARROW_LEFT", finish_mono(im)))

    # 6: ARROW_RIGHT
    im, d = new_mono()
    seg(d, 30, 64, 98, 64, w=S)
    poly(d, [(70, 34), (100, 64), (70, 94)], w=S)
    icons.append(("ARROW_RIGHT", finish_mono(im)))

    # 7: ARROW_UP
    im, d = new_mono()
    seg(d, 64, 98, 64, 30, w=S)
    poly(d, [(34, 58), (64, 28), (94, 58)], w=S)
    icons.append(("ARROW_UP", finish_mono(im)))

    # 8: ROTATE_CW (crisp circular refresh arrow)
    im, d = new_mono()
    arc_smooth(d, 64, 64, 40, -32, 276, w=9)
    poly(d, [(94, 20), (104, 44), (78, 46)], w=9)
    icons.append(("ROTATE_CW", finish_mono(im)))

    # 9: CHEVRON_RIGHT
    im, d = new_mono()
    poly(d, [(50, 32), (82, 64), (50, 96)], w=S)
    icons.append(("CHEVRON_RIGHT", finish_mono(im)))

    # 10: CHEVRON_DOWN
    im, d = new_mono()
    poly(d, [(34, 50), (64, 80), (94, 50)], w=S)
    icons.append(("CHEVRON_DOWN", finish_mono(im)))

    # 11: CHEVRON_UP
    im, d = new_mono()
    poly(d, [(34, 78), (64, 48), (94, 78)], w=S)
    icons.append(("CHEVRON_UP", finish_mono(im)))

    # 12: SEARCH
    im, d = new_mono()
    arc_smooth(d, 56, 56, 32, 0, 360, w=S)
    seg(d, 80, 80, 106, 106, w=11)
    icons.append(("SEARCH", finish_mono(im)))

    # 13: CMD_PALETTE (SquareChevronRight)
    im, d = new_mono()
    rrect(d, [18, 18, 110, 110], r=18, w=S)
    poly(d, [(52, 44), (74, 64), (52, 84)], w=S)
    icons.append(("CMD_PALETTE", finish_mono(im)))

    # 14: SLIDERS (crisp thin-stroke 3-bar sliders)
    im, d = new_mono()
    seg(d, 18, 32, 110, 32, w=8)
    seg(d, 18, 64, 110, 64, w=8)
    seg(d, 18, 96, 110, 96, w=8)
    d.ellipse([36, 20, 60, 44], fill=0)
    arc_smooth(d, 48, 32, 11, 0, 360, w=8)
    d.ellipse([68, 52, 92, 76], fill=0)
    arc_smooth(d, 80, 64, 11, 0, 360, w=8)
    d.ellipse([40, 84, 64, 108], fill=0)
    arc_smooth(d, 52, 96, 11, 0, 360, w=8)
    icons.append(("SLIDERS", finish_mono(im)))

    # 15: HOME
    im, d = new_mono()
    poly(d, [(20, 58), (64, 20), (108, 58)], w=S)
    poly(d, [(30, 52), (30, 106), (98, 106), (98, 52)], w=S)
    poly(d, [(52, 106), (52, 74), (76, 74), (76, 106)], w=9)
    icons.append(("HOME", finish_mono(im)))

    # 16: FOLDER (thin outline for sidebar)
    im, d = new_mono()
    poly(d, [
        (18, 34), (18, 98), (110, 98), (110, 44),
        (64, 44), (54, 30), (22, 30), (18, 34)
    ], w=S, closed=True)
    icons.append(("FOLDER", finish_mono(im)))

    # 17: IMAGE
    im, d = new_mono()
    rrect(d, [18, 22, 110, 106], r=16, w=S)
    d.ellipse([36, 38, 54, 56], fill=255)
    poly(d, [(22, 94), (54, 62), (76, 84), (90, 70), (108, 90)], w=9)
    icons.append(("IMAGE", finish_mono(im)))

    # 18: FILE_TEXT
    im, d = new_mono()
    poly(d, [(28, 16), (76, 16), (100, 40), (100, 112), (28, 112)], w=S, closed=True)
    poly(d, [(76, 16), (76, 40), (100, 40)], w=9)
    seg(d, 44, 62, 84, 62, w=8)
    seg(d, 44, 84, 84, 84, w=8)
    icons.append(("FILE_TEXT", finish_mono(im)))

    # 19: DOWNLOAD
    im, d = new_mono()
    seg(d, 64, 22, 64, 82, w=S)
    poly(d, [(40, 58), (64, 82), (88, 58)], w=S)
    poly(d, [(22, 82), (22, 104), (106, 104), (106, 82)], w=S)
    icons.append(("DOWNLOAD", finish_mono(im)))

    # 20: MUSIC
    im, d = new_mono()
    poly(d, [(48, 86), (48, 30), (100, 22), (100, 76)], w=S)
    arc_smooth(d, 36, 88, 14, 0, 360, w=S)
    arc_smooth(d, 88, 78, 14, 0, 360, w=S)
    icons.append(("MUSIC", finish_mono(im)))

    # 21: VIDEO
    im, d = new_mono()
    rrect(d, [16, 28, 112, 100], r=14, w=S)
    poly(d, [(54, 48), (82, 64), (54, 80)], w=9, closed=True)
    icons.append(("VIDEO", finish_mono(im)))

    # 22: HARD_DRIVE
    im, d = new_mono()
    rrect(d, [16, 32, 112, 98], r=16, w=S)
    seg(d, 18, 66, 110, 66, w=9)
    d.ellipse([80, 78, 92, 90], fill=255)
    d.ellipse([60, 78, 72, 90], fill=255)
    icons.append(("HARD_DRIVE", finish_mono(im)))

    # 23: TRASH
    im, d = new_mono()
    seg(d, 22, 34, 106, 34, w=S)
    poly(d, [(48, 34), (48, 20), (80, 20), (80, 34)], w=S)
    poly(d, [(30, 34), (36, 108), (92, 108), (98, 34)], w=S)
    seg(d, 54, 52, 54, 90, w=8)
    seg(d, 74, 52, 74, 90, w=8)
    icons.append(("TRASH", finish_mono(im)))

    # 24: SETTINGS (crisp hollow Lucide 8-tooth gear outline)
    im, d = new_mono()
    for k in range(8):
        ang = math.radians(k * 45)
        x0 = 64 + 34 * math.cos(ang)
        y0 = 64 + 34 * math.sin(ang)
        x1 = 64 + 48 * math.cos(ang)
        y1 = 64 + 48 * math.sin(ang)
        seg(d, x0, y0, x1, y1, w=11)
    arc_smooth(d, 64, 64, 34, 0, 360, w=9)
    d.ellipse([38, 38, 90, 90], fill=0)
    arc_smooth(d, 64, 64, 15, 0, 360, w=9)
    icons.append(("SETTINGS", finish_mono(im)))

    # 25: PLUS_CIRCLE (+ New, crisp hollow ring + slim centered '+')
    im, d = new_mono()
    arc_smooth(d, 64, 64, 46, 0, 360, w=8)
    seg(d, 64, 42, 64, 86, w=8)
    seg(d, 42, 64, 86, 64, w=8)
    icons.append(("PLUS_CIRCLE", finish_mono(im)))

    # 26: SCISSORS
    im, d = new_mono()
    arc_smooth(d, 38, 38, 15, 0, 360, w=9)
    arc_smooth(d, 38, 90, 15, 0, 360, w=9)
    seg(d, 50, 48, 102, 96, w=9)
    seg(d, 50, 80, 102, 32, w=9)
    icons.append(("SCISSORS", finish_mono(im)))

    # 27: COPY
    im, d = new_mono()
    rrect(d, [44, 44, 106, 106], r=14, w=S)
    poly(d, [(32, 84), (22, 84), (22, 22), (84, 22), (84, 32)], w=S)
    icons.append(("COPY", finish_mono(im)))

    # 28: CLIPBOARD (Paste)
    im, d = new_mono()
    rrect(d, [26, 28, 102, 110], r=14, w=S)
    rrect(d, [46, 16, 82, 38], r=8, w=9, fill=0, outline=255)
    icons.append(("CLIPBOARD", finish_mono(im)))

    # 29: RENAME (Lucide TextCursorInput — split box around crisp I-beam cursor)
    im, d = new_mono()
    poly(d, [(58, 38), (20, 38), (20, 90), (58, 90)], w=9)
    poly(d, [(90, 38), (110, 38), (110, 90), (90, 90)], w=9)
    seg(d, 74, 22, 74, 106, w=9)
    seg(d, 62, 22, 86, 22, w=8)
    seg(d, 62, 106, 86, 106, w=8)
    icons.append(("RENAME", finish_mono(im)))

    # 30: SHARE
    im, d = new_mono()
    arc_smooth(d, 92, 32, 13, 0, 360, w=9)
    arc_smooth(d, 36, 64, 13, 0, 360, w=9)
    arc_smooth(d, 92, 96, 13, 0, 360, w=9)
    seg(d, 48, 57, 80, 39, w=9)
    seg(d, 48, 71, 80, 89, w=9)
    icons.append(("SHARE", finish_mono(im)))

    # 31: WRENCH (crisp open-jaw diagonal wrench)
    im, d = new_mono()
    seg(d, 26, 102, 68, 60, w=10)
    arc_smooth(d, 86, 42, 22, 18, 252, w=9)
    icons.append(("WRENCH", finish_mono(im)))

    # 32: MORE_HORIZ
    im, d = new_mono()
    for cx in [32, 64, 96]:
        d.ellipse([cx - 9, 55, cx + 9, 73], fill=255)
    icons.append(("MORE_HORIZ", finish_mono(im)))

    # 33: FILTER
    im, d = new_mono()
    seg(d, 20, 36, 108, 36, w=S)
    seg(d, 36, 64, 92, 64, w=S)
    seg(d, 50, 92, 78, 92, w=S)
    icons.append(("FILTER", finish_mono(im)))

    # 34: SORT (up-down arrows)
    im, d = new_mono()
    seg(d, 44, 96, 44, 30, w=S)
    poly(d, [(24, 50), (44, 30), (64, 50)], w=9)
    seg(d, 84, 32, 84, 98, w=S)
    poly(d, [(64, 78), (84, 98), (104, 78)], w=9)
    icons.append(("SORT", finish_mono(im)))

    # 35: LAYOUT_GRID
    im, d = new_mono()
    rrect(d, [20, 20, 56, 56], r=10, w=S)
    rrect(d, [72, 20, 108, 56], r=10, w=S)
    rrect(d, [20, 72, 56, 108], r=10, w=S)
    rrect(d, [72, 72, 108, 108], r=10, w=S)
    icons.append(("LAYOUT_GRID", finish_mono(im)))

    # 36: PANEL_RIGHT (details pane toggle — 70/30 right-side split matching Pic 2 & 3)
    im, d = new_mono()
    rrect(d, [16, 20, 112, 108], r=16, w=S)
    seg(d, 84, 22, 84, 106, w=S)
    icons.append(("PANEL_RIGHT", finish_mono(im)))

    # 37: SEND (Ferry paper plane)
    im, d = new_mono()
    poly(d, [(106, 22), (20, 56), (56, 72), (72, 108), (106, 22)], w=9, closed=True)
    seg(d, 104, 24, 56, 72, w=9)
    icons.append(("SEND", finish_mono(im)))

    # 38: EYE
    im, d = new_mono()
    arc_smooth(d, 64, 90, 58, 228, 312, w=S)
    arc_smooth(d, 64, 38, 58, 48, 132, w=S)
    arc_smooth(d, 64, 64, 16, 0, 360, w=S)
    icons.append(("EYE", finish_mono(im)))

    # 39: SHIELD_CHECK
    im, d = new_mono()
    poly(d, [(64, 16), (104, 32), (100, 74), (64, 110), (28, 74), (24, 32)], w=S, closed=True)
    poly(d, [(46, 64), (58, 78), (84, 48)], w=9)
    icons.append(("SHIELD_CHECK", finish_mono(im)))

    # 40: MONITOR
    im, d = new_mono()
    rrect(d, [16, 22, 112, 84], r=12, w=S)
    seg(d, 64, 84, 64, 106, w=S)
    seg(d, 42, 106, 86, 106, w=S)
    icons.append(("MONITOR", finish_mono(im)))

    # 41: WIFI
    im, d = new_mono()
    arc_smooth(d, 64, 96, 62, 228, 312, w=S)
    arc_smooth(d, 64, 96, 40, 226, 314, w=S)
    arc_smooth(d, 64, 96, 20, 225, 315, w=S)
    d.ellipse([56, 88, 72, 104], fill=255)
    icons.append(("WIFI", finish_mono(im)))

    # 42: BLUETOOTH
    im, d = new_mono()
    poly(d, [(38, 42), (90, 86), (64, 108), (64, 20), (90, 42), (38, 86)], w=S)
    icons.append(("BLUETOOTH", finish_mono(im)))

    # 43: ETHERNET
    im, d = new_mono()
    rrect(d, [46, 20, 82, 50], r=8, w=9)
    seg(d, 64, 50, 64, 72, w=9)
    seg(d, 28, 72, 100, 72, w=9)
    seg(d, 28, 72, 28, 90, w=9)
    seg(d, 100, 72, 100, 90, w=9)
    rrect(d, [14, 90, 42, 112], r=6, w=8)
    rrect(d, [86, 90, 114, 112], r=6, w=8)
    icons.append(("ETHERNET", finish_mono(im)))

    # 44: VOLUME
    im, d = new_mono()
    poly(d, [(20, 50), (42, 50), (68, 28), (68, 100), (42, 78), (20, 78)], w=9, closed=True)
    arc_smooth(d, 72, 64, 20, -45, 45, w=9)
    arc_smooth(d, 72, 64, 36, -50, 50, w=9)
    icons.append(("VOLUME", finish_mono(im)))

    # 45: SUN (Brightness)
    im, d = new_mono()
    arc_smooth(d, 64, 64, 22, 0, 360, w=S)
    for k in range(8):
        ang = math.radians(k * 45)
        seg(d, 64 + 34 * math.cos(ang), 64 + 34 * math.sin(ang),
            64 + 48 * math.cos(ang), 64 + 48 * math.sin(ang), w=9)
    icons.append(("SUN", finish_mono(im)))

    # 46: PLAY
    im, d = new_mono()
    d.polygon([(38, 26), (100, 64), (38, 102)], fill=255)
    icons.append(("PLAY", finish_mono(im)))

    # 47: SKIP_BACK
    im, d = new_mono()
    seg(d, 30, 30, 30, 98, w=11)
    d.polygon([(94, 30), (46, 64), (94, 98)], fill=255)
    icons.append(("SKIP_BACK", finish_mono(im)))

    # 48: SKIP_FWD
    im, d = new_mono()
    seg(d, 98, 30, 98, 98, w=11)
    d.polygon([(34, 30), (82, 64), (34, 98)], fill=255)
    icons.append(("SKIP_FWD", finish_mono(im)))

    # 49: POWER
    im, d = new_mono()
    seg(d, 64, 20, 64, 60, w=11)
    arc_smooth(d, 64, 68, 38, -50, 230, w=10)
    icons.append(("POWER", finish_mono(im)))

    # 50: LOCK
    im, d = new_mono()
    rrect(d, [26, 56, 102, 108], r=14, w=S)
    arc_smooth(d, 64, 54, 22, 180, 360, w=S)
    icons.append(("LOCK", finish_mono(im)))

    # 51: MOON
    im, d = new_mono()
    arc_smooth(d, 66, 64, 38, 35, 305, w=S)
    arc_smooth(d, 86, 48, 28, 70, 230, w=9)
    icons.append(("MOON", finish_mono(im)))

    # 52: LIST_VIEW
    im, d = new_mono()
    for y in [34, 64, 94]:
        d.ellipse([20, y - 6, 32, y + 6], fill=255)
        seg(d, 46, y, 108, y, w=S)
    icons.append(("LIST_VIEW", finish_mono(im)))

    # 53: HASH
    im, d = new_mono()
    seg(d, 46, 22, 38, 106, w=9)
    seg(d, 88, 22, 80, 106, w=9)
    seg(d, 22, 46, 106, 46, w=9)
    seg(d, 18, 82, 102, 82, w=9)
    icons.append(("HASH", finish_mono(im)))

    # 54: TAG_ANGLED (Pic 3 crisp angled price-tag outline for sidebar Tags!)
    im, d = new_mono()
    poly(d, [(22, 22), (62, 22), (108, 68), (68, 108), (22, 62)], w=9, closed=True)
    d.ellipse([40, 40, 56, 56], fill=255)
    icons.append(("TAG_ANGLED", finish_mono(im)))

    # 55: MIC (Pic 5 Control Center audio right button)
    im, d = new_mono()
    rrect(d, [46, 18, 82, 72], r=18, w=9)
    arc_smooth(d, 64, 58, 30, 0, 180, w=9)
    seg(d, 64, 88, 64, 108, w=9)
    seg(d, 46, 108, 82, 108, w=9)
    icons.append(("MIC", finish_mono(im)))

    return icons


# ---------------------------------------------------------------------------
# 10 Full-color 20x20 RGBA File & Folder Icons (8x supersampled from 160x160)
# ---------------------------------------------------------------------------

def vgrad_rgba(sz, c_top, c_bot, mask_img):
    grad = Image.new("RGBA", (sz, sz), (0, 0, 0, 0))
    px = grad.load()
    assert px is not None
    for y in range(sz):
        t = y / max(1, sz - 1)
        r = int(c_top[0] + (c_bot[0] - c_top[0]) * t)
        g = int(c_top[1] + (c_bot[1] - c_top[1]) * t)
        b = int(c_top[2] + (c_bot[2] - c_top[2]) * t)
        for x in range(sz):
            a = mask_img.getpixel((x, y))
            if a:
                px[x, y] = (r, g, b, a)
    return grad


def rgba_bytes(img, out_sz):
    small = img.resize((out_sz, out_sz), Image.Resampling.LANCZOS)
    return small.tobytes("raw", "RGBA")


def build_file_icons():
    S = 160
    out = []

    # 0: Warm Golden Folder (1:1 RustyFiles Pic 2)
    im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # Back tab
    m_back = Image.new("L", (S, S), 0)
    db = ImageDraw.Draw(m_back)
    db.rounded_rectangle([12, 24, 72, 64], radius=14, fill=255)
    db.rounded_rectangle([12, 38, 148, 134], radius=16, fill=255)
    im = Image.alpha_composite(im, vgrad_rgba(S, (226, 160, 42), (186, 122, 24), m_back))
    # Front flap
    m_front = Image.new("L", (S, S), 0)
    df = ImageDraw.Draw(m_front)
    df.rounded_rectangle([12, 50, 148, 136], radius=16, fill=255)
    im = Image.alpha_composite(im, vgrad_rgba(S, (250, 198, 76), (229, 158, 36), m_front))
    # Subtle bright top crease highlight
    hl = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(hl).rounded_rectangle([16, 52, 144, 60], radius=4, fill=(255, 245, 210, 95))
    im = Image.alpha_composite(im, hl)
    out.append(("FOLDER", rgba_bytes(im, 20)))

    def doc_badge(top_c, bot_c, accent_c, kind):
        im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        m = Image.new("L", (S, S), 0)
        dm = ImageDraw.Draw(m)
        dm.rounded_rectangle([24, 14, 136, 146], radius=18, fill=255)
        im = Image.alpha_composite(im, vgrad_rgba(S, top_c, bot_c, m))
        d = ImageDraw.Draw(im)
        # Subtle inner border
        d.rounded_rectangle([26, 16, 134, 144], radius=16, outline=(255, 255, 255, 65), width=4)
        if kind == "text":
            for y, w in [(48, 72), (72, 72), (96, 52)]:
                d.rounded_rectangle([42, y, 42 + w, y + 11], radius=5, fill=accent_c)
        elif kind == "image":
            # Sleek PSD / dark graphic badge (Pic 2 cover-art.psd look)
            d.rounded_rectangle([32, 22, 128, 138], radius=14, outline=(56, 178, 255, 220), width=7)
            d.ellipse([50, 44, 72, 66], fill=(96, 200, 255, 240))
            d.polygon([(40, 122), (76, 76), (102, 104), (116, 90), (122, 122)], fill=(56, 178, 255, 195))
        elif kind == "video":
            # Crisp dark media card with clean play triangle (Pic 2 launch-trailer.mp4)
            d.rounded_rectangle([32, 22, 128, 42], radius=6, fill=(255, 255, 255, 45))
            d.polygon([(60, 56), (114, 86), (60, 116)], fill=(255, 255, 255, 240))
        elif kind == "audio":
            d.ellipse([48, 92, 76, 118], fill=(255, 255, 255, 235))
            d.rectangle([68, 42, 78, 102], fill=(255, 255, 255, 235))
            d.polygon([(68, 42), (112, 34), (112, 52), (68, 60)], fill=(255, 255, 255, 235))
        elif kind == "pdf":
            # Clean white page with subtle top lines + crisp red PDF ribbon at bottom
            for y, w in [(38, 64), (58, 52)]:
                d.rounded_rectangle([44, y, 44 + w, y + 9], radius=4, fill=(175, 184, 198, 235))
            d.rounded_rectangle([34, 82, 126, 124], radius=10, fill=(224, 52, 52, 255))
            d.rounded_rectangle([52, 98, 108, 108], radius=4, fill=(255, 255, 255, 240))
        elif kind == "sheet":
            d.rounded_rectangle([34, 30, 126, 54], radius=8, fill=(38, 184, 92, 245))
            for r in range(2):
                for c in range(2):
                    x0 = 40 + c * 42
                    y0 = 66 + r * 30
                    d.rounded_rectangle([x0, y0, x0 + 34, y0 + 20], radius=5, fill=(38, 184, 92, 185))
        elif kind == "code":
            poly(d, [(64, 56), (42, 80), (64, 104)], w=12, fill=(42, 138, 230, 245))
            poly(d, [(96, 56), (118, 80), (96, 104)], w=12, fill=(42, 138, 230, 245))
        elif kind == "exec":
            d.rounded_rectangle([48, 48, 112, 112], radius=14, outline=(255, 255, 255, 235), width=10)
            d.ellipse([68, 68, 92, 92], fill=(255, 255, 255, 235))
        else:
            for y, w in [(54, 68), (82, 54)]:
                d.rounded_rectangle([44, y, 44 + w, y + 10], radius=5, fill=(255, 255, 255, 190))
        return rgba_bytes(im, 20)

    out.append(("TEXT", doc_badge((238, 242, 248), (206, 214, 228), (44, 116, 224, 240), "text")))
    out.append(("IMAGE", doc_badge((18, 34, 68), (10, 20, 44), (56, 178, 255, 240), "image")))
    out.append(("VIDEO", doc_badge((64, 30, 48), (32, 16, 28), (255, 255, 255, 240), "video")))
    out.append(("AUDIO", doc_badge((228, 148, 32), (186, 94, 18), (255, 255, 255, 230), "audio")))
    out.append(("PDF", doc_badge((244, 246, 250), (218, 222, 230), (224, 52, 52, 255), "pdf")))
    out.append(("SHEET", doc_badge((236, 246, 240), (204, 226, 212), (38, 184, 92, 245), "sheet")))
    out.append(("CODE", doc_badge((236, 242, 250), (204, 216, 234), (42, 138, 230, 245), "code")))
    out.append(("EXEC", doc_badge((88, 92, 204), (54, 56, 152), (255, 255, 255, 230), "exec")))
    out.append(("GENERIC", doc_badge((122, 134, 156), (82, 92, 112), (255, 255, 255, 200), "generic")))
    return out


# ---------------------------------------------------------------------------
# 8 Full-color 32x32 RGBA Modern Squircle App Icons (8x supersampled 256->32)
# ---------------------------------------------------------------------------

def build_app_icons():
    S = 256
    out = []

    def squircle(c_top, c_bot, rim=(255, 255, 255, 55)):
        m = Image.new("L", (S, S), 0)
        ImageDraw.Draw(m).rounded_rectangle([14, 14, S - 14, S - 14], radius=56, fill=255)
        im = vgrad_rgba(S, c_top, c_bot, m)
        d = ImageDraw.Draw(im)
        d.rounded_rectangle([16, 16, S - 16, S - 16], radius=54, outline=rim, width=6)
        return im, d

    # 0: Terminal (obsidian squircle + vibrant cyan >_)
    im, d = squircle((38, 42, 52), (16, 18, 24), rim=(140, 210, 255, 70))
    poly(d, [(66, 86), (118, 128), (66, 170)], w=22, fill=(56, 189, 248, 255))
    seg(d, 134, 170, 192, 170, w=20, fill=(235, 246, 255, 255))
    out.append(("TERMINAL", rgba_bytes(im, 32)))

    # 1: System Monitor (deep emerald squircle + glowing pulse wave)
    im, d = squircle((22, 46, 40), (10, 24, 22), rim=(72, 230, 168, 70))
    pts = [(42, 136), (82, 136), (104, 72), (132, 182), (158, 108), (178, 136), (214, 136)]
    poly(d, pts, w=18, fill=(52, 211, 153, 255))
    out.append(("MONITOR", rgba_bytes(im, 32)))

    # 2: RustyFiles / Explorer (obsidian + warm golden folder + orange lightning accent)
    im, d = squircle((44, 34, 28), (20, 16, 15), rim=(255, 175, 70, 85))
    m_b = Image.new("L", (S, S), 0)
    db = ImageDraw.Draw(m_b)
    db.rounded_rectangle([48, 62, 124, 114], radius=18, fill=255)
    db.rounded_rectangle([48, 82, 208, 194], radius=22, fill=255)
    im = Image.alpha_composite(im, vgrad_rgba(S, (238, 140, 32), (196, 94, 18), m_b))
    m_f = Image.new("L", (S, S), 0)
    ImageDraw.Draw(m_f).rounded_rectangle([48, 98, 208, 196], radius=22, fill=255)
    im = Image.alpha_composite(im, vgrad_rgba(S, (255, 202, 74), (242, 142, 28), m_f))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle([54, 102, 202, 110], radius=4, fill=(255, 246, 210, 120))
    out.append(("EXPLORER", rgba_bytes(im, 32)))

    # 3: Notepad (refined slate-blue gradient squircle + crisp paper lines)
    im, d = squircle((48, 136, 224), (24, 78, 168), rim=(190, 226, 255, 75))
    d.rounded_rectangle([68, 54, 188, 202], radius=18, fill=(242, 246, 252, 245))
    for y, w in [(88, 82), (118, 82), (148, 58)]:
        d.rounded_rectangle([86, y, 86 + w, y + 13], radius=6, fill=(44, 114, 204, 230))
    out.append(("NOTEPAD", rgba_bytes(im, 32)))

    # 4: Calculator (sleek obsidian-graphite squircle + dark LCD + crisp buttons + orange =)
    im, d = squircle((46, 48, 56), (22, 24, 28), rim=(255, 255, 255, 58))
    d.rounded_rectangle([54, 48, 202, 98], radius=14, fill=(12, 14, 18, 255))
    for r in range(2):
        for c in range(3):
            cx = 72 + c * 40
            cy = 132 + r * 40
            d.rounded_rectangle([cx - 14, cy - 13, cx + 14, cy + 13], radius=8, fill=(138, 144, 158, 225))
    d.rounded_rectangle([176, 119, 204, 185], radius=12, fill=(245, 108, 32, 255))
    out.append(("CALCULATOR", rgba_bytes(im, 32)))

    # 5: Settings (dark metallic graphite squircle + razor-crisp hollow 8-tooth outline gear)
    im, d = squircle((54, 58, 66), (24, 26, 32), rim=(255, 255, 255, 68))
    for k in range(8):
        ang = math.radians(k * 45)
        seg(d, 128 + 52 * math.cos(ang), 128 + 52 * math.sin(ang),
            128 + 78 * math.cos(ang), 128 + 78 * math.sin(ang), w=22, fill=(224, 228, 236, 250))
    arc_smooth(d, 128, 128, 54, 0, 360, w=20, fill=(224, 228, 236, 250))
    d.ellipse([86, 86, 170, 170], fill=(32, 35, 42, 255))
    arc_smooth(d, 128, 128, 25, 0, 360, w=14, fill=(184, 140, 255, 245))
    out.append(("SETTINGS", rgba_bytes(im, 32)))

    # 6: Quick Search / Spotlight (refined indigo-violet squircle + crisp magnifier)
    im, d = squircle((108, 78, 214), (58, 42, 154), rim=(210, 192, 255, 78))
    arc_smooth(d, 114, 114, 44, 0, 360, w=18, fill=(255, 255, 255, 248))
    seg(d, 148, 148, 194, 194, w=20, fill=(255, 255, 255, 248))
    out.append(("SEARCH", rgba_bytes(im, 32)))

    # 7: Ferry / RustyFiles Brand (signature obsidian + vivid orange bolt/plane)
    im, d = squircle((40, 28, 24), (18, 14, 14), rim=(255, 130, 52, 85))
    d.polygon([(194, 58), (58, 114), (114, 140), (140, 198)], fill=(255, 112, 34, 255))
    seg(d, 188, 64, 114, 140, w=12, fill=(32, 22, 18, 255))
    out.append(("FERRY", rgba_bytes(im, 32)))

    # 8: Start Menu / OS Emblem (clean modern 4-pane luminous glass tiles on dark obsidian)
    im, d = squircle((38, 40, 48), (18, 19, 24), rim=(184, 140, 255, 80))
    d.rounded_rectangle([54, 54, 120, 120], radius=14, fill=(198, 166, 255, 245))
    d.rounded_rectangle([136, 54, 202, 120], radius=14, fill=(148, 118, 238, 235))
    d.rounded_rectangle([54, 136, 120, 202], radius=14, fill=(122, 102, 218, 230))
    d.rounded_rectangle([136, 136, 202, 202], radius=14, fill=(96, 152, 248, 240))
    out.append(("START", rgba_bytes(im, 32)))

    # 9: GTA III (obsidian-lavender squircle + III bars + Ferry-orange base rule)
    im, d = squircle((36, 31, 50), (15, 13, 22), rim=(184, 140, 255, 90))
    for bx in (74, 116, 158):
        m_b = Image.new("L", (S, S), 0)
        ImageDraw.Draw(m_b).rounded_rectangle([bx, 58, bx + 26, 186], radius=8, fill=255)
        im = Image.alpha_composite(im, vgrad_rgba(S, (208, 172, 255), (148, 104, 242), m_b))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle([62, 202, 194, 213], radius=5, fill=(255, 107, 26, 255))
    out.append(("GTA3", rgba_bytes(im, 32)))

    # 10: Task Manager (obsidian-lavender squircle + activity bars + orange rule)
    im, d = squircle((38, 34, 56), (16, 14, 26), rim=(184, 140, 255, 85))
    for bx, bh in [(64, 62), (110, 96), (156, 128)]:
        m_b = Image.new("L", (S, S), 0)
        ImageDraw.Draw(m_b).rounded_rectangle([bx, 196 - bh, bx + 30, 196], radius=9, fill=255)
        im = Image.alpha_composite(im, vgrad_rgba(S, (208, 172, 255), (146, 102, 240), m_b))
    d = ImageDraw.Draw(im)
    d.rounded_rectangle([56, 204, 200, 214], radius=5, fill=(255, 107, 26, 255))
    out.append(("TASKMGR", rgba_bytes(im, 32)))

    # 11: Event Viewer (slate-indigo squircle + log lines with level dots)
    im, d = squircle((44, 48, 66), (20, 22, 32), rim=(150, 170, 255, 80))
    for i, (y, col) in enumerate([(82, (184, 140, 255, 255)), (122, (96, 205, 255, 255)), (162, (255, 107, 26, 255))]):
        d.ellipse([58, y - 9, 76, y + 9], fill=col)
        d.rounded_rectangle([92, y - 7, 196 - i * 18, y + 7], radius=7, fill=(232, 236, 245, 235))
    out.append(("EVENTVIEWER", rgba_bytes(im, 32)))

    # 12: Device Manager (graphite squircle + chip with pins)
    im, d = squircle((40, 44, 52), (18, 20, 26), rim=(160, 170, 190, 80))
    d.rounded_rectangle([84, 84, 172, 172], radius=18, fill=(184, 140, 255, 255))
    d.rounded_rectangle([108, 108, 148, 148], radius=10, fill=(255, 107, 26, 255))
    for px_ in (104, 128, 152):
        seg(d, px_, 66, px_, 84, w=10, fill=(232, 236, 245, 240))
        seg(d, px_, 172, px_, 190, w=10, fill=(232, 236, 245, 240))
        seg(d, 66, px_, 84, px_, w=10, fill=(232, 236, 245, 240))
        seg(d, 172, px_, 190, px_, w=10, fill=(232, 236, 245, 240))
    out.append(("DEVMGR", rgba_bytes(im, 32)))

    return out


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    mono = build_mono_icons()
    mono_bytes = b"".join(b for _, b in mono)
    (ASSETS / "rf_mono16.bin").write_bytes(mono_bytes)

    files = build_file_icons()
    file_bytes = b"".join(b for _, b in files)
    (ASSETS / "rf_color20.bin").write_bytes(file_bytes)

    apps = build_app_icons()
    app_bytes = b"".join(b for _, b in apps)
    (ASSETS / "rf_apps32.bin").write_bytes(app_bytes)

    print(
        f"Generated RustyFiles icons in {ASSETS}:\n"
        f"  rf_mono16.bin  : {len(mono):2d} icons ({len(mono_bytes):6d} bytes)\n"
        f"  rf_color20.bin : {len(files):2d} icons ({len(file_bytes):6d} bytes)\n"
        f"  rf_apps32.bin  : {len(apps):2d} icons ({len(app_bytes):6d} bytes)\n"
        f"  total          : {len(mono_bytes) + len(file_bytes) + len(app_bytes)} bytes"
    )


if __name__ == "__main__":
    main()
