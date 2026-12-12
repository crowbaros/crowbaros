# SPDX-License-Identifier: MIT
from argparse import ArgumentParser
from pathlib import Path
from random import Random

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2560, 1440
X = np.arange(W, dtype=np.float32)[None, :]
Y = np.arange(H, dtype=np.float32)[:, None]


def rgb(code):
    return np.frombuffer(bytes.fromhex(code), dtype=np.uint8).astype(np.float32)


def mix(a, b, weight):
    return a + (b - a) * np.clip(weight, 0, 1)[..., None]


def glow(x, y, width, height):
    return np.exp(-(((X - x) / width) ** 2 + ((Y - y) / height) ** 2))


def field(rng, columns, rows, layers=5, decay=0.54):
    size = (W, H if rows > 1 else 1)
    values = np.zeros(size[::-1], dtype=np.float32)
    for i in range(layers):
        grid = rng.standard_normal((rows, columns), dtype=np.float32)
        values += decay**i * np.asarray(Image.fromarray(grid).resize(size, Image.Resampling.BICUBIC))
        columns *= 2
        if rows > 1:
            rows *= 2
    return values


def ridge(rng, points, roughness):
    xs, ys = zip(*points)
    return np.interp(X, xs, ys).astype(np.float32) + roughness * field(rng, 18, 1, 8, 0.61)


def coverage(mask):
    return np.asarray(mask.resize((W, H), Image.Resampling.LANCZOS), dtype=np.float32) / 255


def fir(draw, rand, x, ground, height):
    x, ground, h = 2 * x, 2 * ground, 2 * height
    lean = h * rand(-0.024, 0.024)
    width = h * rand(0.079, 0.144)
    top = ground - h
    trunk = max(1, 0.0065 * h)
    draw.polygon([(x - trunk, ground), (x + lean, top), (x + trunk, ground)], 255)
    if height > 180:
        for i in range(6):
            length = (i + 1) * 0.0021 * h
            start = (x + lean, top + length)
            tip = (x + lean + (-1)**i * length * 0.47, top + 0.74 * length)
            draw.line([start, tip], 255, 2)
    for side in (-1, 1):
        t, end = rand(0.005, 0.021), rand(0.73, 0.99)
        while t < end:
            cx, cy = x + lean * (1 - t), top + t * h
            span = width * t**0.71 * rand(0.45, 1.27)
            pitch = rand(-0.33, 0.31) + 0.94 * t - 0.34 * max(0, 1 - 3 * t)
            depth = min(0.028 * h, span * 0.51)
            tip = cx + side * span, cy + (pitch - 0.14) * span
            elbow = cx + side * span * 0.69, cy + (pitch + 0.06) * span * 0.69
            draw.polygon([(cx, cy - depth * 0.45), tip, elbow, (cx, cy + depth * 0.61)], 255)
            if height > 70:
                for _ in range(1 + int(span / 1.9)):
                    u = rand(0, 1)
                    px = cx + side * span * u
                    py = cy + span * u * (pitch + 0.23 - 0.37 * u * u)
                    size = depth * (1.3 - u * 0.8) * rand(0.5, 1.4)
                    dx, dy = side * size * rand(0.08, 0.88), size * rand(-0.54, 1.32)
                    draw.polygon([(px, py), (px + dx, py + dy), (px - side * size * 0.32, py - size * 0.27)], 255)
                    if height > 300:
                        for _ in range(6):
                            v = rand(0, 1)
                            ax, ay = px + dx * v, py + dy * v
                            reach = size * rand(0.07, 0.35)
                            end_x = ax + side * reach * rand(-0.3, 1)
                            end_y = ay + reach * rand(-0.4, 1.4)
                            draw.line((ax, ay, end_x, end_y), 255, 2)
            t += rand(0.009, 0.027) + 1.4 / height


