"""Generate a modern, minimalist, high-craft app icon for SynthClip.

Renders at 4x supersampling (2048x2048) and downsamples cleanly to 1024/256
PNGs plus a multi-resolution Windows .ico (16, 24, 32, 48, 64, 128, 256).
"""

import math
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageChops

OUT_DIR = Path(r"c:\Users\Dev\Documents\SynthClip\assets")
OUT_DIR.mkdir(parents=True, exist_ok=True)

S = 2048  # 4x supersample canvas for silky-smooth anti-aliased curves


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def lerp_color(c1, c2, t: float):
    t = max(0.0, min(1.0, t))
    return tuple(int(round(lerp(c1[i], c2[i], t))) for i in range(len(c1)))


def make_squircle_mask(size: int, margin: int, power: float = 5.4) -> Image.Image:
    """Superellipse (Apple/Win11 continuous-corner squircle) mask."""
    mask = Image.new("L", (size, size), 0)
    cx = cy = size / 2.0
    r = size / 2.0 - margin
    pts = []
    steps = 720
    for i in range(steps):
        ang = 2.0 * math.pi * i / steps
        ca = math.cos(ang)
        sa = math.sin(ang)
        x = cx + r * math.copysign(abs(ca) ** (2.0 / power), ca)
        y = cy + r * math.copysign(abs(sa) ** (2.0 / power), sa)
        pts.append((x, y))
    ImageDraw.Draw(mask).polygon(pts, fill=255)
    return mask


def linear_gradient_rect(size: int, box, c_start, c_end, angle_deg: float = 135.0) -> Image.Image:
    """Smooth linear gradient focused accurately across `box = (x0, y0, x1, y1)`."""
    x0, y0, x1, y1 = box
    rad = math.radians(angle_deg)
    dx, dy = math.cos(rad), math.sin(rad)
    g = 256
    inv = 1.0 / (g - 1)
    small = Image.new("RGBA", (g, g))
    px = small.load()
    cx = (x0 + x1) * 0.5 / size
    cy = (y0 + y1) * 0.5 / size
    span_x = max(0.05, (x1 - x0) / size)
    span_y = max(0.05, (y1 - y0) / size)
    # Normalization factor along projection axis
    half_proj = 0.5 * (abs(dx) * span_x + abs(dy) * span_y)
    for y in range(g):
        ny = y * inv - cy
        for x in range(g):
            nx = x * inv - cx
            proj = (nx * dx + ny * dy) / max(0.05, half_proj)
            t = 0.5 + 0.5 * proj
            px[x, y] = lerp_color(c_start, c_end, t)
    return small.resize((size, size), Image.Resampling.BICUBIC)


def radial_glow(size: int, center_xy, radius: float, color_rgba, power: float = 2.2) -> Image.Image:
    g = 256
    scale = g / size
    cx, cy = center_xy[0] * scale, center_xy[1] * scale
    rr = radius * scale
    img = Image.new("RGBA", (g, g), (0, 0, 0, 0))
    px = img.load()
    r0, g0, b0, a0 = color_rgba
    for y in range(g):
        dy = y - cy
        for x in range(g):
            dx = x - cx
            d = math.hypot(dx, dy) / rr
            if d < 1.0:
                alpha = int(round(a0 * ((1.0 - d) ** power)))
                px[x, y] = (r0, g0, b0, alpha)
    return img.resize((size, size), Image.Resampling.BICUBIC)


def rounded_polygon(points, corner_radius: float, steps_per_corner: int = 28):
    n = len(points)
    out = []
    for i in range(n):
        p_prev = points[(i - 1) % n]
        p_curr = points[i]
        p_next = points[(i + 1) % n]

        v1 = (p_prev[0] - p_curr[0], p_prev[1] - p_curr[1])
        v2 = (p_next[0] - p_curr[0], p_next[1] - p_curr[1])
        l1 = math.hypot(*v1)
        l2 = math.hypot(*v2)
        u1 = (v1[0] / l1, v1[1] / l1)
        u2 = (v2[0] / l2, v2[1] / l2)

        dot = max(-1.0, min(1.0, u1[0] * u2[0] + u1[1] * u2[1]))
        half = math.acos(dot) / 2.0
        dist = min(corner_radius / max(0.001, math.tan(half)), min(l1, l2) * 0.42)

        t1 = (p_curr[0] + u1[0] * dist, p_curr[1] + u1[1] * dist)
        t2 = (p_curr[0] + u2[0] * dist, p_curr[1] + u2[1] * dist)
        for s in range(steps_per_corner + 1):
            t = s / steps_per_corner
            omt = 1.0 - t
            out.append((
                omt * omt * t1[0] + 2 * omt * t * p_curr[0] + t * t * t2[0],
                omt * omt * t1[1] + 2 * omt * t * p_curr[1] + t * t * t2[1],
            ))
    return out


