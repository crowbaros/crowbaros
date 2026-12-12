# SPDX-License-Identifier: MIT

from pathlib import Path

import numpy as np
from PIL import Image

FAMILY = Path(__file__).resolve().parents[1]
W, H = 2560, 1440
x = (np.arange(W, dtype=np.float32)[None, :] + 0.5) / W
y = (np.arange(H, dtype=np.float32)[:, None] + 0.5) / H


def rgb(color):
    return np.array(list(bytes.fromhex(color)), dtype=np.float32)


def ramp(t, stops):
    points, colors = zip(*stops)
    channels = zip(*(rgb(c) for c in colors))
    return np.stack([np.interp(t, points, c).astype("f") for c in channels], axis=-1)


def paint(image, color, opacity):
    if isinstance(color, str):
        color = rgb(color)
    image += (color - image) * np.clip(opacity, 0, 1)[..., None]


def grain(rng, width, height):
    lattice = rng.standard_normal((height, width), dtype=np.float32)
    return np.asarray(Image.fromarray(lattice).resize((W, H), Image.Resampling.BICUBIC))


def halo(cx, cy, width, height):
    return np.exp(-(((x - cx) / width) ** 2 + ((y - cy) / height) ** 2))


def sky(rng, stops, warmth, cx, cy, clouds):
    image = np.broadcast_to(ramp(y, stops), (H, W, 3)).copy()
    paint(image, warmth, halo(cx, cy, 0.37, 0.28) * 0.65)
    wisps = grain(rng, 7, 37) + 0.55 * grain(rng, 16, 105) + 0.23 * grain(rng, 57, 289)
    paint(image, "ffd8aa", (wisps - 0.65) * clouds * halo(cx, cy - 0.12, 0.64, 0.16))
    return image


def sun(image, cx, cy, radius):
    distance = np.hypot((x - cx) * W / H, y - cy) - radius
    paint(image, "ffc16c", 0.45 * np.exp(-np.maximum(0, distance) / 0.087))
    paint(image, "fff3be", 0.18 * np.exp(-np.maximum(0, distance) / 0.012))
    disc = ramp((y - cy) / radius, [(-1, "fffadf"), (0.3, "ffeaae"), (1, "ffb272")])
    paint(image, disc, 0.5 - distance * H)


def ridge(image, rng, points, roughness, shadow, haze, light, cx):
    crest = np.interp(x, np.linspace(0, 1, len(points)), points).astype("f")
    for n in (28, 61, 113, 239, 547, 1151, 2213):
        crest += roughness * (28 / n) ** 0.76 * np.interp(x, np.linspace(0, 1, n), rng.normal(size=n))
    depth = y - crest
    slope = np.gradient(crest, axis=1) * W * 1.5
    shadow_side = (x - cx) * 5
    relief = np.zeros_like(depth)
    for stride, weight in [(42, 0.5), (13, 0.3), (3, 0.2)]:
        faces = np.convolve(slope[0], np.ones(stride) / stride, "same").astype("f")
        offset = np.arange(W, dtype=np.float32) + depth * shadow_side * W * 0.24
        offset += grain(rng, 37, 13) * stride * 0.74 + grain(rng, 132, 65) * stride * 0.17
        relief += weight * np.clip(-shadow_side * faces[offset.astype(int).clip(0, W - 1)], 0, 1)
    glow = np.exp(-np.square((x - cx) / 0.22))
    face = ramp(depth, [(0, shadow), (0.18, haze)])
    visible = np.exp(-np.maximum(0, depth) * 20)
    paint(face, light, visible * (0.19 * glow + relief * 0.22))
    paint(face, light, 0.64 * glow * visible**48)
    paint(image, face, depth * H + 0.5)


def last_light(rng):
    cx = 0.569
    image = sky(
        rng, [(0, "372736"), (0.19, "9a4850"), (0.39, "f87b49"), (0.54, "ffbb70")], "ff933f", cx, 0.465, 0.085
    )
    sun(image, cx, 0.432, 0.124)
    layers = [
        (
            [0.39, 0.48, 0.44, 0.48, 0.42, 0.49, 0.51, 0.52, 0.48, 0.42, 0.45, 0.35],
            0.013,
            "cf5941",
            "ffac61",
            "ffc675",
        ),
        (
            [0.49, 0.43, 0.50, 0.47, 0.55, 0.56, 0.6, 0.55, 0.51, 0.46, 0.49, 0.46],
            0.012,
            "a53b36",
            "ff8651",
            "ffab4d",
        ),
        (
            [0.35, 0.43, 0.46, 0.55, 0.59, 0.58, 0.62, 0.65, 0.59, 0.58, 0.55],
            0.009,
            "722e34",
            "da5540",
            "ff8b43",
        ),
        (
            [0.63, 0.65, 0.69, 0.66, 0.68, 0.66, 0.63, 0.58, 0.55, 0.455, 0.42],
            0.01,
            "4b2330",
            "a63f38",
            "fa7840",
        ),
        (
            [0.48, 0.52, 0.6, 0.62, 0.67, 0.75, 0.76, 0.78, 0.75, 0.74, 0.74],
            0.006,
            "331d29",
            "672831",
            "e15439",
        ),
        (
            [0.79, 0.85, 0.83, 0.84, 0.82, 0.8, 0.765, 0.71, 0.69, 0.61, 0.59],
            0.004,
            "211920",
            "432027",
            "bb4231",
        ),
        ([0.72, 0.76, 0.84, 0.86, 0.92, 0.94, 0.97, 0.97, 0.98], 0.003, "19151b", "20171e", "6d2e2b"),
    ]
    for layer in layers:
        ridge(image, rng, *layer, cx)
    return image


