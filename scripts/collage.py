#!/usr/bin/env python3
"""The README's images, put together from the screenshot example's output.

    scripts/collage.py <shots dir> <out dir>

Reads the PNGs `cargo run -p wrat --release --example shots` wrote (and its
`frames/` from `--frames`), writes hero.png, themes.png, tour.png and
recording.gif. scripts/shots.sh runs both. Needs Pillow.
"""

import math
import os
import sys

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

SHOTS, OUT = sys.argv[1], sys.argv[2]
os.makedirs(OUT, exist_ok=True)

BACKDROP = (13, 12, 18)
# The mark's four colours: pink, amber, green, blue.
GLOW = [(255, 79, 139), (255, 176, 46), (61, 220, 132), (77, 157, 255)]
INK = (236, 233, 242)
MUTED = (139, 135, 150)


def font(size, bold=False):
    names = (
        ["SFNSMono.ttf", "Menlo.ttc", "DejaVuSansMono-Bold.ttf", "DejaVuSansMono.ttf"]
        if bold
        else ["SFNSMono.ttf", "Menlo.ttc", "DejaVuSansMono.ttf"]
    )
    for d in ["/System/Library/Fonts", "/System/Library/Fonts/Supplemental",
              "/usr/share/fonts/truetype/dejavu", "/Library/Fonts"]:
        for n in names:
            p = os.path.join(d, n)
            if os.path.exists(p):
                return ImageFont.truetype(p, size)
    return ImageFont.load_default()


def shot(name):
    return Image.open(os.path.join(SHOTS, name + ".png")).convert("RGBA")


def fit(im, width):
    return im.resize((width, round(im.height * width / im.width)), Image.LANCZOS)


def backdrop(w, h, blobs):
    """Near-black with soft pools of colour: (x, y, radius, colour, strength),
    x, y and radius as shares of the width."""
    bg = Image.new("RGB", (w, h), BACKDROP)
    glow = Image.new("RGB", (w, h), (0, 0, 0))
    d = ImageDraw.Draw(glow)
    for x, y, r, c, k in blobs:
        cx, cy, rr = x * w, y * w, r * w
        d.ellipse((cx - rr, cy - rr, cx + rr, cy + rr), fill=tuple(int(v * k) for v in c))
    glow = glow.filter(ImageFilter.GaussianBlur(w * 0.09))
    return ImageChops.add(bg, glow)


def rounded(im, radius):
    mask = Image.new("L", im.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, im.width - 1, im.height - 1), radius, fill=255)
    out = im.convert("RGBA")
    out.putalpha(mask)
    return out


def shadow(canvas, box, radius, blur, alpha):
    x0, y0, x1, y1 = box
    layer = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    ImageDraw.Draw(layer).rounded_rectangle(box, radius, fill=(0, 0, 0, alpha))
    canvas.alpha_composite(layer.filter(ImageFilter.GaussianBlur(blur)))


def save(im, name, limit=1_000_000):
    """PNG, made smaller with a palette if it comes out over `limit`."""
    path = os.path.join(OUT, name)
    im = im.convert("RGB")
    im.save(path, optimize=True)
    if os.path.getsize(path) > limit:
        im.quantize(256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.FLOYDSTEINBERG).save(
            path, optimize=True)
    print(f"{path}: {im.width}x{im.height}, {os.path.getsize(path) // 1024} KB")


# ── hero: the record screen large, two more windows beside it ─────────────

