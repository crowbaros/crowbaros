# SPDX-License-Identifier: MIT

import argparse
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

W, H = 2560, 1440
X = np.arange(W, dtype=np.float32)[None, :]
Y = np.arange(H, dtype=np.float32)[:, None]


def rgb(value):
    return np.array(tuple(bytes.fromhex(value)), np.float32)


def mix(first, last, t):
    weight = np.asarray(t, dtype=np.float32).clip(0, 1)
    return first + (last - first) * weight[..., None]


def ramp(t, *colors):
    stops = np.linspace(0, 1, len(colors))
    channels = np.array([rgb(c) for c in colors]).T
    image = np.empty((*t.shape, 3), np.float32)
    for index, channel in enumerate(channels):
        image[..., index] = np.interp(t, stops, channel)
    return image


def glow(cx, cy, rx, ry):
    return np.exp(-((X - cx) / rx) ** 2 - ((Y - cy) / ry) ** 2)


def soften(image, radius):
    pixels = Image.fromarray((image + 0.5).clip(0, 255).astype(np.uint8))
    return np.asarray(pixels.filter(ImageFilter.GaussianBlur(radius)), np.float32)


def shear(field, x):
    x = x.clip(0, W - 1)
    left = np.minimum(x.astype(np.int32), W - 2)
    fraction = x - left.astype(np.float32)
    a = np.take_along_axis(field, left, axis=1)
    b = np.take_along_axis(field, left + 1, axis=1)
    return a + (b - a) * fraction


def noise(rng, cols, rows, octaves, height=H):
    field = np.zeros((height, W), np.float32)
    for i in range(octaves):
        grid = rng.standard_normal((rows << i, cols << i), dtype=np.float32)
        field += np.asarray(Image.fromarray(grid).resize((W, height), Image.Resampling.BICUBIC)) * 0.54**i
    return field


def ridge(rng, points, roughness):
    x, y = zip(*points)
    profile = np.interp(X, x, y)
    for count in (24, 55, 121, 262, 532, 1070):
        profile += np.interp(X, np.linspace(0, W, count), rng.normal(0, roughness, count))
        roughness *= 0.60
    return profile.astype(np.float32)


