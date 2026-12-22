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
FILL = (36, 104, 184)
PAGE = (236, 242, 250)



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

    # A folder, with the page inside it looking out.
    edge = 0.14 if small else 0.2
    left, right = n * edge, n * (1 - edge)
    top, bottom = n * (edge + 0.06), n * (1 - edge - 0.04)
    r = n * 0.06
    pen = ImageDraw.Draw(out)
    pen.rounded_rectangle((left, top, left + (right - left) * 0.48, top + n * 0.2), radius=r, fill=FILL)
    pen.rounded_rectangle((left, top + n * 0.09, right, bottom), radius=r, fill=FILL)
    if not small:
        pen.rounded_rectangle((left + n * 0.07, top + n * 0.16, right - n * 0.07, bottom), radius=r * 0.6, fill=PAGE)
    pen.rounded_rectangle((left, top + n * (0.2 if small else 0.27), right, bottom), radius=r, fill=LINE)
    return out.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save(HERE / "icon.png")
images[-1].save(HERE / "icon.ico", append_images=images[:-1], sizes=[(s, s) for s in SIZES])
