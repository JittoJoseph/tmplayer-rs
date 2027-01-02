"""Draws the pictures of the installers and the Mac icon, and cuts the Mac's icon font to size.

Only needed when one of them changes: what it makes is in the repository.
  python packaging/art.py                     the pictures
  python packaging/art.py <fluent folder>     and the font, from the fonts folder of
                                              github.com/microsoft/fluentui-system-icons (MIT)
Needs Pillow, and fontTools for the font.
"""
import json
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
FONTS = ROOT / "assets" / "fonts"
TILE, SCREEN, TRACK, BLUE, LIGHT = (30, 30, 40), (14, 14, 18), (58, 58, 70), (42, 171, 238), (237, 237, 242)


def mark(size, tile=True, radius=0.0):
    """The TMPlayer mark (tmplayer.svg of the original project, 1024 wide): a screen and its bar."""
    k = 4
    im = Image.new("RGBA", (size * k, size * k))
    d = ImageDraw.Draw(im)
    s = size * k / 1024
    box = lambda *v: [round(x * s) for x in v]
    if tile:
        d.rounded_rectangle(box(0, 0, 1024, 1024), radius * 1024 * s, TILE)
    d.rounded_rectangle(box(64, 64, 960, 747), 120 * s, SCREEN)
    d.rounded_rectangle(box(576, 853, 917, 896), 21 * s, TRACK)
    d.rounded_rectangle(box(107, 853, 682, 896), 21 * s, BLUE)
    d.ellipse(box(555, 789, 725, 960), LIGHT)
    points = [(x * s, y * s) for x, y in ((427, 277), (619, 405), (427, 533))]
    d.polygon(points, LIGHT)
    d.line(points + points[:2], LIGHT, round(42 * s), "curve")
    for x, y in points:
        d.ellipse([x - 21 * s, y - 21 * s, x + 21 * s, y + 21 * s], LIGHT)
    return im.resize((size, size), Image.LANCZOS)


def squircle(size):
    """Apple's shape for an icon: 824 of 1024, with corners that run out into the sides."""
    k, n = 4, 5.0
    im = Image.new("L", (size * k, size * k))
    c, r = size * k / 2, 412 / 1024 * size * k
    from math import cos, sin, pi
    power = lambda v: abs(v) ** (2 / n) * (1 if v >= 0 else -1)
    ImageDraw.Draw(im).polygon([(c + r * power(cos(t * pi / 1800)), c + r * power(sin(t * pi / 1800))) for t in range(3600)], 255)
    return im.resize((size, size), Image.LANCZOS)


def mac_icon():
    big = Image.new("RGBA", (1024, 1024))
    shape = squircle(1024)
    tile = Image.new("RGBA", (1024, 1024), TILE + (255,))
    inner = mark(690, tile=False)
    tile.alpha_composite(inner, (167, 167))
    big.paste(tile, (0, 0), shape)
    big.save(HERE / "macos" / "tmplayer.icns")
    return big


def words(d, xy, text, size, weight, fill, anchor="mm"):
    d.text(xy, text, fill, ImageFont.truetype(str(FONTS / f"Manrope-{weight}.ttf"), size), anchor)