def forest(rand, ground, height, specimens=()):
    mask = Image.new("L", (2 * W, 2 * H))
    draw = ImageDraw.Draw(mask)
    draw.polygon([(0, 2 * H), *enumerate(ground[0].repeat(2) * 2), (2 * W, 2 * H)], 255)
    x = -height / 5
    while height and x < W + height / 5:
        y = ground[0, min(W - 1, max(0, int(x)))]
        fir(draw, rand, x, y + 0.06 * height, height * rand(0.35, 1.52))
        x += rand(0.023, 0.103) * height
    for tree in specimens:
        fir(draw, rand, *tree)
    return coverage(mask)


def cloudbreak(rng, rand):
    cloud = field(rng, 4, 9, 7)
    light = glow(1470, 402, 665, 375)
    image = mix(rgb("122e2e"), rgb("94b292"), Y / 790 + cloud * 0.052)
    image = mix(image, rgb("f8ebb8"), light * (0.95 + 0.07 * cloud))
    disc = np.hypot(X - 1470, Y - 366)
    haze = field(rng, 7, 49, 6)
    image = mix(image, rgb("fffcdf"), np.exp(-disc / 105) * 0.42)
    image = mix(image, rgb("fffeed"), (49 - disc) / 2)
    image = mix(image, rgb("dfdfb4"), (haze + 0.5) * 0.16 * light)
    mist = mix(rgb("9fc1ae"), rgb("f1eab7"), glow(1390, 535, 700, 550))
    ranges = [
        ([(0, 303), (400, 365), (900, 488), (1120, 468), (1430, 556), (1980, 338), (2240, 374), (2560, 189)],
         32, 12, "577b6b", 633, 0.79),
        ([(0, 194), (290, 365), (620, 577), (940, 640), (1420, 838), (2560, 960)],
         22, 34, "244641", 700, 0.59),
        ([(0, 1020), (860, 842), (1340, 792), (1750, 663), (2170, 486), (2560, 404)],
         25, 47, "1b4741", 872, 0.77),
        ([(0, 464), (310, 565), (640, 756), (887, 805), (1310, 950), (1980, 1150), (2560, 1150)],
         28, 86, "143731", 989, 0.6),
        ([(0, 1300), (660, 1230), (1425, 1080), (1550, 959), (1920, 935), (2250, 767), (2560, 690)],
         25, 128, "0b2927", 1140, 0.44),
    ]
    for points, roughness, height, ink, level, amount in ranges:
        ground = ridge(rng, points, roughness)
        trees = forest(rand, ground, height)
        bank = field(rng, 6, 13, 7, 0.59)
        pigment = rgb(ink) + (bank * 2.7)[..., None]
        pigment = mix(pigment, rgb("fff6c2"), light * 0.65)
        image = mix(image, pigment, trees)
        level += 74 * field(rng, 4, 1, 4, 0.38)
        wisps = np.exp(-((Y - level + 39 * bank) / 168) ** 2)
        image = mix(image, mist, amount * wisps * (0.62 + 0.38 * np.sin(X / 802)))

    ground = ridge(rng, [(0, 970), (640, 1300), (1400, 1480), (2050, 1350), (2560, 1190)], 26)
    giants = [(97, 1150, 770), (381, 1270, 695), (566, 1330, 1072), (747, 1360, 630),
              (948, 1460, 610), (1864, 1450, 465), (2143, 1420, 889), (2288, 1360, 563), (2570, 1260, 924)]
    image = mix(image, rgb("081f1d"), forest(rand, ground, 245, giants))
    return mix(image, rgb("051311"), (Y / H) ** 5 * 0.92)


