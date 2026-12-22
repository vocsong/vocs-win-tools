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


def draw(size: int) -> Image.Image:
    n = size * OVER
    shade = Image.new("RGBA", (1, n))
    for y in range(n):
        t = y / (n - 1)
        shade.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)) + (255,))
    shade = shade.resize((n, n))
    shape = Image.new("L", (n, n))
    ImageDraw.Draw(shape).rounded_rectangle((0, 0, n - 1, n - 1), radius=n * 0.22, fill=255)
    out = Image.new("RGBA", (n, n))
    out.paste(shade, mask=shape)

    # A magnifying glass.
    width = max(n * 0.085, 1.8 * OVER)
    x, y, r = n * 0.44, n * 0.44, n * 0.23
    wash = Image.new("RGBA", (n, n))
    ImageDraw.Draw(wash).ellipse((x - r, y - r, x + r, y + r), fill=(*FILL, 90))
    out = Image.alpha_composite(out, wash)
    pen = ImageDraw.Draw(out)
    ring = r + width / 2
    pen.ellipse((x - ring, y - ring, x + ring, y + ring), outline=LINE, width=round(width))
    start, end = x + r * 0.78, n * 0.79
    pen.line((start, start, end, end), fill=LINE, width=round(width * 1.15))
    cap = width * 1.15 / 2
    pen.ellipse((end - cap, end - cap, end + cap, end + cap), fill=LINE)
    return out.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save(HERE / "icon.png")
images[-1].save(HERE / "icon.ico", append_images=images[:-1], sizes=[(s, s) for s in SIZES])