def iceberg(rng, surface):
    facets = Image.new("L", (W, H))
    pen = ImageDraw.Draw(facets)
    summit, saddle, spur = (1474, 263), (1234, 388), (1120, 366)
    foot, tip = (1345, 650), (1160, 1230)
    pen.polygon([(636, 650), (717, 566), (926, 498), spur, saddle, summit,
                 (1664, 518), (1793, 488), (1933, 593), (2005, 673),
                 (1840, 942), (1503, 999), tip, (782, 973)], 172)
    pen.polygon([(665, 655), (926, 498), (845, 643)], 220)
    pen.polygon([(824, 650), (926, 498), spur, (1032, 505), (970, 660)], 247)
    pen.polygon([(974, 660), (1032, 505), spur, (1186, 660)], 131)
    pen.polygon([spur, saddle, (1227, 658), (1154, 558)], 69)
    pen.polygon([(1090, 638), (1182, 411), saddle, summit, foot], 224)
    pen.polygon([(1070, 641), (1343, 434), summit, foot], 185)
    pen.polygon([(1295, 577), summit, (1406, 652), (1230, 667)], 244)
    pen.polygon([summit, (1618, 418), (1726, 655), foot], 92)
    pen.polygon([summit, (1522, 460), (1477, 634), foot], 51)
    pen.polygon([(1618, 418), (1680, 563), (1548, 645)], 126)
    pen.polygon([(1562, 655), (1694, 527), (1793, 488), (1722, 672)], 213)
    pen.polygon([(1793, 488), (1933, 593), (2005, 673), (1706, 663)], 102)
    pen.polygon([(689, 646), (866, 642), (1025, 1133), (771, 930)], 90)
    pen.polygon([(845, 643), (970, 660), (1079, 972)], 219)
    pen.polygon([(970, 647), (1222, 644), tip, (1041, 1050)], 118)
    pen.polygon([(1222, 644), foot, tip], 210)
    pen.polygon([foot, (1720, 646), (1583, 1045), tip], 58)
    pen.polygon([foot, (1413, 646), (1472, 845), tip], 114)
    pen.polygon([(1720, 646), (1955, 683), (1720, 959), (1480, 1080)], 160)
    pen.polygon([(1920, 643), (2026, 695), (1819, 972), (1660, 1004)], 68)
    pen.polygon([(760, 922), (1111, 1090), tip, (882, 1082)], 130)
    pen.polygon([(1111, 1090), (1472, 845), (1348, 1155), tip], 99)

    chisel = noise(rng, 123, 12, 5)
    dx = 6 * noise(rng, 20, 9, 5) + 1.6 * chisel
    dy = 6 * noise(rng, 36, 17, 5)
    distance = Y - surface
    ix = (X + dx).clip(0, W - 1).astype(np.int32)
    iy = Y + dy + np.where(distance > 0, 65, -50).astype(np.float32) * np.exp(-abs(distance) / 84)
    faces = np.asarray(facets)[iy.clip(0, H - 1).astype(np.int32), ix].astype(np.float32) / 255
    grooves = noise(rng, 440, 19, 3)
    lines = shear(grooves, X + Y * 0.54 + dx)
    grain = 0.027 * lines + 0.044 * chisel + 0.026 * grooves
    cracks = np.maximum(abs(lines) - 1.36, 0) * 0.08
    ridges = np.maximum(faces - np.roll(faces, 2, axis=0), 0)
    strata = np.cos(0.081 * (Y + 0.26 * X + dy) + noise(rng, 12, 5, 4))
    light = 0.77 * faces + grain - cracks + ridges * 0.44 + 0.015 * strata
    light += 0.059 * noise(rng, 12, 6, 4) + 0.056 * np.sin(X / 75 + Y / 193)
    light += 0.16 * glow(1280, 341, 425, 184) + 0.09 * glow(1488, 590, 160, 155)
    light += 0.25 * np.exp(-abs(Y - (faces > 0).argmax(0)) / 21)
    return light, faces > 0


def polar_sky(rng):
    sky = ramp(Y / 663, "060f24", "102b51", "20688d", "93dce6")
    sky = mix(sky, rgb("dcf8fe"), 0.69 * glow(925, 542, 792, 213))
    curtain = 340 - 0.14 * X - 138 * np.cos(X / 415) + noise(rng, 14, 1, 3, height=1) * 6
    streak = noise(rng, 105, 1, 3, height=1)
    veil = np.exp(-abs(Y - curtain) / np.where(Y < curtain, 130, 13).astype(np.float32))
    sky += (veil * glow(532, 108, 661, 446) * (0.54 + streak * 0.14))[..., None] * rgb("005b4d")
    for y, color in [(530, "80b7ce"), (570, "417fa2"), (594, "224c79")]:
        land = ridge(rng, [(0, y - 60), (598, y + 33), (1754, y + 50), (W, y - 46)], 17)
        sky = mix(sky, rgb(color), 0.77 * (Y > land) * ((632 - Y) / 30).clip(0, 1))
    sky = mix(sky, rgb("aecddc"), 0.7 * glow(1240, 608, 1960, 28))
    stars = rng.random((H, W), dtype=np.float32)
    sky += (np.maximum(stars - 0.999, 0) * 198000 * (1 - Y / 420).clip(0, 1))[..., None]
    return sky