def stillwater(rng, rand):
    lake = 842
    clouds = field(rng, 4, 17, 6)
    sky = mix(rgb("a6c6c1"), rgb("faf8e9"), Y / 635 + clouds * 0.042)
    sky = mix(sky, rgb("ffefcf"), glow(1620, 416, 970, 365) * 0.93)
    peaks = [(0, 492), (220, 361), (415, 409), (704, 269), (819, 345), (866, 321),
             (1062, 434), (1197, 388), (1510, 556), (1900, 520), (2100, 479), (2500, 536), (2560, 485)]
    edge = ridge(rng, peaks, 17)
    texture = field(rng, 15, 19, 7, 0.62)
    cut = 707 + (X - 707) * 430 / (Y + 140) + 12 * texture
    folds = field(rng, 80, 6, 5, 0.63)[Y.astype(int), cut.astype(int) % W]
    sun = np.tanh((X - 740 + 18 * texture - 23 * folds) / 65)
    rock = mix(rgb("567582"), rgb("f1eacb"), 0.42 + 0.26 * sun + 0.19 * folds + 0.06 * texture)
    snow = (316 - Y + 47 * folds + 25 * texture + 36 * sun) / 23
    rock = mix(rock, rgb("fff8e2"), snow)
    image = mix(sky, rock, (Y - edge) * 0.54)
    image = mix(image, sky, 0.25 + (Y - 263) / 435 + clouds * 0.1)
    for points, height, ink, level in [
        ([(0, 394), (455, 558), (720, 574), (1235, 749), (1537, 724), (2130, 621), (2560, 520)],
         22, "709388", 699),
        ([(0, 541), (480, 695), (930, 881), (1590, 792), (2200, 670), (2560, 621)],
         43, "426458", 765),
        ([(0, 678), (540, 809), (780, 901), (1500, 1050), (2240, 807), (2560, 730)],
         68, "22473e", 824),
    ]:
        ground = ridge(rng, points, 13)
        image = mix(image, rgb(ink), forest(rand, ground, height))
        fog = field(rng, 6, 36, 5)
        image = mix(image, rgb("ecf2e0"), (Y - level + 147 + 19 * fog) / 166)

    shore = lake + 12 + (-53 + 7 * field(rng, 171, 1, 4)) * np.exp(-((X - 1420) / 195) ** 2)
    trees = [(1274, 833, 143), (1348, 826, 252), (1410, 819, 186), (1447, 814, 358),
             (1478, 817, 243), (1546, 829, 189), (1586, 835, 90), (1618, 840, 68)]
    for _ in range(120):
        x = rand(1234, 1609)
        trees.append((x, lake, rand(25, 145) * np.exp(-((x - 1430) / 164) ** 2)))
    island = forest(rand, shore, 0, trees)
    image = mix(image, rgb("1a3b33"), island)
    stones = field(rng, 318, 355, 3)
    moss = np.clip(0.18 + 0.18 * stones, 0, 0.55)
    image = mix(image, rgb("bdc692"), (Y - shore + 2) / 36 * island * moss)

    distance = (Y[lake:] - lake) / (H - lake)
    wave = field(rng, 29, 356, 3, 0.72)[lake:]
    drift = field(rng, 8, 109, 4, 0.63)[lake:]
    sx = np.clip(X + 16 * distance * drift, 0, W - 1).astype(int)
    source = 2 * lake - Y[lake:] + (0.01 + distance) * (41 * wave + 18 * drift)
    source = np.clip(source, 0, lake - 2)
    sy = source.astype(np.int32)
    reflection = mix(image[sy, sx], image[sy + 1, sx], source - sy.astype(np.float32))
    water = mix(reflection, rgb("32665e"), 0.052 + 0.67 * distance)
    glint = glow(1140, 946, 270, 205)[lake:] * np.clip((wave + drift - 1.45) * 1.7, 0, 1)
    water = mix(water, rgb("fff4d9"), 0.57 * glint)
    water += ((wave * 3 + drift * 2) * (distance + 0.3))[..., None]
    water[:, 1:] = mix(water[:, 1:], water[:, :-1], 0.35)
    image[lake:] = water

    flock = Image.new("L", (W * 2, H * 2))
    draw = ImageDraw.Draw(flock)
    for x, y, span, tilt in [(934, 554, 22, 0.5), (1016, 526, 27, -0.11), (1092, 565, 19, -0.32), (1119, 551, 12, 0)]:
        for side in (-1, 1):
            dx, dy = side * span, (tilt * side - 0.35) * span
            draw.polygon([(2 * x, 2 * y), (2 * x + dx * 0.51, 2 * y + dy * 0.48 - 3),
                          (2 * x + dx, 2 * y + dy), (2 * x, 2 * y + 4)], 255)
    image = mix(image, rgb("29453b"), coverage(flock) * 0.74)
    return image


