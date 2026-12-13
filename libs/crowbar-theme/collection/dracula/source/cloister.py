# SPDX-License-Identifier: MIT

import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

WIDTH, HEIGHT = 2560, 1440
SHORE, SILL = 946, 1130
X = np.arange(WIDTH, dtype=np.float32)[None, :] + 0.5
Y = np.arange(HEIGHT, dtype=np.float32)[:, None] + 0.5


def rgb(code):
    return np.array(list(bytes.fromhex(code)), dtype=np.float32)


def image(array):
    return Image.fromarray(np.clip(array + 0.5, 0, 255).astype(np.uint8))


def ramp(field, stops, colors):
    channels = zip(*(rgb(c) for c in colors.split()))
    return np.stack([np.interp(field, stops, row).astype(np.float32) for row in channels], axis=-1)


def paint(array, color, weight):
    array += (rgb(color) - array) * np.clip(weight, 0, 1)[..., None]


def glow(distance, radius):
    return np.exp(-((distance / radius) ** 2))


def noise(rng, cols, rows, height):
    grid = rng.standard_normal((rows, cols), dtype=np.float32)
    return np.array(Image.fromarray(grid).resize((WIDTH, height), Image.Resampling.BICUBIC))


def sky(rng, dawn, light, altitude):
    y = Y[:SHORE]
    x = X - light
    colors = "7e89b6 cba7ba f8d6be fff1c5 fffbe6" if dawn else "17182e 333565 74549a c079aa f1a595"
    field = y + glow(x, 780) * 135 - 70 * glow(X, 680)
    scene = ramp(field, [0, 360, 645, 825, 990], colors)
    if not dawn:
        for _ in range(640):
            u, v = rng.integers(2, [WIDTH - 2, 710])
            lightness = rng.uniform(0.1, 1) ** 3
            scene[v, u] += 135 * lightness
            if lightness > 0.84:
                scene[v - 2:v + 3, u] += 31
                scene[v, u - 2:u + 3] += 31
    dy = y - altitude
    radius = 77 if dawn else 98
    distance = np.hypot(x, dy)
    halo = "fff6ce" if dawn else "bd93f9"
    paint(scene, halo, 0.42 * glow(distance, 420) + 0.45 * glow(distance, 165))
    paint(scene, "fffbea" if dawn else "f7d9ff", 0.48 * glow(distance, 118))
    disc = 0.8 * noise(rng, 80, 35, SHORE) + 0.4 * noise(rng, 220, 95, SHORE)
    shade = (0.4 + 0.3 * disc + dy / radius * 0.3).clip(0, 1)
    moon = rgb("fffef0") if dawn else rgb("fffbff") - shade[..., None] * rgb("191307")
    scene += (moon - scene) * np.clip(radius + 0.5 - distance, 0, 1)[..., None]
    vapor = noise(rng, 7, 30, SHORE)
    for k in [2, 4, 8, 16, 32]:
        vapor += noise(rng, 7 * k, 25 * k, SHORE) / k**0.72
    tilt = 0.000035 * x**2 + 7 * noise(rng, 9, 8, SHORE)
    vapor = vapor[np.clip(y + tilt, 0, SHORE - 1).astype(int), X.astype(int)]
    cloud = np.clip(vapor - 0.38, 0, 2) * glow(y - 630, 235)
    paint(scene, "ebc6af" if dawn else "463668", cloud * 0.21)
    rim = np.maximum(cloud - np.roll(cloud, 6, axis=0), 0)
    paint(scene, "fffbeb" if dawn else "ff9aca", 0.38 * rim)
    return scene


def mountains(scene, rng, dawn):
    layers = [
        [594, 761, 621, 704, 635, 755, 766, 714, 606, 690, 505, 621, 540],
        [737, 670, 737, 720, 781, 773, 840, 796, 745, 768, 691, 624, 682],
        [744, 787, 832, 769, 812, 843, 839, 888, 831, 830, 799, 767, 734],
        [799, 809, 856, 840, 883, 913, 905, 958, 903, 874, 878, 834, 803],
    ]
    hues = "e9b9ac cf9fa6 a68ca0 7f7795" if dawn else "a1709e 704f86 443865 2b284d"
    y = Y[:SHORE]
    for i, (peaks, hue) in enumerate(zip(layers, hues.split())):
        ridge = np.interp(X, np.linspace(0, WIDTH, len(peaks)), peaks).astype(np.float32)
        for n in [26, 52, 104, 208, 416, 832, 1664]:
            ridge += noise(rng, n, 1, 1) * (23 - 4 * i) * (26 / n) ** 0.85
        paint(scene, hue, y - ridge + 0.5)
        mist = glow(y - (770 + 57 * i), 89) * (0.37 + 0.08 * noise(rng, 10, 65, SHORE))
        paint(scene, "fff3cf" if dawn else "d48dc3", mist)


