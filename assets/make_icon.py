#!/usr/bin/env python3
"""Render the app icon: a yagura (櫓, a Japanese lookout tower) whose cabin
glows with a shell prompt.

    assets/icon.png  1024x1024 on the macOS icon grid
    assets/icon.ico  16-256px for Windows: the rounded square fills the canvas,
                     and sizes up to 32px use a simplified tower
    assets/wizard-small.png  the same at 147px for the installer's wizard pages

Drawn at 4x and downsampled for antialiasing. Needs Pillow and numpy:
    python3 assets/make_icon.py
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

S = 4  # supersampling factor
N = 1024 * S

BG_TOP = (36, 44, 82)
BG_BOTTOM = (12, 15, 32)
AMBER = (247, 172, 52)
GLOW = (255, 196, 92)
CABIN = (20, 24, 46)

ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
SMALL_MAX = 32  # taskbar / title bar sizes, drawn with tower(small=True)


def p(*xy):
    """Scale 1024-space coordinates to the supersampled canvas."""
    return [v * S for v in xy]


def background():
    # macOS icon grid: an 824px rounded square centered on the 1024 canvas.
    t = np.linspace(0.0, 1.0, N)[:, None, None]
    grad = (np.array(BG_TOP) * (1 - t) + np.array(BG_BOTTOM) * t).astype(np.uint8)
    grad = np.broadcast_to(grad, (N, N, 3))
    img = Image.fromarray(np.ascontiguousarray(grad), "RGB").convert("RGBA")
    mask = Image.new("L", (N, N), 0)
    ImageDraw.Draw(mask).rounded_rectangle(p(100, 100, 924, 924), radius=185 * S, fill=255)
    out = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    out.paste(img, (0, 0), mask)
    return out


def tower(d, small=False):
    # At small sizes the cross bracing only smears the legs into a solid
    # block, so drop it (and the finial) and thicken the remaining strokes.
    w = 33 * S if small else 22 * S
    # Legs, splayed outward toward the ground.
    d.line(p(372, 560, 318, 812), fill=AMBER, width=w)
    d.line(p(652, 560, 706, 812), fill=AMBER, width=w)
    if small:
        d.line(p(340, 724, 684, 724), fill=AMBER, width=24 * S)
    else:
        # Tie beams and cross bracing in two tiers.
        d.line(p(352, 682, 672, 682), fill=AMBER, width=16 * S)
        d.line(p(332, 788, 692, 788), fill=AMBER, width=16 * S)
        for (x0, y0, x1, y1) in [(372, 566, 664, 682), (652, 566, 360, 682),
                                 (360, 682, 692, 788), (664, 682, 332, 788)]:
            d.line(p(x0, y0, x1, y1), fill=AMBER, width=10 * S)
    # Railing platform.
    d.rounded_rectangle(p(318, 528, 706, 562), radius=6 * S, fill=AMBER)
    # Cabin.
    d.rectangle(p(358, 372, 666, 528), fill=CABIN, outline=AMBER,
                width=27 * S if small else 18 * S)
    # Hipped roof with upturned eaves.
    d.polygon(p(470, 232, 554, 232, 704, 344, 760, 352, 742, 382,
                282, 382, 264, 352, 320, 344), fill=AMBER)
    if not small:
        # Finial.
        d.ellipse(p(498, 196, 526, 224), fill=AMBER)


def prompt_glow(small=False):
    # A `>_` prompt lit inside the cabin, with a soft halo.
    layer = Image.new("RGBA", (N, N), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    d.line(p(438, 418, 482, 450, 438, 482), fill=GLOW,
           width=25 * S if small else 18 * S, joint="curve")
    d.rounded_rectangle(p(502, 466 if small else 470, 584, 486), radius=4 * S, fill=GLOW)
    halo = layer.filter(ImageFilter.GaussianBlur(16 * S))
    return Image.alpha_composite(halo, layer)


def compose(small=False):
    img = background()
    tower(ImageDraw.Draw(img), small)
    return Image.alpha_composite(img, prompt_glow(small))


def main():
    full = compose()
    png = Path(__file__).with_name("icon.png")
    full.resize((1024, 1024), Image.LANCZOS).save(png)
    print(png)

    # Windows icons have no grid margin: crop to the rounded square.
    box = p(100, 100, 924, 924)
    full, small = full.crop(box), compose(small=True).crop(box)
    frames = [(small if s <= SMALL_MAX else full).resize((s, s), Image.LANCZOS)
              for s in ICO_SIZES]
    ico = Path(__file__).with_name("icon.ico")
    frames[-1].save(ico, sizes=[(s, s) for s in ICO_SIZES], append_images=frames[:-1])
    print(ico)

    # Inno Setup's own default WizardSmallImageFile is 147px.
    wizard = Path(__file__).with_name("wizard-small.png")
    full.resize((147, 147), Image.LANCZOS).save(wizard)
    print(wizard)


if __name__ == "__main__":
    main()
