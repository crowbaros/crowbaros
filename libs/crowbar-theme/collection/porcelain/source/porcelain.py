# SPDX-License-Identifier: MIT
import argparse
import subprocess
from math import cos, pi, sin
from pathlib import Path

import cairo
import numpy as np


WIDTH, HEIGHT = 2560, 1440
X = np.arange(WIDTH, dtype=np.float32)[None, :] + 0.5
Y = np.arange(HEIGHT, dtype=np.float32)[:, None] + 0.5


def rgb(value):
    return np.array(tuple(bytes.fromhex(value)), dtype=np.float32)


def mix(a, b, amount):
    return a + (b - a) * np.asarray(amount, dtype=np.float32)[..., None]


def smooth(t):
    t = np.clip(t, 0, 1)
    return t * t * (3 - 2 * t)


def band(t, start, end, softness=1):
    return smooth((t - start) / softness + 0.5) * smooth((end - t) / softness + 0.5)


def glow(t):
    return np.exp(-t * t)


def wash(rng, width, height):
    field = rng.standard_normal((height + 1, width + 1), dtype=np.float32)
    x, y = X * (width / WIDTH), Y * (height / HEIGHT)
    i, j = x.astype(int), y.astype(int)
    rows = field[:, i[0]] + np.diff(field, axis=1)[:, i[0]] * smooth(x - i)
    return (rows[j[:, 0]] + np.diff(rows, axis=0)[j[:, 0]] * smooth(y - j)).astype(np.float32)


def drawing():
    return cairo.Context(cairo.ImageSurface(cairo.FORMAT_ARGB32, WIDTH, HEIGHT))


def overlay(image, pen):
    surface = pen.get_target()
    surface.flush()
    pixels = np.frombuffer(surface.get_data(), dtype=np.uint32).reshape(HEIGHT, WIDTH)
    image *= (1 - (pixels >> 24).astype(np.float32) / 255)[..., None]
    for channel, shift in enumerate((16, 8, 0)):
        image[..., channel] += (pixels >> shift) & 255


def ink(pen, color, opacity=1):
    red, green, blue = bytes.fromhex(color)
    pen.set_source_rgba(red / 255, green / 255, blue / 255, opacity)


def oval(pen, x, y, rx, ry, color, opacity=1):
    pen.save()
    pen.translate(x, y)
    pen.scale(rx, ry)
    pen.arc(0, 0, 1, 0, 2 * pi)
    ink(pen, color, opacity)
    pen.fill()
    pen.restore()


def branch(arc, t):
    a, b, c = map(np.asarray, arc)
    return (1 - t) ** 2 * a + 2 * t * (1 - t) * b + t**2 * c


def sprig(pen, rng, arc, weight, count):
    a, b, c = map(np.asarray, arc)
    previous = a
    pen.set_line_cap(cairo.LINE_CAP_ROUND)
    ink(pen, "574b37")
    for t in np.linspace(0.04, 1, 25):
        point = branch(arc, t)
        pen.move_to(*previous)
        pen.line_to(*point)
        pen.set_line_width(weight * (1 - 0.85 * t))
        pen.stroke()
        previous = point
    for n in range(count):
        t = 1 if n == 0 else (n + rng.uniform(-0.2, 0.2)) / count
        point = branch(arc, t)
        direction = (1 - t) * (b - a) + t * (c - b)
        angle = np.arctan2(direction[1], direction[0])
        if n:
            angle += (-1) ** n * rng.uniform(0.5, 1.65)
        length = rng.uniform(37, 98) * (1.15 - 0.28 * t)
        width = length * rng.uniform(0.09, 0.27)
        curve = rng.uniform(-0.27, 0.27) * length
        pen.save()
        pen.translate(*point)
        pen.rotate(angle)
        pen.scale(length, 1)
        pen.move_to(0, 0)
        pen.curve_to(0.29, width + curve, 0.63, width, 1, 0)
        pen.curve_to(0.72, -width, 0.24, curve - width, 0, 0)
        ink(pen, rng.choice(["213738", "344745", "515d4c", "75806a", "929478"]))
        pen.fill()
        pen.move_to(0, 0)
        pen.curve_to(0.25, curve, 0.61, 0, 1, 0)
        pen.curve_to(0.73, width, 0.25, width + curve, 0, 0)
        ink(pen, "efe3bb", rng.uniform(0.09, 0.3))
        pen.fill()
        pen.restore()


