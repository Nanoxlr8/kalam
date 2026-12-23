#!/usr/bin/env python3
"""Draws every icon of Kalam: `python3 assets/make_icons.py` (needs Pillow).

The mark is three voice bars and a text caret. Each size is laid out on its own pixel grid, so nothing is blurred by scaling.
"""
import io
import pathlib
import struct

from PIL import Image, ImageDraw

HERE = pathlib.Path(__file__).parent
OVER = 16  # supersampling

# Same colours as the main window.
TILE, WHITE = (10, 122, 112), (255, 255, 255)
INK_ON_DARK, INK_ON_LIGHT = (236, 241, 239), (22, 32, 29)
RED_ON_DARK, RED_ON_LIGHT, INK_ON_RED = (255, 138, 125), (192, 43, 32), (44, 8, 5)

# size: (bar width, x of the three bars, their heights, x of the caret, its height, width of its serifs, serif thickness)
# The numbers are whole pixels; the mark is centred vertically.
TILE_GRID = {
    16: (2, (2, 5, 8), (4, 8, 4), 12, 10, 4, 1),
    20: (2, (3, 6, 9), (4, 10, 6), 14, 12, 4, 1),
    24: (2, (4, 8, 12), (6, 12, 8), 17, 14, 6, 2),
    28: (2, (5, 9, 13), (6, 14, 8), 20, 16, 6, 2),
    32: (3, (5, 10, 15), (8, 16, 10), 22, 18, 7, 2),
    40: (3, (6, 12, 18), (8, 18, 12), 28, 22, 9, 3),
    48: (4, (8, 15, 22), (10, 22, 14), 33, 26, 10, 3),
}
GLYPH_GRID = {
    16: (2, (1, 4, 7), (4, 10, 6), 12, 14, 4, 1),
    20: (2, (1, 5, 9), (4, 12, 6), 15, 16, 6, 2),
    24: (2, (2, 6, 10), (6, 14, 8), 18, 20, 6, 2),
    28: (3, (2, 7, 12), (6, 16, 10), 21, 22, 7, 2),
    32: (3, (2, 8, 14), (8, 20, 12), 24, 26, 9, 3),
    40: (4, (3, 10, 17), (10, 24, 14), 30, 32, 10, 3),
    48: (4, (4, 12, 20), (12, 28, 16), 36, 38, 12, 4),
}


def scaled(row, k):
    return [[v * k for v in part] if isinstance(part, tuple) else part * k for part in row]


def mark(draw, size, grid, colour):
    w, bars, heights, caret, tall, wide, thick = grid.get(size) or scaled(grid[48], size / 48)

    def bar(x, y, bw, bh):
        round_by = min(bw, bh) / 2 if min(bw, bh) > 1 else 0
        box = [x * OVER, y * OVER, (x + bw) * OVER - 1, (y + bh) * OVER - 1]
        draw.rounded_rectangle(box, round_by * OVER, fill=colour)

    for x, h in zip(bars, heights):
        bar(x, (size - h) / 2, w, h)
    top = (size - tall) / 2
    bar(caret, top, w, tall)
    left = caret + w / 2 - wide / 2
    bar(left, top, wide, thick)
    bar(left, top + tall - thick, wide, thick)


def picture(size, grid, ink, tile=None, alpha=1.0):
    big = Image.new("RGBA", (size * OVER, size * OVER), (*(tile or ink), 0))
    draw = ImageDraw.Draw(big)
    if tile:
        draw.rounded_rectangle([0, 0, size * OVER - 1, size * OVER - 1], size * OVER * 0.25, fill=(*tile, 255))
    mark(draw, size, grid, (*ink, 255))
    # Averaging must not mix in the colour of transparent pixels.
    small = big.convert("RGBa").resize((size, size), Image.Resampling.BOX).convert("RGBA")
    if alpha < 1:
        small.putalpha(small.getchannel("A").point(lambda a: round(a * alpha)))
    return small


def png(image):
    out = io.BytesIO()
    image.save(out, "PNG", optimize=True)
    return out.getvalue()


def bmp(image):
    """The classic form: a bottom-up 32-bit bitmap and an (unused) 1-bit mask."""
    w, h = image.size
    pixels = image.transpose(Image.Transpose.FLIP_TOP_BOTTOM).tobytes("raw", "BGRA")
    mask = bytes(((w + 31) // 32 * 4) * h)
    return struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, len(pixels), 0, 0, 0, 0) + pixels + mask


def write_ico(name, images, classic_up_to=0):
    blobs = [bmp(i) if i.width <= classic_up_to else png(i) for i in images]
    head, offset = struct.pack("<HHH", 0, 1, len(images)), 6 + 16 * len(images)
    for image, blob in zip(images, blobs):
        side = image.width % 256  # 0 means 256
        head += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    (HERE / name).write_bytes(head + b"".join(blobs))


def main():
    # Explorer, the taskbar and the installer read small sizes in the classic form everywhere.
    app = [picture(s, TILE_GRID, WHITE, TILE) for s in (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)]
    write_ico("kalam.ico", app, classic_up_to=48)
    tray = {
        # On a dark taskbar, on a light taskbar.
        "tray-dark.ico": dict(ink=INK_ON_DARK),
        "tray-light.ico": dict(ink=INK_ON_LIGHT),
        "tray-rec-dark.ico": dict(ink=INK_ON_RED, tile=RED_ON_DARK),
        "tray-rec-light.ico": dict(ink=WHITE, tile=RED_ON_LIGHT),
        "tray-off-dark.ico": dict(ink=INK_ON_DARK, alpha=0.42),
        "tray-off-light.ico": dict(ink=INK_ON_LIGHT, alpha=0.42),
    }
    for name, look in tray.items():
        grid = TILE_GRID if look.get("tile") else GLYPH_GRID
        write_ico(name, [picture(s, grid, **look) for s in (16, 20, 24, 28, 32, 40, 48)])


if __name__ == "__main__":
    main()
