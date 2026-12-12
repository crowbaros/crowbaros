# SPDX-License-Identifier: MIT

import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2560, 1440
X = np.arange(W, dtype=np.float32)[None, :]
Y = np.arange(H, dtype=np.float32)[:, None]


def color(hex_rgb):
    return np.array(tuple(bytes.fromhex(hex_rgb)), dtype=np.float32)


def blend(base, ink, amount):
    return base + (color(ink) - base) * np.clip(amount, 0, 1)[..., None]


def gradient(stops):
    heights, shades = zip(*stops)
    rows = [np.interp(Y, heights, channel) for channel in np.array(list(map(color, shades))).T]
    return np.stack(rows, axis=-1).astype(np.float32)


def noise(rng, cols, rows=1):
    grain = rng.standard_normal((rows, cols), dtype=np.float32)
    size = (W, H if rows > 1 else 1)
    return np.asarray(Image.fromarray(grain).resize(size, Image.Resampling.BICUBIC))


def pool(x, y, width, height):
    return np.exp(-((X - x) / width) ** 2 - ((Y - y) / height) ** 2)


def soften(field, radius):
    layer = Image.fromarray(np.clip(field * 255 + 0.5, 0, 255).astype(np.uint8))
    return np.asarray(layer.filter(ImageFilter.GaussianBlur(radius)), dtype=np.float32) / 255


def aurora(rng):
    points = [
        (-200, 780), (60, 640), (400, 492), (660, 437), (850, 455), (940, 519),
        (882, 571), (828, 606), (979, 595), (1354, 443), (1580, 310),
        (1700, 283), (1834, 333), (1680, 477), (1734, 503), (2085, 342),
        (2500, 87), (2750, 0),
    ]
    t = np.linspace(0, 1, 1200, endpoint=False)[:, None]
    knots = np.asarray(points)
    curve = []
    for a, b, c, d in zip(knots, knots[1:], knots[2:], knots[3:]):
        curve.append(b + 0.5 * t * (c - a + t * (2 * a - 5 * b + 4 * c - d + t * (3 * (b - c) - a + d))))
    x, y = np.concatenate(curve).T
    u = np.linspace(0, 1, x.size)
    for count, scale in [(26, 19), (81, 4), (194, 1.8)]:
        y += np.interp(u, np.linspace(0, 1, count), rng.normal(0, scale, count))
    power = 0.24 + 0.42 * np.sin(u * 9.5 - 0.35) ** 2
    power *= (np.hypot(np.gradient(x), np.gradient(y)) / 1.6).clip(0.04, 1)
    sheet = np.zeros((H, W), np.float32)
    np.add.at(sheet, (y.astype(int), x.astype(int)), power)
    for row in range(H - 2, -1, -1):
        sheet[row] += 0.993 * sheet[row + 1]
    fan = 0.79 + 0.11 * noise(rng, 47) + 0.085 * noise(rng, 219) + 0.08 * noise(rng, 880)
    light = (soften(sheet, 9) * 0.75 + soften(sheet, 37) * 0.5) * fan
    haze = soften(sheet, 84)
    top = np.roll(haze, -160, axis=0)
    rays = (X - 1230) / (1 + Y / 2140) + 1230
    index = np.minimum(rays.astype(np.int32), W - 2)
    weight = rays - index.astype(np.float32)

    def project(layer):
        lo = np.take_along_axis(layer, index, axis=1)
        hi = np.take_along_axis(layer, index + 1, axis=1)
        return (lo + (hi - lo) * weight)[..., None]

    return (project(light) * color("53d698") + project(haze) * color("1d7752")
            + project(top) * color("912a86"))