def windows():
    w, h = 164 * 3, 314 * 3
    im = Image.new("RGB", (w, h), (11, 11, 14))
    logo = mark(216, radius=0.2)
    im.paste(logo, (w // 2 - 108, 262), logo)
    d = ImageDraw.Draw(im)
    words(d, (w / 2, 560), "TMPlayer", 62, 800, (244, 244, 247))
    words(d, (w / 2, 628), "Your Telegram videos,", 28, 500, (170, 170, 182))
    words(d, (w / 2, 666), "on the big screen", 28, 500, (170, 170, 182))
    im.save(HERE / "windows" / "wizard.png", optimize=True)
    mark(58 * 3, radius=0.2).save(HERE / "windows" / "wizard-small.png", optimize=True)


def mac():
    """What the disk image opens to, 660 by 400 points, for Retina screens as well."""
    for k, name in ((1, "dmg.png"), (2, "dmg@2x.png")):
        im = Image.new("RGB", (660 * k, 400 * k), (238, 238, 242))
        d = ImageDraw.Draw(im)
        words(d, (330 * k, 62 * k), "Drag TMPlayer to Applications", 24 * k, 700, (28, 28, 34))
        words(d, (330 * k, 94 * k), "Then open it from there", 14 * k, 500, (110, 110, 122))
        y, ink = 220 * k, (150, 150, 162)
        d.line([(282 * k, y), (376 * k, y)], ink, 4 * k)
        d.line([(360 * k, y - 16 * k), (377 * k, y), (360 * k, y + 16 * k)], ink, 4 * k, "curve")
        im.save(HERE / "macos" / name, optimize=True, dpi=(72 * k, 72 * k))


# Windows' own code points (src/ui/theme.rs), and the icon of the Fluent set that is drawn the same.
REGULAR = {
    0xE721: "search", 0xE896: "arrow_download", 0xE713: "settings", 0xE72B: "arrow_left", 0xE740: "arrow_maximize",
    0xE73F: "arrow_minimize", 0xE767: "speaker_2", 0xE74F: "speaker_mute", 0xE7F0: "closed_caption", 0xE893: "next",
    0xED3C: "skip_back_10", 0xED3D: "skip_forward_30", 0xE73E: "checkmark", 0xE711: "dismiss", 0xE72C: "arrow_clockwise",
    0xE8B7: "folder", 0xE710: "add", 0xE946: "info", 0xF0E2: "grid", 0xE7C4: "slide_multiple", 0xE8FD: "text_bullet_list_ltr",
    0xE76B: "chevron_left", 0xE76C: "chevron_right", 0xE70D: "chevron_down", 0xE70E: "chevron_up", 0xE724: "send", 0xE72A: "arrow_right", 0xE712: "more_horizontal", 0xE7B3: "eye",
    0xE9A6: "page_fit", 0xE7F4: "tv", 0xE921: "subtract", 0xE922: "maximize", 0xE923: "square_multiple", 0xE8BB: "dismiss",
}
FILLED = {0xF5B0: "play", 0xF8AE: "pause", 0xE735: "star"}


def font(folder):
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    from fontTools.ttLib import TTFont

    glyphs, widths, names = {".notdef": TTGlyphPen(None).glyph()}, {".notdef": (1000, 0)}, {}
    for style, wanted in (("Regular", REGULAR), ("Filled", FILLED)):
        source = TTFont(folder / f"FluentSystemIcons-{style}.ttf")
        codes = json.loads((folder / f"FluentSystemIcons-{style}.json").read_text("utf-8"))
        cmap, outlines = source.getBestCmap(), source.getGlyphSet()
        for code, name in wanted.items():
            glyph = cmap[codes[f"ic_fluent_{name}_20_{style.lower()}"]]
            # The set is drawn with a margin that Windows' font does not have.
            k = 1000 / source["head"].unitsPerEm * 1.12
            wide, top, low = source["hmtx"][glyph][0], source["hhea"].ascent, source["hhea"].descent
            pen = TTGlyphPen(None)
            outlines[glyph].draw(TransformPen(pen, (k, 0, 0, k, 500 - wide * k / 2, 500 - (top + low) * k / 2)))
            n = f"u{code:04X}"
            glyphs[n], widths[n], names[code] = pen.glyph(dropImpliedOnCurves=False), (1000, 0), n
    b = FontBuilder(1000, isTTF=True)
    b.setupGlyphOrder(list(glyphs))
    b.setupCharacterMap(names)
    b.setupGlyf(glyphs)
    b.setupHorizontalMetrics({n: (w, b.font["glyf"][n].xMin if hasattr(b.font["glyf"][n], "xMin") else 0) for n, (w, _) in widths.items()})
    b.setupHorizontalHeader(ascent=1000, descent=0)
    b.setupNameTable({"familyName": "TMPlayer Icons", "styleName": "Regular", "copyright": "Fluent System Icons, (c) Microsoft Corporation, MIT"})
    b.setupOS2(sTypoAscender=1000, sTypoDescender=0, usWinAscent=1000, usWinDescent=0)
    b.setupPost()
    b.save(FONTS / "icons.ttf")
    (FONTS / "MIT-icons.txt").write_text((folder / "LICENSE").read_text("utf-8"), "utf-8", newline="\n")


if __name__ == "__main__":
    windows()
    mac()
    mac_icon()
    if len(sys.argv) > 1:
        font(Path(sys.argv[1]))