def soundings(rng):
    sky = polar_sky(rng)
    surface = 645 + noise(rng, 10, 3, 4) * 6
    depth = np.maximum(Y - surface, 0)
    ripples = noise(rng, 38, 480, 2)
    ray_x = ((X - 885) / (1 + depth / 850) + 1100).astype(np.int32)
    rays = noise(rng, 42, 2, 3, height=8)[0, ray_x.clip(0, W - 1)]
    light, mask = iceberg(rng, surface)
    water = ramp(depth / 740, "0e6180", "093b62", "062141", "041126", "040c19")
    water = mix(water, rgb("41d6f3"), glow(876, 616, 500, 315) * (0.32 + 0.08 * rays))
    ice = ramp(light, "061839", "074078", "157eae", "55cedd", "b6eef6", "f6ffff")
    submersion = (Y - surface + ripples) / 2
    sea = mix(sky, water, submersion)
    underwater = mix(ice, water, 0.25 + depth / 690)
    underwater *= np.array([0.21, 0.87, 0.99], np.float32)
    ice = mix(ice, underwater, submersion)
    sea = soften(mix(sea, ice, mask), 0.60)
    foam = np.exp(-abs(Y - surface + 4 * ripples) / 10)
    sea = mix(sea, rgb("a6f7ff"), foam * (0.45 + 0.34 * ripples))
    sea += (np.exp(-abs(Y - surface) / 45) * ripples * 11)[..., None]
    sea += (np.maximum(rays, 0) * np.exp(-depth / 174) * (depth > 0))[..., None] * rgb("071017")
    dust = np.maximum(rng.random((H, W), dtype=np.float32) - 0.9985, 0) * 59000
    sea += (dust * (depth > 0) * np.exp(-depth / 376))[..., None]
    return sea


def mountains(rng, sky, points, base, palette, roughness):
    cx, cy = np.array(points).T
    drift = noise(rng, 19, 7, 5)
    side = np.tanh((1130 - X) / 291)
    u = X - side * 0.49 * Y + drift * 12
    ridge_x = cx - 0.49 * cy * np.tanh((1130 - cx) / 291)
    profile = np.interp(u, ridge_x, cy).astype(np.float32)
    offsets = noise(rng, 13, 7, 6)
    rock = noise(rng, 57, 24, 5)
    peaks = ridge(rng, points, roughness)
    chutes = shear(noise(rng, 137, 15, 5), (u + 650) * 0.66)
    slopes = 1.1 * profile + 13 * offsets + 12 * chutes + 5 * rock
    padded = np.pad(slopes, ((0, 0), (9, 9)), mode="edge")
    shelter = (padded[:, 18:] - padded[:, :-18]) / 18 * side
    detail = (np.gradient(slopes, axis=1) * side).clip(-4, 4)
    lit = (shelter * 0.41 + detail * 0.09 + 0.07 * rock - 0.18).clip(0, 1)
    snow = ((base - Y) / 240 - 0.51 - 0.06 * abs(detail) + 0.18 * rock).clip(0, 1)
    light = 0.08 + 0.53 * lit + 0.35 * snow + 0.03 * detail
    mist = np.exp(-abs(base - Y + 3 * rock) / 121)
    snowfield = mix(ramp(light, *palette), rgb("d3edf5"), 0.69 * mist)
    return mix(sky, snowfield, ((Y - peaks + 0.5) / 1.3).clip(0, 1) * (Y < base))