def vessel(image, x, y, profile, shadow, light, rim):
    h, r = np.array(profile).T
    slope = np.gradient(r, h)
    i = np.clip(np.searchsorted(h, y) - 1, 0, len(h) - 2)
    dy = h[i + 1] - h[i]
    t = np.clip((y - h[i]) / dy, 0, 1)
    radius = r[i] + (r[i + 1] - r[i]) * smooth(t)
    radius += t * (1 - t) * dy * ((1 - t) * slope[i] - t * slope[i + 1])
    radius = radius.astype(np.float32)
    u = np.clip(x / radius, -1, 1)
    z = np.sqrt(1 - u**2)
    slope = np.gradient(radius, axis=0)
    diffuse = (0.45 * z - 0.72 * u + 0.57 * slope) / np.sqrt(1 + slope**2)
    value = 0.08 + 0.84 * smooth((diffuse + 0.43) / 1.31)
    value += 0.22 * glow((u - 0.9) * 7) + 0.05 * glow((u + 1) * 14)
    value += 0.1 * glow((y - h[-1] + 40) / 43)
    value -= 0.21 * glow((y - h[-1]) / 21)
    line = y - rim * z
    value += 0.006 * np.sin(line * 0.57) + 0.005 * np.cos(line * 1.34)
    ceramic = mix(rgb(shadow), rgb(light), value)
    reflection = band(u, -0.61, -0.32, 0.065) * band(slope, 0.05, 1.03, 0.22)
    reflection *= 1 - band(u, -0.46, -0.42, 0.017)
    ceramic = mix(ceramic, rgb("fffef5"), reflection * 0.53)
    ceramic = mix(ceramic, rgb("3b352b"), 0.46 * glow((line - h[-1]) / 5))
    mask = smooth(radius - abs(x) + 0.5) * band(line, 0, h[-1])
    image[:] = mix(image, ceramic, mask)
    return line, mask


def window_light(rng):
    table = smooth((Y - 972) / 3)
    pane = X + 2.8 * np.maximum(Y - 972, 0)
    slant = Y - 0.5 * pane
    panes = band(pane, 190, 2250, 104) - band(pane, 712, 789, 91)
    panes *= 1 - band(pane, 1950, 2011, 106)
    sun = panes * (band(slant, -808, -301, 100) + band(slant, -219, 430, 100))
    sun *= 0.9 + 0.06 * wash(rng, 5, 3)
    wall = mix(rgb("b7b5ae"), rgb("e8ddcc"), glow((X - 1230) / 1210) * glow((Y - 505) / 1130))
    wall += (3 * wash(rng, 6, 4) + 1.2 * wash(rng, 92, 51))[..., None]
    wall -= 19 * glow((Y[..., None] - 976) / 54)
    stone = mix(rgb("d1c5ae"), rgb("b5aa9a"), smooth((Y - 975) / 580))
    stone = stone + (1.5 * wash(rng, 21, 157))[..., None]
    image = mix(wall, stone, table)
    return mix(image, rgb("fff4d8"), sun * (0.69 + 0.12 * table))