def vesper(rng):
    image = sky(
        rng, [(0, "12121d"), (0.43, "342838"), (0.64, "733e45"), (0.75, "ee7a4b")], "ee683b", 0.32, 0.86, 0.036
    )
    square = np.arange(-5, 6, dtype="f") ** 2
    radius = square[:, None] + square
    glow = np.exp(-radius / 1.6) + np.exp(-radius / 15) * 0.18
    for sx, sy, strength in rng.random((680, 3)):
        if sy > 0.59 or (0.55 < sx < 0.71 and 0.29 < sy < 0.52):
            continue
        i, j = int(sx * W), int(sy * H)
        if i < 6 or j < 6 or i > W - 6:
            continue
        paint(image[j - 5 : j + 6, i - 5 : i + 6], "fff2d9", glow * strength**3 * (1 - sy))
    ridge(
        image,
        rng,
        [0.67, 0.7, 0.71, 0.75, 0.71, 0.72, 0.69, 0.67, 0.7],
        0.009,
        "7d3939",
        "ef7652",
        "ffc270",
        0.31,
    )
    ridge(
        image, rng, [0.61, 0.68, 0.74, 0.8, 0.78, 0.75, 0.745, 0.72], 0.007, "472836", "9f4337", "ff8451", 0.3
    )
    ridge(
        image,
        rng,
        [0.87, 0.86, 0.85, 0.81, 0.79, 0.75, 0.7, 0.59, 0.54],
        0.007,
        "241d2a",
        "472533",
        "de6040",
        0.3,
    )
    ridge(image, rng, [0.72, 0.76, 0.84, 0.87, 0.9, 0.91, 0.93, 0.9], 0.005, "17151e", "1c171f", "b45242", 0.35)
    dx, dy = (x - 0.596) * W, (y - 0.41) * H
    along = dx * 0.8660254 - dy * 0.5
    across = dx * 0.5 + dy * 0.8660254
    tail = np.exp(-np.maximum(0, along) / 82) * np.clip(along + 1, 0, 1)
    paint(image, "49d7e8", 0.22 * tail * np.exp(-(across / 5.0) ** 2))
    paint(image, "9ae8ed", tail * np.exp(-(across / 1.15) ** 2))
    paint(image, "49d7e8", 0.37 * halo(0.596, 0.41, 0.005, 0.009))
    paint(image, "d8e5ec", np.clip(3.8 - np.hypot(dx, dy), 0, 1))
    return image


def mesa(image, rng, cx, base, width, height, dark, lit, sunward):
    u = (x - cx) / width
    v = (base - y) / height
    blocks = grain(rng, 114, 6) + 0.42 * grain(rng, 509, 24) + 0.19 * grain(rng, 1257, 53)
    strata = grain(rng, 4, 98) + 0.43 * grain(rng, 9, 355)
    profile = np.interp(
        v,
        [0, 0.22, 0.32, 0.35, 0.4, 0.78, 0.9, 0.93, 1],
        [1.52, 0.69, 0.52, 0.54, 0.405, 0.35, 0.331, 0.36, 0.35],
    ).astype("f")
    taper = u + 0.032 * v + 0.034 * np.sin(v * 5)
    erosion = blocks[:, :1] * 0.017 + strata[:, :1] * 0.007
    rock = profile - abs(taper) + erosion
    top = 0.98 + 0.009 * blocks[:1] + 0.028 * np.tanh(blocks[:1] * 1.5 + 0.4)
    cliffs = np.minimum(rock, top - v)
    outcrop = np.gradient(blocks, axis=1) * 2.8
    face = np.broadcast_to(rgb(dark), image.shape).copy()
    light = (taper - outcrop * 0.1) * sunward + 0.052 * blocks + 0.014 * strata
    paint(face, lit, (light - 0.18) * 4.5)
    face += (strata * 3 + blocks * 4)[..., None]
    paint(face, "ff9d60", 0.35 - v * 0.97)
    foot = v + 0.006 * blocks + 0.019 * np.cos(u * 3)
    paint(image, "612539", 0.34 * np.exp(-abs(foot - 0.015) * 23 - (u - 0.45) ** 2))
    opacity = np.clip(cliffs * height * H + 0.5, 0, 1)
    paint(image, face, opacity * np.clip(foot * 14, 0, 1))