def first_light(rng):
    sky = ramp(Y / 850, "568cb5", "acd5e7", "e2ebef", "ffead8", "fff7ea")
    clouds = noise(rng, 4, 65, 4) + 0.8 * noise(rng, 6, 18, 4)
    sky = mix(sky, rgb("fff0e5"), (clouds - 0.67) * 0.3 * glow(1467, 412, 1303, 245))
    sky = mix(sky, rgb("ffdfbd"), 0.87 * glow(1100, 507, 576, 288))
    sky = mix(sky, rgb("fffaca"), glow(1100, 502, 218, 163) * 0.57)
    distance = np.hypot(X - 1100, Y - 502)
    sky = mix(sky, rgb("fffff5"), 65 - distance)
    afar = ridge(rng, [(0, 421), (762, 651), (1232, 679), (1670, 507), (W, 489)], 21)
    sky = mix(sky, rgb("afbdce"), 0.68 * (Y > afar))
    sky = mountains(rng, sky, [(0, 419), (348, 410), (496, 514), (610, 485),
                                (907, 740), (1072, 761), (1310, 641), (1496, 392),
                                (1580, 436), (1730, 351), (1900, 603), (W, 392)],
                    855, ("5f80a5", "809ebd", "add0e5", "f7e7db", "fff7ed"), 22)
    sky = mix(sky, rgb("fff3dd"), 0.64 * glow(1089, 687, 462, 145))
    sky = mountains(rng, sky, [(0, 395), (122, 489), (349, 574), (471, 665),
                                (683, 751), (912, 862), (1216, 861), (1630, 615),
                                (1780, 395), (1837, 417), (2022, 275), (2180, 429),
                                (2360, 356), (W, 447)],
                    848, ("244973", "37648f", "7099bd", "cde4ee", "fff2e0"), 18)
    sky = mix(sky, rgb("fff5ec"), 0.71 * glow(1052, 802, 814, 74))
    peninsula = ridge(rng, [(0, 400), (135, 549), (273, 539), (433, 677), (835, 783),
                             (1062, 870), (1540, 887), (2080, 732), (W, 645)], 13)
    hills = ramp((Y - 450) / 393, "27476d", "40678f", "89b0ca", "c5dce9")
    sky = mix(sky, hills, 0.8 * (Y > peninsula))
    edge = ridge(rng, [(0, 553), (190, 710), (317, 715), (667, 849),
                       (1131, 905), (1742, 900), (2115, 772), (W, 609)], 12)
    coast = ramp((Y - 527) / 350, "0d2846", "143356", "204166", "386285")
    sky = mix(sky, coast, Y > edge)
    point = ridge(rng, [(0, 685), (127, 754), (198, 807), (467, 870)], 8)
    sky = mix(sky, rgb("102d4c"), Y > point)
    depth = np.maximum(Y - 854, 0)
    ripples = 0.69 * noise(rng, 27, 548, 2) + noise(rng, 13, 137, 3)
    lookup = (854 - depth * (1.04 + 0.12 * ripples) - 3 * ripples).clip(0, 853)
    reflection = sky[lookup.astype(np.int32), np.arange(W)]
    water = ramp(depth / 590, "a3d2df", "7ac1d3", "36869c", "124861")
    water = mix(reflection, water, 0.06 + depth / 671)
    water = mix(water, rgb("ffe5bb"), glow(1100, 921, 294, 389) * 0.38)
    glitter = np.maximum(0, ripples - 0.53) * glow(1100, 970, 158, 422)
    water = mix(water, rgb("fffbea"), glitter)
    shimmer = noise(rng, 56, 380, 3) * 1.9
    water += (shimmer + ripples * 2.5)[..., None]
    return mix(sky, pack_ice(rng, water), Y - 853)


def pack_ice(rng, water):
    floes = Image.new("L", (W, H))
    pen = ImageDraw.Draw(floes)
    for cx, cy, scale in [(2024, 952, 95), (514, 1057, 133), (1588, 891, 41),
                          (2328, 1155, 212), (146, 1204, 174)]:
        for i in range(31):
            size = scale / (1 + i * 0.42)
            x = cx + rng.normal(0, scale * 1.3) if i else cx
            y = cy + rng.normal(0, scale * 0.29) if i else cy
            angle = np.linspace(0, 2 * np.pi, 10, endpoint=False) + rng.random()
            radius = size * rng.uniform(0.62, 1.1, len(angle))
            outline = zip(x + np.cos(angle) * radius, y + np.sin(angle) * radius * 0.077)
            pen.polygon(list(outline), int(rng.integers(91, 238)))
    floes = floes.filter(ImageFilter.GaussianBlur(0.68))
    cover = np.asarray(floes, np.float32) / 255
    water = mix(water, rgb("0f4c75"), np.roll(cover, 5, axis=0))
    water = mix(water, rgb("6ebed9"), np.roll(cover, 3, axis=0))
    return mix(water, rgb("ebfaff"), cover)