def heartwood(rng, _rand):
    pulp = field(rng, 7, 5, 6, 0.45)
    dx, dy = X - 1490, Y - 645
    u = 0.85 * dx - 0.53 * dy
    v = 0.53 * dx + 0.85 * dy
    v += 81 * np.sin(u / 260) + 36 * np.sin((u + v) / 190) + 12 * pulp
    u += 92 * np.sin(v / 235) + 18 * field(rng, 6, 6, 5, 0.4)
    theta = np.arctan2(v, u * 0.64)
    radius = np.hypot(v, u * 0.64) * (1 + 0.026 * np.sin(5 * theta) + 0.057 * np.cos(3 * theta))
    ring = radius / 145 + 0.12 * np.sin(radius / 37) + 0.16 * np.cos(radius / 93)
    edge = ring % 1
    light = 0.69 * glow(1410, 287, 816, 665) + 0.55 * glow(330, 1305, 724, 711)
    tone = light + 0.15 * np.sin(1.3 * ring + theta) + 0.1 * np.sin(2.7 * ring) + 0.022 * pulp
    tone += 0.27 * edge**2 - 0.36 * np.exp(-edge * 7)
    image = mix(rgb("061b19"), rgb("478676"), tone)
    image = mix(image, rgb("e6edb3"), (tone - 0.69) * 1.63)
    grain = 2 * np.pi * (ring * 7 + 0.29 * np.sin(radius / 18) + 0.03 * pulp)
    fine = (0.5 + 0.5 * np.cos(grain)) ** 24
    image = mix(image, rgb("dbdf9f"), light * ((0.34 + 0.13 * np.sin(grain / 3)) * fine + 1.15 * edge**49))
    padded = np.pad(image, ((1, 1), (1, 1), (0, 0)), mode="edge")
    neighbours = padded[:-2, 1:-1] + padded[2:, 1:-1] + padded[1:-1, :-2] + padded[1:-1, 2:]
    return 0.56 * image + 0.11 * neighbours


