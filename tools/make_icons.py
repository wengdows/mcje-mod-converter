#!/usr/bin/env python3
"""生成应用图标资源（转换箭头 + 红色 MOD）。

用法：python3 tools/make_icons.py
产物：
  icons/app-icon.png / app-icon.svg
  windows/assets/icon.ico / icon_256.rgba
  android/app/src/main/res/mipmap-*/ic_launcher.png 等
"""
import math
import os
import struct

from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SIZE = 2048          # 超采样画布
SS = 4               # 缩小倍数 → 512 输出基准
BASE = SIZE // SS    # 512

C_BG_TOP = (32, 40, 54)
C_BG_BOTTOM = (18, 22, 30)
C_ARROW = (79, 140, 255)
C_ARROW_LIGHT = (120, 174, 255)
C_RED = (226, 59, 52)
FONT_PATH = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"


def rounded_mask(size, radius):
    m = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(m)
    d.rounded_rectangle([0, 0, size - 1, size - 1], radius=radius, fill=255)
    return m


def vertical_gradient(size, top, bottom):
    img = Image.new("RGB", (1, size))
    px = img.load()
    for y in range(size):
        t = y / max(1, size - 1)
        px[0, y] = tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
    return img.resize((size, size))


def ring_arrow(draw, cx, cy, radius, width, start, end, color):
    """顺时针圆弧 + 末端箭头。start/end 为角度（度，0=右，顺时针）。"""
    box = [cx - radius, cy - radius, cx + radius, cy + radius]
    draw.arc(box, start=start, end=end, fill=color, width=width)
    for a_deg in (start, end):
        rad = math.radians(a_deg)
        px, py = cx + radius * math.cos(rad), cy + radius * math.sin(rad)
        r = width / 2
        draw.ellipse([px - r, py - r, px + r, py + r], fill=color)

    rad = math.radians(end)
    px, py = cx + radius * math.cos(rad), cy + radius * math.sin(rad)
    tangent = (-math.sin(rad), math.cos(rad))
    normal = (math.cos(rad), math.sin(rad))
    tip = (px + tangent[0] * width * 1.05, py + tangent[1] * width * 1.05)
    hw = width * 0.92
    b1 = (px + normal[0] * hw, py + normal[1] * hw)
    b2 = (px - normal[0] * hw, py - normal[1] * hw)
    draw.polygon([tip, b1, b2], fill=color)


def build_icon(size):
    img = vertical_gradient(SIZE, C_BG_TOP, C_BG_BOTTOM).convert("RGBA")
    d = ImageDraw.Draw(img)
    cx = cy = SIZE // 2

    # 中心柔光
    glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    for i in range(60, 0, -1):
        r = SIZE * 0.30 * i / 60
        alpha = int(12 * (1 - i / 60))
        gd.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(79, 140, 255, alpha))
    img = Image.alpha_composite(img, glow)
    d = ImageDraw.Draw(img)

    radius = SIZE * 0.315
    width = int(SIZE * 0.055)
    ring_arrow(d, cx, cy, radius, width, 22, 158, C_ARROW)
    ring_arrow(d, cx, cy, radius, width, 202, 338, C_ARROW_LIGHT)

    # 红色 MOD 文字（宽度控制在箭头内圈）
    max_w = SIZE * 0.46
    font_size = int(SIZE * 0.26)
    while True:
        font = ImageFont.truetype(FONT_PATH, font_size)
        bbox = d.textbbox((0, 0), "MOD", font=font)
        w = bbox[2] - bbox[0]
        if w <= max_w or font_size < 40:
            break
        font_size -= 8
    bbox = d.textbbox((0, 0), "MOD", font=font)
    tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
    pos = (cx - tw / 2 - bbox[0], cy - th / 2 - bbox[1])
    # 描边 + 填充
    d.text(pos, "MOD", font=font, fill=C_RED, stroke_width=int(font_size * 0.03),
           stroke_fill=(140, 26, 22))

    icon = img.resize((size, size), Image.LANCZOS)
    mask = rounded_mask(size, int(size * 0.225))
    icon.putalpha(mask)
    return icon


def circle_variant(icon):
    size = icon.size[0]
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).ellipse([0, 0, size - 1, size - 1], fill=255)
    out = icon.copy()
    out.putalpha(mask)
    return out


def main():
    icons_dir = os.path.join(ROOT, "icons")
    os.makedirs(icons_dir, exist_ok=True)
    master = build_icon(1024)
    master.save(os.path.join(icons_dir, "app-icon.png"))
    master.resize((512, 512), Image.LANCZOS).save(
        os.path.join(icons_dir, "app-icon-512.png"))

    # Windows：.ico + 原始 RGBA（供 eframe 窗口图标使用，避免引入解码依赖）
    win_assets = os.path.join(ROOT, "windows", "assets")
    os.makedirs(win_assets, exist_ok=True)
    ico_sizes = [(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (16, 16)]
    master.save(os.path.join(win_assets, "icon.ico"), format="ICO", sizes=ico_sizes)
    master.save(os.path.join(win_assets, "icon.png"))
    rgba = master.resize((256, 256), Image.LANCZOS).convert("RGBA")
    with open(os.path.join(win_assets, "icon_256.rgba"), "wb") as f:
        f.write(rgba.tobytes())

    # Android：传统 mipmap + 自适应图标前景
    res = os.path.join(ROOT, "android", "app", "src", "main", "res")
    densities = {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}
    for name, px in densities.items():
        d = os.path.join(res, "mipmap-" + name)
        os.makedirs(d, exist_ok=True)
        ic = master.resize((px, px), Image.LANCZOS)
        ic.save(os.path.join(d, "ic_launcher.png"))
        circle_variant(ic).save(os.path.join(d, "ic_launcher_round.png"))
        # 自适应图标前景：内容缩放到 66% 安全区，透明背景
        fg = Image.new("RGBA", (px * 2, px * 2), (0, 0, 0, 0))
        inner = master.resize((int(px * 1.32), int(px * 1.32)), Image.LANCZOS)
        fg.paste(inner, ((fg.size[0] - inner.size[0]) // 2,
                         (fg.size[1] - inner.size[1]) // 2), inner)
        fg.save(os.path.join(d, "ic_launcher_foreground.png"))
    print("icons generated")

    # 尺寸校验信息
    with open(os.path.join(icons_dir, "app-icon.svg"), "w", encoding="utf-8") as f:
        f.write(SVG)


SVG = """<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#202836"/>
      <stop offset="1" stop-color="#12161e"/>
    </linearGradient>
  </defs>
  <rect x="0" y="0" width="512" height="512" rx="115" fill="url(#bg)"/>
  <g fill="none" stroke="#4f8cff" stroke-width="28" stroke-linecap="round">
    <path d="M 105 300 A 160 160 0 0 0 190 405"/>
    <path d="M 407 212 A 160 160 0 0 0 322 107" stroke="#78aeff"/>
  </g>
  <g fill="#4f8cff">
    <polygon points="196,406 178,360 226,376"/>
  </g>
  <g fill="#78aeff">
    <polygon points="316,106 334,152 286,136"/>
  </g>
  <text x="256" y="292" text-anchor="middle" font-family="DejaVu Sans, Arial, sans-serif"
        font-size="118" font-weight="bold" fill="#e23b34">MOD</text>
</svg>"""


if __name__ == "__main__":
    # SVG 常量需要先定义再写文件
    main()