def draw_rounded_bracket(draw: ImageDraw.ImageDraw, cx, cy, sx, sy, length, width, color):
    r = width * 0.5
    p_end_x = cx + sx * length
    p_end_y = cy + sy * length
    draw.line([(cx, cy), (p_end_x, cy)], fill=color, width=width)
    draw.line([(cx, cy), (cx, p_end_y)], fill=color, width=width)
    for px, py in ((cx, cy), (p_end_x, cy), (cx, p_end_y)):
        draw.ellipse([px - r, py - r, px + r, py + r], fill=color)


def main():
    canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    margin = int(S * 0.068)

    # 1. Grounded drop shadow
    outer_mask = make_squircle_mask(S, margin=margin, power=5.2)
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    shadow.paste(Image.new("RGBA", (S, S), (0, 0, 0, 150)), (0, int(S * 0.022)), outer_mask)
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=int(S * 0.024)))
    canvas.alpha_composite(shadow)

    # 2. Deep obsidian-slate squircle body with subtle directional lighting
    body_bg = linear_gradient_rect(
        S,
        (margin, margin, S - margin, S - margin),
        (23, 28, 41, 255),
        (8, 10, 15, 255),
        angle_deg=122,
    )
    body_bg.alpha_composite(radial_glow(S, (S * 0.34, S * 0.30), S * 0.44, (36, 236, 218, 66), power=2.1))
    body_bg.alpha_composite(radial_glow(S, (S * 0.68, S * 0.72), S * 0.46, (124, 92, 255, 72), power=2.1))
    body_bg.alpha_composite(radial_glow(S, (S * 0.50, S * 0.05), S * 0.52, (220, 240, 255, 24), power=2.8))

    # Subtle rounded camera-frame corner ticks pushed comfortably inside the squircle
    vf_layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    vd = ImageDraw.Draw(vf_layer)
    inset = int(S * 0.175)
    b_len = int(S * 0.068)
    b_w = int(S * 0.011)
    b_col = (225, 235, 255, 34)
    x0, y0, x1, y1 = inset, inset, S - inset, S - inset
    for cx, cy, sx, sy in ((x0, y0, 1, 1), (x1, y0, -1, 1), (x0, y1, 1, -1), (x1, y1, -1, -1)):
        draw_rounded_bracket(vd, cx, cy, sx, sy, b_len, b_w, b_col)
    body_bg.alpha_composite(vf_layer)

    body = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    body.paste(body_bg, (0, 0), outer_mask)
    canvas.alpha_composite(body)

    # 3. Crisp metallic rim highlight (top-left bright cool silver-cyan -> bottom-right deep indigo)
    inner_mask = make_squircle_mask(S, margin=margin + int(S * 0.008), power=5.2)
    rim_mask = ImageChops.subtract(outer_mask, inner_mask)
    rim_grad = linear_gradient_rect(
        S,
        (margin, margin, S - margin, S - margin),
        (180, 244, 248, 150),
        (118, 102, 224, 92),
        angle_deg=135,
    )
    rim = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    rim.paste(rim_grad, (0, 0), rim_mask)
    canvas.alpha_composite(rim)

    # 4. Main Emblem: sharp geometric Play triangle with precision diagonal "clip" slice
    tri_pts = [
        (S * 0.340, S * 0.245),
        (S * 0.758, S * 0.500),
        (S * 0.340, S * 0.755),
    ]
    tri_box = (S * 0.32, S * 0.24, S * 0.77, S * 0.76)
    tri_poly = rounded_polygon(tri_pts, corner_radius=S * 0.058, steps_per_corner=32)

    tri_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(tri_mask).polygon(tri_poly, fill=255)

    # Diagonal slice cleanly bisecting the play triangle so both halves clearly belong to it
    slice_angle = math.radians(-22.0)
    nx, ny = -math.sin(slice_angle), math.cos(slice_angle)
    tx, ty = math.cos(slice_angle), math.sin(slice_angle)
    cut_cx, cut_cy = S * 0.50, S * 0.515
    half_gap = S * 0.020
    far = S * 1.4

    top_clip = Image.new("L", (S, S), 0)
    ImageDraw.Draw(top_clip).polygon([
        (cut_cx - tx * far - nx * half_gap, cut_cy - ty * far - ny * half_gap),
        (cut_cx + tx * far - nx * half_gap, cut_cy + ty * far - ny * half_gap),
        (cut_cx + tx * far - nx * far, cut_cy + ty * far - ny * far),
        (cut_cx - tx * far - nx * far, cut_cy - ty * far - ny * far),
    ], fill=255)

    bot_clip = Image.new("L", (S, S), 0)
    ImageDraw.Draw(bot_clip).polygon([
        (cut_cx - tx * far + nx * half_gap, cut_cy - ty * far + ny * half_gap),
        (cut_cx + tx * far + nx * half_gap, cut_cy + ty * far + ny * half_gap),
        (cut_cx + tx * far + nx * far, cut_cy + ty * far + ny * far),
        (cut_cx - tx * far + nx * far, cut_cy - ty * far + ny * far),
    ], fill=255)

    upper_raw = ImageChops.multiply(tri_mask, top_clip)
    lower_raw = ImageChops.multiply(tri_mask, bot_clip)

    # Subtle kinetic shear along the slice line (modern motion-cut feel)
    sx = int(tx * S * 0.020)
    sy = int(ty * S * 0.020)
    upper_mask = ImageChops.offset(upper_raw, sx, sy)
    lower_mask = ImageChops.offset(lower_raw, -sx // 2, -sy // 2)

    combined_mask = ImageChops.lighter(upper_mask, lower_mask)

    # Soft radiant glow halo matching the emblem's exact gradient colors
    halo = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    halo_grad = linear_gradient_rect(
        S,
        tri_box,
        (46, 245, 224, 155),
        (134, 90, 255, 165),
        angle_deg=135,
    )
    halo.paste(halo_grad, (0, 0), combined_mask)
    halo = halo.filter(ImageFilter.GaussianBlur(radius=int(S * 0.044)))
    canvas.alpha_composite(halo)

    # Upper slice: luminous mint-cyan -> crisp electric cyan-blue
    upper_grad = linear_gradient_rect(
        S,
        (S * 0.34, S * 0.24, S * 0.76, S * 0.56),
        (132, 255, 236, 255),
        (18, 198, 235, 255),
        angle_deg=128,
    )
    upper_img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    upper_img.paste(upper_grad, (0, 0), upper_mask)
    # Soft glossy top sheen
    upper_sheen = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sheen_grad = linear_gradient_rect(
        S,
        (S * 0.34, S * 0.24, S * 0.72, S * 0.44),
        (255, 255, 255, 95),
        (255, 255, 255, 0),
        angle_deg=105,
    )
    upper_sheen.paste(sheen_grad, (0, 0), upper_mask)
    upper_img.alpha_composite(upper_sheen)
    canvas.alpha_composite(upper_img)

    # Lower slice: vivid electric cobalt -> rich neon indigo-violet
    lower_grad = linear_gradient_rect(
        S,
        (S * 0.32, S * 0.44, S * 0.75, S * 0.76),
        (56, 152, 255, 255),
        (146, 86, 255, 255),
        angle_deg=122,
    )
    lower_img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    lower_img.paste(lower_grad, (0, 0), lower_mask)
    canvas.alpha_composite(lower_img)

    # Crisp subtle edge highlight along the slice cut for tactile razor-sharpness
    slice_edge_layer = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # 2px upward offset subtracted to leave a delicate bright upper inner lip
    up_lip = ImageChops.subtract(upper_mask, ImageChops.offset(upper_mask, 0, -int(S * 0.005)))
    lip_grad = linear_gradient_rect(S, tri_box, (235, 255, 255, 110), (200, 230, 255, 45), angle_deg=0)
    slice_edge_layer.paste(lip_grad, (0, 0), up_lip)
    canvas.alpha_composite(slice_edge_layer)

    # 5. Sleek glowing live-record indicator dot (top-right, glass-lens soft specular)
    dot_cx, dot_cy = S * 0.720, S * 0.280
    dot_r = S * 0.042

    canvas.alpha_composite(radial_glow(S, (dot_cx, dot_cy), dot_r * 3.8, (255, 76, 106, 175), power=2.3))

    dot_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(dot_mask).ellipse(
        [dot_cx - dot_r, dot_cy - dot_r, dot_cx + dot_r, dot_cy + dot_r],
        fill=255,
    )
    dot_grad = linear_gradient_rect(
        S,
        (dot_cx - dot_r, dot_cy - dot_r, dot_cx + dot_r, dot_cy + dot_r),
        (255, 132, 152, 255),
        (240, 56, 92, 255),
        angle_deg=135,
    )
    dot_img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    dot_img.paste(dot_grad, (0, 0), dot_mask)
    # Soft feathered glass highlight (not a hard cartoon circle)
    soft_spec = radial_glow(S, (dot_cx - dot_r * 0.22, dot_cy - dot_r * 0.24), dot_r * 0.65, (255, 255, 255, 165), power=1.8)
    spec_clipped = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    spec_clipped.paste(soft_spec, (0, 0), dot_mask)
    dot_img.alpha_composite(spec_clipped)
    canvas.alpha_composite(dot_img)

    # Export PNGs + multi-size Windows .ico
    img_1024 = canvas.resize((1024, 1024), Image.Resampling.LANCZOS)
    img_256 = canvas.resize((256, 256), Image.Resampling.LANCZOS)

    png_1024_path = OUT_DIR / "synthclip-icon-1024.png"
    png_256_path = OUT_DIR / "synthclip-icon.png"
    ico_path = OUT_DIR / "synthclip.ico"

    img_1024.save(png_1024_path, "PNG")
    img_256.save(png_256_path, "PNG")

    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    img_1024.save(ico_path, format="ICO", sizes=sizes)

    print(f"Saved: {png_1024_path} ({png_1024_path.stat().st_size} bytes)")
    print(f"Saved: {png_256_path} ({png_256_path.stat().st_size} bytes)")
    print(f"Saved: {ico_path} ({ico_path.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
