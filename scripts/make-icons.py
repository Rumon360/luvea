"""Draws Luvea's icon files from the logo's shapes. Needs Pillow.

Run from the repository root: python scripts/make-icons.py
"""

from math import cos, radians, sin
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path("crates/luvea/assets")
BIG = 2048


def arc(x, y, r, start, end):
    """Points on a circle, in degrees clockwise from the right."""
    steps = 48
    angles = (radians(start + (end - start) * i / steps) for i in range(steps + 1))
    return [(x + r * cos(a), y + r * sin(a)) for a in angles]


# Outlines and colours measured on the 1536 x 1024 logo.
LEFT, TOP, RIGHT, BOTTOM = 363, 367, 579, 615
STEM = [
    (458, 367),
    *arc(417, 510, 41, 0, 90),
    *arc(404, 510, 41, 90, 180),
    *arc(417, 421, 54, 180, 270),
]
ARROW = [
    (420, 474),
    *arc(562, 491, 17, -90, 45),
    *arc(455.5, 595.5, 19, 45, 135),
    (380, 547),
]
# How far a gradient leans to the right, then its colours by height.
STEM_COLORS = 0.33, [
    (372, (200, 150, 250)),
    (400, (184, 129, 250)),
    (425, (158, 101, 248)),
    (450, (128, 74, 246)),
    (475, (98, 50, 236)),
    (500, (72, 34, 198)),
    (525, (50, 21, 158)),
    (550, (32, 12, 122)),
    (580, (26, 9, 104)),
]
ARROW_COLORS = 0.2, [
    (500, (170, 113, 250)),
    (530, (150, 91, 249)),
    (560, (122, 66, 246)),
    (590, (96, 47, 241)),
    (630, (76, 29, 232)),
]


def color_at(stops, at):
    at = min(max(at, stops[0][0]), stops[-1][0])
    for (a, low), (b, high) in zip(stops, stops[1:]):
        if at <= b:
            t = (at - a) / (b - a)
            return tuple(round(p + (q - p) * t) for p, q in zip(low, high))


def draw():
    """The logo with nothing behind it, filling the height of a square."""
    scale = BIG * 0.96 / (BOTTOM - TOP)
    cx, cy = (LEFT + RIGHT) / 2, (TOP + BOTTOM) / 2
    image = Image.new("RGBA", (BIG, BIG))
    # Gradients are smooth, so they are worked out small and enlarged.
    small = 256
    step = BIG / small
    for outline, (lean, stops) in ((ARROW, ARROW_COLORS), (STEM, STEM_COLORS)):
        fill = Image.new("RGB", (small, small))
        for py in range(small):
            for px in range(small):
                x = (px * step - BIG / 2) / scale + cx
                y = (py * step - BIG / 2) / scale + cy
                fill.putpixel((px, py), color_at(stops, y + lean * (x - LEFT)))
        mask = Image.new("L", (BIG, BIG))
        points = [((x - cx) * scale + BIG / 2, (y - cy) * scale + BIG / 2) for x, y in outline]
        ImageDraw.Draw(mask).polygon(points, fill=255)
        image.paste(fill.resize((BIG, BIG), Image.BICUBIC), (0, 0), mask)
    return image


if __name__ == "__main__":
    logo = draw()
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = {s: logo.resize((s, s), Image.LANCZOS) for s in sizes}
    images[256].save(
        OUT / "luvea.ico",
        sizes=[(s, s) for s in sizes],
        append_images=[images[s] for s in sizes[:-1]],
    )
    images[256].save(OUT / "luvea.png", optimize=True)
    images[40].save(OUT / "mark.png", optimize=True)
    (OUT / "tray.rgba").write_bytes(images[32].tobytes())
