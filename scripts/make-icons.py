"""Draws Zipline's icon files from the logo's shapes. Needs Pillow.

Run from the repository root: python scripts/make-icons.py
"""

from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

OUT = Path("crates/zipline/assets")
BIG = 2048
WHITE = (245, 246, 250)
BLUE = (75, 171, 251), (51, 118, 255)
LINE = (125, 146, 181), (70, 84, 114)
TILE = (17, 19, 24, 255)

# Outlines measured on the 1254 px logo: x, y, corner radius.
TOP = [(490, 446, 0), (546, 390, 20), (853, 390, 22), (805, 446, 0)]
DIAGONAL = [(692, 446, 0), (805, 446, 0), (610, 607, 0), (488, 607, 0)]
BOTTOM = [(488, 607, 0), (697, 607, 0), (737, 660, 0), (428, 660, 20)]
ARROW = [(690, 568, 0), (836, 568, 0), (763, 657, 0)]
SPEED = [(397, 477, 583, 505), (343, 535, 495, 558)]


def rounded(points):
    """The outline with its corners replaced by curves."""
    out = []
    n = len(points)
    for i, (x, y, r) in enumerate(points):
        if not r:
            out.append((x, y))
            continue
        ends = []
        for px, py, _ in (points[i - 1], points[(i + 1) % n]):
            d = ((px - x) ** 2 + (py - y) ** 2) ** 0.5
            k = min(r * 1.5, d / 2) / d
            ends.append((x + (px - x) * k, y + (py - y) * k))
        (ax, ay), (bx, by) = ends
        for s in range(17):
            t = s / 16
            u = 1 - t
            out.append(
                (u * u * ax + 2 * u * t * x + t * t * bx, u * u * ay + 2 * u * t * y + t * t * by)
            )
    return out


def draw(size):
    speed = size >= 48
    box = (343, 390, 836, 660) if speed else (440, 390, 836, 660)
    fill = 0.74 if speed else 0.8
    scale = BIG * fill / (box[2] - box[0])
    dx = BIG / 2 - (box[0] + box[2]) / 2 * scale
    dy = BIG / 2 - (box[1] + box[3]) / 2 * scale

    def at(p):
        return p[0] * scale + dx, p[1] * scale + dy

    image = Image.new("RGBA", (BIG, BIG), (0, 0, 0, 0))
    ImageDraw.Draw(image).rounded_rectangle((0, 0, BIG - 1, BIG - 1), BIG * 0.22, fill=TILE)

    def paint(shape, colors):
        mask = Image.new("L", (BIG, BIG), 0)
        shape(ImageDraw.Draw(mask))
        left, _, right, _ = mask.getbbox()
        a, b = colors
        ramp = Image.new("RGB", (right - left, 1))
        for x in range(right - left):
            t = x / (right - left)
            ramp.putpixel((x, 0), tuple(round(p + (q - p) * t) for p, q in zip(a, b)))
        layer = Image.new("RGB", (BIG, BIG))
        layer.paste(ramp.resize((right - left, BIG)), (left, 0))
        image.paste(layer, (0, 0), ImageChops.multiply(mask, image.getchannel("A")))

    if speed:
        for x0, y0, x1, y1 in SPEED:
            paint(
                lambda d: d.rounded_rectangle(
                    (*at((x0, y0)), *at((x1, y1))), (y1 - y0) / 2 * scale, fill=255
                ),
                LINE,
            )
    for outline, colors in (
        (TOP, (WHITE, WHITE)),
        (BOTTOM, (WHITE, WHITE)),
        (DIAGONAL, BLUE),
        (ARROW, BLUE),
    ):
        points = [at(p) for p in rounded(outline)]
        paint(lambda d: d.polygon(points, fill=255), colors)
    return image.resize((size, size), Image.LANCZOS)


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
