"""Generate WinIsland's original icon set (no third-party assets).

Usage: python scripts/gen_icons.py
Requires Pillow. Outputs to crates/app/icons/.
"""
from __future__ import annotations

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

OUT = Path(__file__).resolve().parent.parent / "crates" / "app" / "icons"
OUT.mkdir(parents=True, exist_ok=True)

S = 1024


def lerp(a: tuple[int, int, int], b: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(3))  # type: ignore[return-value]


def make_master() -> Image.Image:
    # Diagonal indigo -> teal gradient on a rounded square.
    grad = Image.new("RGB", (S, S))
    px = grad.load()
    c1 = (79, 108, 255)
    c2 = (34, 196, 190)
    c3 = (124, 92, 255)
    for y in range(S):
        for x in range(0, S, 1):
            t = (x + y) / (2 * S)
            u = x / S
            col = lerp(lerp(c1, c2, t), c3, 0.35 * (1 - u) * (1 - t))
            px[x, y] = col
    mask = Image.new("L", (S, S), 0)
    md = ImageDraw.Draw(mask)
    md.rounded_rectangle((48, 48, S - 48, S - 48), radius=232, fill=255)
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    img.paste(grad, (0, 0), mask)

    # Subtle top highlight for depth.
    hi = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hi)
    hd.rounded_rectangle((90, 70, S - 90, 430), radius=200, fill=(255, 255, 255, 24))
    hi = hi.filter(ImageFilter.GaussianBlur(36))
    hi.putalpha(Image.composite(hi.getchannel("A"), Image.new("L", (S, S), 0), mask))
    img = Image.alpha_composite(img, hi)

    draw = ImageDraw.Draw(img)

    # The "island": a floating pill attached to the top edge, with a small gap
    # above it so the shape reads as a hanging island.
    pill_box = (196, 236, S - 196, 548)
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    sd.rounded_rectangle((196, 264, S - 196, 588), radius=156, fill=(8, 14, 40, 150))
    shadow = shadow.filter(ImageFilter.GaussianBlur(40))
    img = Image.alpha_composite(img, shadow)
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(pill_box, radius=156, fill=(12, 18, 38, 235))
    # Inner glass rim.
    draw.rounded_rectangle(pill_box, radius=156, outline=(255, 255, 255, 70), width=10)

    # Three status dots: working (cyan), waiting (amber), done (green).
    dots = [
        (364, 392, 66, (86, 224, 255)),
        (512, 392, 66, (255, 198, 92)),
        (660, 392, 66, (116, 240, 170)),
    ]
    for cx, cy, r, col in dots:
        glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
        gd = ImageDraw.Draw(glow)
        gd.ellipse((cx - r - 22, cy - r - 22, cx + r + 22, cy + r + 22), fill=(*col, 90))
        glow = glow.filter(ImageFilter.GaussianBlur(26))
        img = Image.alpha_composite(img, glow)
        draw = ImageDraw.Draw(img)
        draw.ellipse((cx - r, cy - r, cx + r, cy + r), fill=(*col, 255))
        draw.ellipse((cx - r + 20, cy - r + 14, cx - r + 46, cy - r + 40), fill=(255, 255, 255, 190))

    # Signal arc above the pill: the agent "waking up".
    arc = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ad = ImageDraw.Draw(arc)
    for i, (spread, alpha) in enumerate([(150, 70), (210, 46), (272, 28)]):
        ad.arc((S // 2 - 260 - spread // 2, 130 - spread // 2, S // 2 + 260 + spread // 2, 470 + spread // 2),
               start=212, end=328, fill=(255, 255, 255, alpha), width=22 - i * 3)
    arc = arc.filter(ImageFilter.GaussianBlur(3))
    img = Image.alpha_composite(img, arc)

    # Bottom accent: three rising bars, "momentum".
    for i, (bx, bh) in enumerate([(392, 92), (468, 142), (544, 196), (620, 142), (696, 92)]):
        alpha = 120 + i * 18
        draw.rounded_rectangle((bx, 830 - bh + 44, bx + 56, 830 + 44), radius=28, fill=(255, 255, 255, alpha))

    # Re-apply rounded mask to clean up anything outside the tile.
    out = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    out.paste(img, (0, 0), mask)
    return out


def main() -> None:
    master = make_master()
    master.save(OUT / "icon.png")
    for name, size in [
        ("32x32.png", 32),
        ("128x128.png", 128),
        ("128x128@2x.png", 256),
        ("Square30x30Logo.png", 30),
        ("Square44x44Logo.png", 44),
        ("Square71x71Logo.png", 71),
        ("Square89x89Logo.png", 89),
        ("Square107x107Logo.png", 107),
        ("Square142x142Logo.png", 142),
        ("Square150x150Logo.png", 150),
        ("Square284x284Logo.png", 284),
        ("Square310x310Logo.png", 310),
        ("StoreLogo.png", 50),
    ]:
        master.resize((size, size), Image.LANCZOS).save(OUT / name)
    master.save(OUT / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    # Tray icons are small and need crisp silhouettes; the rounded tile works at 64px.
    tray = master.resize((64, 64), Image.LANCZOS)
    tray.save(OUT / "tray.png")
    print(f"icons written to {OUT}")


if __name__ == "__main__":
    main()
