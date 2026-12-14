"""Generate WinIsland's original icon set (no third-party assets).

The mark follows the app's Vibe Island visual language: a warm charcoal tile,
a terracotta pixel sun, a green pixel island with a palm and blue water
pixels. It is drawn procedurally with Pillow so the icon, tray icon and
in-app SVG logo stay recognisably the same.

Usage: python scripts/gen_icons.py
Requires Pillow. Outputs to crates/app/icons/ (and web/public/favicon.png).
"""
from __future__ import annotations

from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "crates" / "app" / "icons"
PUBLIC = Path(__file__).resolve().parent.parent / "web" / "public"
OUT.mkdir(parents=True, exist_ok=True)
PUBLIC.mkdir(parents=True, exist_ok=True)

S = 1024
G = 32  # one pixel-art cell in master pixels (32 x 32 grid)


def make_master() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle((40, 40, S - 40, S - 40), radius=224, fill=255)

    # Warm charcoal vertical gradient (#202023 -> #0c0c0e).
    grad = Image.new("RGB", (S, S))
    gp = grad.load()
    for y in range(S):
        t = y / (S - 1)
        c = (int(round(34 - 22 * t)), int(round(34 - 22 * t)), int(round(37 - 23 * t)))
        for x in range(S):
            gp[x, y] = c
    img.paste(grad, (0, 0), mask)
    draw = ImageDraw.Draw(img)
    # Subtle inner rim for the tile edge.
    draw.rounded_rectangle((48, 48, S - 56, S - 56), radius=216, outline=(255, 255, 255, 34), width=8)

    def px(x: int, y: int, w: int, h: int, color: tuple[int, int, int, int]) -> None:
        draw.rectangle((x * G, y * G, (x + w) * G - 1, (y + h) * G - 1), fill=color)

    # Terracotta sun.
    px(21, 6, 4, 4, (217, 119, 87, 255))
    # Palm trunk and fronds.
    px(14, 9, 2, 7, (138, 138, 138, 255))
    px(16, 10, 4, 2, (138, 138, 138, 255))
    px(16, 12, 2, 2, (138, 138, 138, 255))
    # Pixel island: bright top, darker base.
    px(12, 15, 6, 2, (52, 211, 153, 255))
    px(9, 17, 12, 2, (52, 211, 153, 255))
    px(6, 19, 20, 2, (31, 157, 107, 255))
    # Blue water shimmer.
    px(5, 23, 5, 2, (96, 165, 250, 255))
    px(12, 25, 6, 1, (96, 165, 250, 255))
    px(21, 22, 4, 1, (96, 165, 250, 190))
    # Tiny status pixels below the water: green / orange / blue.
    px(9, 27, 3, 2, (52, 211, 153, 255))
    px(14, 27, 3, 2, (251, 146, 60, 255))
    px(19, 27, 3, 2, (96, 165, 250, 255))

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
        resample = Image.NEAREST if size <= 44 else Image.LANCZOS
        master.resize((size, size), resample).save(OUT / name)
    master.save(
        OUT / "icon.ico",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    # Tray icons are small and need crisp silhouettes.
    tray = master.resize((64, 64), Image.LANCZOS)
    tray.save(OUT / "tray.png")
    tray.save(PUBLIC / "favicon.png")
    print(f"icons written to {OUT}; favicon written to {PUBLIC / 'favicon.png'}")


if __name__ == "__main__":
    main()