def vase_details(pen, rng):
    vine = ((1430, 909), (1585, 883), (1653, 763))
    ink(pen, "204970", 0.78)
    pen.move_to(*vine[0])
    pen.curve_to(1503, 895, 1582, 872, *vine[-1])
    pen.curve_to(1588, 869, 1504, 900, *vine[0])
    pen.fill()
    for n, (angle, length) in enumerate([
        (-1.4, 92), (0.42, 104), (-1.27, 67), (0.2, 89),
        (-1.46, 83), (-0.11, 61), (-1.17, 47), (-0.18, 44),
    ]):
        pen.save()
        pen.translate(*branch(vine, 0.2 + n * 0.102))
        pen.rotate(angle)
        pen.scale(length, length)
        pen.move_to(0, 0)
        pen.curve_to(0.37, -0.33, 0.74, -0.03, 1, 0)
        pen.curve_to(0.52, -0.01, 0.68, 0.22, 0, 0)
        ink(pen, "214669", 0.74)
        pen.fill()
        pen.restore()
    oval(pen, 1625, 590, 60, 11, "fffdf0")
    oval(pen, 1625, 590, 55, 8.5, "877e6c")
    oval(pen, 1619, 592, 48, 6, "403c30")
    left = ((1625, 595), (1552, 397), (1275, 313))
    tall = ((1630, 595), (1677, 370), (1544, 202))
    right = ((1637, 595), (1781, 376), (2006, 393))
    sprig(pen, rng, left, 7, 0)
    sprig(pen, rng, (branch(left, 0.58), (1346, 406), (1192, 491)), 3, 8)
    sprig(pen, rng, (branch(left, 0.77), (1362, 302), (1342, 213)), 3, 6)
    sprig(pen, rng, (left[-1], (1165, 285), (1055, 341)), 1.8, 9)
    sprig(pen, rng, tall, 5, 9)
    sprig(pen, rng, (branch(tall, 0.44), (1689, 361), (1731, 254)), 3, 6)
    sprig(pen, rng, right, 4.5, 11)
    sprig(pen, rng, (branch(right, 0.55), (1844, 397), (1863, 332)), 2.5, 4)


def first_light(rng):
    image = window_light(rng)
    scale, left, top = 0.89, 12, 119
    x, y = (X - left) / scale, (Y - top) / scale
    for cx, bottom, width, rim in [(1625, 1062, 111, 14), (1284, 1115, 63, 19)]:
        reach = np.maximum(x - cx, 0)
        cast = glow(((y - bottom - reach * 0.12) / (width * 0.41 + reach * 0.09)) ** 2)
        cast *= glow((reach / (5 * width)) ** 2) * smooth((x - cx + width) / width)
        contact = np.hypot((x - cx) / width, (y - bottom) / rim)
        shade = 0.34 * cast + 0.58 * glow(contact / 1.48) + 0.35 * glow((contact - 1) * 7)
        image = mix(image, rgb("4a3723"), np.minimum(0.96, shade))
    jar = [(0, 60), (8, 60), (36, 57), (72, 64), (101, 98), (150, 171),
           (210, 204), (267, 213), (336, 201), (399, 169), (452, 118), (462, 111), (472, 111)]
    line, mask = vessel(image, x - 1625, y - 590, jar, "8f928d", "fffff6", 14)
    bands = band(line, 11, 14) + band(line, 20, 21.5) + band(line, 452, 455)
    image = mix(image, rgb("244760"), bands * mask * 0.76)
    pen = drawing()
    pen.translate(left, top)
    pen.scale(scale, scale)
    vase_details(pen, rng)
    overlay(image, pen)
    bowl = [(0, 170), (12, 169), (64, 149), (99, 120), (123, 81),
            (130, 65), (136, 63), (143, 63)]
    line, mask = vessel(image, x - 1284, y - 972, bowl, "131f29", "597887", 19)
    image = mix(image, rgb("c8ac7b"), mask * band(line, 13, 15) * 0.85)
    pen = drawing()
    pen.translate(left, top)
    pen.scale(scale, scale)
    oval(pen, 1284, 972, 170, 28, "424f51")
    oval(pen, 1284, 972, 168, 26, "f8ead0")
    pen.save()
    pen.translate(1284, 972)
    pen.scale(164, 24)
    inner = cairo.LinearGradient(-0.8, -0.6, 0.9, 0.45)
    inner.add_color_stop_rgb(0, 0.53, 0.48, 0.38)
    inner.add_color_stop_rgb(1, 1, 0.97, 0.86)
    pen.arc(0, 0, 1, 0, 2 * pi)
    pen.set_source(inner)
    pen.fill()
    pen.restore()
    oval(pen, 1284, 979, 148, 16, "91612d")
    oval(pen, 1280, 980, 136, 14, "b5843a")
    oval(pen, 1215, 975, 35, 2, "ffe7a4", 0.65)
    overlay(image, pen)
    return image


