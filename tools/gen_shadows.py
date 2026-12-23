#!/usr/bin/env python3
"""Generate feathered 9-slice drop-shadow PNGs + dock glow PNGs.

Shadows: a black rounded-rect frame (peak alpha ~31%) Gaussian-
blurred so alpha falls smoothly to exactly 0 at least 2 px before
every image boundary -- no hard rectangular edges ever appear.
Windows/Start use 14px-extent slices (corners 14x14, edges 14px
perpendicular falloff). Dock pills use a dedicated 9-slice with
28px corners (radius-27 pill) + 28px edges. Slint draws the 8
slices around a frame; edges stretch along the frame, corners
stay fixed. Glows: radial gradients behind active/hovered dock
icons, tinted per app.

Requires Pillow. Run from repo root:
    py -3 tools/gen_shadows.py
"""
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent.parent
SHADOWS = HERE / "shell_ui" / "assets" / "shadows"
ICONS = HERE / "shell_ui" / "assets" / "icons"

PEAK = 80  # ~31% of 255
EXTENT = 14  # window/Start shadow spread (px)


def zero_outer_edge(img: Image.Image, px: int = 2) -> Image.Image:
    """Force the outer `px` border to alpha 0 (no hard edges)."""
    px_data = img.load()
    assert px_data is not None
    w, h = img.size
    for y in range(h):
        for x in range(w):
            if x < px or y < px or x >= w - px or y >= h - px:
                px_data[x, y] = (0, 0, 0, 0)
    return img


def frame_master(size: int, radius: int, inset: int, blur: float) -> Image.Image:
    """Black rounded-rect blurred into a feathered frame."""
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle(
        [inset, inset, size - inset - 1, size - inset - 1],
        radius=radius,
        fill=(0, 0, 0, PEAK),
    )
    return img.filter(ImageFilter.GaussianBlur(radius=blur))


def gen_window_shadows() -> None:
    """Window/Start 9-slice: corners 14x14, edges 14px falloff."""
    SHADOWS.mkdir(parents=True, exist_ok=True)
    master = frame_master(160, radius=10, inset=7, blur=3.5)
    master.crop((0, 0, EXTENT, EXTENT)).save(SHADOWS / "shadow-tl.png")
    master.crop((160 - EXTENT, 0, 160, EXTENT)).save(SHADOWS / "shadow-tr.png")
    master.crop((0, 160 - EXTENT, EXTENT, 160)).save(SHADOWS / "shadow-bl.png")
    master.crop((160 - EXTENT, 160 - EXTENT, 160, 160)).save(
        SHADOWS / "shadow-br.png"
    )
    master.crop((60, 0, 80, EXTENT)).save(SHADOWS / "shadow-top.png")
    master.crop((60, 160 - EXTENT, 80, 160)).save(SHADOWS / "shadow-bottom.png")
    master.crop((0, 60, EXTENT, 80)).save(SHADOWS / "shadow-left.png")
    master.crop((160 - EXTENT, 60, 160, 80)).save(SHADOWS / "shadow-right.png")
    # Guarantee zero alpha at every slice boundary.
    for name in ("tl", "tr", "bl", "br", "top", "bottom", "left", "right"):
        p = SHADOWS / f"shadow-{name}.png"
        zero_outer_edge(Image.open(p)).save(p)


def gen_pill_shadows(body_h: int, suffix: str = "") -> None:
    """Pill 3-slice for a capsule of height `body_h`: left cap
    (28 x body_h+28, full capsule height), 20px center strip
    (straight falloff), right cap. The caps contain the complete
    rounded-end falloff (radius 24, 14px vertical spread) so the
    shadow hugs the capsule with zero seams. Slint draws cap at
    (x-28, y-14), strip at (x, y-14) stretched horizontally, cap
    at (x+w, y-14)."""
    height = body_h + 28
    master = Image.new("RGBA", (220, height), (0, 0, 0, 0))
    d = ImageDraw.Draw(master)
    # Capsule body: 14px shadow spread above/below, radius 24.
    d.rounded_rectangle([14, 14, 205, 14 + body_h - 1], radius=24, fill=(0, 0, 0, PEAK))
    master = master.filter(ImageFilter.GaussianBlur(radius=4.0))
    master.crop((0, 0, 28, height)).save(SHADOWS / f"shadow-pill{suffix}-left.png")
    master.crop((90, 0, 110, height)).save(SHADOWS / f"shadow-pill{suffix}-center.png")
    master.crop((220 - 28, 0, 220, height)).save(SHADOWS / f"shadow-pill{suffix}-right.png")
    for name in ("left", "center", "right"):
        p = SHADOWS / f"shadow-pill{suffix}-{name}.png"
        zero_outer_edge(Image.open(p)).save(p)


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
    gen_pill_shadows(48)         # side islands
    gen_pill_shadows(72, "-72")  # center dock island
    gen_glows()
    print("shadows + glows written to", SHADOWS, "and", ICONS)