def hero():
    W, H = 2400, 1290
    c = backdrop(W, H, [
        (0.10, 0.08, 0.20, GLOW[0], 0.50),
        (0.45, 0.55, 0.14, GLOW[1], 0.30),
        (0.92, 0.10, 0.20, GLOW[3], 0.55),
        (0.90, 0.52, 0.16, GLOW[2], 0.45),
    ]).convert("RGBA")
    for name, at in [("tour-history-synthwave.framed", (1470, 10)),
                     ("tour-settings-models-aurora.framed", (1470, 650))]:
        c.alpha_composite(fit(shot(name), 940), at)
    main = fit(shot("theme-spectrum.framed"), 1620)
    c.alpha_composite(main, (-10, (H - main.height) // 2))
    save(c, "hero.png")


# ── theme wall: the record screen in every theme and every view ────────────

THEMES = ["terminal", "magma", "aurora", "synthwave", "ember", "ice", "spectrum",
          "rose", "citrus", "graphite", "custom", "moss", "paper"]
VIEWS = [("bars", "synthwave"), ("ridge", "aurora"), ("rings", "magma"), ("duo", "moss"),
         ("lissa", "rose"), ("matrix", "citrus"), ("swarm", "ice"), ("flame", "ember"),
         ("plasma", "custom"), ("warp", "app"), ("scope", "ice")]


def themes():
    tiles = [(f"theme-{t}", t, "waterfall") for t in THEMES]
    tiles += [(f"view-{v}-{t}", "your app's colours" if t == "app" else t, v) for v, t in VIEWS]
    # Interleave so no two neighbours share a view.
    order = []
    a, b = tiles[:13], tiles[13:]
    while a or b:
        if a:
            order.append(a.pop(0))
        if b:
            order.append(b.pop(0))
    cols, gap, pad, label = 4, 26, 48, 44
    tw = (2400 - 2 * pad - (cols - 1) * gap) // cols
    th = round(tw * 1344 / 2200)
    rows = math.ceil(len(order) / cols)
    W, H = 2400, 2 * pad + rows * (th + label) + (rows - 1) * gap
    c = backdrop(W, H, [(0.1, 0.1, 0.25, GLOW[0], 0.25), (0.9, 0.3, 0.25, GLOW[3], 0.25),
                        (0.2, 0.9, 0.25, GLOW[2], 0.2), (0.85, 0.95, 0.25, GLOW[1], 0.22)]).convert("RGBA")
    d = ImageDraw.Draw(c)
    f, fb = font(22), font(22, bold=True)
    for i, (name, theme, view) in enumerate(order):
        x = pad + (i % cols) * (tw + gap)
        y = pad + (i // cols) * (th + label + gap)
        shadow(c, (x, y + 6, x + tw, y + th + 6), 14, 12, 160)
        c.alpha_composite(rounded(fit(shot(name), tw), 14), (x, y))
        d.text((x + 4, y + th + 12), theme, font=fb, fill=INK)
        d.text((x + 4 + d.textlength(theme + "  ", font=fb), y + th + 12), view, font=f, fill=MUTED)
    save(c, "themes.png")


# ── tour: the other screens ────────────────────────────────────────────────

TOUR = [
    ("setup-model.framed", "setup", "engine, model, mic, hotkey: a minute, once"),
    ("tour-history-synthwave.framed", "history", "typo-tolerant search as you type"),
    ("tour-settings-models-aurora.framed", "models", "a library, downloads with progress"),
    ("tour-clean-up-citrus.framed", "clean-up", "try your rewrite on a sample first"),
    ("tour-clean-up-apps-ember.framed", "per app", "casual in Slack, an email in Mail"),
    ("tour-look-spectrum.framed", "look", "every change previewed live"),
    ("tour-record-both-synthwave.framed", "mic + system", "two sources, two graphs"),
    ("tour-help-rose.framed", "keys", "? shows every key of the screen you are on"),
]


def tour():
    cols, pad, gap, label = 2, 40, 10, 60
    tw = (2400 - 2 * pad - gap) // cols
    th = round(tw * 1612 / 2400)
    rows = math.ceil(len(TOUR) / cols)
    W, H = 2400, 2 * pad + rows * (th + label) + (rows - 1) * gap
    c = backdrop(W, H, [(0.15, 0.2, 0.25, GLOW[3], 0.25), (0.85, 0.45, 0.25, GLOW[0], 0.25),
                        (0.2, 0.85, 0.25, GLOW[1], 0.2)]).convert("RGBA")
    d = ImageDraw.Draw(c)
    f, fb = font(30), font(30, bold=True)
    for i, (name, title, what) in enumerate(TOUR):
        x = pad + (i % cols) * (tw + gap)
        y = pad + (i // cols) * (th + label + gap)
        lx = x + round(tw * 60 / 2400)
        d.text((lx, y + 12), title, font=fb, fill=INK)
        d.text((lx + d.textlength(title + "   ", font=fb), y + 12), what, font=f, fill=MUTED)
        c.alpha_composite(fit(shot(name), tw), (x, y + label))
    save(c, "tour.png")


# ── a few seconds of a take, looping ───────────────────────────────────────

def animation(width=880, every=2, limit=3_000_000):
    folder = os.path.join(SHOTS, "frames")
    names = sorted(n for n in os.listdir(folder) if n.endswith(".framed.png"))
    if not names:
        return
    frames = [fit(Image.open(os.path.join(folder, n)).convert("RGBA"), width)
              for n in names[::every]]
    flat = []
    for im in frames:
        bg = Image.new("RGBA", im.size, BACKDROP + (255,))
        bg.alpha_composite(im)
        flat.append(bg.convert("RGB"))
    # One palette for every frame, so the colours do not flicker.
    pal = flat[len(flat) // 2].quantize(255, method=Image.Quantize.MEDIANCUT)
    gif = [im.quantize(palette=pal, dither=Image.Dither.NONE) for im in flat]
    path = os.path.join(OUT, "recording.gif")
    gif[0].save(path, save_all=True, append_images=gif[1:], duration=round(1000 * every / 30),
                loop=0, optimize=True, disposal=1)
    print(f"{path}: {len(gif)} frames, {os.path.getsize(path) // 1024} KB")
    if os.path.getsize(path) > limit:
        print("recording.gif is over the limit: fewer frames or a smaller width", file=sys.stderr)


hero()
themes()
tour()
animation()