def dry_river(rng):
    image = sky(
        rng, [(0, "536278"), (0.2, "c78d83"), (0.4, "ffa768"), (0.53, "ffd9a0")], "ffd999", 0.38, 0.48, 0.16
    )
    sun(image, 0.38, 0.48, 0.039)
    ridge(
        image,
        rng,
        [0.39, 0.47, 0.51, 0.49, 0.51, 0.52, 0.46, 0.44, 0.47, 0.4],
        0.01,
        "c96f54",
        "ffbd7a",
        "ffdb90",
        0.38,
    )
    ridge(
        image,
        rng,
        [0.37, 0.48, 0.53, 0.54, 0.57, 0.53, 0.485, 0.5, 0.46],
        0.006,
        "aa5050",
        "fd9863",
        "ffc380",
        0.38,
    )
    ground = ramp(y, [(0.58, "ec895d"), (0.7, "a24d42"), (1, "341e2a")])
    paint(image, ground, (y - 0.58) * H)
    mesa(image, rng, 0.49, 0.614, 0.057, 0.101, "ab5151", "fb9658", -1)
    mesa(image, rng, 0.56, 0.609, 0.028, 0.135, "ac5350", "ffaf64", -1)
    mesa(image, rng, 0.72, 0.656, 0.143, 0.305, "783846", "e97643", -1)
    mesa(image, rng, 0.647, 0.67, 0.041, 0.218, "793641", "f58c4c", -1)
    mesa(image, rng, 0.202, 0.683, 0.096, 0.278, "743044", "da5b3a", 1)
    mesa(image, rng, 0.088, 0.705, 0.141, 0.301, "612b3b", "bd4d36", 1)
    d = np.maximum(0, y - 0.592)
    wash = 0.39 + 0.2 * np.sin(13 * np.log(1 + d * 8)) * np.sqrt(d)
    gravel = grain(rng, 29, 534) + 0.3 * grain(rng, 125, 1050)
    riverbed = abs(x - wash + 0.007 * gravel * d) - d * 0.077
    paint(image, "ffbe76", np.clip(0.5 - W * riverbed, 0, 1) * np.exp(-d * 7) * (y > 0.592))
    image += (gravel * np.clip(d * 92, 0, 3))[..., None]
    ridge(
        image, rng, [0.55, 0.59, 0.66, 0.72, 0.81, 0.91, 0.99, 1.05], 0.004, "482235", "6e2e38", "ef7644", 0.35
    )
    ridge(
        image,
        rng,
        [1.05, 0.88, 0.85, 0.82, 0.76, 0.695, 0.68, 0.61, 0.59],
        0.004,
        "321e2c",
        "4b2530",
        "cb5231",
        0.38,
    )
    ridge(image, rng, [0.74, 0.78, 0.87, 0.9, 0.93, 1.03, 1.0], 0.003, "1f1823", "291a24", "a04533", 0.37)
    return image


def fold(rng):
    image = ramp(y + 0.54 * x, [(0, "2e2026"), (0.56, "e16836"), (0.95, "ffbb72")])
    strata = grain(rng, 4, 330)
    for i in range(7):
        u = x - 0.07 * i
        crest = 0.18 * i - 0.24 + 0.32 * np.cos(u * 5.5 + 1.1) + 0.26 * x
        distance = (y - crest) / (0.16 + 0.09 * np.sin(7 * u + i))
        planes = ramp(
            distance,
            [
                (0, "ffca8b"),
                (0.025, "fa9053"),
                (0.20, "cc5430"),
                (0.53, "6a2525"),
                (0.95, "2c1821"),
                (2, "17141b"),
            ],
        )
        streak = distance * 200 + 0.69 * np.sin(distance * 69) + 0.15 * strata
        planes += (np.sin(streak) * 3 + np.sin(streak * 0.41) * 2)[..., None]
        paint(planes, "190f1b", 0.48 - 0.48 * np.cos(7 * u + i * 0.74))
        paint(image, planes, (y - crest) * H + 0.5)
    return image


def salt(_rng):
    image = ramp(y + x * 0.08, [(0, "e8b895"), (0.45, "ffe2bc"), (0.72, "fff5de")])
    paint(image, "fff9e6", 0.5 + H * (0.047 - np.hypot((x - 0.389) * W / H, y - 0.399)))
    for crest, stops in [
        (0.57 + 0.126 * np.sin(4.7 * x - 0.62), [(0, "ffda9e"), (0.245, "df8549")]),
        (0.72 + 0.123 * np.sin(4.06 * x + 0.8), [(0, "b85631"), (0.32, "f7a455")]),
        (0.76 + 0.19 * np.sin(3.82 * x - 0.6), [(0, "ffe0a7"), (0.3, "ed934e")]),
    ]:
        paint(image, ramp(y - crest, stops), (y - crest) * H + 0.5)
    return image


def render(name, seed, scene):
    rng = np.random.default_rng(seed)
    image = scene(rng)
    image += rng.standard_normal((H, W, 1), dtype=np.float32) * 1.74
    art = Image.fromarray(np.clip(image + 0.5, 0, 255).astype("uint8"))
    art.save(FAMILY / f"wallpapers/{name}.webp", quality=87, method=6)


if __name__ == "__main__":
    render("last-light", 702, last_light)
    render("dry-river", 181, dry_river)
    render("fold", 392, fold)
    render("salt", 824, salt)
    render("vesper", 409, vesper)