def hemlock(rng, rand):
    veil = field(rng, 4, 3, 6, 0.42)
    image = mix(rgb("97b2a4"), rgb("faf7e4"), 0.11 + 0.89 * glow(1540, 541, 1370, 1070) + 0.035 * veil)
    mask = Image.new("L", (2 * W, 2 * H))
    draw = ImageDraw.Draw(mask)

    def xy(p):
        return (p.real * 2, p.imag * 2)

    def curve(a, b, c, t):
        return (1 - t) ** 2 * a + 2 * t * (1 - t) * b + t**2 * c

    def stem(start, bend, tip, width, pigment, size=0):
        previous = start
        count = 2 + int(abs(tip - start) / 7)
        for i in range(1, count + 1):
            t = i / count
            point = curve(start, bend, tip, t)
            draw.line([xy(previous), xy(point)], pigment, int(width * 2 * (1 - t * 0.83)) + 1)
            if size and i > 1:
                direction = (point - previous) / abs(point - previous)
                for side in (-1, 1):
                    root = point + direction * rand(-3, 3)
                    length = size * (0.65 + 0.33 * np.sin(t * np.pi)) * rand(0.71, 1.12)
                    angle = side * (1.24 - 0.96 * t**3) * rand(0.79, 1.12)
                    blade = direction * length * np.exp(angle * 1j)
                    mid = root + blade * (0.52 + 0.15j * side)
                    steps = (0, 0.19, 0.43, 0.7, 0.91, 0.98, 1)
                    line = [curve(root, mid, root + blade, u) for u in steps]
                    widths = (0, 0.58, 0.92, 1, 0.83, 0.41, 0)
                    outline = [p + blade * 0.061j * w for p, w in zip(line, widths)]
                    outline += [p - blade * 0.061j * w for p, w in zip(line, widths)][::-1]
                    ink = int(pigment * rand(0.67, 1))
                    draw.polygon([xy(v) for v in outline], ink)
                    draw.line([xy(v) for v in line[:-2]], int(ink * 0.78), 2)
            previous = point

    for x, y, dx, dy in [(0, 150, 880, 130), (100, 150, 414, 480), (370, 685, 350, 510), (102, 710, 244, 606)]:
        base = complex(x, y)
        stem(base, base + complex(dx * 0.84, dy * 0.15), base + complex(dx, dy), 16, 210, 97)
    shadow = np.asarray(mask.filter(ImageFilter.GaussianBlur(44)), dtype=np.float32)[::2, ::2]
    image = mix(image, rgb("2f6957"), shadow / 740)
    mask.paste(0, (0, 0, *mask.size))
    spine = (-285 + 280j, 502 + 983j, 1342 + 753j)
    stem(*spine, 17, 246)
    for t, bend, end, size in [
        (0.038, 135 + 218j, 38 + 529j, 72), (0.074, 81 + 241j, 220 + 490j, 81),
        (0.164, 221 + 102j, 272 + 386j, 78), (0.21, 230 - 117j, 470 - 153j, 65),
        (0.25, 265 - 2j, 491 + 53j, 65), (0.35, 219 + 313j, 429 + 386j, 76),
        (0.443, 190 + 71j, 382 + 246j, 59), (0.52, 107 - 151j, 329 - 236j, 72),
        (0.56, 170 - 102j, 358 - 69j, 67), (0.62, 245 + 69j, 289 + 322j, 75),
        (0.68, 78 + 119j, 310 + 142j, 57), (0.78, 97 - 133j, 346 - 132j, 64),
        (0.86, 161 - 11j, 351 + 201j, 59), (0.936, 216 - 69j, 379 + 12j, 55),
    ]:
        base = curve(*spine, t)
        stem(base, base + bend, base + end, 5, int(rand(195, 254)), size)
    pigment = mix(rgb("062721"), rgb("839754"), 0.12 + 0.18 * field(rng, 11, 9) + X / W * 0.45)
    return mix(image, pigment, coverage(mask))


def canopy(rng, bank):
    margin = 36
    heights = np.zeros((H + 2 * margin, W + 2 * margin), dtype=np.float32)
    for size in range(11, margin, 2):
        axis = np.arange(-size, size + 1, dtype=np.float32)
        angle = np.arctan2(axis[:, None], axis)
        radius = np.hypot(axis[:, None], axis)
        for _ in range(8):
            spokes = rng.integers(8, 15) * angle + rng.uniform(0, 6)
            boughs = 0.1 * np.sin(spokes) + 0.06 * np.cos(17 * angle + radius)
            boughs += 0.052 * rng.standard_normal(radius.shape, dtype=np.float32)
            crown = np.maximum(0, size - radius * (1.22 + boughs))
            for x, y in rng.integers([0, 0], [W, H], size=(112, 2)):
                if bank[y, x] < 7:
                    continue
                left, top = x + margin - size, y + margin - size
                side = 2 * size + 1
                tile = heights[top:top + side, left:left + side]
                np.maximum(tile, crown, out=tile)
    return heights[margin:-margin, margin:-margin]