def sky(rng, day):
    if day:
        sky = gradient([(0, "7593b5"), (416, "b2c6dc"), (725, "f6dbcb"), (895, "ffedcc")])
        sky = blend(sky, "fff2d6", pool(1158, 750, 497, 303))
        clouds = 0.75 * noise(rng, 6, 17) + 0.25 * noise(rng, 16, 68)
        sky = blend(sky, "fff9e7", 0.31 * (clouds - 0.15) * pool(1484, 560, 1888, 254))
        sun = np.hypot(X - 1158, Y - 707)
        sky = blend(sky, "fffeef", 0.56 * np.exp(-sun / 137) + (56 - sun).clip(0, 1))
    else:
        sky = gradient([(0, "0b111d"), (367, "182943"), (691, "334464"), (917, "a58092")])
        sky = sky + aurora(rng)
        stars = rng.random((H, W), dtype=np.float32)
        stars = ((stars - 0.9992) / 0.0008).clip(0, 1) ** 2
        sky += ((stars + 3 * soften(stars, 1.1)) * (1 - Y / 820).clip(0, 1))[..., None] * 194
    return sky


def spruce(pen, rng, x, base, size):
    lean = rng.normal(0, size * 0.024)
    span = size * rng.uniform(0.085, 0.16)
    crown = base - size
    pen.line((x + lean, crown, x, base), fill=255, width=max(1, int(size * 0.013)))
    for side in (-1, 1):
        points = [(x + lean, crown)]
        for h in np.linspace(0.04, rng.uniform(0.72, 0.92), int(6 + np.sqrt(size))):
            y = crown + size * h
            width = span * h ** 0.74 * side * rng.uniform(0.5, 1.3)
            stem = x + lean * (1 - h)
            points += [(stem + width, y + abs(width) * 0.5),
                       (stem + width * 0.45, y + abs(width) * 0.36)]
        points.append((x, base - size * 0.12))
        pen.polygon(points, fill=255)


def ridges(rng, sky, day):
    inks = ["b1afbe", "8797ad", "667f98", "435c77"] if day else ["485473", "364567", "273957", "162840"]
    for layer, (shade, level, height, distance) in enumerate(zip(
            inks, [805, 858, 915, 995], [3, 12, 35, 87], [1, 2, 4, 9])):
        ridge = level - (X - 1255) ** 2 * 0.000058
        ridge += 38 * noise(rng, 6) + 5 * noise(rng, 47) + 1.8 * noise(rng, 197)
        silhouette = Image.new("L", (W, H))
        pen = ImageDraw.Draw(silhouette)
        pen.polygon([(0, H), *enumerate(ridge[0]), (W, H)], fill=255)
        if layer:
            for x in range(0, W, distance):
                size = rng.uniform(0.35, 1.65) * height
                spruce(pen, rng, x, ridge[0, x] + 0.32 * size, size)
        mask = np.asarray(silhouette.filter(ImageFilter.GaussianBlur(0.7)), np.float32) / 255
        sky = blend(sky, shade, mask)
        mist = pool(1250, level + 54, 1580, 68)
        sky = blend(sky, "ffe7d5" if day else "889fc6", mask * mist * 0.5)
    if day:
        sky = blend(sky, "fff1cf", pool(1158, 822, 396, 200) * 0.48)
    return sky


