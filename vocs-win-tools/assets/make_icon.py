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

    # Four tools, one of them in use.
    gap, side = n * 0.075, n * 0.25
    start = (n - 2 * side - gap) / 2
    for row in range(2):
        for column in range(2):
            x, y = start + column * (side + gap), start + row * (side + gap)
            on = (row, column) == (0, 1)
            tile = Image.new("RGBA", (n, n))
            ImageDraw.Draw(tile).rounded_rectangle(
                (x, y, x + side, y + side),
                radius=side * 0.28,
                fill=LINE if on else (*FILL, 110),
            )
            out = Image.alpha_composite(out, tile)
    return out.resize((size, size), Image.LANCZOS)


images = [draw(s) for s in SIZES]
images[-1].save(HERE / "icon.png")
images[-1].save(HERE / "icon.ico", append_images=images[:-1], sizes=[(s, s) for s in SIZES])