def ridge(rng, heights, scale=1):
    edge = np.interp(X, np.linspace(0, WIDTH, len(heights)), heights)
    for n, roughness in ((31, 19), (71, 12), (139, 7), (317, 4), (831, 2), (2513, 1)):
        edge += np.interp(X, np.linspace(0, WIDTH, n), rng.normal(0, roughness * scale, n))
    return edge.astype(np.float32)


def pine(pen, rng, x, y, height):
    pen.save()
    pen.translate(x, y)
    pen.scale(height, height)
    pen.rotate(rng.uniform(-0.22, 0.09))
    ink(pen, "183645")
    pen.move_to(-0.025, 0)
    pen.line_to(0.005, -1)
    pen.line_to(0.03, 0)
    pen.fill()
    for t in np.linspace(0.18, 1, 23):
        spread = (1.1 - t) ** 0.65
        dx = spread * rng.uniform(-0.35, 0.32)
        pen.set_line_width(0.009)
        pen.move_to(0, -t + 0.03)
        pen.line_to(dx, -t)
        pen.stroke()
        for _ in range(min(27, 3 + int(height / 4))):
            cx = dx + rng.normal(0, 0.089 * spread)
            cy = -t + rng.normal(0, 0.025)
            oval(pen, cx, cy, 0.065 * spread, rng.uniform(0.009, 0.034),
                 rng.choice(["193845", "132f3e", "244956", "22424d"]), 0.78)
    pen.restore()


def sailboat(pen, rng):
    pen.translate(1436, 988)
    ink(pen, "2b3737")
    pen.move_to(-85, -10)
    pen.curve_to(-22, -1, 47, -2, 79, -13)
    pen.line_to(62, 0)
    pen.line_to(-67, 1)
    pen.fill()
    pen.rectangle(-10, -151, 2.2, 149)
    pen.fill()
    ink(pen, "664c3b", 0.82)
    pen.set_line_width(1)
    pen.move_to(-64, -8)
    pen.line_to(-9, -139)
    pen.stroke()
    pen.save()
    pen.move_to(-8, -144)
    pen.curve_to(13, -126, 49, -77, 54, -35)
    pen.line_to(-8, -17)
    pen.close_path()
    ink(pen, "fff4d7")
    pen.fill_preserve()
    pen.clip()
    for i in range(1, 6):
        pen.move_to(-8, -135 + 21 * i)
        pen.line_to(58, -151 + 21 * i)
        ink(pen, "bd9b74", 0.63)
        pen.set_line_width(1)
        pen.stroke()
    pen.restore()
    for i in range(143):
        drift = rng.normal(0, 2 + i / 12)
        if i > 21:
            width = 31 * np.sqrt(1 - (i / 143) ** 2)
            oval(pen, drift + width - 8, i, width, 0.8, "fff4d7", rng.uniform(0.05, 0.45))
        oval(pen, drift - 9, i, rng.uniform(1, 5), 0.7, "2b3737", 0.19)
        oval(pen, rng.normal(0, 32), 3 + rng.exponential(11), rng.uniform(2, 24), 0.9, "313e43", 0.24)


