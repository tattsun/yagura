#!/usr/bin/env python3
"""Draw the app icon: a watchman. The roof of a yagura (櫓, a Japanese lookout
tower) is his hat, and its two lit windows, shaped like block cursors, are his
eyes. They sit a little to the right: he is looking sideways.

    assets/icon.png  1024x1024 on the macOS icon grid
    assets/icon-16.png, icon-32.png, icon-64.png  the same at the sizes that
                     macos/bundle.sh does not scale down from icon.png
    assets/icon-48.png, icon-128.png, icon-256.png, icon-512.png  the same at the
                     other sizes that linux/package.sh takes
    assets/icon.ico  16-256px for Windows: the tile fills the canvas
    assets/wizard-small.png  the same at 147px for the installer's wizard pages

Every size is drawn on its own. Up to 64px, all that is straight and level is on
whole pixels, so that the eyes are sharp and stay apart.

This script is the only source of the images: change it and run it again. Needs
Pillow and numpy, and makes the same files every time:
    python3 assets/make_icon.py
"""

from pathlib import Path
from typing import NamedTuple

import numpy as np
from PIL import Image

HERE = Path(__file__).parent
SAMPLES = 8  # per pixel in each direction, for antialiasing

SKY = (120, 197, 214)
WALL = (29, 24, 38)
EYES = (255, 208, 131)
ROOF = (65, 55, 90)

# File, width of the tile, width of the canvas. Apple's grid has a tile of 824px on
# a canvas of 1024px. The small ones are the nearest that start on a pixel, but at
# 16px, where 12 would be nearer than 14, there would be too little to see.
MAC = [
    ("icon.png", 824, 1024),
    ("icon-16.png", 14, 16),
    ("icon-32.png", 26, 32),
    ("icon-64.png", 52, 64),
]
# Icons that are square take up as much of the canvas on GNOME as on macOS.
LINUX = [
    ("icon-48.png", 38, 48),
    ("icon-128.png", 104, 128),
    ("icon-256.png", 206, 256),
    ("icon-512.png", 412, 512),
]
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
WIZARD = 147  # Inno Setup's own default WizardSmallImageFile

# The radius of the tile's corners, as a part of its width: 185.4 of 824px, the shape
# of icons since macOS 11, and the same on Windows. macOS 26 has a rounder tile and
# cuts icons of this shape to it, but one that does not look like a tile it makes
# smaller and puts on a gray one. So leave no gap that it could find: no rounder
# corners than these, and nothing translucent, such as a shadow.
# https://developer.apple.com/videos/play/wwdc2025/220
CORNER = 185.4 / 824


class Watchman(NamedTuple):
    """Where he is on a tile, in pixels from its top left corner. The right half
    mirrors the left one, which is given here. Only the eyes are not the same."""

    ridge: tuple  # x, y: the top of the roof
    tip: tuple  # x, y: the upper end of the eaves
    lip: tuple  # x, y: the lower end of the eaves
    brim: tuple  # x, y: from here to the middle, the roof's lower edge is level
    wall: tuple  # x, y, x, y: two points on the outer edge of the wall
    eyes: tuple  # x of the left one, x of the right one, width, y of the lower end


# As he was designed.
DESIGN = 824
WATCHMAN = Watchman(
    ridge=(338, 96), tip=(28, 370), lip=(52.5, 440), brim=(412, 490),
    wall=(150, 400, 88, 900), eyes=(296, 488, 96, 666),
)

# Where rounding is not enough, by the width of the tile: the eyes would be only 1
# or 2 pixels apart. The wall is upright on the two smallest: a slope would blur it,
# and the tile's corners would cut off its foot.
BY_HAND = {
    14: Watchman(ridge=(6, 2), tip=(1, 5.85), lip=(1.5, 7), brim=(2, 8),
                 wall=(2, 8, 2, 14), eyes=(4, 9, 2, 12)),
    16: Watchman(ridge=(6, 2), tip=(1, 6.8), lip=(1.5, 8), brim=(3, 9),
                 wall=(3, 9, 3, 16), eyes=(5, 10, 2, 13)),
    24: Watchman(ridge=(10, 3), tip=(1, 10.7), lip=(1.5, 12), brim=(4, 14),
                 wall=(4, 14, 3, 24), eyes=(8, 15, 3, 19)),
}


def watchman(width):
    """The watchman for a tile of this many pixels."""
    if width in BY_HAND:
        return BY_HAND[width]
    k = width / DESIGN
    man = Watchman(*(tuple(v * k for v in field) for field in WATCHMAN))
    if width > 64:
        return man
    ridge, tip, lip, brim, eyes = (
        tuple(round(v) for v in field)
        for field in (man.ridge, man.tip, man.lip, man.brim, man.eyes))
    # The slope of the roof is lowest just before the tip, which is a little higher:
    # it is the lowest point that goes on a pixel.
    tip = (tip[0], ridge[1] + (tip[1] - ridge[1]) / 1.04)
    # Level above both eyes, or their upper ends would be blurred.
    brim = (width - eyes[1] - eyes[2], brim[1])
    return Watchman(ridge, tip, lip, brim, man.wall, eyes)


