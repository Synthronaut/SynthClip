"""Generate SynthClip app icon and state-specific dynamic tray icons.

Outputs:
- assets/synthclip.ico            (default app icon & idle tray)
- assets/synthclip-recording.ico  (bright glowing coral live-rec dot)
- assets/synthclip-paused.ico     (amber dot — Alt-Tab Privacy Shield active)
- assets/synthclip-muted.ico      (muted slate dot — Mic muted)
"""

import math
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageChops

OUT_DIR = Path(r"c:\Users\Dev\Documents\SynthClip\assets")
OUT_DIR.mkdir(parents=True, exist_ok=True)
S = 1024  # 4x supersample for 256px max icon


def lerp(a, b, t):
    return a + (b - a) * t


def lerp_color(c1, c2, t):
    t = max(0.0, min(1.0, t))
    return tuple(int(round(lerp(c1[i], c2[i], t))) for i in range(len(c1)))


def make_squircle_mask(size, margin, power=5.2):
    mask = Image.new("L", (size, size), 0)
    cx = cy = size / 2.0
    r = size / 2.0 - margin
    pts = []
    for i in range(720):
        ang = 2.0 * math.pi * i / 720
        ca, sa = math.cos(ang), math.sin(ang)
        pts.append((cx + r * math.copysign(abs(ca) ** (2.0 / power), ca),
                    cy + r * math.copysign(abs(sa) ** (2.0 / power), sa)))
    ImageDraw.Draw(mask).polygon(pts, fill=255)
    return mask


def linear_gradient_rect(size, box, c_start, c_end, angle_deg=135.0):
    x0, y0, x1, y1 = box
    rad = math.radians(angle_deg)
    dx, dy = math.cos(rad), math.sin(rad)
    g = 192
    inv = 1.0 / (g - 1)
    small = Image.new("RGBA", (g, g))
    px = small.load()
    cx = (x0 + x1) * 0.5 / size
    cy = (y0 + y1) * 0.5 / size
    half_proj = max(0.05, 0.5 * (abs(dx) * (x1 - x0) / size + abs(dy) * (y1 - y0) / size))
    for y in range(g):
        ny = y * inv - cy
        for x in range(g):
            nx = x * inv - cx
            px[x, y] = lerp_color(c_start, c_end, 0.5 + 0.5 * (nx * dx + ny * dy) / half_proj)
    return small.resize((size, size), Image.Resampling.BICUBIC)


def radial_glow(size, center_xy, radius, color_rgba, power=2.2):
    g = 192
    sc = g / size
    cx, cy = center_xy[0] * sc, center_xy[1] * sc
    rr = radius * sc
    img = Image.new("RGBA", (g, g), (0, 0, 0, 0))
    px = img.load()
    r0, g0, b0, a0 = color_rgba
    for y in range(g):
        dy = y - cy
        for x in range(g):
            d = math.hypot(x - cx, dy) / rr
            if d < 1.0:
                px[x, y] = (r0, g0, b0, int(round(a0 * ((1.0 - d) ** power))))
    return img.resize((size, size), Image.Resampling.BICUBIC)


