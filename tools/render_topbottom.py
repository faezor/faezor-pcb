#!/usr/bin/env python3
"""Both sides of the board in one picture, for the final look before a board is called done:
run/out/render_top.png and render_bottom.png (tools/render3d.sh), cut to the board, side by side or one above the
other - whichever shows the board bigger - at most 2000 px a side, as run/out/render_topbottom.png.

  python3 tools/render_topbottom.py [run/out] [prefix]     # TOPBOTTOM_OK run/out/render_topbottom.png ...

One image instead of two keeps a look cheap; 2000 px is the most an image may have once a conversation holds many
images, and the renders are not enlarged (the silkscreen stays as sharp as KiCad drew it). The bottom render is seen
from below, as the board lies when turned over: bottom-side text reads normally there.
"""
import os, sys

from PIL import Image, ImageChops, ImageDraw, ImageFont

MAX = 2000      # px, longest side of the result
PAD = 16        # px between and around the pictures
BG = (255, 255, 255)
INK = (40, 40, 40)


def _font(size):
    for f in ("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
              "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
              "/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/Library/Fonts/Arial.ttf"):
        if os.path.exists(f):
            return ImageFont.truetype(f, size)
    try:
        return ImageFont.load_default(size=size)
    except TypeError:  # Pillow < 10.1
        return ImageFont.load_default()


def board_only(im):
    """the render cut to what is drawn: its transparent background (kicad-cli pcb render), or else a plain background
    the colour of the corner, trimmed away; a few px of margin kept"""
    im = im.convert("RGBA")
    box = im.getchannel("A").getbbox()
    if box is None or box == (0, 0) + im.size:
        rgb = im.convert("RGB")
        bg = Image.new("RGB", im.size, rgb.getpixel((0, 0)))
        box = ImageChops.difference(rgb, bg).convert("L").point(lambda v: 255 if v > 12 else 0).getbbox()
    if box is None:
        box = (0, 0) + im.size
    m = 6
    box = (max(0, box[0] - m), max(0, box[1] - m), min(im.width, box[2] + m), min(im.height, box[3] + m))
    flat = Image.new("RGB", im.size, BG)
    flat.paste(im, mask=im.getchannel("A"))
    return flat.crop(box)


def layout(a, b, label_h):
    """(scale, side_by_side) with the larger scale, never above 1"""
    best = None
    for side in (True, False):
        if side:
            w = a.width + b.width + 3 * PAD
            h = max(a.height, b.height) + label_h + 2 * PAD
        else:
            w = max(a.width, b.width) + 2 * PAD
            h = a.height + b.height + 2 * label_h + 3 * PAD
        s = min(1.0, MAX / w, MAX / h)
        if best is None or s > best[0] + 1e-9:
            best = (s, side)
    return best


def stitch(top, bottom):
    """the combined picture (PIL image) of two renders"""
    a, b = board_only(top), board_only(bottom)
    label_h = 34
    s, side = layout(a, b, label_h)
    if s < 1.0:
        a = a.resize((max(1, round(a.width * s)), max(1, round(a.height * s))), Image.LANCZOS)
        b = b.resize((max(1, round(b.width * s)), max(1, round(b.height * s))), Image.LANCZOS)
    font = _font(22)
    if side:
        W, H = a.width + b.width + 3 * PAD, max(a.height, b.height) + label_h + 2 * PAD
        spots = ((PAD, PAD), (2 * PAD + a.width, PAD))
    else:
        W, H = max(a.width, b.width) + 2 * PAD, a.height + b.height + 2 * label_h + 3 * PAD
        spots = ((PAD, PAD), (PAD, 2 * PAD + label_h + a.height))
    out = Image.new("RGB", (min(W, MAX), min(H, MAX)), BG)
    d = ImageDraw.Draw(out)
    for im, (x, y), name in ((a, spots[0], "TOP"), (b, spots[1], "BOTTOM (seen from below)")):
        d.text((x, y + 4), name, fill=INK, font=font)
        out.paste(im, (x, y + label_h))
    return out, s, side


def main(argv):
    out_dir = argv[0] if argv else os.path.join(os.environ.get("PCB_WS", "."), "run", "out")
    pfx = argv[1] if len(argv) > 1 else "render"
    src = [os.path.join(out_dir, f"{pfx}_{side}.png") for side in ("top", "bottom")]
    missing = [p for p in src if not os.path.exists(p)]
    if missing:
        print(f"TOPBOTTOM_FAIL missing {', '.join(missing)} (tools/render3d.sh renders them)")
        return 1
    img, s, side = stitch(Image.open(src[0]), Image.open(src[1]))
    dst = os.path.join(out_dir, f"{pfx}_topbottom.png")
    img.save(dst, optimize=True)
    print(f"TOPBOTTOM_OK {dst} {img.width}x{img.height} px, {'side by side' if side else 'one above the other'}, "
          f"renders at {s:.2f} x, {os.path.getsize(dst) // 1024} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
