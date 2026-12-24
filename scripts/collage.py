#!/usr/bin/env python3
"""The README's images, put together from the screenshot example's output.

    scripts/collage.py <shots dir> <out dir>

Reads the PNGs `cargo run -p wrat --release --example shots` wrote (and its
`frames/` from `--take`), writes hero.png, meeting.png, history.png,
themes.png and recording.gif. scripts/shots.sh runs both. Needs Pillow.
"""

import os
import sys

from PIL import Image, ImageChops, ImageDraw, ImageFilter

SHOTS, OUT = sys.argv[1], sys.argv[2]
os.makedirs(OUT, exist_ok=True)

BACKDROP = (13, 12, 18)
# The mark's four colours: pink, amber, green, blue.
PINK, AMBER, GREEN, BLUE = (255, 79, 139), (255, 176, 46), (61, 220, 132), (77, 157, 255)


def shot(name):
    return Image.open(os.path.join(SHOTS, name + ".png")).convert("RGBA")


def fit(im, width):
    return im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)


def backdrop(w, h, blobs):
    """Near-black with soft pools of colour: (x, y, radius, colour, strength),
    x and radius as shares of the width, y of the height."""
    bg = Image.new("RGB", (w, h), BACKDROP)
    glow = Image.new("RGB", (w, h), (0, 0, 0))
    d = ImageDraw.Draw(glow)
    for x, y, r, c, k in blobs:
        cx, cy, rr = x * w, y * h, r * w
        d.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), fill=tuple(int(v * k) for v in c))
    glow = glow.filter(ImageFilter.GaussianBlur(w * 0.09))
    return ImageChops.add(bg, glow).convert("RGBA")


def save(im, name, limit=1_500_000):
    """PNG, made smaller with a palette if it comes out over `limit`."""
    path = os.path.join(OUT, name)
    im = im.convert("RGB")
    im.save(path, optimize=True)
    if os.path.getsize(path) > limit:
        im.quantize(256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.FLOYDSTEINBERG).save(
            path, optimize=True)
    print(f"{path}: {im.width}x{im.height}, {os.path.getsize(path) // 1024} KB")


def window(name, out, blobs, width=1800):
    """One window, as large as the picture allows, on a glow of its own."""
    im = fit(shot(name), width)
    c = backdrop(width, im.height, blobs)
    c.alpha_composite(im)
    save(c, out)


# ── theme wall: every view, each in a theme of its own ─────────────────────

WALL = [
    ["wall-waterfall-spectrum", "wall-ridge-aurora", "wall-flame-ember"],
    ["wall-bars-synthwave", "wall-scope-paper", "wall-matrix-citrus"],
    ["wall-swarm-ice", "wall-plasma-custom", "wall-rings-magma"],
    ["wall-lissa-rose", "wall-duo-moss", "wall-warp-graphite"],
]


def themes(width=2000):
    tw = width // 3
    th = fit(shot(WALL[0][0] + ".framed"), tw).height
    c = backdrop(width, th * len(WALL), [
        (0.1, 0.1, 0.2, PINK, 0.35), (0.9, 0.3, 0.2, BLUE, 0.35),
        (0.2, 0.8, 0.2, GREEN, 0.3), (0.85, 0.95, 0.2, AMBER, 0.3)])
    for y, row in enumerate(WALL):
        for x, name in enumerate(row):
            c.alpha_composite(fit(shot(name + ".framed"), tw), (x * tw, y * th))
    save(c, "themes.png")


# ── a whole take, looping ──────────────────────────────────────────────────

def animation(width=900, limit=5_000_000):
    folder = os.path.join(SHOTS, "frames")
    names = sorted(n for n in os.listdir(folder) if n.endswith(".framed.png"))
    first = fit(Image.open(os.path.join(folder, names[0])).convert("RGBA"), width)
    glow = backdrop(*first.size, [(0.1, 0.1, 0.2, PINK, 0.4), (0.9, 0.9, 0.2, BLUE, 0.4)])
    flat = []
    for n in names:
        im = glow.copy()
        im.alpha_composite(fit(Image.open(os.path.join(folder, n)).convert("RGBA"), width))
        flat.append(im.convert("RGB"))
    # One palette for every frame, so the colours do not flicker.
    pal = flat[len(flat) // 2].quantize(255, method=Image.Quantize.MEDIANCUT)
    gif = [im.quantize(palette=pal, dither=Image.Dither.NONE) for im in flat]
    path = os.path.join(OUT, "recording.gif")
    # Frames are named by their tick, 30 a second.
    every = int(names[1][:4]) - int(names[0][:4])
    gif[0].save(path, save_all=True, append_images=gif[1:], duration=round(1000 * every / 30),
                loop=0, optimize=True, disposal=1)
    print(f"{path}: {len(gif)} frames, {os.path.getsize(path) // 1024} KB")
    if os.path.getsize(path) > limit:
        sys.exit("recording.gif is over the limit: fewer frames or a smaller width")


window("readme-hero.framed", "hero.png", [
    (0.05, 0.1, 0.2, PINK, 0.55), (0.95, 0.15, 0.2, BLUE, 0.55),
    (0.9, 0.95, 0.18, GREEN, 0.4), (0.15, 0.95, 0.15, AMBER, 0.35)])
window("readme-meeting.framed", "meeting.png", [
    (0.05, 0.1, 0.2, AMBER, 0.5), (0.95, 0.9, 0.2, PINK, 0.45)])
window("readme-history.framed", "history.png", [
    (0.05, 0.9, 0.2, GREEN, 0.45), (0.95, 0.1, 0.2, BLUE, 0.5)])
themes()
animation()
