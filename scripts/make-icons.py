"""Draws Zipline's icon files from the logo's shapes. Needs Pillow.

Run from the repository root: python scripts/make-icons.py
"""

from math import cos, radians, sin
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path("crates/zipline/assets")
BIG = 2048
TILE = (13, 19, 26)
ORANGE = (255, 81, 35)
WHITE = (243, 246, 252)


def arc(x, y, r, start, end):
    """Points on a circle, in degrees clockwise from the right."""
    steps = 48
    angles = (radians(start + (end - start) * i / steps) for i in range(steps + 1))
    return [(x + r * cos(a), y + r * sin(a)) for a in angles]


# Outlines measured on the 1024 px logo. The mark fills 256 to 768 both ways.
Z = [
    *arc(724, 300, 44, -90, 45),
    (427, 667),
    (533, 667),
    (613, 768),
    *arc(300, 724, 44, 90, 225),
    (597, 356),
    *arc(366, 250, 106, 90, 177),
    (260, 256),
]
ARROW = [
    (714, 430),
    (714, 636),
    *arc(755, 645, 9, -90, 38),
    *arc(663, 759, 9, 38, 142),
    *arc(573, 645, 9, 142, 270),
    (614, 636),
    (614, 531),
]


def draw(size, fill=None, radius=0.22):
    # Small icons need a larger mark to stay readable.
    fill = fill or (0.62 if size >= 48 else 0.74)
    scale = BIG * fill / 512
    image = Image.new("RGBA", (BIG, BIG), (*TILE, 0))
    d = ImageDraw.Draw(image)
    d.rounded_rectangle((0, 0, BIG - 1, BIG - 1), BIG * radius, fill=TILE)
    for outline, color in ((Z, ORANGE), (ARROW, WHITE)):
        d.polygon([tuple((v - 512) * scale + BIG / 2 for v in p) for p in outline], fill=color)
    return image.resize((size, size), Image.LANCZOS)


if __name__ == "__main__":
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = {s: draw(s) for s in sizes}
    images[256].save(
        OUT / "zipline.ico",
        sizes=[(s, s) for s in sizes],
        append_images=[images[s] for s in sizes[:-1]],
    )
    images[256].save(OUT / "zipline.png", optimize=True)
    images[40].save(OUT / "mark.png", optimize=True)
    (OUT / "tray.rgba").write_bytes(images[32].tobytes())