def island(scene, rng, dawn):
    pic = image(scene).resize((WIDTH * 2, SHORE * 2), Image.Resampling.BICUBIC)
    pen = ImageDraw.Draw(pic)
    rock, roof, wall, face, trim, lamp = (
        "615874 6f5772 927281 d7997e ffe1a8 ffb979" if dawn else
        "22213b 312541 453453 644160 945275 ffad87"
    ).split()

    def polygon(color, *points):
        pen.polygon([(round(2 * x), round(2 * y)) for x, y in points], "#" + color)

    def block(color, x, y, w, h):
        polygon(color, (x, y), (x + w, y), (x + w, y + h), (x, y + h))

    def cypress(x, base, height):
        width = height * rng.uniform(0.045, 0.085)
        lean = rng.uniform(-3, 3)
        sides = []
        for sign in (-1, 1):
            for h in np.linspace(0, 1, int(height)):
                spread = width * np.sin(np.pi * h**0.68) ** 0.66
                u = x + sign * (spread + rng.normal(0, 0.68)) + h * lean
                sides.append((u, base - height * h))
            sides.reverse()
        polygon(rock, *sides)

    def house(x, base, width, h):
        y = base - h
        block(wall, x, y, width, h)
        block(face, x + width * 0.74, y, width * 0.26, h)
        rise = min(17, width * 0.32)
        polygon(roof, (x - 3, y), (x + 6, y - rise), (x + width - 6, y - rise), (x + width + 3, y))
        polygon(trim, (x + width - 8, y - rise), (x + width - 5, y - rise), (x + width + 3, y))
        for u in range(x + 4, x + width - 5, 8):
            block(lamp if rng.random() < 0.36 and not dawn else roof, u, y + 6, 2, 4)

    def tower(x, y, width, spire):
        block(wall, x, y, width, 920 - y)
        block(face, x + width * 0.7, y, width * 0.3, 920 - y)
        for offset, ledge in [(0, 5), (9, 2), (51, 3), (55, 2)]:
            block(roof, x - ledge, y + offset, width + ledge * 2, 2)
            block(trim, x + width * 0.7, y + offset + 2, width * 0.3, 1)
        for offset in [0.18, 0.42, 0.8]:
            u = x + width * offset
            color = lamp if not dawn and offset == 0.42 else rock
            block(color, u, y + 21, width * 0.1, 23)
            polygon(color, (u, y + 21), (u + width * 0.05, y + 15), (u + width * 0.1, y + 21))
            block(roof, u, y + 29, width * 0.1, 1.5)
        for offset in [0.11, 0.60]:
            block(roof, x + offset * width, y + 57, 2, 815 - y)
        block(roof, x + width * 0.34, y + 70, 3, 11)
        block(trim, x + width * 0.68, y + 57, 1, 790 - y)
        tip = x + width / 2
        block(roof, tip - 0.6, y - spire - 17, 1.2, 23)
        for sign, hue in [(-1, roof), (1, face)]:
            polygon(hue, (tip + width * 0.12, y), (tip, y - spire),
                    (tip + sign * width * 0.38, y - 17), (tip + sign * (width / 2 + 6), y))
        block(trim, tip - 1, y - spire - 15, 2, 2)

    tower(1018, 755, 26, 88)
    house(1031, 888, 119, 72)
    tower(1091, 698, 42, 123)
    for x in range(929, 1220, 32):
        house(x, 914, int(rng.integers(30, 56)), int(rng.integers(25, 62)))
    for x, h in [(944, 126), (967, 83), (984, 99), (1179, 130), (1209, 103), (1252, 63)]:
        cypress(x, 923, h + 12)
    for start, stop, heights in [
        (0, 714, [80, 60, 27, 35, 12, 0]),
        (813, 1370, [0, 34, 56, 62, 36, 18, 0]),
        (1875, WIDTH + 1, [0, 15, 38, 52, 95]),
    ]:
        coastline = np.arange(start, stop)
        ridge = np.interp(coastline, np.linspace(start, stop, len(heights)), heights)
        ridge = np.maximum(0, ridge + rng.normal(0, 1.1, len(coastline)))
        for u in range(0, len(ridge), 5):
            size = min(ridge[u] * 0.45, 18) * rng.uniform(0, 1)
            base = SHORE - ridge[u]
            if start == 1875 and ridge[u] > 18 and rng.random() < 0.11:
                cypress(u + start, base + 7, rng.uniform(55, 148))
            if size > 2:
                for dx in range(-int(size), int(size), 2):
                    r = rng.uniform(1.5, 4.5)
                    left = u + start + dx
                    top = base - np.sqrt(size**2 - dx**2) + rng.normal(0, 1.5)
                    pen.ellipse((2 * (left - r), 2 * (top - r), 2 * (left + r), 2 * (top + r)), "#" + rock)
                    block(rock, left - 1, top, 2, max(0, SHORE - top))
        polygon(rock, (start, SHORE), *zip(coastline, SHORE - ridge), (stop, SHORE))
    return np.array(pic.resize((WIDTH, SHORE), Image.Resampling.LANCZOS), np.float32)