def curve(*points):
    """Points on the Bezier curve with these control points."""
    t = np.linspace(0, 1, 129)[:, None]
    points = [np.array(point, float) for point in points]
    while len(points) > 1:
        points = [a + (b - a) * t for a, b in zip(points, points[1:])]
    return points[0]


def mirrored(width, *left):
    """The outline whose left half goes through these points, from the top down."""
    left = np.concatenate([np.atleast_2d(points) for points in left])
    return np.concatenate([left, (left * (-1, 1) + (width, 0))[::-1]])


def tile_outline(width):
    # The rounded corner of Apple's UIBezierPath, for a radius of 1. It bends more
    # slowly at both ends than an arc, and so begins further from the corner.
    bend = curve((1.5287, 0), (1.0885, 0), (0.8684, 0), (0.6315, 0.0749))
    turn = curve((0.6315, 0.0749), (0.3728, 0.1691), (0.1691, 0.3728), (0.0749, 0.6315))
    top = np.concatenate([bend, turn, bend[::-1, ::-1]]) * CORNER * width
    return mirrored(width, top, (top * (1, -1) + (0, width))[::-1])


def roof_outline(width, man):
    (x0, y0), (x1, y1), (x2, y2), (x3, y3) = man.ridge, man.tip, man.lip, man.brim
    slope = curve(man.ridge,
                  (x0 + (x1 - x0) * 0.26, y0 + (y1 - y0) * 0.8515),
                  (x0 + (x1 - x0) * 0.62, y0 + (y1 - y0) * 1.1588),
                  man.tip)
    return mirrored(width, slope, curve(man.lip, (x2 + (x3 - x2) * 0.3377, y3), man.brim))


def eye_outline(x, top, width, bottom):
    return np.array([(x, top), (x + width, top), (x + width, bottom), (x, bottom)], float)


def inside(outline, width):
    """Which samples of a tile are inside an outline."""
    n = width * SAMPLES
    a = outline * SAMPLES - 0.5  # the middle of a sample is at a whole number
    b = np.roll(a, -1, axis=0)
    samples = np.zeros((n, n), bool)
    for y in range(n):
        crosses = (a[:, 1] <= y) != (b[:, 1] <= y)
        (ax, ay), (bx, by) = a[crosses].T, b[crosses].T
        xs = np.ceil(np.sort(ax + (y - ay) * (bx - ax) / (by - ay)))
        xs = xs.clip(0, n).astype(int)
        for start, end in zip(xs[::2], xs[1::2]):
            samples[y, start:end] = True
    return samples


def draw(width, canvas=None):
    """The icon, with a tile of `width` pixels in the middle of the canvas."""
    man = watchman(width)
    left, right, eye, bottom = man.eyes
    top = man.lip[1]  # behind the roof
    layers = [
        (WALL, mirrored(width, man.wall[:2], man.wall[2:])),
        (EYES, eye_outline(left, top, eye, bottom)),
        (EYES, eye_outline(right, top, eye, bottom)),
        (ROOF, roof_outline(width, man)),
    ]
    colors = [SKY, WALL, EYES, ROOF]
    samples = np.zeros((width * SAMPLES, width * SAMPLES), np.uint8)  # in colors
    for color, outline in layers:
        samples[inside(outline, width)] = colors.index(color)
    samples[~inside(tile_outline(width), width)] = len(colors)  # none

    # How much of each pixel has each color.
    samples = samples.reshape(width, SAMPLES, width, SAMPLES)
    parts = np.stack([(samples == i).mean(axis=(1, 3)) for i in range(len(colors))], axis=-1)
    alpha = parts.sum(axis=-1, keepdims=True)
    rgb = parts @ np.array(colors, float) / np.where(alpha > 0, alpha, 1)
    pixels = np.concatenate([rgb, alpha * 255], axis=-1).round().astype(np.uint8)
    margin = ((canvas or width) - width) // 2
    return Image.fromarray(np.pad(pixels, ((margin, margin), (margin, margin), (0, 0))))


def main():
    for name, width, canvas in MAC + LINUX:
        draw(width, canvas).save(HERE / name)

    frames = [draw(size) for size in ICO_SIZES]
    frames[-1].save(HERE / "icon.ico", sizes=[f.size for f in frames],
                    append_images=frames[:-1])
    draw(WIZARD).save(HERE / "wizard-small.png")


if __name__ == "__main__":
    main()