def tributary(rng, _rand):
    x, y = X - 1280, Y - 720
    u = 0.735 * x - 0.678 * y
    v = 0.678 * x + 0.735 * y
    u += 122 * np.sin(v / 224)
    bend = -225 * np.sin(u / 211 + 0.11) + 59 * np.sin(u / 124 - 1.2) + 19 * np.sin(u / 60)
    course = v + bend + 16 * field(rng, 12, 6, 7, 0.58)
    creek = y - 136 - 0.37 * x + 82 * np.sin(x / 146 + 0.9) + 25 * np.cos(x / 66)
    creek += 14 * field(rng, 18, 8, 7)
    width = 48 + 14 * np.sin(u / 116) + 6 * field(rng, 14, 8)
    bank = np.minimum(np.abs(course) - width, np.maximum(np.abs(creek) - 20, -x))

    z = canopy(rng, bank) * np.clip(0.88 + 0.21 * field(rng, 12, 7), 0.15, 1.2)
    slope_y, slope_x = np.gradient(z)
    shade = np.zeros_like(z)
    for step in [2, 4, 7, 11, 16, 24, 32, 44]:
        offset = (step + 1) // 2
        shadow = z[:-step, :-offset] - z[step:, offset:] - step * 0.37
        area = shade[step:, offset:]
        np.maximum(area, shadow, out=area)
    moss = field(rng, 8, 5, 7)
    sun = np.clip(0.31 + slope_y * 0.37 + slope_x * 0.22, 0, 1) * np.exp(-shade / 3)
    tone = np.clip(0.31 + 0.11 * moss + 0.44 * glow(1180, 592, 1323, 823), 0.09, 1)
    color = mix(rgb("24664f"), rgb("9bb482"), 0.44 + moss * 0.28)
    treetops = mix(rgb("05171a"), color, tone * (0.45 * sun + z / 81))

    ice = rgb("49d7e8")
    frost = rgb("d8e5ec")
    light = glow(1270, 768, 556, 415)
    eddies = field(rng, 41, 33, 6, 0.71)
    flow = field(rng, 47, 212, 4, 0.69)
    fx = np.clip(0.69 * u + W / 2, 0, W - 1).astype(int)
    fy = ((course + 5 * eddies) * 1.12 + H / 2).astype(int) % H
    ripples = flow[fy, fx]
    depth = np.exp(-np.abs(bank) / 15)
    rapids = (0.29 + 0.16 * ripples + 0.23 * eddies) * light
    water = mix(rgb("0a3539"), ice, 0.25 + 0.69 * light + 0.05 * ripples - 0.54 * depth)
    water = mix(water, frost, rapids * (1 - depth))
    gravel = np.clip((eddies - 0.58) * 0.82, 0, 1) * np.exp(-((bank + 8) / 13) ** 2)
    water = mix(water, rgb("9ca77d"), gravel * (0.22 + 0.47 * light))
    image = mix(water, treetops, (bank + np.minimum(z, 12) + 4) / 10)
    fog = field(rng, 5, 6, 8, 0.61)
    mist = (0.32 + fog * 0.2) * (glow(537, 429, 794, 436) + glow(2182, 1216, 753, 470))
    return mix(image, rgb("b0c9b8"), mist)


def render(directory):
    directory.mkdir(parents=True, exist_ok=True)
    for name, seed, paint in [
        ("cloudbreak", 1703, cloudbreak),
        ("stillwater", 3719, stillwater),
        ("heartwood", 9127, heartwood),
        ("hemlock", 8021, hemlock),
        ("tributary", 2401, tributary),
    ]:
        rng = np.random.default_rng(seed)
        pixels = paint(rng, Random(seed).uniform)
        pixels += 1.1 * rng.standard_normal((H, W, 1), dtype=np.float32)
        image = Image.fromarray(np.uint8(np.clip(pixels + 0.5, 0, 255)))
        image.save(directory / f"{name}.webp", quality=92, method=6)


if __name__ == "__main__":
    parser = ArgumentParser(description="Render the five Evergreen wallpapers offline.")
    parser.add_argument("directory", type=Path, help="Destination for the WebP files")
    render(parser.parse_args().directory)
