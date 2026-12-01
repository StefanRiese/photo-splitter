#!/usr/bin/env python3
"""Generate assets/icon.png, icon.ico and icon.icns (needs Pillow)."""
from PIL import Image, ImageDraw, ImageFilter
import math

S = 4096  # supersampled canvas, downscaled to 1024


def photo(size, angle, center, base, accent):
    w, h = size
    img = Image.new("RGBA", (w, h), (250, 250, 247, 255))
    d = ImageDraw.Draw(img)
    m = int(w * 0.07)  # white photo border
    d.rectangle([m, m, w - m, h - m], fill=base)
    d.polygon([(m, h - m), (w * 0.38, h * 0.52), (w * 0.62, h - m)], fill=accent)
    d.polygon([(w * 0.45, h - m), (w * 0.72, h * 0.42), (w - m, h - m)], fill=tuple(int(c * 0.8) for c in accent[:3]) + (255,))
    d.ellipse([w * 0.66, h * 0.16, w * 0.82, h * 0.16 + w * 0.16], fill=(255, 220, 90, 255))
    # drop shadow
    pad = int(w * 0.2)
    layer = Image.new("RGBA", (w + 2 * pad, h + 2 * pad), (0, 0, 0, 0))
    sh = Image.new("RGBA", (w, h), (0, 0, 0, 110))
    layer.paste(sh, (pad, pad + int(h * 0.03)))
    layer = layer.filter(ImageFilter.GaussianBlur(w * 0.03))
    layer.alpha_composite(img, (pad, pad))
    layer = layer.rotate(angle, resample=Image.BICUBIC, expand=True)
    return layer, center


def main():
    bg = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([int(S * .04)] * 2 + [int(S * .96)] * 2, radius=int(S * .2), fill=255)
    plate = Image.new("RGBA", (S, S), (38, 44, 56, 255))
    # soft gradient on the plate
    grad = Image.linear_gradient("L").resize((S, S))
    plate = Image.composite(Image.new("RGBA", (S, S), (70, 82, 104, 255)), plate, grad.point(lambda v: 255 - v))
    bg.paste(plate, (0, 0), mask)
    for (sz, ang, ctr, base, acc) in [
        ((int(S * .46), int(S * .36)), 9, (S * .36, S * .38), (120, 175, 225, 255), (70, 140, 90, 255)),
        ((int(S * .36), int(S * .46)), -8, (S * .66, S * .45), (240, 170, 120, 255), (150, 90, 70, 255)),
        ((int(S * .5), int(S * .34)), -3, (S * .46, S * .73), (150, 205, 170, 255), (60, 120, 110, 255)),
    ]:
        layer, c = photo(sz, ang, ctr, base, acc)
        bg.alpha_composite(layer, (int(c[0] - layer.width / 2), int(c[1] - layer.height / 2)))
    # dashed detection rectangle accent
    out = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    out.paste(bg, (0, 0), mask)
    icon = out.resize((1024, 1024), Image.LANCZOS)
    icon.save("assets/icon.png")
    icon.save("assets/icon.ico", sizes=[(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (24, 24), (16, 16)])
    icon.save("assets/icon.icns")


if __name__ == "__main__":
    main()