def snow(rng, scene, day):
    slopes = [(988, 38, 712, 2.1), (1032, 39, 407, -1.4), (1103, 72, 561, -0.53),
              (1259, 113, 586, 2.6), (1396, 101, 701, -0.5)]
    if day:
        inks = [("fce8d8", "bbcbdc"), ("fdf3e8", "b5c9dc"), ("efebe8", "98accb"),
                ("d8dee9", "889fbe"), ("abbfda", "7d94b2")]
    else:
        inks = [("577090", "303f61"), ("7e97b0", "415872"), ("617da1", "32476a"),
                ("3f587d", "202e49"), ("2e4365", "111d32")]
    grain = noise(rng, 16, 43)
    for (y, height, width, phase), (bright, shadow) in zip(slopes, inks):
        edge = y + height * np.sin(X / width + phase) + 6 * noise(rng, 12) + noise(rng, 63)
        depth = Y - edge
        shade = (1 - np.exp(-np.maximum(depth, 0) / 92)) + grain * 0.023
        snowbank = blend(color(bright), shadow, shade)
        scene += (snowbank - scene) * ((depth + 1) / 2).clip(0, 1)[..., None]
    trail = Image.new("L", (W, H))
    pen = ImageDraw.Draw(trail)
    for step, t in enumerate(np.linspace(0, 1.14, 54)):
        x = 1429 - 890 * t**1.38 + 41 * np.sin(8 * t)
        y = 1043 + 603 * t**2.5 - 280 * t**3 + (0.6 + 5 * t) * (-1) ** step
        size = 1.5 + 5 * t**2
        pen.ellipse((x - size, y - size / 3, x + size, y + size / 3), 255)
    tracks = np.asarray(trail.filter(ImageFilter.GaussianBlur(0.85)), np.float32) / 255
    scene = blend(scene, "566d8e" if day else "192a44", tracks * 0.44)
    return blend(scene, "faf9ee" if day else "a2c5e2", np.roll(tracks, 2, axis=0) * 0.28)


def boughs(rng, pen, x, base, size):
    lean = rng.normal(0, size * 0.016)
    crown = base - size
    trunk = size * 0.005
    pen.polygon([(x - trunk, base), (x + lean, crown), (x + trunk, base)], 255)
    span = size * rng.uniform(0.12, 0.17)
    for side in (-1, 1):
        for h in np.linspace(0.018, rng.uniform(0.77, 0.85), int(size * 0.29)):
            stem = x + lean * (1 - h)
            y = crown + size * h + rng.normal(0, 1.3)
            reach = side * span * h**0.72 * rng.uniform(0.41, 1.22)
            tilt = abs(reach) * rng.uniform(0.08, 0.84)
            branch = [(stem, y), (stem + reach, y + tilt)]
            for f in np.linspace(0.89, 0.15, 5):
                twig = abs(reach) * rng.uniform(0.07, 0.39)
                branch.extend([(stem + reach * f + side * twig * 0.34, y + tilt * f + twig),
                               (stem + reach * f, y + tilt * f + twig * 0.38)])
            branch.append((stem, y + size * 0.055))
            pen.polygon(branch, 255)


def grove(rng, scene, day):
    shade = Image.new("L", (W, H))
    shadows = ImageDraw.Draw(shade)
    shadows.polygon([(1367, 1039), (1522, 1038), (1601, 1064), (1415, 1070)], 140)
    trees = Image.new("L", (W, H))
    pen = ImageDraw.Draw(trees)
    for x, base, height in [
        (1070, 1022, 107), (1143, 1018, 188), (1190, 1021, 90), (1216, 1031, 132),
        (1565, 1029, 196), (1609, 1017, 149), (1657, 1036, 248), (1711, 1033, 108),
        (80, 1087, 408), (186, 1094, 195), (250, 1100, 512), (355, 1090, 257),
        (402, 1108, 190), (477, 1120, 319), (2155, 1178, 145), (2222, 1176, 278),
        (2270, 1181, 124), (2390, 1194, 401), (2507, 1210, 236),
    ]:
        boughs(rng, pen, x, base, height)
        radius = height * 0.105
        offset = height * (x - 1158) / 1090
        shadows.polygon([(x - 4, base), (x + 4, base), (x + offset + radius, base + height * 0.14),
                         (x + offset - radius, base + height * 0.14)], 123)
        shadows.ellipse((x - radius, base - 3, x + radius, base + 3), 184)
    mask = np.asarray(shade.filter(ImageFilter.GaussianBlur(4)), np.float32) / 255
    scene = blend(scene, "6d86ab" if day else "152848", mask * (0.65 if day else 0.44))
    needles = np.asarray(trees.filter(ImageFilter.GaussianBlur(0.5)), np.float32) / 255
    scene = blend(scene, "2a425f" if day else "101b2f", needles)
    frost = (needles - np.roll(needles, 2, axis=0)).clip(0, 1)
    scene = blend(scene, "d8dee9" if day else "81a1c1", 0.45 * frost)
    lift = (897 - Y).clip(0, 178) / 178
    wisp = 1464 - 102 * lift**1.4 + 7 * np.sin(14 * lift)
    smoke = np.exp(-((X - wisp) / (4 + 26 * lift)) ** 2) * (1 - lift) * (Y < 897)
    return blend(scene, "fffae6" if day else "d8dee9", smoke * 0.22)