def pressure(rng):
    u = (X - 1470) / 1060
    v = (Y - 596) / 970
    radius = np.hypot(u, v * 0.86)
    twist = 2.75 * np.exp(-radius**2 * 1.3) - 1.55
    a = u * np.cos(twist) + v * np.sin(twist)
    b = v * np.cos(twist) - u * np.sin(twist)
    bow = 0.17 * np.sin(5.3 * a - 1.2 * b) * np.cos(2.3 * b)
    t = b + 0.41 * a + bow + 0.0042 * noise(rng, 6, 4, 4)
    light = 0.365 - 0.137 * v + 0.23 * np.sin(4.2 * a + 2.1 * b)
    light += 0.24 * np.cos(6.2 * t + 1.3 * a) + 0.09 * np.cos(8.2 * t - 1.6 * b)
    light += 0.11 * np.sin(22 * t) + 0.035 * np.cos(61 * t + 3 * a)
    veins = t + 0.017 * np.cos(5 * b + 8.1 * a)
    light += 0.008 * np.sin(319 * veins) + 0.013 * np.sin(175 * t) * np.sin(11 * a)
    light += 0.18 * glow(1120, 308, 694, 444)
    ice = ramp(light, "06152e", "122c67", "184b8c", "137faf", "38c7d5", "adeff2", "f7ffff")
    specks = np.maximum(noise(rng, 1247, 699, 2) - 1.45, 0)
    for center, width in [(-0.46, 0.13), (-0.13, 0.09), (0.12, 0.23), (0.74, 0.12)]:
        d = veins - center
        foam = np.exp(-abs(d) / np.where(d > 0, width, 0.001).astype(np.float32))
        rim = np.exp(-abs(d) * 270)
        grain = np.exp(-abs(d - 0.024) * 24) * specks
        shine = 0.46 * foam + 0.51 * rim + 0.74 * grain
        ice = mix(ice, rgb("deffff"), shine * (0.75 + 0.34 * np.sin(a * 5)))
    return ice


def drift(rng):
    water = ramp((Y + X * 0.21) / 1978, "deedf6", "f7fbff", "e0f4f9", "b9dbe9")
    water = mix(water, rgb("ffffff"), glow(818, 476, 984, 350) * 0.76)
    turbulence = 1.9 * noise(rng, 6, 45, 3) + 5 * noise(rng, 6, 6, 3)
    distance = np.hypot(X - 1284, (Y - 758 + turbulence) * 3.18)
    for radius in [318, 370, 426, 536, 778, 1166, 1532]:
        d = (distance - radius) / (3 + radius / 109)
        wave = np.exp(-d**2) - np.exp(-((d + 1.45) / 0.8) ** 2)
        water += (wave * (21 - radius / 115) * (0.65 + 0.35 * np.sin(X / 129 + Y / 170)))[..., None]
    water = mix(water, rgb("69b1ce"), glow(1405, 810, 261, 48) * 0.67)
    water = mix(water, rgb("2681b3"), glow(1319, 776, 156, 35) * 0.67)
    water = mix(water, rgb("ffffff"), glow(1064, 767, 181, 32) * 0.7)
    faces, alpha = floating_ice()
    brightness = faces / 255 + 0.069 * np.cos((X + 76 + Y * 0.37) / 38)
    brightness += glow(1400, 775, 102, 19) * 0.16
    crystal = ramp(brightness, "083459", "125d93", "28abd0", "94e6eb", "c6edf9", "fcffff")
    bottom = H - 1 - (alpha[::-1] > 127).argmax(0)
    depth = Y - bottom.astype(np.float32)
    reflect = (Y - 2.1 * depth + 5 * noise(rng, 70, 440, 2)).clip(0, H - 1).astype(np.int32)
    sample = reflect, np.arange(W)
    reflection = np.exp(-abs(depth) / 27) * (depth > 0) * (alpha[sample] > 0)
    water = mix(water, crystal[sample], reflection * 0.52)
    return mix(water, crystal, alpha / 255)