def still_water(rng):
    sun_x, sun_y = 1070, 390
    sun_distance = np.hypot(X - sun_x, Y - sun_y)
    sky = mix(rgb("a8bcc0"), rgb("ffedce"), smooth((Y + 296) / 981))
    image = mix(sky, rgb("ffdeb4"), 0.72 * glow(sun_distance / 464))
    image += (4 * wash(rng, 8, 21) + 2 * wash(rng, 18, 55))[..., None]
    image = mix(image, rgb("fffae0"), smooth(119 - sun_distance))
    lake = 865
    mist = 0.64 * wash(rng, 6, 34) + 0.31 * wash(rng, 13, 74)
    for color, heights, depth, density in [
        ("ac9f92", [537, 393, 446, 546, 559, 649, 489, 389, 458, 270, 312], 184, 0.39),
        ("667d8c", [443, 487, 626, 667, 664, 597, 497, 544, 401, 446, 302], 237, 0.48),
        ("4e7282", [438, 527, 520, 669, 685, 726, 791, 772, 612, 556, 465], 197, 0.63),
        ("345563", [678, 655, 713, 756, 836, 723, 692, 663, 579, 647, 617], 175, 0.73),
        ("264958", [570, 617, 701, 772, 840, 934, 930, 857, 750, 758, 694], 210, 0.9),
    ]:
        edge = ridge(rng, heights)
        distance = Y - edge
        shade = smooth((lake - Y) / 159) * glow((distance + 31 * mist) / depth)
        pigment = rgb(color) + (4 * wash(rng, 21, 17) + 4 * wash(rng, 137, 101))[..., None]
        image = mix(image, pigment, smooth(distance + 0.5) * density * (0.12 + 0.88 * shade))
        image = mix(image, rgb("fff3de"), 0.33 * glow((Y - lake + 18 * mist) / 127))
    edge = ridge(rng, [758, 829, 891, 933, 992, 989, 996, 941, 823, 761, 635], 0.53)
    pen = drawing()
    for _ in range(1750):
        x = rng.integers(WIDTH)
        y = edge[0, x]
        if y < lake - 9:
            pine(pen, rng, x, y + 5, rng.uniform(5, 26))
    for x, height in [(2071, 79), (2111, 122), (2156, 83), (2303, 65), (2407, 105)]:
        pine(pen, rng, x, edge[0, x] + 10, height)
    overlay(image, pen)
    island = rgb("1b3c49") + (4 * wash(rng, 77, 38) + 4 * mist)[..., None]
    image = mix(image, island, smooth(Y - edge + 0.5))
    wave = 0.37 * wash(rng, 12, 275) + 0.26 * wash(rng, 26, 848) + 0.37 * wash(rng, 43, 1340)
    distance = np.maximum(Y - lake, 0)
    reflected = lake - distance * (0.8 + 0.22 * wave)
    reflection = np.take_along_axis(image, reflected.astype(int)[:, :, None], axis=0)
    water = mix(rgb("e9decc"), rgb("82999d"), smooth(distance / 705))
    water = mix(water, reflection, 0.78 * glow(distance / 356))
    glitter = glow((X - sun_x) / (87 + 0.18 * distance))
    water = mix(water, rgb("ffedc6"), 0.64 * glitter)
    water += (wave * (5 + 14 * glitter))[..., None]
    water = mix(water, rgb("fffeed"), smooth(wave * 5 - 2.5) * glitter)
    image = mix(image, water, smooth((Y - lake) / 3))
    pen = drawing()
    for _ in range(530):
        x, y = rng.uniform(0, WIDTH), lake + rng.exponential(163)
        oval(pen, x, y, rng.uniform(4, 56), rng.uniform(0.35, 1.1), "fffce6", rng.uniform(0.15, 0.48))
    for x, y, size in [(1368, 395, 8), (1396, 382, 12), (1434, 394, 9)]:
        pen.save()
        pen.translate(x, y)
        pen.scale(size, size)
        pen.rotate(rng.uniform(-0.32, 0.32))
        pen.move_to(-1, -0.36)
        pen.curve_to(-0.41, -0.4, -0.22, -0.15, 0, 0)
        pen.curve_to(0.2, -0.25, 0.54, -0.54, 1, -0.47)
        pen.curve_to(0.5, -0.31, 0.26, -0.07, 0, 0.21)
        ink(pen, "536264", 0.78)
        pen.fill()
        pen.restore()
    sailboat(pen, rng)
    overlay(image, pen)
    return image