def cabin(scene, day):
    x, y, width, height = 1320, 860, 280, 202
    scale = 4
    window = scene[y:y + height, x:x + width]
    house = Image.fromarray(window.clip(0, 255).astype(np.uint8)).resize((width * scale, height * scale))
    pen = ImageDraw.Draw(house)

    def shape(points, sun, moon):
        pen.polygon([(px * scale, py * scale) for px, py in points], "#" + (sun if day else moon))

    def block(left, top, right, bottom, sun, moon):
        shape([(left, top), (right, top), (right, bottom), (left, bottom)], sun, moon)

    block(88, 124, 207, 181, "713d37", "111926")
    shape([(97, 71), (151, 129), (151, 181), (47, 181), (47, 129)], "b3664d", "202532")
    for step in range(11):
        block(49 + step * 9, 127, 50 + step * 9, 180, "995645", "191e2a")
    block(152, 124, 207, 136, "552f32", "0b111d")
    shape([(96, 65), (161, 65), (222, 128), (154, 128)], "97abc3", "475e80")
    shape([(92, 63), (160, 63), (217, 121), (151, 121)], "e4e7ed", "657e9f")
    shape([(32, 130), (95, 61), (160, 130), (155, 136), (95, 78), (38, 136)], "582f30", "0a111e")
    shape([(31, 127), (93, 60), (161, 60), (162, 65), (96, 67), (35, 133)], "fff7ea", "98b1ca")
    shape([(95, 60), (161, 128), (156, 129), (92, 66)], "fff7ea", "8fa7c3")
    block(136, 40, 151, 86, "663739", "12192a")
    block(133, 37, 154, 44, "462f36", "0d1626")
    block(133, 35, 154, 38, "eee5e1", "a1b4c9")
    block(100, 143, 119, 181, "613b3a", "0e1521")
    for left, top, size in [(90, 101, 12), (64, 145, 18), (168, 146, 14), (192, 146, 10)]:
        block(left - 2, top - 2, left + size + 2, top + 18, "f2dcc3", "0b111d")
        block(left, top, left + size, top + 16, "46576a", "ffce75")
        block(left + size / 2 - 1, top, left + size / 2, top + 16, "d9c4ad", "6a3d31")
        block(left, top + 6, left + size, top + 7, "d9c4ad", "6a3d31")
    shape([(25, 184), (72, 176), (116, 181), (164, 178), (234, 184)], "e4e4e8", "61789a")
    window[:] = house.resize((width, height), Image.Resampling.LANCZOS)
    if not day:
        warm = 0.38 * pool(1393, 1013, 19, 21) + 0.23 * pool(1416, 969, 14, 14)
        warm += 0.27 * pool(1506, 1014, 39, 25) + 0.21 * pool(1410, 1049, 89, 9)
        scene += warm[..., None] * color("ff8a2a")
    return scene


def render(day, output):
    scene = sky(np.random.default_rng(271), day)
    land = np.random.default_rng(94)
    scene = ridges(land, scene, day)
    scene = snow(land, scene, day)
    scene = grove(land, scene, day)
    scene = cabin(scene, day)
    scene += land.normal(0, 1.5, (H, W, 1)).astype(np.float32)
    image = Image.fromarray(np.clip(scene + 0.5, 0, 255).astype(np.uint8))
    image.save(output, quality=90, method=6)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    destination = parser.parse_args().output
    destination.mkdir(parents=True, exist_ok=True)
    render(False, destination / "long-night.webp")
    render(True, destination / "short-day.webp")
