# SPDX-License-Identifier: MIT

import subprocess
from pathlib import Path

import numpy as np


FAMILY = Path(__file__).resolve().parents[1]
WIDTH, HEIGHT = 3200, 1800
X = np.arange(WIDTH, dtype=np.float32)[None, :] + 0.5
Y = np.arange(HEIGHT, dtype=np.float32)[:, None] + 0.5


def noise(rng, dx=1, dy=1):
    grid = rng.standard_normal((HEIGHT // dy + 2, WIDTH // dx + 2), dtype=np.float32)
    if dx > 1:
        cols = np.arange(WIDTH) // dx
        grid = grid[:, cols] + np.diff(grid, axis=1)[:, cols] * ((X % dx) / dx)
    if dy > 1:
        rows = np.arange(HEIGHT) // dy
        grid = grid[rows] + np.diff(grid, axis=0)[rows] * ((Y % dy) / dy)
    return grid[:HEIGHT, :WIDTH]


def glow(distance, width):
    return np.exp(-((distance / width) ** 2))


def step(distance, softness=1):
    t = np.clip(0.5 + distance / softness, 0, 1)
    return t * t * (3 - 2 * t)


def blend(back, front, amount):
    return back + (front - back) * amount


def concrete(rng):
    aggregate = noise(rng, 2, 2)
    pores = np.minimum(0, aggregate + 1.25)
    return (
        0.06 * noise(rng)
        + 0.22 * pores
        + 0.04 * noise(rng, 8, 8)
        + 0.045 * noise(rng, 64, 64)
        + 0.03 * noise(rng, 4, 150)
        + 0.045 * noise(rng, 350, 400)
    )


def formwork(x, y):
    u, v = x % 580, y % 360
    joint = np.minimum(np.minimum(u, 580 - u), np.minimum(v, 360 - v))
    tie_x = abs(u - 290) - 192
    tie_y = abs(v - 180) - 92
    hole = np.hypot(tie_x, tie_y)
    return (
        1
        - 0.36 * glow(joint, 1.7)
        + 0.13 * glow(joint - 3, 1.4)
        - 0.68 * step(6 - hole, 2)
        + 0.32 * glow(hole - 7, 1.2) * tie_y / 7
    )


def lightwell(rng):
    x, y = X - 1800, Y - 795
    distance = np.hypot(x, y) - 585
    cast = step(-y - 0.64 * x - 275, 58)
    grain = concrete(rng)
    wall = (35 + 42 * glow(x + 500, 990) + 46 * cast) * (1 + grain)
    wall *= formwork(x + 290, y + 180)
    wall *= 1 - 0.63 * glow(x - 960, 380) - 0.6 * glow(x + 1360, 330)
    wall += 44 * glow(distance - 1, 1.8)
    reveal = (73 + 0.095 * y - 0.036 * x) * (1 + grain)
    reveal *= 1 - 0.32 * glow(distance, 48)
    sky = 205 + 0.066 * y + 3 * noise(rng, 340, 110)
    inside = blend(reveal, sky, step(553 - np.hypot(x + 94, y + 28)))
    image = blend(wall, inside, step(-distance))

    span = np.maximum(2340 - X, 0)
    flight = 944 + 18 * np.ceil(span / 30)
    rail = 805 + 0.6 * span
    posts = (abs((X - 2340 + 90) % 180 - 90) < 2) & (Y > rail)
    image = blend(image, 29, posts)
    image = blend(image, 19 + 50 * glow(Y - rail + 3, 1), step(4 - abs(Y - rail)))
    shade = 11 + 21 * glow(x - 80, 920) * glow(Y - flight, 350)
    steps = shade * (1 + grain) + 28 * glow(Y - flight, 2)
    image = blend(image, steps, step(Y - flight))

    for edge, side, light in [(485, -1, 26), (2760, 1, 13)]:
        d = side * (X - edge)
        pier = (light + 16 * glow(d, 240)) * (1 + grain)
        image = blend(image, pier, step(d))
        image += 26 * glow(d, 1.5)
    return image


def quarry(rng):
    x = np.arange(WIDTH)
    sun = np.hypot(X - 1420, Y - 475)
    image = 148 + 0.075 * Y + 14 * glow(sun, 770) + 9 * glow(sun, 180)
    image += 4 * noise(rng, 540, 150) + 1.5 * noise(rng, 250, 25)
    image = blend(image, 253, step(83 - sun, 3))
    fog = noise(rng, 280, 69) + 0.4 * noise(rng, 110, 22)
    ridges = [
        ([660, 600, 780, 756, 819, 684, 501, 595, 478], 155),
        ([703, 855, 818, 946, 863, 833, 745, 684, 720], 135),
        ([470, 585, 702, 920, 1030, 926, 853, 736, 679], 100),
        ([1080, 1070, 1050, 1080, 948, 887, 659, 584, 344], 65),
        ([293, 625, 802, 940, 1094, 1136, 1162, 1200, 1300], 41),
        ([1370, 1300, 1270, 1210, 1139, 1079, 992, 779, 752], 21),
    ]
    for i, (peaks, ink) in enumerate(ridges):
        ridge = np.interp(x, np.linspace(0, WIDTH, len(peaks)), peaks)
        for pitch in (170, 88, 37, 18, 7, 3, 1):
            knots = np.arange(0, WIDTH + pitch, pitch)
            ridge += pitch**0.64 * np.interp(x, knots, rng.standard_normal(len(knots)))
        depth = Y - ridge.astype(np.float32)
        rock = noise(rng, 12, 105) + 0.6 * noise(rng, 4, 46)
        face = ink + (1.5 + i) * rock * glow(depth, 217)
        face += 4 * fog * glow(depth - 280, 240)
        haze = step(depth + 18 * fog - 175, 380)
        image = blend(image, face + (61 - i * 10) * haze, step(depth, 2))

    water = Y - 1155
    mist = 0.36 * glow(water + 14 + 12 * fog, 49) * glow(X - 1640, 775)
    image = blend(image, 152 + 7 * noise(rng, 246, 9), mist)
    waves = noise(rng, 45, 2) + 0.4 * noise(rng, 15, 1)
    reflection = 1155 - water + waves * (2 + water * 0.073)
    mirrored = image[np.clip(reflection, 0, HEIGHT - 1).astype(int), x]
    lake = 60 + 0.51 * np.minimum(mirrored, 208) - 0.088 * water + 3 * waves
    lake += 24 * glow(X - 1420, np.maximum(175 + waves * 28, 12)) * glow(water, 380)
    return blend(image, lake, step(water, 3))


def lathe(rng):
    x, y = X - 1940, Y - 1210
    r = np.hypot(x, y)
    angle = np.arctan2(y, x)
    reflection = np.cos(2 * angle + 0.96)
    glint = glow(reflection - 1, 0.054) + 0.4 * glow(reflection + 1, 0.025)
    tool = rng.standard_normal(int(r.max()) + 1, dtype=np.float32)
    brush = tool[r.astype(int)] * 0.044 + 0.015 * noise(rng)
    image = 18 + 12 * glow(r - 1680, 440)
    for radius, level, roll in [
        (1710, 0.46, 0.4), (1560, 0.9, 0.25), (1210, 0.29, -0.84),
        (1138, 0.68, -0.6), (860, 0.44, -1.1), (794, 1.08, -0.1), (477, 0.52, 0.65),
    ]:
        depth = radius - r
        face = 66 + 42 * np.cos(2 * angle + roll) + 88 * glint
        face *= level * (1 + brush) * (1 - 0.44 * glow(depth, 83))
        face += (66 + 54 * reflection) * glow(depth - 4, 2.6)
        face += (27 + 14 * reflection) * glow(depth - 11, 1)
        image *= 1 - 0.79 * glow(depth, 41) - 0.17 * glow(depth, 5)
        image = blend(image, face, step(depth))
    return image


def fold(rng):
    seam = 0.8 * (X - 1790) + 0.6 * (Y - 920)
    linen = noise(rng, 76, 1) + 0.75 * noise(rng)
    lower = 182 + 39 * glow(seam - 470, 600) - 58 * glow(seam, 290)
    upper = 146 + 88 * glow(seam, 760) - 18 * Y / HEIGHT
    image = blend(upper, lower, step(seam))
    image += 20 * glow(seam + 3, 3) - 54 * glow(seam - 2, 2)
    return image + 1.85 * linen


def index(rng):
    x, y = X - 1600, Y - 870
    r = np.hypot(x, y)
    grain = noise(rng, 1, 54)
    image = 18 + 20 * glow(x + 600, 1530) * glow(y + 810, 1320)
    image += 1.4 * grain
    ring = np.clip((x + y) / 402, -1, 1)
    image += (41 + 37 * ring) * glow(r - 296, 2)
    image -= 13 * glow(r - 282, 10)
    image = blend(image, 24 + 8 * glow(y - 240, 214) + grain, step(274 - r))
    image += (42 - 38 * ring) * glow(r - 274, 1.5)
    theta = np.arctan2(x, -y)
    divisions = np.cos(60 * theta)
    major = np.cos(12 * theta) > 0.999
    ticks = step(divisions - 0.91, 0.12) * step(r - np.where(major, 211, 232)) * step(247 - r)
    image += ticks * np.where(major, 93, 35)
    image += 43 * glow(r - 74, 1.3) - 11 * glow(r - 78, 3)
    image += 14 * glow(r, 58)
    return image


def render(study, seed):
    rng = np.random.default_rng(seed)
    light = study(rng)
    light += rng.standard_normal(light.shape, dtype=np.float32) * 1.25
    tones = [0, 20, 68, 150, 228, 255]
    silver = [
        (4, 5, 7), (17, 20, 24), (63, 69, 74),
        (147, 151, 154), (231, 229, 223), (255, 254, 249),
    ]
    pixels = np.empty((HEIGHT, WIDTH, 3), dtype=np.uint8)
    for channel, ramp in enumerate(zip(*silver)):
        pixels[:, :, channel] = np.interp(light, tones, ramp).round()
    command = ["magick", "-size", f"{WIDTH}x{HEIGHT}", "-depth", "8", "rgb:-"]
    if study is index:
        along = 0.5 * (X - 1600) - 0.8660254 * (Y - 870)
        across = 0.8660254 * (X - 1600) + 0.5 * (Y - 870)
        d = np.hypot(across, along - np.clip(along, 107, 197))
        ink = 0.88 * step(5 - d) + 0.12 * glow(d, 17)
        pixels[:] = blend(pixels.astype("f"), np.array([73, 215, 232], dtype="f"), ink[:, :, None])
    command += ["-strip", "-quality", "87", str(FAMILY / "wallpapers" / f"{study.__name__}.webp")]
    subprocess.run(command, input=pixels.tobytes(), check=True)


if __name__ == "__main__":
    for number, study in enumerate([lightwell, quarry, lathe, fold, index]):
        render(study, 90500 + number)
