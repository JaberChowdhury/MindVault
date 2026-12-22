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


def lerp(a, b, t):
    return tuple(round(a[i] + (b[i] - a[i]) * t) for i in range(3))


def diagonal_gradient(size, stops):
    """RGB image with a top-left -> bottom-right gradient.

    stops: list of (offset 0..1, (r, g, b)).
    """
    small = 256
    img = Image.new("RGB", (small, small))
    px = img.load()
    for y in range(small):
        for x in range(small):
            t = (x + y) / (2 * (small - 1))
            for (o0, c0), (o1, c1) in zip(stops, stops[1:]):
                if o0 <= t <= o1:
                    px[x, y] = lerp(c0, c1, (t - o0) / max(o1 - o0, 1e-9))
                    break
            else:
                px[x, y] = stops[-1][1]
    return img.resize((size, size), Image.BICUBIC)


def render(size):
    """Render the icon at `size` px (design space is 512 units)."""
    s = size * SS
    k = s / 512.0  # design-unit -> pixel scale

    def P(x, y):
        return (x * k, y * k)

    tile = diagonal_gradient(
        s,
        [(0.0, (0x2B, 0x2A, 0x6E)), (0.55, (0x1D, 0x2A, 0x6B)),
         (1.0, (0x0B, 0x6E, 0x7D))],
    ).convert("RGBA")

    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle(
        [P(16, 16), P(496, 496)], radius=108 * k, fill=255)
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    img.paste(tile, (0, 0), mask)

    # glass sheen + depth, clipped to the tile
    overlay = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    od = ImageDraw.Draw(overlay)
    od.ellipse([P(-150, -110), P(450, 230)], fill=(255, 255, 255, 36))
    od.ellipse([P(160, 280), P(720, 660)], fill=(0, 0, 0, 46))
    img.paste(Image.composite(overlay, Image.new("RGBA", (s, s), (0, 0, 0, 0)), mask),
              (0, 0), Image.composite(overlay.split()[3],
                                      Image.new("L", (s, s), 0), mask))

    d = ImageDraw.Draw(img)
    # tile rim light
    d.rounded_rectangle([P(17.5, 17.5), P(494.5, 494.5)], radius=107 * k,
                        outline=(120, 130, 180, 255), width=max(1, round(3 * k)))

    # vault ring: gradient approximated with arc segments
    ring_box = [P(256 - 152, 256 - 152), P(256 + 152, 256 + 152)]
    c_from, c_to = (0x7D, 0xD3, 0xFC), (0xA7, 0x8B, 0xFA)
    steps = 180
    for i in range(steps):
        a0 = 360.0 * i / steps
        # gradient position of the arc midpoint (top-left -> bottom-right)
        mid = math.radians(a0 + 180.0 / steps)
        t = (math.cos(mid) + math.sin(mid) + 2) / 4
        d.arc(ring_box, a0, a0 + 360.0 / steps + 1,
              fill=lerp(c_from, c_to, t) + (255,), width=round(40 * k))

    # graph links / wheel spokes
    for x, y in [(256, 128), (368, 330), (144, 330)]:
        d.line([P(256, 256), P(x, y)], fill=(0xE0, 0xF2, 0xFE, 255),
               width=round(22 * k))
        r = 11 * k  # round caps
        for cx, cy in [(256, 256), (x, y)]:
            d.ellipse([P(cx, cy)[0] - r, P(cx, cy)[1] - r,
                       P(cx, cy)[0] + r, P(cx, cy)[1] + r],
                      fill=(0xE0, 0xF2, 0xFE, 255))

    # satellite notes
    for (x, y), color in [((256, 118), (0x7D, 0xD3, 0xFC)),
                          ((378, 338), (0xA7, 0x8B, 0xFA)),
                          ((134, 338), (0x2D, 0xD4, 0xBF))]:
        d.ellipse([P(x - 34, y - 34), P(x + 34, y + 34)], fill=color + (255,))

    # hub note
    d.ellipse([P(210, 210), P(302, 302)], fill=(0xFB, 0xBF, 0x24, 255))
    d.ellipse([P(210, 210), P(302, 302)], outline=(255, 243, 205, 255),
              width=max(1, round(6 * k)))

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
