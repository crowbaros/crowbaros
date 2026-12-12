# SPDX-License-Identifier: MIT

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2560, 1440
X = np.arange(W, dtype=np.float32)[None, :]
Y = np.arange(H, dtype=np.float32)[:, None]


def rgb(code):
    return np.array(list(bytes.fromhex(code)), np.float32)


def image(pixels):
    return Image.fromarray(np.clip(pixels + 0.5, 0, 255).astype(np.uint8))


def pixels(pic):
    return np.array(pic, np.float32)


def gradient(*stops):
    rows, colors = zip(*stops)
    ramp = [np.interp(Y, rows, channel) for channel in zip(*map(rgb, colors))]
    return np.stack(ramp, axis=2).astype(np.float32).repeat(W, axis=1)


def noise(rng, across, down, height=H):
    grid = rng.standard_normal((down, across), dtype=np.float32)
    return pixels(Image.fromarray(grid).resize((W, height), Image.Resampling.BICUBIC))


def glow(x, y, rx, ry):
    return np.exp(-(((X - x) / rx) ** 2 + ((Y - y) / ry) ** 2))


def tint(canvas, color, opacity):
    canvas += (rgb(color) - canvas) * np.clip(opacity, 0, 1)[:, :, None]


def sky(rng, horizon, light, *stops):
    canvas = gradient(*stops)
    tint(canvas, "ffd1b5", glow(light, horizon, 820, 265) * 0.71)
    vapor = noise(rng, 6, 21) + noise(rng, 18, 74) * 0.55
    vapor += noise(rng, 54, 185) * 0.28 + noise(rng, 140, 390) * 0.16
    vapor += noise(rng, 355, 800) * 0.085
    drift = 0.000027 * (X - light) ** 2 + 13 * noise(rng, 7, 16)
    rows = np.clip(Y + drift, 0, H - 1).astype(int)
    vapor = vapor[rows, X.astype(int)]
    veil = np.exp(-((Y - horizon + 200) / 295) ** 2)
    tint(canvas, "5c4e88", (vapor - 0.18) * 0.3 * veil)
    rim = np.maximum(vapor - np.roll(vapor, -7, axis=0), 0) * np.clip(vapor, 0, 1)
    tint(canvas, "ffccbd", rim * 0.54 * veil)
    return canvas


def lights(pic, radius, strength):
    base = pixels(pic)
    neighborhood = pixels(pic.filter(ImageFilter.GaussianBlur(6)))
    sources = image(np.maximum(base - neighborhood - 38, 0) * 2.0)
    return image(base + pixels(sources.filter(ImageFilter.GaussianBlur(radius))) * strength)


