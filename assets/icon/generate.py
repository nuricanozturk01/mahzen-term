#!/usr/bin/env python3
"""Draws the MahzenTerm icon: SVG source plus PNG/ICO/ICNS renditions (needs Pillow). Run from the repo root."""
from PIL import Image, ImageDraw, ImageChops
import pathlib

OUT = pathlib.Path(__file__).parent
S = 1024
TOP, BOT = (20, 70, 80), (5, 20, 28)
TEAL, MINT = (95, 240, 221), (232, 255, 251)
RECT = (64, 64, 960, 960)
RADIUS = 210
CHEV = [(330, 300), (560, 500), (330, 700)]
CHEV_W = 84
CURSOR = (610, 650, 800, 716)


def render(size, ss=4):
    n = S * ss
    k = ss
    base = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    grad = Image.new("RGBA", (n, n))
    px = ImageDraw.Draw(grad)
    for y in range(n):
        t = y / (n - 1)
        px.line([(0, y), (n, y)], fill=tuple(int(TOP[i] + (BOT[i] - TOP[i]) * t) for i in range(3)) + (255,))
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).rounded_rectangle([v * k for v in RECT], RADIUS * k, fill=255)
    base.paste(grad, (0, 0), mask)
    rings = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    rd = ImageDraw.Draw(rings)
    for r, a in ((330, 40), (250, 28)):  # depth rings, blended over the background
        rd.ellipse([(512 - r) * k, (512 - r) * k, (512 + r) * k, (512 + r) * k], outline=TEAL + (a,), width=10 * k)
    base = Image.alpha_composite(base, rings)
    base.putalpha(ImageChops.multiply(base.getchannel("A"), mask))
    d = ImageDraw.Draw(base)
    pts = [(x * k, y * k) for x, y in CHEV]
    d.line(pts, fill=TEAL + (255,), width=CHEV_W * k, joint="curve")
    for x, y in (pts[0], pts[-1]):
        r = CHEV_W * k / 2
        d.ellipse([x - r, y - r, x + r, y + r], fill=TEAL + (255,))
    d.rounded_rectangle([v * k for v in CURSOR], 22 * k, fill=MINT + (255,))
    return base.resize((size, size), Image.LANCZOS)


SVG = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {S} {S}" width="{S}" height="{S}">
  <title>MahzenTerm</title>
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="rgb{TOP}"/><stop offset="1" stop-color="rgb{BOT}"/>
    </linearGradient>
    <clipPath id="clip"><rect x="{RECT[0]}" y="{RECT[1]}" width="{RECT[2]-RECT[0]}" height="{RECT[3]-RECT[1]}" rx="{RADIUS}"/></clipPath>
  </defs>
  <rect x="{RECT[0]}" y="{RECT[1]}" width="{RECT[2]-RECT[0]}" height="{RECT[3]-RECT[1]}" rx="{RADIUS}" fill="url(#bg)"/>
  <g clip-path="url(#clip)" fill="none" stroke="rgb{TEAL}">
    <circle cx="512" cy="512" r="330" stroke-width="10" stroke-opacity="0.157"/>
    <circle cx="512" cy="512" r="250" stroke-width="10" stroke-opacity="0.11"/>
  </g>
  <polyline points="{' '.join(f'{x},{y}' for x, y in CHEV)}" fill="none" stroke="rgb{TEAL}" stroke-width="{CHEV_W}" stroke-linecap="round" stroke-linejoin="round"/>
  <rect x="{CURSOR[0]}" y="{CURSOR[1]}" width="{CURSOR[2]-CURSOR[0]}" height="{CURSOR[3]-CURSOR[1]}" rx="22" fill="rgb{MINT}"/>
</svg>
"""

if __name__ == "__main__":
    (OUT / "mahzenterm.svg").write_text(SVG)
    big = render(1024)
    sizes = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
    (OUT / "png").mkdir(exist_ok=True)
    for s in sizes:
        render(s).save(OUT / "png" / f"{s}x{s}.png", optimize=True)
    big.save(OUT / "mahzenterm.ico", sizes=[(s, s) for s in (16, 24, 32, 48, 64, 128, 256)])
    big.save(OUT / "mahzenterm.icns")
    raw = OUT.parent.parent / "crates/app/assets/icon-128.rgba"  # window icon: raw RGBA, no image codec needed
    raw.parent.mkdir(parents=True, exist_ok=True)
    raw.write_bytes(render(128).tobytes())
    print("ok")