def slip(rng):
    x = (X - 1450) / 1180
    y = (Y - 815) / 871 + 0.405 * x
    radius = np.hypot(x, y)
    theta = np.arctan2(y, x)
    image = np.full((HEIGHT, WIDTH, 3), rgb("143449"), dtype=np.float32)
    glaze = 0.008 * wash(rng, 24, 12) + 0.011 * wash(rng, 120, 86)
    for i in range(11):
        size = 3.31 * 0.765**i
        angle = theta + 0.39 * i - 1.16
        edge = size * (1 + 0.13 * np.cos(3 * angle) + 0.105 * np.cos(2 * angle + 0.7))
        distance = (edge - radius) * 800
        inside = distance / (size * 344)
        shine = 0.43 + 0.42 * np.cos(theta + 1.94) + 0.11 * np.sin(3 * angle + 0.9)
        luster = 0.56 + 0.36 * shine + 0.14 * glow(inside * 3.6) - 0.56 * smooth(inside)
        pigment = smooth((i - 3.6) / 5.6)
        light = mix(rgb("fff3e3"), rgb("4c8593"), pigment)
        dark = mix(rgb("597478"), rgb("051225"), pigment)
        ceramic = mix(dark, light, luster + glaze)
        ceramic += (22 * glow((distance - 3) / 4) - 14 * glow((distance - 11) / 4))[..., None]
        if i == 7:
            gold = mix(rgb("865328"), rgb("ffefbc"), 0.57 + 0.38 * np.sin(5 * theta + 2.4))
            ceramic = mix(ceramic, gold, band(distance, 10, 14, 1.6))
        image *= 1 - (0.38 * np.exp(-np.abs(inside) * 5.3))[..., None]
        image = mix(image, ceramic, smooth(distance + 0.5))
    return mix(rgb("091e33"), image, smooth(radius / 0.164))


def steep(rng):
    cx, cy = 1344, 694
    x, y = X - cx, Y - cy
    radius = np.hypot(x, y)
    angle = np.arctan2(y, x)
    light = np.cos(angle - 0.62)
    linen = 0.16 + 0.84 * glow((x + 482) / 1790) * glow((y + 268) / 1254)
    linen += 0.02 * wash(rng, 9, 6) + 0.012 * wash(rng, 186, 159)
    image = mix(rgb("c2b29d"), rgb("f8efdc"), linen)
    shade = smooth((298 - np.hypot(x - 64, y - 46)) / 48)
    shade += 0.25 * glow((radius - 253) / 56)
    image = mix(image, rgb("48352b"), shade * 0.37)
    porcelain = rgb("fffdf5")
    value = 0.73 + 0.22 * light + 0.17 * glow((radius - 199) / 52)
    value -= 0.14 * glow((radius - 162) / 6)
    value += 0.2 * glow((radius - 264) / 6) - 0.24 * glow((radius - 272) / 3)
    saucer = mix(rgb("aaafa7"), porcelain, value)
    rings = band(radius, 247, 250) + band(radius, 257, 258.5)
    saucer = mix(saucer, rgb("153962"), rings * 0.84)
    image = mix(image, saucer, smooth(272 - radius))
    shadow = smooth((147 - np.hypot(x - 104, y - 82)) / 24)
    shadow = np.maximum(shadow, smooth((162 - radius) / 33))
    image = mix(image, rgb("4b3e33"), 0.42 * shadow + 0.21 * glow((radius - 132) / 20))
    dx = 0.956 * x + 0.294 * y
    dy = 0.956 * y - 0.294 * x
    handle = np.hypot(dx - 150, dy * 1.46)
    image = mix(image, rgb("473723"), 0.26 * glow((np.hypot(dx - 172, (dy - 30) * 1.46) - 56) / 23))
    ceramic = mix(rgb("a7a095"), porcelain, 0.1 + 0.94 * glow((handle - 59) / 11))
    image = mix(image, ceramic, band(handle, 49, 70))
    value = 0.41 + 0.46 * light + 0.19 * glow((radius - 136) / 3)
    china = mix(rgb("928a7e"), porcelain, value)
    china = mix(china, porcelain, 0.95 * glow((radius - 141) / 3.8))
    image = mix(image, china, smooth(146 - radius))
    infusion = smooth((0.74 * x + 0.58 * y + 80) / 207)
    tea = mix(rgb("54270f"), rgb("d9872b"), infusion)
    tea += (29 * glow((radius - 122) / 6) - 38 * glow((radius - 129) / 2))[..., None]
    tea = mix(tea, rgb("ffe4ae"), glow((radius - 126) / 1.4) * smooth(-light))
    reflection = band(dx, -100, -26, 9) * band(dy, -94, -17, 7)
    reflection *= 1 - band(dx, -72, -64, 5)
    tea = mix(tea, rgb("fffbea"), reflection * 0.28)
    image = mix(image, tea, smooth(130 - radius))
    pen = drawing()
    for _ in range(56):
        a = rng.normal(0.93, 0.18)
        r = 121 - rng.exponential(5)
        size = rng.uniform(0.66, 3.1)
        u, v = cx + r * cos(a), cy + r * sin(a)
        oval(pen, u, v, size, size, "6c3616", 0.64)
        oval(pen, u - size * 0.27, v - size * 0.27, size * 0.57, size * 0.56, "ffe1a3", 0.84)
    overlay(image, pen)
    return image


