#!/usr/bin/env python3
"""Generate MindVault icon rasters from the design in assets/icon/mindvault.svg.

Pure Pillow: the SVG geometry is mirrored here procedurally (supersampled
4x, then downscaled) so no SVG rasteriser (rsvg/convert/inkscape) is
needed. If you edit the SVG, mirror the change here and re-run.

Outputs (committed to the repo):
  assets/icon/png/mindvault-<size>.png   16 24 32 48 64 128 256 512 1024
  assets/icon/mindvault.ico              multi-size (16..256)
  assets/icon/mindvault.icns             PNG-based ICNS container

Usage: python3 script/make-icons.py [--preview PATH]
"""

import io
import math
import struct
import sys
from pathlib import Path

try:
    from PIL import Image, ImageDraw
except ImportError:
    sys.exit("make-icons.py needs Pillow: pip install Pillow")

ROOT = Path(__file__).resolve().parent.parent
ICON_DIR = ROOT / "assets" / "icon"
SIZES = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
SS = 4  # supersample factor over the 512-unit design space


def render(size):
    """Render the icon at `size` px (design space is 512 units).

    Four rounded sticks (37x291, spacing 66, rotation 25 degrees clockwise, last
    coral) centred on a cream rounded tile. Mirrors assets/icon/mindvault.svg.
    """
    s = size * SS
    k = s / 512.0

    def P(x, y):
        return (x * k, y * k)

    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([P(16, 16), P(496, 496)], radius=100 * k,
                        fill=(0xFF, 0xF3, 0xE0, 255))

    ink = (0x2F, 0x28, 0x28, 255)
    coral = (0xFF, 0x7A, 0x59, 255)
    for cx, color in [(157, ink), (223, ink), (289, ink), (355, coral)]:
        # draw the stick upright on its own layer, rotate about its centre
        layer = Image.new("RGBA", (s, s), (0, 0, 0, 0))
        ld = ImageDraw.Draw(layer)
        ld.rounded_rectangle([P(cx - 18.5, 110.5), P(cx + 18.5, 401.5)],
                             radius=18.5 * k, fill=color)
        # PIL rotate() is counter-clockwise; SVG rotate(25) clockwise = PIL -25.
        layer = layer.rotate(-25, resample=Image.BICUBIC,
                             center=P(cx, 256))
        img.alpha_composite(layer)

    return img.resize((size, size), Image.LANCZOS)


def write_icns(images, path):
    """PNG-based .icns: header + typed PNG chunks (no external tools)."""
    # type code -> pixel size (incl. @2x retina variants)
    entries = [(b"icp4", 16), (b"icp5", 32), (b"ic11", 32), (b"ic12", 64),
               (b"ic07", 128), (b"ic08", 256), (b"ic13", 256),
               (b"ic09", 512), (b"ic14", 512), (b"ic10", 1024)]
    chunks = b""
    for code, size in entries:
        if size not in images:
            continue
        buf = io.BytesIO()
        images[size].save(buf, "PNG")
        data = buf.getvalue()
        chunks += code + struct.pack(">I", len(data) + 8) + data
    path.write_bytes(b"icns" + struct.pack(">I", len(chunks) + 8) + chunks)


def write_preview(images, path):
    """Contact sheet: big render + every size on light and dark."""
    pad, big = 24, 512
    width = pad * 2 + big + 320
    height = pad * 2 + big
    sheet = Image.new("RGB", (width, height), (24, 24, 28))
    sheet.paste(images[512], (pad, pad), images[512])
    d = ImageDraw.Draw(sheet)
    x0 = pad * 2 + big
    # light strip (top) and dark strip (bottom), all sizes + magnified smalls
    d.rectangle([x0, pad, width - pad, pad + 260], fill=(240, 240, 242))
    for strip_y in (pad + 14, pad + 286):
        x = x0 + 14
        for size in (128, 64, 48, 32, 24, 16):
            sheet.paste(images[size], (x, strip_y), images[size])
            x += size + 10
        # magnified 16/24/32 (nearest) under the row
        x = x0 + 14
        for size in (16, 24, 32):
            mag = images[size].resize((size * 3, size * 3), Image.NEAREST)
            sheet.paste(mag, (x, strip_y + 142), mag)
            x += size * 3 + 12
    sheet.save(path)


def main():
    preview = None
    if "--preview" in sys.argv:
        preview = Path(sys.argv[sys.argv.index("--preview") + 1]).expanduser()

    png_dir = ICON_DIR / "png"
    png_dir.mkdir(parents=True, exist_ok=True)
    images = {}
    for size in SIZES:
        images[size] = render(size)
        out = png_dir / f"mindvault-{size}.png"
        images[size].save(out)
        print(f"wrote {out.relative_to(ROOT)}")

    ico = ICON_DIR / "mindvault.ico"
    images[256].save(ico, format="ICO",
                     sizes=[(s, s) for s in (16, 24, 32, 48, 64, 128, 256)])
    print(f"wrote {ico.relative_to(ROOT)}")

    icns = ICON_DIR / "mindvault.icns"
    write_icns(images, icns)
    print(f"wrote {icns.relative_to(ROOT)}")

    if preview:
        preview.parent.mkdir(parents=True, exist_ok=True)
        write_preview(images, preview)
        print(f"wrote preview {preview}")


if __name__ == "__main__":
    main()
