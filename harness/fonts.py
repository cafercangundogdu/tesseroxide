"""Platform-independent font resolution (shared by gen.py / gen_tests.py).

Logical name -> (macOS Supplemental font, Linux DejaVu equivalent).
Order: TESSEROXIDE_FONT_DIR (if set, the macOS then the DejaVu file name is looked up), macOS, DejaVu directories.
Note: images generated with the same seed are not bit-identical across platforms because of font differences;
reference dumps are always re-derived from the generated images, so this is not a problem.
"""
import os

MAC_DIRS = ["/System/Library/Fonts/Supplemental", "/Library/Fonts"]
LINUX_DIRS = ["/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/dejavu", "/usr/share/fonts/TTF",
              "/usr/local/share/fonts"]

FONTS = {
    "sans":         ("Arial.ttf",               "DejaVuSans.ttf"),
    "sans-bold":    ("Arial Bold.ttf",          "DejaVuSans-Bold.ttf"),
    "sans-cond":    ("Arial Narrow.ttf",        "DejaVuSansCondensed.ttf"),
    "serif":        ("Times New Roman.ttf",     "DejaVuSerif.ttf"),
    "serif-italic": ("Times New Roman Italic.ttf", "DejaVuSerif-Italic.ttf"),
    "mono":         ("Courier New.ttf",         "DejaVuSansMono.ttf"),
    "georgia":      ("Georgia.ttf",             "DejaVuSerif.ttf"),
    "verdana":      ("Verdana.ttf",             "DejaVuSans.ttf"),
}


def font_path(name):
    mac, dv = FONTS[name]
    dirs = []
    if os.environ.get("TESSEROXIDE_FONT_DIR"):
        dirs.append(os.environ["TESSEROXIDE_FONT_DIR"])
    cands = [(d, mac) for d in dirs + MAC_DIRS] + [(d, dv) for d in dirs + LINUX_DIRS]
    for d, f in cands:
        p = os.path.join(d, f)
        if os.path.exists(p):
            return p
    raise FileNotFoundError(f"font not found: {name} ({mac} / {dv}); set TESSEROXIDE_FONT_DIR")


def font(name, size):
    from PIL import ImageFont
    return ImageFont.truetype(font_path(name), size)