def floating_ice():
    left, top, width, height = 940, 620, 670, 230
    shape = Image.new("LA", (width * 3, height * 3))
    pen = ImageDraw.Draw(shape)

    def plane(value, *points):
        pen.polygon([(3 * (x - left), 3 * (y - top)) for x, y in points], (value, 255))

    a, b, c, d = (1070, 743), (1206, 702), (1361, 637), (1478, 711)
    e, f, g = (1507, 760), (1321, 814), (1152, 780)
    p, q = (1239, 761), (1371, 754)
    plane(85, a, b, c, d, e, f, g)
    plane(237, a, b, c, p)
    plane(250, a, p, g)
    plane(184, p, c, q)
    plane(120, q, c, d)
    plane(59, d, q, e)
    plane(95, e, q, f)
    plane(158, p, q, f)
    plane(114, p, f, g)
    plane(214, b, (1227, 726), c)
    plane(200, a, (1125, 760), g)
    plane(171, (1435, 729), d, e)
    plane(193, q, (1435, 729), e)
    plane(206, p, (1298, 779), f)
    plane(142, g, (1125, 760), p)
    plane(123, a, (1137, 788), (1316, 831), f, g)
    plane(63, f, (1316, 831), (1507, 780), e)
    plane(88, f, (1316, 831), (1437, 798))
    plane(165, (1094, 782), (1240, 819), (1164, 823))
    plane(241, (1094, 782), (1190, 802), (1240, 819))
    plane(107, (960, 761), (1016, 778), (1064, 768))
    plane(216, (960, 761), (1017, 751), (1064, 768), (1016, 773))
    plane(231, (1522, 732), (1590, 749), (1552, 751))
    plane(89, (1522, 732), (1552, 751), (1590, 749), (1548, 756))
    layer = Image.new("LA", (W, H))
    layer.paste(shape.resize((width, height), Image.Resampling.BOX), (left, top))
    return np.asarray(layer, np.float32).transpose(2, 0, 1)


def frostline(rng):
    ice, frost = rgb("49d7e8"), rgb("d8e5ec")
    u = (X - 1280) / 835
    v = (Y - 725) / 835
    s = u + 0.21 * np.cos(4 * v + u) - 0.17 * np.sin(5 * v - 1.25 * u)
    terrain = 0.386 * u + v - 0.21 * np.sin(4 * s + 0.9 * v) + 0.106 * np.cos(8 * s - 2 * v)
    terrain += 0.031 * noise(rng, 9, 6, 4)
    gy, gx = np.gradient(terrain)
    scale = np.hypot(gx, gy).clip(0.00045)
    sun = (0.62 * gx + 0.78 * gy) / scale
    spacing = 0.074
    level = np.floor(terrain / spacing)
    offset = terrain % spacing
    lower = offset / scale
    upper = (spacing - offset) / scale
    slate = ramp(1 + level / 17, "09101d", "1b2f44", "415a70")
    deep = ramp(level / 12, "11354d", "081a30", "060d19")
    shelf = mix(slate, deep, level + 1)
    shadow = (0.66 + 0.18 * sun) * np.exp(-lower / 8)
    shelf *= 1 - shadow[..., None]
    bevel = np.exp(-upper / 1.9) * (0.43 + 0.36 * sun)
    shelf = mix(shelf, frost, bevel * np.where(level < 0, 0.39, 0.12))
    shelf = soften(shelf, 0.67)
    edge = terrain / scale
    bloom = np.exp(-abs(edge) / 29) * glow(1260, 758, 1141, 556)
    shelf = mix(shelf, ice, 0.34 * bloom)
    shelf = mix(shelf, ice, (4.5 - abs(edge)) * 0.84)
    shelf = mix(shelf, frost, (2.0 - abs(edge + 3)).clip(0, 1) * sun.clip(0, 1))
    return shelf


def render(paint, seed, path):
    rng = np.random.default_rng(seed)
    pixels = paint(rng)
    grain = rng.standard_normal((H, W, 1), dtype=np.float32) * 1.28
    image = Image.fromarray((pixels + grain + 0.5).clip(0, 255).astype(np.uint8))
    image.save(path, "WEBP", quality=94, method=6)


def main():
    parser = argparse.ArgumentParser(description="Render the five Glacier wallpapers offline.")
    parser.add_argument("output", type=Path, help="directory for the WebP files")
    output = parser.parse_args().output
    output.mkdir(parents=True, exist_ok=True)
    for name, paint, seed in [
        ("soundings", soundings, 173),
        ("first-light", first_light, 501),
        ("pressure", pressure, 817),
        ("drift", drift, 640),
        ("frostline", frostline, 946),
    ]:
        render(paint, seed, output / f"{name}.webp")


if __name__ == "__main__":
    main()