def district(rng, pic, base, heights, width, tone, power):
    draw = ImageDraw.Draw(pic)
    height = np.interp(X[0], np.linspace(0, W, len(heights)), heights)
    x = -5
    while x < W:
        w = int(width * rng.uniform(0.55, 1.45))
        top = base - int(height[max(x, 0)] * rng.uniform(0.36, 1.1))
        color = rgb(tone) + rng.uniform(-6, 7)
        wall, side = tuple(color.astype(int)), tuple((color + [14, 10, 16]).astype(int))
        edge = x + int(w * rng.uniform(0.2, 0.42))
        draw.rectangle((x, top, x + w, base), wall)
        draw.rectangle((x, top, edge, base), side)
        if rng.random() < 0.48:
            draw.rectangle((x + w // 5, top - w // 6, x + w * 3 // 4, top), wall)
        elif w > 40 and rng.random() < 0.5:
            draw.polygon([(x, top), (x + w, top - w // 3), (x + w, top)], wall)
        for _ in range(rng.integers(0, 5)):
            roof = x + rng.integers(0, w - 2)
            draw.rectangle((roof, top - rng.integers(2, 9), roof + rng.integers(1, 6), top), wall)
        if rng.random() < 0.31:
            tip = top - int(w * rng.uniform(0.32, 1.08))
            draw.line((edge, top, edge, tip), wall)
            if w > 34:
                draw.line((edge, tip, edge, tip + 1), "#ff897b", 2)
        if power:
            pitch = max(4, width // 10)
            for col in range(x + pitch, x + w - 1, pitch):
                draw.line((col, top + 2, col, base), tuple((color - 4).astype(int)))
            if w > 32 and rng.random() < 0.38:
                draw.line((x, top + 3, x + w, top + 3), "#c5a2b7", 1)
                draw.line((x, top + 7, x + w, top + 7), "#8e7c9f", 1)
            if w > 48 and rng.random() < 0.3:
                draw.line((edge, top + 2, edge, base), "#b88ea0", 1)
            for y in range(top + pitch, base, pitch + 2):
                if rng.random() < 0.34:
                    continue
                office = rgb(rng.choice(["ffbb94", "ffe5bb", "dad6ff", "aaaafc"]))
                lit = rng.uniform(0.09, 0.64)
                for col in range(x + 2, x + w - pitch, pitch):
                    if rng.random() < lit:
                        lamp = color + (office - color) * rng.uniform(0.16, power)
                        draw.line((col, y, col + pitch // 2, y), tuple(lamp.astype(int)), max(1, (pitch + 1) // 3))
        x += max(3, int(w * rng.uniform(0.72, 1.12)))


def reflections(rng, pic, shore):
    canvas = pixels(pic)
    h = H - shore
    depth = Y[:h] / h
    wave = noise(rng, 36, 77, h) + 0.5 * noise(rng, 91, 205, h)
    swell = noise(rng, 16, 42, h) + 0.25 * wave
    rows = shore - 3 - Y[:h] * 0.83 + wave * (6 + 80 * depth)
    cols = np.clip(X + swell * (1.5 + 12 * depth), 0, W - 1).astype(int)
    mirror = canvas[np.clip(rows, 0, shore - 1).astype(int), cols]
    water = canvas[shore:]
    water[:] = mirror * (0.78 - 0.60 * depth[:, :, None])
    water += (wave * 3 + 1)[:, :, None] + rgb("10112c") * (0.3 + depth[:, :, None] * 0.32)
    glints = np.maximum(canvas[shore - 19:shore].max(axis=0) - 101, 0)
    glints = np.maximum(glints, 0.35 * np.roll(glints, 3, axis=0))
    broken = np.clip(wave - 0.33, 0, 1.6) * np.exp(-2.6 * depth)
    water += glints[cols] * broken[:, :, None] * 0.84
    water *= 1 - 0.29 * depth[:, :, None]
    return image(canvas)


def exchange(rng, pic, x, base):
    draw = ImageDraw.Draw(pic)
    draw.line((x, 410, x, 493), "#2d294b", 3)
    draw.line((x, 438, x, 490), "#565078", 7)
    draw.line((x, 438, x, 476), "#ffcdae", 2)
    draw.ellipse((x - 2, 407, x + 2, 411), "#ff8d84")
    for half, top in [(9, 476), (17, 499), (25, 531), (33, 563), (44, 632), (56, 841)]:
        draw.rectangle((x - half, top, x + half, base), "#292845")
        draw.rectangle((x - half, top, x - half // 3, base), "#49446b")
        draw.line((x - half, top, x + half, top), "#d092a5", 2)
        for col in range(x - half + 3, x + half, 6):
            draw.line((col, top + 6, col, base), "#222343", 2)
            if top < 575:
                draw.line((col, top + 4, col, top + 23), "#ffd6af", 2)
            for y in range(top + 31, min(top + 220, base), 9):
                if rng.random() < 0.36:
                    draw.line((col, y, col, y + 2), rng.choice(["#937e93", "#dfac99", "#64628a"]), 2)


def lilac_exchange(rng):
    canvas = sky(rng, 853, 1070, (0, "202349"), (325, "56538e"), (618, "b18bc4"), (884, "fca6a8"))
    tint(canvas, "c894ef", glow(1130, 490, 1300, 204) * 0.22)
    moon = (X - 1250) ** 2 + (Y - 459) ** 2
    shade = (X - 1236) ** 2 + (Y - 446) ** 2
    tint(canvas, "fff3e0", 0.12 * np.exp(-moon / 8500))
    tint(canvas, "fff5dd", np.clip(43 - np.sqrt(moon), 0, 1) * np.clip(np.sqrt(shade) - 43, 0, 1))
    pic = image(canvas)
    draw = ImageDraw.Draw(pic)
    for _ in range(309):
        x, y = rng.integers(0, W), rng.integers(0, 460)
        star = rng.choice(["#8585b4", "#b6b5e0", "#e3d6fa"])
        if (x - 1250) ** 2 + (y - 459) ** 2 > 2600:
            draw.point((x, y), star)
    shore = 1010
    district(rng, pic, 963, [133, 258, 162, 126, 217, 290, 116, 202], 20, "967fa9", 0)
    district(rng, pic, 985, [224, 168, 294, 136, 100, 365, 203, 230], 33, "635d91", 0.32)
    mist = pixels(pic)
    tint(mist, "ffc2ae", glow(1050, 914, 890, 136) * 0.68)
    pic = image(mist)
    district(rng, pic, shore, [176, 232, 366, 233, 117, 205, 435, 267, 348, 180], 56, "3d3c68", 0.64)
    mist = pixels(pic)
    tint(mist, "e391b3", glow(1130, 939, 1390, 141) * 0.36)
    pic = image(mist)
    exchange(rng, pic, 1568, shore)
    district(rng, pic, shore, [129, 318, 183, 103, 75, 145, 253, 119, 211, 112], 71, "222341", 0.94)
    district(rng, pic, shore, [68, 64, 38, 80, 42, 90, 49, 87], 48, "151830", 0.63)
    draw = ImageDraw.Draw(pic)
    draw.line((0, shore - 5, W, shore - 5), "#14162e", 10)
    for x in np.cumsum(rng.integers(9, 27, 160)):
        if rng.random() < 0.69:
            draw.line((x, shore - 11, x + rng.integers(1, 5), shore - 11), "#ffc183", 2)
    for x in (386, 437, 467, 744, 750, 1510, 1525, 1550, 2113, 2150, 2162):
        draw.ellipse((x - 3, shore - 15, x + 2, shore - 10), "#ffcd9d")
    canvas = pixels(lights(pic, 3, 0.95))
    haze = glow(440, 1000, 96, 39) + glow(1540, 1000, 160, 39) + glow(2135, 1000, 101, 44)
    tint(canvas, "f997a0", haze * 0.24)
    return reflections(rng, image(canvas), shore)


def ridge(rng, canvas, heights, tone, haze, roughness):
    profile = np.interp(X, np.linspace(0, W, len(heights)), heights)
    for step in range(7):
        detail = rng.standard_normal(16 * 2**step)
        profile += np.interp(X, np.linspace(0, W, len(detail)), detail) * roughness * 0.56**step
    profile = profile.astype(np.float32)
    depth = Y - profile
    fog = Y - pixels(Image.fromarray(profile).resize((12, 1)).resize((W, 1)))
    bank = rgb(tone) + (rgb(haze) - rgb(tone)) * np.clip(fog / 270, 0, 1)[:, :, None]
    canvas[:] = np.where(depth[:, :, None] >= 0, bank, canvas)
    return profile[0]


def pines(rng, draw, profile, color, size):
    for x in range(0, W, max(3, size // 11)):
        h = int(size * rng.uniform(0.22, 1.16))
        y = profile[x] + size * 0.13 - h
        if y >= H:
            continue
        draw.line((x, y, x, y + h), color, max(1, h // 26))
        for tier in range(3, 21):
            width = tier * h * rng.uniform(0.005, 0.012)
            top = y + tier * h / 20
            draw.polygon([(x, top - 0.19 * h), (x - width, top), (x, top - 0.04 * h),
                          (x + width, top + 0.02 * h)], color)


def detail(pic, draw, *args):
    layer = Image.new("RGBA", (2 * W, 2 * H))
    draw(ImageDraw.Draw(layer), *args)
    overlay = layer.resize((W, H), Image.Resampling.LANCZOS)
    pic.paste(overlay, mask=overlay)
    return pic


def cables(draw):
    steel = "#232340"

    def height(x):
        return 181 + 0.324 * x - 0.000083 * x**2

    for lift, width in [(0, 6), (-9, 3), (-54, 3)]:
        path = [(2 * x, 2 * (height(x) + lift * (1 - x / 3200))) for x in range(0, W + 1, 4)]
        draw.line(path, steel, width)

    for car, scale in [(1527, 0.47), (978, 1.0)]:
        def point(x, y):
            return (2 * (car + x * scale), 2 * (height(car) + y * scale))

        def panel(color, *xy):
            draw.polygon([point(*p) for p in xy], color)

        for x in range(-20, 23, 10):
            y = (0.324 - 0.000166 * car) * x
            draw.ellipse((point(x - 4, y - 5), point(x + 4, y + 3)), steel)
        draw.line([point(-22, -2), point(20, 5)], steel, int(11 * scale))
        draw.line([point(0, 0), point(0, 22), point(-12, 35), point(-12, 59)], steel, int(10 * scale))
        panel(steel, (-12, 32), (18, 58), (-12, 52))
        panel(steel, (-61, 57), (-37, 51), (44, 51), (66, 61), (73, 88),
              (63, 137), (42, 146), (-44, 146), (-63, 132), (-69, 85))
        panel("#393452", (-58, 60), (40, 55), (67, 65), (-15, 65))
        panel("#ad7483", (-62, 63), (-10, 64), (66, 63), (66, 66), (-62, 66))
        panel("#ffce95", (-59, 69), (31, 69), (35, 85), (32, 109), (-60, 109), (-64, 86))
        panel("#cc8780", (37, 69), (60, 70), (66, 87), (61, 105), (38, 108), (40, 86))
        panel("#534366", (-60, 114), (31, 114), (28, 139), (-46, 139), (-58, 131))
        panel("#ffdfae", (-57, 71), (-39, 71), (-60, 94), (-62, 86))
        panel("#ffe0ad", (-12, 71), (8, 71), (-12, 93))
        shadow = "#5b4358"
        riders = [(-49, 90, 1), (-29, 95, 1), (20, 87, -1)] if scale > 0.5 else [(-3, 91, -1), (19, 89, -1)]
        for x, y, look in riders:
            draw.ellipse((point(x - 4, y - 5), point(x + 4, y + 5)), shadow)
            panel(shadow, (x + 3 * look, y - 2), (x + 6 * look, y + 2), (x + 3 * look, y + 3))
            panel(shadow, (x - 10, 110), (x - 8, y + 9), (x - 2, y + 5), (x - 2, y + 3),
                  (x + 2, y + 3), (x + 2, y + 6), (x + 7, y + 8), (x + 10, 110))
        for x in (-38, -15, 9, 49):
            draw.line((point(x, 67), point(x, 111)), steel, max(2, int(8 * scale)))
        draw.line([point(-54, 117), point(30, 117)], "#c4828b", int(4 * scale))
        draw.line([point(-42, 141), point(35, 141)], "#8b687a", 2)
        draw.line([point(-15, 111), point(-15, 140)], steel, 2)
        draw.line([point(9, 111), point(9, 140)], steel, 2)
        draw.ellipse((point(-55, 122), point(-51, 126)), "#ff9577")
        draw.ellipse((point(21, 122), point(25, 126)), "#ff9577")


def hillside_local(rng):
    canvas = sky(rng, 712, 1670, (0, "433f74"), (324, "a18cc4"), (602, "e49dad"), (747, "ffc7aa"))
    sun = np.hypot(X - 1822, Y - 595)
    tint(canvas, "ffe3bc", np.exp(-sun / 122) * 0.85)
    tint(canvas, "fff6dc", 61 - sun)
    ridge(rng, canvas, [470, 563, 668, 643, 563, 643, 631, 609, 620], "b588a8", "edb6bf", 23)
    ridge(rng, canvas, [587, 661, 615, 768, 748, 736, 685, 620], "8976a1", "d9b1c4", 17)
    ridge(rng, canvas, [680, 800, 695, 828, 804, 900, 760, 722, 671], "605c8c", "c1a1bc", 12)
    tint(canvas, "ffd4bb", glow(1830, 598, 504, 165) * 0.49)
    pic = image(canvas)
    district(rng, pic, 973, [118, 72, 44, 84, 123, 43, 60], 14, "766a94", 0.45)
    canvas = pixels(pic)
    tint(canvas, "e8bcca", glow(1580, 979, 1300, 87) * 0.65)
    inlet = noise(rng, 84, 622) * 3
    lake = rgb("726996") + glow(1810, 1020, 702, 180)[:, :, None] * rgb("74595b")
    canvas[973:] = (lake + inlet[:, :, None])[973:]
    ridge(rng, canvas, [701, 746, 871, 932, 1008, 1017, 1195, 1500], "3c416c", "7b7098", 9)
    ridge(rng, canvas, [1480, 1310, 1155, 1100, 1034, 993, 902, 825], "444366", "887999", 11)
    pic = image(canvas)
    draw = ImageDraw.Draw(pic)
    for _ in range(64):
        x = rng.integers(0, W)
        y = 1110 - 0.14 * abs(x - 1410) + rng.normal(0, 46)
        for _ in range(28):
            a, b = x + rng.normal(0, 47), y + rng.normal(0, 8)
            if 0 < a < W and 0 < b < H and canvas[int(b), int(a), 0] < 115:
                draw.line((a, b, a + rng.uniform(1, 4), b), rng.choice(["#ffbd8a", "#ffd8ae", "#dca7ab"]), 2)
    canvas = pixels(lights(pic, 3, 1.5))
    trees = ridge(rng, canvas, [866, 916, 955, 1084, 1172, 1270, 1278, 1220, 1125], "292c50", "57537c", 13)
    pic = image(canvas)
    pines(rng, ImageDraw.Draw(pic), trees, "#292c50", 33)
    canvas = pixels(pic)
    trees = ridge(rng, canvas, [963, 1069, 1190, 1266, 1374, 1425, 1375, 1255], "181b36", "10152b", 17)
    pic = image(canvas)
    pines(rng, ImageDraw.Draw(pic), trees, "#181b36", 97)
    return detail(pic, cables)


def bokeh(canvas, x, y, radius, color, amount, blur):
    reach = int(radius * 1.6) + 1
    rows = slice(max(0, y - reach), max(0, y + reach))
    cols = slice(max(0, x - reach), max(0, x + reach))
    u = (X[:, cols] - x) / radius
    v = (Y[rows] - y) / (radius * 1.07)
    r = np.hypot(u + v * (x - W / 2) * 0.00012, v)
    edge = np.clip((1 - r) / blur + 0.5, 0, 1)
    ring = 0.26 * np.exp(-((r - 0.91) / (0.06 + blur * 0.4)) ** 2)
    intensity = edge * (0.68 + 0.18 * r + ring) + 0.24 * np.exp(-2.3 * r**2)
    canvas[rows, cols] += rgb(color) * amount * intensity[:, :, None]


def rain(rng):
    glass = np.zeros((H, W), dtype=np.float32)
    for count, low, high in [(5200, 1, 3), (940, 3, 7), (192, 7, 17), (13, 17, 34)]:
        for _ in range(count):
            x, y = rng.integers(0, W), rng.integers(0, H)
            r = rng.uniform(low, high)
            length = rng.uniform(0.77, 1.44)
            skew = rng.uniform(-0.27, 0.27)
            rows = slice(max(0, y - int(2 * r)), y + int(2 * r) + 1)
            cols = slice(max(0, x - int(2 * r)), x + int(2 * r) + 1)
            v = (Y[rows] - y) / (r * length)
            u = (X[:, cols] - x) / r + skew * v
            d = (u * (1 - v * 0.16))**2 + v**2
            d += 0.079 * np.sin(u * 4 + 2 * v + x) * np.sin(3 * v + y)
            drop = np.maximum(0, 1 - d) * r * 0.52
            glass[rows, cols] = np.maximum(glass[rows, cols], drop)
            if r > 11 and rng.random() < 0.28:
                trace = rng.uniform(6, 23) * r
                for offset in range(int(trace), 0, -3):
                    row = y - offset
                    center = x + 0.055 * offset + 5 * np.sin(offset / r + x) + 2 * np.sin(offset / 8)
                    start = max(0, int(center - 0.6 * r))
                    stop = int(center + 0.6 * r) + 1
                    if row < 0:
                        continue
                    width = (1 - offset / trace) * r * 0.20 + 0.65
                    runoff = np.maximum(0, 1 - ((X[:, start:stop] - center) / width)**2) * width * 0.24
                    area = glass[row:row + 3, start:stop]
                    np.maximum(area, runoff, out=area)
    return glass


def rain_delay(rng):
    canvas = gradient((0, "13152f"), (590, "343062"), (920, "201e40"), (1440, "0e1226"))
    canvas += noise(rng, 29, 3)[:, :, None] * 6
    canvas += glow(1770, 720, 520, 508)[:, :, None] * rgb("432b59")
    canvas += glow(489, 799, 342, 258)[:, :, None] * rgb("572134")
    for center, height, radius, color, strength in [
        (230, 510, 87, "857bff", 0.32), (493, 830, 93, "ff5e49", 0.59),
        (760, 745, 56, "ffb978", 0.44), (1240, 810, 29, "c4abff", 0.35),
        (1620, 790, 52, "b69eff", 0.43), (1893, 598, 127, "bc96ff", 0.44),
        (2280, 765, 91, "697fff", 0.37), (2110, 935, 105, "ffc68e", 0.55),
    ]:
        for _ in range(12):
            x, y = int(rng.normal(center, radius * 1.6)), int(rng.normal(height, radius * 1.3))
            bokeh(canvas, x, y, radius * rng.uniform(0.39, 1.2), color,
                  strength * rng.uniform(0.28, 1), rng.uniform(0.11, 0.64))
    canvas += noise(rng, 202, 6)[:, :, None] * 1.3
    street = canvas[700:920].mean(axis=0)
    pavement = np.clip((Y - 893) / 427, 0, 1) * np.exp(-((Y - 1023) / 338)**2)
    canvas += street * pavement[:, :, None] * 0.57
    canvas += glow(681, 783, 403, 95)[:, :, None] * rgb("472310")
    canvas = 311 * (1 - np.exp(-canvas / 269))
    glass = rain(rng)
    glass = (glass * 2 + np.roll(glass, 1, axis=0) + np.roll(glass, 1, axis=1)) * 0.25
    dy, dx = np.gradient(glass)
    slope = np.hypot(dx, dy)
    row = np.clip(Y + dy * 414, 0, H - 1).astype(int)
    col = np.clip(X + dx * 489, 0, W - 1).astype(int)
    lens = canvas[row, col] * 1.15 + canvas * 0.21
    lens *= (1 - np.minimum(slope**1.9 * 0.81, 0.72))[:, :, None]
    caustic = np.exp(-((dy + 0.64)**2 + (dx - 0.27)**2) * 16)
    lens += rgb("ded9ff") * caustic[:, :, None] * 0.75
    reflection = np.exp(-((dy - 0.33)**2 + (dx + 0.43)**2) * 64)
    lens += rgb("fcdfff") * reflection[:, :, None] * 0.41
    glass = np.clip(glass, 0, 1)[:, :, None]
    focus = 0.28 + 0.7 * glow(1600, 626, 1070, 703) + 0.6 * glow(342, 641, 391, 521)
    wet = canvas * (1 - glass) + lens * glass
    wet *= (0.83 + 0.17 * np.exp(-((Y - 683) / 448)**2))[:, :, None]
    mist = pixels(image(wet).filter(ImageFilter.GaussianBlur(3)))
    return image(mist + (wet - mist) * focus[:, :, None])


def swift(draw, x, y, span, tilt, wing):
    outline = []
    for direction in (1, -1):
        tip = 0.5 * direction
        lift = wing * (1 + 0.14 * direction)
        points = [(0, -0.11), (0.024 * direction, -0.104), (0.038 * direction, -0.077)]
        for t in np.linspace(0.09, 1, 14):
            points.append((tip * t, -0.04 - lift * (1 - (1 - t)**2.6) + t * 0.05))
        for t in np.linspace(1, 0.14, 12):
            points.append((tip * t, 0.09 - (lift + 0.08) * (1 - (1 - t)**1.75)))
        points += [(direction * 0.036, 0.1), (direction * 0.058, 0.21), (0, 0.15)]
        for u, v in points[::direction]:
            outline.append((2 * (x + span * (u - v * tilt)), 2 * (y + span * (v + u * tilt))))
    draw.polygon(outline, "#4e4a73")


def rooftop_choir(rng):
    canvas = gradient((0, "a59fce"), (640, "d8cce7"), (1050, "ffe0d1"), (1440, "eee5f1"))
    tint(canvas, "fff6ed", glow(1650, 958, 986, 492) * 0.64)
    canvas += noise(rng, 8, 65)[:, :, None] * 1.24
    pic = image(canvas)
    district(rng, pic, H, [353, 375, 325, 351, 457, 384, 475, 399], 89, "d8cada", 0)
    canvas = pixels(pic.filter(ImageFilter.GaussianBlur(3)))
    tint(canvas, "fff1e7", np.clip((Y - 923) / 243, 0.26, 0.85))
    pic = image(canvas)
    district(rng, pic, H, [260, 288, 171, 241, 175, 162, 285, 326], 146, "b3abc9", 0)
    canvas = pixels(pic.filter(ImageFilter.GaussianBlur(2)))
    tint(canvas, "ddcfdd", np.clip((Y - 1100) / 237, 0, 0.86))
    return detail(image(canvas), rooftop)


def rooftop(draw):
    ink = "#4e4a73"
    for x in (1890, 1960, 2128, 2200):
        draw.line((x, 1818, x, 2244), ink, 19)
    for y in (1847, 1995):
        draw.line((1898, y, 2191, y + 150), ink, 6)
        draw.line((2194, y, 1896, y + 150), ink, 6)
        draw.line((1893, y, 2192, y), ink, 6)
    draw.rectangle((2020, 1804, 2058, 2234), ink)
    draw.rectangle((1840, 1493, 2240, 1837), ink)
    draw.rectangle((2080, 1494, 2240, 1824), "#9480a0")
    for x in range(1858, 2240, 21):
        draw.line((x, 1494, x, 1826), "#685d82", 3)
    for y in (1511, 1583, 1673, 1752, 1816):
        draw.line((1836, y, 2243, y), "#48466a", 7)
    draw.polygon([(1813, 1497), (2038, 1390), (2266, 1497)], ink)
    draw.polygon([(2038, 1390), (2265, 1496), (2146, 1496)], "#786b8b")
    draw.line((2037, 1394, 2037, 1366), ink, 7)
    draw.line((2025, 1366, 2052, 1366), ink, 7)
    draw.rectangle((1817, 1833, 2262, 1851), "#454364")
    for x in (1792, 1824):
        draw.line((x, 1540, x, 2244), ink, 5)
    for y in range(1550, 2234, 29):
        draw.line((1793, y, 1825, y), ink, 4)
    for y in range(1560, 1833, 130):
        draw.line((1823, y, 1854, y), ink, 5)
    draw.polygon([(0, 2376), (2226, 2126), (2900, 2328), (2900, 2880), (0, 2880)], "#605b83")
    draw.polygon([(2226, 2126), (2900, 2328), (2900, 2880), (2226, 2880)], "#9988aa")
    draw.line([(0, 2389), (2224, 2139), (2913, 2346)], ink, 29)
    draw.line([(2226, 2126), (2910, 2333)], "#ecbdba", 7)
    draw.polygon([(0, 2656), (1383, 2471), (1383, 2880), (0, 2880)], ink)
    draw.line([(0, 2656), (1383, 2471)], "#74678a", 8)
    for x, y, span, tilt, wing in [
        (1221, 658, 38, -0.41, 0.23), (1256, 583, 51, -0.13, 0.29),
        (1352, 600, 34, 0.12, 0.08), (1425, 506, 68, 0.43, 0.26),
        (1515, 559, 35, -0.34, 0.25), (1610, 491, 41, 0.04, 0.05),
        (1649, 439, 27, -0.21, 0.4),
    ]:
        swift(draw, x, y, span, tilt, wing)


def viaduct(draw, shore):
    spans = [(-1780, 356), (610, 2120), (2260, 3080)]

    def deck(x):
        return 56 + 0.16 * x

    def arch(shift, height, tone):
        points = [(-200, 2 * deck(-100)), (2 * W + 200, 2 * deck(W + 100)), (W * 2 + 200, shore * 2)]
        for start, end in reversed(spans):
            for angle in np.linspace(0, np.pi, 246):
                x = start + (end - start) * (0.5 + 0.5 * np.cos(angle))
                y = shore - height * (shore - deck(x)) * np.sin(angle)
                points.append((2 * (x + shift), 2 * y))
        points.append((-200, shore * 2))
        draw.polygon(points, tone)

    for offset, lift, color in [(130, 0.725, "#191931"), (85, 0.74, "#101329"), (45, 0.75, "#18182f"),
                                (0, 0.78, "#302b4a"), (0, 0.814, "#191b37"), (0, 0.832, "#252343")]:
        arch(offset, lift, color)
    for x, end in [(356, 610), (2120, 2260)]:
        center = x + (end - x) * 0.5
        trim = (end - x) * 0.52
        top = 2 * deck(center) + 49
        draw.polygon([(2 * center - trim, top - 0.16 * trim), (2 * center + trim, top + 0.16 * trim),
                      (2 * center + trim, 2 * shore), (2 * center - trim, 2 * shore)], "#211e3c")
        draw.line((2 * center + trim, top + 0.16 * trim, 2 * center + trim, 2 * shore), "#383055", 5)
        draw.line((2 * center - trim, top - 0.16 * trim, 2 * center - trim, 2 * shore), "#16172d", 8)
        draw.rectangle((2 * x - 34, 2 * (shore - 42), 2 * (end + 25), 2 * shore), "#131529")
        draw.line((2 * x - 34, 2 * (shore - 42), 2 * (end + 25), 2 * (shore - 42)), "#423960", 4)
    for y, size, color in [(42, 9, "#383155"), (31, 29, "#171933"), (0, 8, "#464065"), (-27, 4, "#101127")]:
        draw.line((0, 2 * (deck(0) + y), 2 * W, 2 * (deck(W) + y)), color, size)
    x = 0
    for i in range(206):
        x += 24 * (1 - x / 4840)
        y = deck(x)
        draw.line((2 * x, 2 * y, 2 * x, 2 * (y - 27)), "#181831", 4)
        if i % 20 == 0:
            top = y - 155 * (1 - x / 4840)
            draw.line((2 * x, 2 * y, 2 * x, 2 * top), "#171832", 7)
            draw.line((2 * x - 14, 2 * top, 2 * x + 14, 2 * top), "#171832", 6)
            draw.ellipse((2 * x - 7, 2 * top - 18, 2 * x + 7, 2 * top - 2), "#ffd3b8")
            draw.line((2 * x - 13, 2 * top - 18, 2 * x + 13, 2 * top - 18), "#171832", 6)


def clear_channel(rng):
    shore = 914
    canvas = gradient((0, "121637"), (470, "494579"), (746, "8375ab"), (920, "bd8fab"))
    canvas += noise(rng, 11, 88)[:, :, None] * 2.4
    tint(canvas, "ffd4aa", glow(1520, 931, 451, 89) * 0.52)
    ridge(rng, canvas, [840, 811, 873, 919, 892, 833, 789, 843], "635985", "9581a4", 14)
    pic = image(canvas)
    district(rng, pic, shore, [95, 45, 86, 65, 42, 77, 39, 104, 67], 18, "38365e", 0.69)
    draw = ImageDraw.Draw(pic)
    draw.rectangle((0, shore - 9, W, shore), "#1e2240")
    for x in rng.integers(0, W, 460):
        draw.line((x, shore - 10, x + rng.integers(1, 4), shore - 10), "#ffbf8c", 1)
    detail(pic, viaduct, shore)
    canvas = pixels(reflections(rng, lights(pic, 5, 1.4), shore))
    tint(canvas, "101730", np.clip((Y - shore) / 467, 0, 0.53))
    x, y = 1535, 1051
    tint(canvas, "0b102b", glow(x, y - 52, 471, 127) * 0.69)
    tint(canvas, "0b102b", glow(x, y + 6, 90, 8) * 0.97)
    pic = image(canvas)
    draw = ImageDraw.Draw(pic)
    draw.polygon([(x - 41, y - 14), (x + 41, y - 14), (x + 34, y), (x - 33, y)], "#111327")
    draw.polygon([(x - 16, y - 13), (x - 6, y - 80), (x + 6, y - 80), (x + 16, y - 13)], "#111327")
    draw.rectangle((x - 12, y - 82, x + 12, y - 76), "#0e1129")
    for side in (-1, 1):
        draw.line((x + side * 26, y - 14, x + side * 10, y - 80), "#111327", 4)
        draw.line((x + side * 11, y - 70, x - side * 19, y - 30), "#111327", 3)
    draw.line((x - 38, y - 15, x + 38, y - 15), "#457388", 2)
    draw.line((x - 10, y - 99, x + 10, y - 99), "#181832", 4)
    canvas = pixels(pic)
    canvas += glow(x, y - 91, 34, 34)[:, :, None] * rgb("0f506a")
    canvas += glow(x, y - 91, 109, 4)[:, :, None] * rgb("10455c")
    ripples = noise(rng, 59, 491)
    path = np.exp(-((X - x + noise(rng, 37, 291) * 17) / (20 + 0.06 * abs(Y - y)))**2)
    sparkle = path * np.clip(ripples - 0.16, 0, 1) * np.exp(-np.maximum(0, Y - y) / 164)
    canvas[y:] += sparkle[y:, :, None] * rgb("49d7e8")
    pic = image(canvas)
    draw = ImageDraw.Draw(pic)
    draw.rectangle((x - 7, y - 97, x + 7, y - 85), "#49d7e8")
    draw.line((x, y - 96, x, y - 86), "#d8e5ec", 5)
    return pic


STUDIES = {
    "lilac-exchange": (91101, lilac_exchange),
    "hillside-local": (91102, hillside_local),
    "rain-delay": (91103, rain_delay),
    "rooftop-choir": (91104, rooftop_choir),
    "clear-channel": (91105, clear_channel),
}


def render(name):
    seed, draw = STUDIES[name]
    rng = np.random.default_rng(seed)
    canvas = pixels(draw(rng))
    canvas += rng.normal(0, 1.7, (H, W, 1)).astype(np.float32)
    path = Path(__file__).resolve().parents[1] / "wallpapers" / f"{name}.webp"
    path.parent.mkdir(exist_ok=True)
    image(canvas).save(path, quality=89, method=6)
    return path


if __name__ == "__main__":
    for study in STUDIES:
        print(render(study).name)
