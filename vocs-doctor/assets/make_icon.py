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

    # A plus, as on a first aid kit, with a tick in it: looked at, and fine.
    arm, long = n * (0.32 if small else 0.27), n * (0.76 if small else 0.68)
    middle = n / 2
    bars = [
        (middle - arm / 2, middle - long / 2, middle + arm / 2, middle + long / 2),
        (middle - long / 2, middle - arm / 2, middle + long / 2, middle + arm / 2),
    ]
    plus = Image.new("L", (n, n))
    pen = ImageDraw.Draw(plus)
    for bar in bars:
        pen.rounded_rectangle(bar, radius=n * 0.07, fill=255)
    out = Image.alpha_composite(out, Image.composite(
        Image.new("RGBA", (n, n), (*FILL, 255) if small else (*FILL, 120)),
        Image.new("RGBA", (n, n)),
        plus,
    ))
    if small:
        return out.resize((size, size), Image.LANCZOS)

    pen = ImageDraw.Draw(out)
    width = round(n * 0.085)
    points = [(n * 0.33, n * 0.52), (n * 0.45, n * 0.64), (n * 0.69, n * 0.37)]
    pen.line(points, fill=LINE, width=width, joint="curve")
    for x, y in (points[0], points[-1]):
        r = width / 2
        pen.ellipse((x - r, y - r, x + r, y + r), fill=LINE)
    return out.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save(HERE / "icon.png")
images[-1].save(HERE / "icon.ico", append_images=images[:-1], sizes=[(s, s) for s in SIZES])