def lake(scene, rng, dawn, light):
    h = SILL - SHORE
    depth = Y[:h] / h
    waves = noise(rng, 64, 55, h) + noise(rng, 165, 150, h) * 0.7
    y = SHORE - 1 - depth * (285 + 23 * waves)
    x = X + depth * noise(rng, 50, 105, h) * 13
    water = scene[y.astype(int), np.clip(x, 0, WIDTH - 1).astype(int)].copy()
    paint(water, "938590" if dawn else "3f315d", 0.22 + depth * 0.39)
    glint = glow(X - light, depth * 115 + 28) * (0.85 + waves)
    paint(water, "fff7d4" if dawn else "ffcced", 0.72 * glint)
    highlights = noise(rng, 108, 168, h)
    paint(water, "ffdfbe" if dawn else "d39bce", (highlights - 1.2) * depth * 0.6)
    return np.vstack([scene, water])


def arches(u, y):
    x = 488 - abs(u)
    distance = np.hypot(x + 184, 692 - y) - 592
    angle = np.arctan2(692 - y, x + 184)
    joints = glow(np.sin(angle * 22), 0.04)
    value = np.interp(distance,
        [0, 2, 5, 18, 20, 22, 25, 29, 35, 39, 40, 45, 47, 61, 69, 72, 75, 77, 80, 81, 101],
        [1, .7, .47, .29, .09, .38, .53, .22, .11, .12, .32, .23, .37, .26, .18, .11, .13, .31, .24, .17, .2]
    ).astype(np.float32)
    value -= 0.13 * joints * (distance < 73)
    value += 0.10 * glow(distance - 82, 9)
    height = y - 201
    ring = np.hypot(u, height)
    quatrefoil = np.minimum(np.hypot(abs(u) - 36, height), np.hypot(u, abs(height) - 36)) - 40
    relief = np.interp(ring,
        [0, 80, 86, 89, 93, 98, 100, 101, 108, 112, 113, 117, 124],
        [.18, .15, .10, .4, .3, .13, .14, .4, .33, .14, .27, .15, .2]
    ).astype(np.float32)
    relief += 0.54 * glow(quatrefoil, 5) + 0.15 * glow(quatrefoil - 9, 2)
    return np.minimum(distance, quatrefoil), np.where(ring < 124, relief, value)


def pillars(u, y):
    levels = [
        (692, 106, .75), (694, 106, .44), (702, 106, .25), (703, 104, .18),
        (706, 102, .13), (710, 101, .37), (711, 106, .55), (714, 106, .20),
        (716, 99, .12), (724, 93, .18), (739, 88, .35), (758, 66, .14),
        (763, 66, .11), (764, 73, .48), (768, 73, .25), (770, 71, .12),
        (772, 66, .38), (775, 66, .13), (777, 63, .04), (810, 63, .20),
        (1038, 63, .23), (1039, 69, .62), (1044, 69, .22), (1047, 67, .15),
        (1053, 84, .48), (1058, 84, .31), (1062, 79, .1), (1068, 84, .2),
        (1070, 91, .63), (1075, 91, .38), (1078, 90, .18), (1080, 94, .19),
        (1106, 94, .24), (1107, 100, .5), (1114, 103, .24), (1116, 103, .14),
        (1118, 112, .52), (1120, 112, .25), (1130, 112, .16)
    ]
    rows, widths, levels = zip(*levels)
    width = np.interp(y, rows, widths).astype(np.float32)
    distance = width - abs(u)
    core = abs(u) / width
    shade = np.interp(core,
        [0, .28, .42, .48, .52, .56, .6, .67, .76, .81, .89, .94, 1],
        [.08, 0, -.079, .08, .12, -.07, -.04, .15, .05, -.07, .09, .17, .32]
    ).astype(np.float32)
    shaft = ((y > 719) & (y < 762)) | ((y > 776) & (y < 1039))
    block = 0.19 * (core > .83) + 0.13 * (core > .93)
    value = np.interp(y, rows, levels).astype(np.float32) + np.where(shaft, shade, block)
    value += 0.38 * glow(distance, 2.3)
    return distance, value


