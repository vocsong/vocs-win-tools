"""Draws the app icon. Needs Pillow. Run it again after changing the shape:

    python assets/make_icon.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).parent
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
OVER = 8  # Drawn larger, then scaled down, for smooth edges.

TOP, BOTTOM = (38, 43, 54), (18, 20, 26)
LINE = (77, 163, 255)
FILL = (51, 140, 237)

# A quiet stretch, a spike and back, as shares of the drawing area. The small sizes only have
# room for the spike.
DETAILED = [(0, 0.62), (0.2, 0.62), (0.34, 0.78), (0.52, 0.06), (0.68, 0.9), (0.8, 0.5), (1, 0.5)]
SIMPLE = [(0, 0.66), (0.26, 0.66), (0.5, 0.08), (0.74, 0.66), (1, 0.66)]


def draw(size: int) -> Image.Image:
    n = size * OVER
    small = size <= 24
    shade = Image.new("RGBA", (1, n))
    for y in range(n):
        t = y / (n - 1)
        shade.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)) + (255,))
    shade = shade.resize((n, n))
    shape = Image.new("L", (n, n))
    ImageDraw.Draw(shape).rounded_rectangle((0, 0, n - 1, n - 1), radius=n * 0.22, fill=255)
    out = Image.new("RGBA", (n, n))
    out.paste(shade, mask=shape)

    left, right = n * (0.1 if small else 0.14), n * (0.9 if small else 0.86)
    top, bottom = n * 0.18, n * 0.84
    points = [
        (left + x * (right - left), top + y * (bottom - top))
        for x, y in (SIMPLE if small else DETAILED)
    ]
    wash = Image.new("RGBA", (n, n))
    ImageDraw.Draw(wash).polygon([(left, bottom), *points, (right, bottom)], fill=(*FILL, 90))
    out = Image.alpha_composite(out, wash)

    pen = ImageDraw.Draw(out)
    width = round(max(n * 0.075, 1.7 * OVER))
    pen.line(points, fill=LINE, width=width, joint="curve")
    for x, y in (points[0], points[-1]):
        r = width / 2
        pen.ellipse((x - r, y - r, x + r, y + r), fill=LINE)
    return out.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save(HERE / "icon.png")
images[-1].save(HERE / "icon.ico", append_images=images[:-1], sizes=[(s, s) for s in SIZES])