def render_variant(dot_top, dot_bot, dot_glow_rgb, dot_scale=1.0, out_name="synthclip.ico"):
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    margin = int(S * 0.068)
    outer_mask = make_squircle_mask(S, margin=margin)
    body_bg = linear_gradient_rect(S, (margin, margin, S - margin, S - margin), (23, 28, 41, 255), (8, 10, 15, 255), 122)
    body_bg.alpha_composite(radial_glow(S, (S * 0.34, S * 0.30), S * 0.44, (36, 236, 218, 66), 2.1))
    body_bg.alpha_composite(radial_glow(S, (S * 0.68, S * 0.72), S * 0.46, (124, 92, 255, 72), 2.1))
    body = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    body.paste(body_bg, (0, 0), outer_mask)
    canvas.alpha_composite(body)

    inner_mask = make_squircle_mask(S, margin=margin + int(S * 0.008))
    rim_mask = ImageChops.subtract(outer_mask, inner_mask)
    rim_grad = linear_gradient_rect(S, (margin, margin, S - margin, S - margin), (180, 244, 248, 150), (118, 102, 224, 92), 135)
    rim = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    rim.paste(rim_grad, (0, 0), rim_mask)
    canvas.alpha_composite(rim)

    # Play triangle slice
    tri_pts = [(S * 0.34, S * 0.245), (S * 0.758, S * 0.50), (S * 0.34, S * 0.755)]
    tri_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(tri_mask).polygon(tri_pts, fill=255)
    slice_angle = math.radians(-22.0)
    nx, ny = -math.sin(slice_angle), math.cos(slice_angle)
    tx, ty = math.cos(slice_angle), math.sin(slice_angle)
    cx, cy = S * 0.50, S * 0.515
    gap = S * 0.020
    far = S * 1.4
    top_clip = Image.new("L", (S, S), 0)
    ImageDraw.Draw(top_clip).polygon([
        (cx - tx * far - nx * gap, cy - ty * far - ny * gap),
        (cx + tx * far - nx * gap, cy + ty * far - ny * gap),
        (cx + tx * far - nx * far, cy + ty * far - ny * far),
        (cx - tx * far - nx * far, cy - ty * far - ny * far),
    ], fill=255)
    bot_clip = Image.new("L", (S, S), 0)
    ImageDraw.Draw(bot_clip).polygon([
        (cx - tx * far + nx * gap, cy - ty * far + ny * gap),
        (cx + tx * far + nx * gap, cy + ty * far + ny * gap),
        (cx + tx * far + nx * far, cy + ty * far + ny * far),
        (cx - tx * far + nx * far, cy - ty * far + ny * far),
    ], fill=255)
    sx, sy = int(tx * S * 0.020), int(ty * S * 0.020)
    up = ImageChops.offset(ImageChops.multiply(tri_mask, top_clip), sx, sy)
    lo = ImageChops.offset(ImageChops.multiply(tri_mask, bot_clip), -sx // 2, -sy // 2)

    ug = linear_gradient_rect(S, (S * 0.34, S * 0.24, S * 0.76, S * 0.56), (132, 255, 236, 255), (18, 198, 235, 255), 128)
    ui = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ui.paste(ug, (0, 0), up)
    canvas.alpha_composite(ui)

    lg = linear_gradient_rect(S, (S * 0.32, S * 0.44, S * 0.75, S * 0.76), (56, 152, 255, 255), (146, 86, 255, 255), 122)
    li = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    li.paste(lg, (0, 0), lo)
    canvas.alpha_composite(li)

    # Dynamic state dot
    dx, dy = S * 0.720, S * 0.280
    dr = S * 0.046 * dot_scale
    canvas.alpha_composite(radial_glow(S, (dx, dy), dr * 4.2, (*dot_glow_rgb, 200), 2.1))
    dm = Image.new("L", (S, S), 0)
    ImageDraw.Draw(dm).ellipse([dx - dr, dy - dr, dx + dr, dy + dr], fill=255)
    dg = linear_gradient_rect(S, (dx - dr, dy - dr, dx + dr, dy + dr), (*dot_top, 255), (*dot_bot, 255), 135)
    di = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    di.paste(dg, (0, 0), dm)
    canvas.alpha_composite(di)

    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    canvas.save(OUT_DIR / out_name, format="ICO", sizes=sizes)
    print(f"Saved {out_name}")


if __name__ == "__main__":
    # Keep existing primary synthclip.ico intact; generate dynamic tray state variants.
    render_variant((255, 110, 130), (255, 36, 68), (255, 48, 82), 1.45, "synthclip-recording.ico")
    render_variant((255, 212, 102), (245, 160, 20), (245, 185, 66), 1.45, "synthclip-paused.ico")
    render_variant((150, 162, 184), (92, 104, 126), (120, 132, 152), 1.35, "synthclip-muted.ico")
