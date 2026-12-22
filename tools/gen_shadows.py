#!/usr/bin/env python3
"""Generate feathered 9-slice drop-shadow PNGs + dock glow PNGs.

Shadows: a black rounded-rect frame (alpha ~45%) Gaussian-blurred so
alpha falls smoothly to 0 over ~20 px, sliced into 4 corners (24x24)
+ 4 stretchable edges (24px perpendicular falloff). Slint draws the
8 slices around a window/Start panel; edges stretch along the frame,
corners stay fixed. Pill shadow: one horizontally-stretchable blurred
pill for the floating dock islands. Glows: radial gradients behind
active/hovered dock icons, tinted per app.

Requires Pillow. Run from repo root:
    py -3 tools/gen_shadows.py
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent.parent
SHADOWS = HERE / "shell_ui" / "assets" / "shadows"
ICONS = HERE / "shell_ui" / "assets" / "icons"

# Falloff extent (px) and peak alpha (~45%).
EXTENT = 24
PEAK = 115  # 45% of 255


def frame_master(size: int, radius: int) -> Image.Image:
    """Black rounded-rect ring blurred into a feathered frame."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    # Fill a rounded rect inset by EXTENT//2 so the blur spreads
    # symmetrically beyond the nominal window edge.
    inset = EXTENT // 2
    d.rounded_rectangle(
        [inset, inset, size - inset - 1, size - inset - 1],
        radius=radius,
        fill=(0, 0, 0, PEAK),
    )
    return img.filter(ImageFilter.GaussianBlur(radius=5.0))


def gen_window_shadows() -> None:
    """9-slice: corners 24x24, edges 24 perpendicular x 20 along."""
    SHADOWS.mkdir(parents=True, exist_ok=True)
    master = frame_master(192, radius=14)
    # Corners: 24x24 from each master corner.
    master.crop((0, 0, EXTENT, EXTENT)).save(SHADOWS / "shadow-tl.png")
    master.crop((192 - EXTENT, 0, 192, EXTENT)).save(SHADOWS / "shadow-tr.png")
    master.crop((0, 192 - EXTENT, EXTENT, 192)).save(SHADOWS / "shadow-bl.png")
    master.crop((192 - EXTENT, 192 - EXTENT, 192, 192)).save(
        SHADOWS / "shadow-br.png"
    )
    # Edges: straight sections far from the corners (x/y 60..80).
    master.crop((60, 0, 80, EXTENT)).save(SHADOWS / "shadow-top.png")
    master.crop((60, 192 - EXTENT, 80, 192)).save(SHADOWS / "shadow-bottom.png")
    master.crop((0, 60, EXTENT, 80)).save(SHADOWS / "shadow-left.png")
    master.crop((192 - EXTENT, 60, 192, 80)).save(SHADOWS / "shadow-right.png")


def gen_pill_shadow() -> None:
    """Single stretchable pill shadow (120x28 master, radius 14)."""
    img = Image.new("RGBA", (120, 28), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([6, 6, 113, 21], radius=8, fill=(0, 0, 0, PEAK))
    img.filter(ImageFilter.GaussianBlur(radius=4.0)).save(
        SHADOWS / "shadow-pill.png"
    )


def radial_glow(rgb: tuple[int, int, int], size: int = 56) -> Image.Image:
    """Radial gradient: rgb at 45% alpha center -> transparent edge."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    px = img.load()
    assert px is not None
    center = (size - 1) / 2.0
    for y in range(size):
        for x in range(size):
            dist = ((x - center) ** 2 + (y - center) ** 2) ** 0.5 / center
            if dist >= 1.0:
                continue
            # Smooth falloff, ~45% peak alpha.
            alpha = int(115 * (1.0 - dist) ** 1.6)
            px[x, y] = (*rgb, alpha)
    return img


GLOWS = {
    "glow-folder": (255, 178, 48),     # amber
    "glow-terminal": (96, 205, 255),   # accent blue
    "glow-monitor": (45, 212, 191),    # teal
    "glow-notepad": (196, 140, 255),   # lavender
    "glow-settings": (200, 205, 215),  # silver
}


def gen_glows() -> None:
    ICONS.mkdir(parents=True, exist_ok=True)
    for name, rgb in GLOWS.items():
        radial_glow(rgb).save(ICONS / f"{name}.png")


if __name__ == "__main__":
    gen_window_shadows()
    gen_pill_shadow()
    gen_glows()
    print("shadows + glows written to", SHADOWS, "and", ICONS)
