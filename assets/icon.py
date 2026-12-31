"""Draws the icon: a lens over lines of text. Run: python assets/icon.py (needs Pillow)."""
from pathlib import Path
from PIL import Image, ImageDraw

BACK, DIM, DARK = (10, 36, 43), (38, 84, 95), (4, 17, 21)
AMBER, ICE, GREEN = (255, 181, 71), (143, 240, 255), (168, 224, 160)
S = 1024


def bar(draw, x0, x1, y, h, color):
    draw.rounded_rectangle((x0, y - h / 2, x1, y + h / 2), h / 2, fill=color)


def icon(small):
    image = Image.new("RGBA", (S, S))
    draw = ImageDraw.Draw(image)
    draw.rounded_rectangle((0, 0, S - 1, S - 1), 230, fill=BACK)
    if not small:
        for y, x0, x1 in [(170, 150, 600), (170, 670, 870), (310, 130, 420), (310, 490, 890), (714, 130, 560), (714, 630, 890), (854, 150, 380), (854, 450, 800)]:
            bar(draw, x0, x1, y, 62, DIM)
    r, ring = (430, 96) if small else (322, 60)
    c = S / 2
    draw.ellipse((c - r, c - r, c + r, c + r), fill=AMBER)
    r -= ring
    draw.ellipse((c - r, c - r, c + r, c + r), fill=DARK)
    if small:
        for y, x0, x1, color in [(390, 330, 694, ICE), (634, 330, 600, AMBER)]:
            bar(draw, x0, x1, y, 124, color)
    else:
        for y, x0, x1, color in [(384, 400, 640, GREEN), (512, 326, 500, ICE), (512, 566, 700, AMBER), (640, 400, 590, GREEN)]:
            bar(draw, x0, x1, y, 66, color)
    return image


here = Path(__file__).parent
sizes = {n: icon(n <= 24).resize((n, n), Image.LANCZOS) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)}
sizes[256].save(here / "icon.png", optimize=True)
sizes[256].save(here / "icon.ico", append_images=[sizes[n] for n in sizes if n != 256], sizes=[(n, n) for n in sizes])