def inlay(rng):
    x, y = X - WIDTH / 2, Y - 615
    image = mix(rgb("0a111b"), rgb("253142"), glow((x + 257) / 1113) * glow((y + 194) / 1263))
    cone = glow(x / (212 + 0.66 * np.maximum(y, 0))) * smooth((y + 58) / 239)
    image = mix(image, rgb("e4b47b"), 0.49 * cone * glow((y - 199) / 501))
    image += (2.5 * wash(rng, 18, 13) + 1.4 * wash(rng, 101, 99))[..., None]
    wood = rgb("19181a") + (1.4 * wash(rng, 17, 483))[..., None]
    halo = np.hypot(x / 590, (y - 521) / 166)
    wood = mix(wood, rgb("edb977"), 0.69 * glow(halo**1.32))
    image = mix(image, wood, smooth((y - 394) / 5))
    image = mix(image, rgb("10141b"), band(x, -5, 5) * smooth(-y))
    collar = mix(rgb("47392c"), rgb("ccb18c"), glow((x + 19) / 11))
    collar = collar + (7 * np.sin(y * 1.8) * band(y, -308, -286))[..., None]
    image = mix(image, collar, band(x, -34, 34) * band(y, -322, -252))
    opening = np.hypot(x / 290, y / 46)
    image = mix(image, rgb("865935"), smooth((1 - opening) * 77))
    inside = mix(rgb("f5bb76"), rgb("fff7d3"), glow(opening * 1.06))
    inside -= (36 * glow((opening - 0.98) / 0.06))[..., None]
    image = mix(image, inside, smooth((0.97 - opening) * 79))
    image += rgb("ffc475") * (0.21 * glow(x / 231) * glow((y - 27) / 78))[..., None]
    dome = np.clip((y + 266) / 266, 0, 1)
    width = 290 * np.sqrt(1 - (1 - dome) ** 2)
    u = np.clip(x / np.maximum(width, 1), -1, 1)
    z = np.sqrt(1 - u**2)
    rib = np.cos(34 * np.arcsin(u))
    light = 0.14 + 0.72 * glow((u + 0.53) / 0.49) + 0.21 * (1 - z)
    light += (0.045 + light * 0.067) * rib
    light *= 1 - 0.58 * dome
    glaze = mix(rgb("081321"), rgb("6c879a"), light)
    rim = y + 46 * z
    glaze += (26 * glow((rim + 1) / 3) + 8 * glow(rim / 26))[..., None]
    glaze = mix(glaze, rgb("49d7e8"), band(rim, -18, -13))
    image = mix(image, glaze, smooth(width - abs(x)) * smooth(-rim + 0.5))
    return image


def render(name, paint, seed, output):
    rng = np.random.default_rng(seed)
    image = paint(rng)
    grain = rng.standard_normal((HEIGHT, WIDTH), dtype=np.float32)
    image += (1.85 * grain + 0.8 * wash(rng, 835, 470))[..., None]
    pixels = np.clip(np.rint(image), 0, 255).astype(np.uint8)
    command = [
        "magick", "-size", f"{WIDTH}x{HEIGHT}", "-depth", "8", "rgb:-",
        "-strip", "-quality", "92", "-define", "webp:method=6", "webp:-",
    ]
    encoded = subprocess.run(command, input=pixels.tobytes(), stdout=subprocess.PIPE, check=True)
    (output / f"{name}.webp").write_bytes(encoded.stdout)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    render("first-light", first_light, 33891, args.output)
    render("still-water", still_water, 44373, args.output)
    render("slip", slip, 95331, args.output)
    render("steep", steep, 75687, args.output)
    render("inlay", inlay, 25937, args.output)