def arcade(scene, rng, dawn, light):
    u = (X - WIDTH / 2) % 976 - 488
    y = Y[:SILL]
    border, value = arches(u, y[:692])
    foot, shade = pillars(u, y[692:])
    border, value = np.vstack([border, foot]), np.vstack([value, shade])
    direction = np.sign(light - (X - u)) * np.tanh(u / 57) * np.tanh((488 - abs(u)) / 90)
    value *= (0.62 + 0.21 * direction + 0.23 * glow(X - light, 830)) * (0.75 + y / 3600)
    value += (0.18 + 0.09 * direction) * glow(border, 4)
    value += 0.017 * noise(rng, 14, 18, SILL) + 0.016 * noise(rng, 90, 38, SILL)
    value += 0.018 * noise(rng, 300, 515, SILL)
    stone = "655574 927788 b69294 dbad95 f5c59f fff2bc" if dawn else "0f101d 1c1b31 342c4b 554069 9c638b f3a8ac"
    vault = ramp(value, [0, .13, .27, .42, .69, 1], stone)
    scene += (vault - scene) * np.clip(border + .5, 0, 1)[..., None]
    return scene


def pavement(scene, rng, dawn, light):
    h = HEIGHT - SILL
    depth = Y[:h] / h
    blurred = np.asarray(image(scene).filter(ImageFilter.GaussianBlur(6)), np.float32)
    refraction = 4 * noise(rng, 70, 170, h) + 12 * noise(rng, 24, 90, h)
    y = SILL - 1 - depth * (525 + refraction)
    floor = blurred[y.astype(int), X.astype(int)].copy()
    paint(floor, "836d7a" if dawn else "151527", 0.51 + depth * 0.39)
    paint(floor, "ffd599" if dawn else "c593cd", glow(X - light, 155) * (0.28 - depth * 0.25))
    scale = 1 + 1.3 * depth
    u = (X - 1280) / scale
    v = 1.72 * depth / scale
    slope = 1.3 * 210 * np.round(u / 210) / h
    side = abs((u + 105) % 210 - 105) * scale / np.hypot(slope, 1)
    grout = np.minimum(side, 465 * abs((v + .135) % .27 - .135))
    floor += (1.3 * noise(rng, 320, 140, h) + 2.5 * noise(rng, 38, 20, h))[..., None]
    paint(floor, "473749" if dawn else "0a0915", 0.53 * glow(grout, 1.05))
    paint(floor, "efc19d" if dawn else "806188", 0.19 * glow(grout - 1.45, 0.85))
    pier = abs((X - 1280) % 976 - 488 + depth * (light - X) * 0.48)
    shadow = glow(np.maximum(0, pier - 104), 12 + 171 * depth) * glow(depth, 0.55)
    paint(floor, "443852" if dawn else "080814", shadow * 0.57)
    return np.vstack([scene, floor])


def render(seed, dawn):
    rng = np.random.default_rng(seed)
    light = 1468
    scene = sky(rng, dawn, light, 637 if dawn else 512)
    mountains(scene, rng, dawn)
    scene = island(scene, rng, dawn)
    scene = lake(scene, rng, dawn, light)
    scene = arcade(scene, rng, dawn, light)
    scene = pavement(scene, rng, dawn, light)
    edge = ((X - 1280) / 1280) ** 2 + ((Y - 720) / 720) ** 2
    scene *= (1 - edge * (0.083 if dawn else 0.13))[..., None]
    scene += rng.normal(0, 1.85, (HEIGHT, WIDTH, 1)).astype(np.float32)
    return image(scene)


if __name__ == "__main__":
    output = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1] / "wallpapers"
    output.mkdir(parents=True, exist_ok=True)
    for filename, seed, dawn in [("moonrise", 91701, False), ("first-bell", 91702, True)]:
        render(seed, dawn).save(output / f"{filename}.webp", quality=89, method=6)
