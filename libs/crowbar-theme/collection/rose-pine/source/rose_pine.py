# SPDX-License-Identifier: MIT

import json
import random
import sys
from cmath import rect
from math import pi, sin, tau
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

SOURCE = Path(__file__).resolve().parent
PALETTE = json.loads((SOURCE / "upstream.json").read_text())
WIDTH, HEIGHT, SCALE = 2560, 1440, 2
SUN = 1490 + 525j
SHORE = 965


def palette(name):
    return {role: tuple(bytes.fromhex(c[1:])) for role, c in PALETTE[name]["colors"].items()}


def mix(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def band(stops, height):
    rows, colors = zip(*stops)
    channels = [np.interp(np.arange(height * SCALE) / SCALE, rows, values) for values in zip(*colors)]
    return Image.fromarray(np.uint8(np.column_stack(channels))[:, None, :]).resize((WIDTH * SCALE, height * SCALE))


def xy(point):
    return round(SCALE * point.real), round(SCALE * point.imag)


def curve(a, b, c, count=24):
    for i in range(count + 1):
        t = i / count
        yield a * (1 - t) ** 2 + 2 * b * (1 - t) * t + c * t**2


class AlpinePrint:
    def __init__(self, day, seed):
        self.day, self.seed = day, seed
        self.rng = random.Random(seed)
        self.uniform = self.rng.uniform
        self.ink = palette("dawn" if day else "main")
        self.moon = palette("moon")
        self.dark = self.ink["text" if day else "base"]
        self.paper = self.ink["surface" if day else "text"]
        self.blue = self.ink["pine"]
        self.pink = self.ink["rose"]
        self.gold = self.ink["gold"]
        self.mist = mix(self.ink["iris"], self.pink, 0.45)
        self.sky()

    def shape(self, color, points):
        self.draw.polygon([xy(p) for p in points], fill=color)

    def circle(self, color, point, radius):
        offset = radius * (1 + 1j)
        self.draw.ellipse((xy(point - offset), xy(point + offset)), fill=color)

    def stroke(self, color, path, width):
        self.draw.line([xy(p) for p in path], fill=color, width=max(1, round(SCALE * width)), joint="curve")

    def sky(self):
        if self.day:
            stops = [(0, mix(self.ink["foam"], self.paper, 0.78)), (480, self.ink["base"]),
                     (780, mix(self.pink, self.paper, 0.60)), (975, self.gold)]
        else:
            stops = [(0, self.dark), (320, self.moon["overlay"]), (650, self.ink["highlightHigh"]),
                     (875, mix(self.mist, self.dark, 0.34)), (990, self.pink)]
        self.image = band(stops, HEIGHT)
        self.draw = ImageDraw.Draw(self.image)
        if not self.day:
            for _ in range(165):
                p = complex(self.uniform(0, WIDTH), self.uniform(75, 760))
                r = self.uniform(0.4, 1.8)
                self.circle(mix(self.ink["highlightHigh"], self.paper, self.uniform(0.1, 0.7)), p, r)
            for p in (401 + 406j, 871 + 236j, 1280 + 374j, 1919 + 261j, 2220 + 495j):
                self.shape(self.pink, [p + rect(r, i * pi / 4) for i, r in enumerate([5, 1, 8, 1] * 2)])
        disc = mix(self.pink, self.gold, 0.27) if self.day else mix(self.pink, self.paper, 0.55)
        self.circle(disc, SUN, 120)
        if not self.day:
            for _ in range(185):
                p = SUN + rect(self.uniform(18, 109), self.uniform(0, tau))
                self.circle(mix(disc, self.mist, self.uniform(0.05, 0.18)), p, self.uniform(1, 6))
        cloud = self.paper if self.day else mix(self.moon["overlay"], self.mist, 0.22)
        for x, y, length in [(278, 522, 560), (625, 578, 212), (1615, 592, 445), (1964, 520, 286),
                             (1788, 625, 154), (2300, 429, 351), (807, 417, 142)]:
            for _ in range(4):
                p = complex(x + self.uniform(-0.25, 0.25) * length, y + self.uniform(-10, 10))
                w = length * self.uniform(0.17, 0.53)
                h = self.uniform(0.8, 5)
                self.shape(cloud, [p - w, p - 0.2 * w - 1j * h, p + w, p + 0.4 * w + 1j * h])

        if self.day:
            for p, size in ((518 + 432j, 19), (571 + 413j, 12), (633 + 438j, 15), (465 + 478j, 10)):
                wing = size * (1 - 0.26j)
                self.shape(self.dark, [p - wing * (1 + 0.32j), p - wing * (0.46 + 0.35j), p,
                                       p + wing * (0.52 - 0.35j), p + wing, p + 0.18j * wing])

    def broken(self, a, b, rough):
        if abs(a - b) < 7:
            yield a
            return
        mid = (a + b) / 2 + (b - a) * 1j * self.uniform(-rough, rough)
        yield from self.broken(a, mid, rough)
        yield from self.broken(mid, b, rough)

    def crag(self, color, points, rough=0.06):
        path = [p for a, b in zip(points, points[1:]) for p in self.broken(a, b, rough)]
        self.shape(color, path + points[-1:])

    def peak(self, tip, size, lean, tones):
        shadow, rock, light, snow = tones

        def facet(color, *points):
            self.crag(color, [tip + (p + p.imag * lean) * size for p in points], 0.10)

        facet(shadow, -337 + 367j, -192 + 157j, -111 + 85j, 0, -34 + 143j, -86 + 194j,
              -114 + 278j, -298 + 360j)
        facet(light, -145 + 175j, 0, 34 + 18j, 133 + 203j, 95 + 184j, 63 + 138j,
              78 + 187j, -3 + 62j, -49 + 122j, -64 + 120j, -145 + 175j)
        facet(snow, -111 + 127j, -45 + 48j, 0, 84 + 85j, 110 + 167j, 49 + 76j, 18 + 61j,
              37 + 117j, -2 + 39j, -43 + 104j, -22 + 52j, -111 + 127j)
        facet(mix(rock, shadow, 0.52), -5 + 62j, 43 + 183j, -41 + 166j, -108 + 274j,
              -72 + 184j, -69 + 131j, -5 + 62j)
        for _ in range(90):
            flank = self.uniform(-100, 99)
            start = complex(flank, self.uniform(12, 67) + abs(flank) * 1.21)
            fall = complex(self.uniform(-1.45, -0.39) if flank < 16 else self.uniform(0.01, 0.45), 1)
            cut = self.uniform(21, 176) * fall
            tone = self.rng.choice([shadow, shadow, rock, light, snow] if flank < 16 else [rock, rock, snow, light])
            spur = self.uniform(2, 12) * (1 if flank < 16 else -1)
            facet(tone, start, start + cut * 0.56 + spur, start + cut, start + spur, start)
        facet(snow, -27 + 46j, -13 - 16j, 28 - 12j, 22 + 42j, -6 + 24j, -27 + 46j)

    def mountains(self):
        haze = mix(self.mist, self.paper, 0.65) if self.day else mix(self.moon["overlay"], self.mist, 0.38)
        self.crag(haze, [-20 + 689j, 250 + 711j, 410 + 588j, 619 + 722j, 874 + 605j, 1270 + 798j,
                         1468 + 703j, 1514 + 712j, 1738 + 593j, 1850 + 667j, 2001 + 513j,
                         2179 + 630j, 2255 + 591j, 2590 + 785j, 2590 + 1000j, -20 + 1000j], 0.09)
        shadow = mix(self.blue, self.ink["iris"], 0.6) if self.day else self.moon["highlightMed"]
        rock = mix(shadow, self.mist, 0.38)
        light = mix(self.pink, self.paper, 0.5) if self.day else mix(self.mist, self.paper, 0.19)
        snow = self.paper if self.day else self.pink
        peak = 1095 + 441j
        spire = 762 + 599j
        ridge = [135 + 945j, 477 + 770j, 569 + 717j, 619 + 723j, spire, 801 + 625j, 838 + 692j,
                 893 + 664j, 981 + 534j, 1025 + 516j, peak, 1132 + 508j, 1156 + 517j, 1227 + 635j,
                 1271 + 622j, 1341 + 707j, 1370 + 702j, 1447 + 781j, 1501 + 786j, 1697 + 952j]
        crest = [p for a, b in zip(ridge, ridge[1:]) for p in self.broken(a, b, 0.065)]
        mask = Image.new("L", self.image.size)
        ImageDraw.Draw(mask).polygon([xy(p) for p in crest] + [xy(1697 + 998j), xy(135 + 998j)], fill=255)
        sky = self.image.copy()
        self.shape(shadow, crest + [1697 + 998j, 135 + 998j])
        self.crag(rock, [580 + 733j, spire, 840 + 672j, 963 + 533j, peak, 1260 + 597j,
                        1360 + 674j, 1635 + 876j, 1096 + 929j, 841 + 821j, 580 + 733j])
        tones = shadow, rock, light, snow
        self.crag(mix(rock, shadow, 0.62),
                  [885 + 834j, 1033 + 665j, 1092 + 513j, 1151 + 680j, 1170 + 655j, 1200 + 788j,
                   1222 + 753j, 1271 + 656j, 1343 + 814j, 1391 + 768j, 1435 + 888j, 1034 + 951j], 0.055)
        self.crag(shadow, [987 + 739j, 1097 + 550j, 1056 + 701j, 1066 + 692j, 1000 + 804j,
                          930 + 827j, 987 + 739j])
        self.crag(shadow, [1102 + 885j, 1180 + 751j, 1249 + 669j, 1251 + 705j, 1226 + 737j,
                          1209 + 803j, 1124 + 878j, 1102 + 885j], 0.073)
        self.peak(spire, 0.65, -0.18, tones)
        self.peak(peak, 1.06, 0.025, tones)
        self.peak(1271 + 622j, 0.52, 0.11, tones)
        self.image.paste(sky, None, mask.point(lambda v: 255 - v))
        foothills = mix(shadow, self.blue, 0.22)
        self.crag(foothills, [-8 + 686j, 432 + 645j, 773 + 831j, 1010 + 766j, 1260 + 889j,
                              1417 + 855j, 1595 + 795j, 1836 + 637j, 2214 + 789j, 2569 + 730j,
                              2569 + 1100j, -8 + 1100j], 0.075)
        self.crag(mix(foothills, self.dark, 0.29), [-8 + 899j, 335 + 724j, 643 + 752j, 1123 + 932j,
                  1350 + 924j, 1936 + 783j, 2444 + 786j, 2569 + 724j, 2569 + 1100j, -8 + 1100j], 0.05)

    def water(self):
        horizon = mix(self.pink, self.paper, 0.65) if self.day else mix(self.pink, self.blue, 0.61)
        deep = self.ink["foam"] if self.day else self.ink["surface"]
        self.image.paste(band([(0, horizon), (172, mix(self.blue, deep, 0.5)), (475, deep)], HEIGHT - SHORE),
                         (0, SHORE * SCALE))
        for _ in range(1300):
            y = self.uniform(SHORE, HEIGHT - 1)
            x = self.uniform(0, WIDTH - 1)
            p = complex(x, y)
            w = self.uniform(4, 57) * (y - 420) / 710
            color = mix(self.image.getpixel(xy(p)), self.rng.choice([self.paper, self.dark]), self.uniform(0.04, 0.21))
            self.stroke(color, [p - w, p + w], self.uniform(0.6, 2.8))
        for _ in range(185):
            depth = self.uniform(0, 368)
            x = self.rng.gauss(SUN.real, 10 + depth * 0.2)
            p = complex(x, SHORE + depth)
            w = self.uniform(3, 64) * (1 - depth / 420)
            glint = mix(horizon, self.paper, self.uniform(0.18, 0.93))
            color = mix(glint, deep, depth / 482)
            self.shape(color, [p - w, p + 1j * self.uniform(1.2, 3.3), p + w, p - 1.4j])

    def fir(self, p, height, color):
        tip = p + complex(self.uniform(-0.06, 0.06), -1) * height
        width = self.uniform(0.13, 0.21) * height
        self.shape(color, [p - height * 0.016, tip, p + height * 0.016])
        if height >= 145:
            for side in (-1, 1):
                for i in range(1, 58):
                    t = (i + self.uniform(-0.42, 0.42)) / 60
                    root = tip + (p - tip) * t
                    reach = side * width * (t**0.78) * self.uniform(0.54, 1.23)
                    end = root + reach + 1j * abs(reach) * self.uniform(0.21, 0.69)
                    elbow = root + reach * 0.38 + 1j * abs(reach) * 0.54
                    bulk = min(0.024 * height, abs(reach) * 0.38)
                    self.shape(color, [root - 1j * bulk, *curve(root, elbow, end, 8), root + 1j * bulk])
                    for k, twig in enumerate(curve(root, elbow, end, 12)):
                        r = (1.15 - k / 16) * abs(reach)
                        needle = r * complex(side * self.uniform(0.09, 0.26), self.uniform(-0.22, 0.4))
                        self.shape(color, [twig - 0.14j * r, twig + needle, twig + 0.12j * r])
            return
        for sign in (-1, 1):
            points = [tip]
            for y in np.linspace(0.05, self.uniform(0.78, 0.99), 10 + int(height * 0.036)):
                a = tip + (p - tip) * y
                side = sign * width * (y**0.69) * self.uniform(0.73, 1.15)
                b = a + side + abs(side) * self.uniform(0.02, 0.45) * 1j
                points.extend([a + side * 0.1 - 0.056j * height, b - side * 0.48 + 0.01j * height, b])
            self.shape(color, points + [p - height * 0.07j])

    def headland(self, profile, y, color, trees):
        xs, ys = zip(*profile)
        line = [complex(x, np.interp(x, xs, ys) + self.uniform(-2.8, 2.8)) for x in range(xs[0], xs[-1], 4)]
        self.shape(color, [complex(xs[0], y), *line, complex(xs[-1], y)])
        stride = max(1, int(trees / 48))
        for p in line[::stride]:
            depth = min(1, (y - p.imag) / trees)
            if depth > 0.06:
                self.fir(p + 1j * 3, self.uniform(0.24, 1.1) * trees * depth, color)
        for _ in range(465):
            x = self.uniform(xs[0], xs[-1])
            depth = (y - np.interp(x, xs, ys)) * 0.31
            if depth > 0:
                p = complex(x, y + self.uniform(0, depth))
                w = self.uniform(2, 55)
                ink = mix(color, self.ink["foam"], self.uniform(0.03, 0.23))
                self.shape(ink, [p - w, p + 2j, p + w, p - 1j])

    def forest(self):
        if self.day:
            far = mix(self.blue, self.ink["foam"], 0.32)
            near = mix(self.blue, self.dark, 0.30)
        else:
            far = mix(self.dark, self.blue, 0.61)
            near = mix(self.dark, self.blue, 0.23)
        self.headland([(-20, 759), (184, 791), (331, 820), (445, 857), (790, 891),
                       (906, 932), (1015, 941), (1150, 984)], 984, far, 48)
        self.headland([(1438, 993), (1601, 945), (1765, 923), (1820, 892),
                       (2052, 823), (2383, 785), (2580, 701)], 993, far, 42)
        self.headland([(-20, 781), (130, 819), (217, 860), (379, 918), (493, 920),
                       (603, 987), (835, 1047)], 1047, near, 89)
        self.headland([(1280, 1085), (1357, 1070), (1410, 1068), (1488, 1085)], 1085, near, 24)
        for x, h in [(1335, 39), (1369, 64), (1385, 98), (1406, 68), (1439, 46)]:
            self.fir(complex(x, 1077), h, near)
        self.headland([(1627, 1097), (1756, 1070), (1853, 1033), (2006, 1009),
                       (2184, 972), (2510, 812), (2580, 835)], 1097, near, 86)
        ground = mix(self.dark, self.blue, 0.55 if self.day else 0.11)
        for x, h in [(-16, 620), (164, 755), (288, 547), (369, 335), (435, 284), (548, 189)]:
            self.fir(complex(x, 1190 + x / 4), h, ground)
        self.headland([(-10, 1000), (294, 1137), (481, 1213), (763, 1376), (1046, 1451)], 1451, ground, 116)
        self.headland([(1632, 1452), (1801, 1370), (2215, 1262), (2568, 1120)], 1452, ground, 64)

    def leaf(self, base, angle, length):
        axis = rect(length, angle)
        bend = self.uniform(-0.15, 0.15)
        width = self.uniform(0.16, 0.26)
        top = mix(self.blue, self.ink["foam"], self.uniform(0.07, 0.6))
        bottom = mix(self.dark, self.blue, self.uniform(0.3, 0.84))
        vein = mix(top, self.paper, 0.50)
        outline = mix(self.dark, self.blue, 0.22)

        def pos(t, offset=0):
            return base + axis * complex(t, offset + bend * sin(pi * t))

        def breadth(t):
            return width * sin(pi * t) ** 0.78 * (1.26 - 0.57 * t)

        for side, color in [(-1, bottom), (1, top)]:
            edge = []
            for i in range(25):
                t = i / 24
                edge.append(pos(t, side * breadth(t)))
                if 1 <= i < 23:
                    edge.append(pos(t + 0.034, side * (breadth(t) + 0.024)))
            self.shape(color, edge + [pos(i / 24) for i in range(24, -1, -1)])
            self.stroke(outline, edge, 1.6)
            for i in range(1, 8):
                t = i * 0.102
                end = pos(t + 0.175, side * breadth(t + 0.175) * 0.86)
                self.shape(mix(color, vein, 0.66), [pos(t - 0.03), end, pos(t)])
        self.stroke(vein, [pos(i / 30) for i in range(30)], 1.2)

    def branch(self, base, elbow, tip, width, leaves):
        path = list(curve(base, elbow, tip, 100))
        for i, (p, q) in enumerate(zip(path, path[1:])):
            w = width * (1 - 0.72 * i / 100)
            self.stroke(self.dark, [p, q], w + 3)
            self.stroke(mix(self.gold, self.dark, 0.43), [p, q], w)
        self.stroke(mix(self.pink, self.gold, 0.28), path, 1.3)
        for i, angle, length in leaves:
            self.leaf(path[i], angle * pi / 180, length)
        return path

    def blossom(self, center, radius, angle, tilt, shade):
        petal = mix(self.pink, self.paper, shade)
        ink = mix(self.ink["love"], self.dark, 0.34)
        turn = rect(radius, angle)

        def project(z):
            return center + turn * complex(z.real, z.imag * tilt)

        for i in (0, 2, 4, 1, 3):
            axis = rect(self.uniform(0.92, 1.08), i * tau / 5 + self.uniform(-0.09, 0.09))
            light = mix(petal, self.paper, self.uniform(0, 0.26))
            fold = mix(light, self.ink["love"], 0.74)
            edge = [0, 0.56 - 0.48j, 0.95 - 0.35j, 1.04 - 0.12j, 0.83, 1.03 + 0.15j,
                    0.93 + 0.39j, 0.51 + 0.46j, 0]
            outline = []
            for n in range(1, len(edge) - 1):
                a, b, c = edge[n - 1 : n + 2]
                outline.extend(project(z * axis * self.uniform(0.988, 1.012))
                               for z in curve((a + b) / 2, b, (b + c) / 2, 9))
            self.shape(light, [center, *outline])
            self.stroke(ink, [center, *outline, center], 1.3)
            self.stroke(mix(light, self.paper, 0.74), outline[12:48], radius * 0.028)
            for k in range(21):
                slope = k / 20 - 0.5
                reach = self.uniform(0.21, 0.88) * (1 - abs(slope) * 0.42)
                root = axis * complex(0.08, slope * 0.1)
                tip = axis * reach * complex(1, slope)
                self.shape(mix(fold, light, self.uniform(0.04, 0.78)),
                           [project(root), project(tip), project(root + 0.16 * axis * (1 + slope * 1.4j))])
            self.shape(fold, [center, project(axis * (0.34 - 0.23j)), project(axis * 0.21),
                              project(axis * (0.36 + 0.2j))])
        core = [project(rect(self.uniform(0.11, 0.15), a * tau / 30)) for a in range(30)]
        self.shape(ink, core)
        pollen = mix(self.gold, self.paper, 0.20)
        for i in range(36):
            a = tau * i / 36
            tip = project(rect(self.uniform(0.15, 0.30), a))
            self.stroke(self.gold, [project(rect(0.067, a + 0.22)), tip], 1.5)
            self.circle(ink, tip, radius * 0.031)
            self.circle(pollen, tip, radius * 0.022)
        self.circle(self.gold, center, radius * 0.069)
        for i in range(8):
            self.circle(ink, project(rect(0.046, tau * i / 8)), radius * 0.011)

    def bud(self, p, angle, size):
        v = rect(size, angle * pi / 180)
        red = self.ink["love"]
        tip = p + v
        self.shape(red, [*curve(p, p + v * (0.59 - 0.56j), tip), *curve(tip, p + v * (0.41 + 0.56j), p)])
        self.shape(self.pink, [*curve(p + 0.18 * v, p + v * (0.69 - 0.38j), tip), p + v * (0.64 + 0.05j)])
        for side in (-1, 1):
            self.shape(self.blue, [p - 0.1 * v, p + v * (0.26 + side * 0.31j),
                                   p + v * (0.76 + side * 0.32j), p + v * (0.25 + side * 0.19j)])
        self.shape(self.ink["foam"], [p, p + v * (0.2 - 0.12j), p + v * 0.55, p + v * (0.22 + 0.08j)])

    def roses(self):
        stem = self.branch(2580 + 1510j, 2077 + 1225j, 2089 + 815j, 19,
                           [(6, 194, 247), (17, 259, 195), (37, 173, 183), (48, 316, 198),
                            (66, 208, 175), (77, 295, 196), (94, 232, 212)])
        left = self.branch(stem[63], 1950 + 961j, 1802 + 1017j, 10,
                           [(16, 165, 136), (29, 230, 122), (52, 135, 137), (64, 249, 168), (73, 162, 134)])
        self.branch(left[67], 1768 + 944j, 1664 + 949j, 6, [(55, 223, 94)])
        self.bud(1664 + 949j, 195, 77)
        top = self.branch(stem[79], 2183 + 716j, 2288 + 622j, 10,
                          [(20, 341, 208), (53, 325, 174), (89, 267, 167), (95, 337, 170)])
        self.branch(top[66], 2212 + 524j, 2110 + 468j, 7, [(42, 221, 134), (61, 279, 146)])
        self.bud(2110 + 468j, 218, 78)
        self.branch(stem[35], 2398 + 1134j, 2473 + 854j, 12,
                    [(12, 2, 193), (32, 222, 169), (37, 347, 174), (73, 203, 163), (85, 292, 143)])
        self.bud(2473 + 854j, 284, 88)
        self.branch(stem[29], 2091 + 1296j, 1967 + 1180j, 9,
                    [(23, 155, 172), (52, 166, 187), (73, 264, 131), (79, 156, 125)])
        self.bud(1967 + 1180j, 230, 69)
        self.blossom(1802 + 1017j, 87, -1.09, 0.76, 0.19)
        self.blossom(2288 + 622j, 91, -0.51, 0.68, 0.25)
        self.blossom(2397 + 1040j, 115, 0.85, 0.81, 0.08)
        self.blossom(2089 + 815j, 135, 0.37, 0.93, 0.33)

    def finish(self, output):
        self.mountains()
        self.water()
        self.forest()
        self.roses()
        image = self.image.resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS)
        pixels = np.array(image, dtype=np.float32)
        noise = np.random.default_rng(self.seed)
        for size, intensity in [(1, 2.1), (4, 1.7), (25, 1.1)]:
            grain = noise.standard_normal((HEIGHT // size, WIDTH // size), dtype=np.float32)
            field = Image.fromarray(grain).resize((WIDTH, HEIGHT), Image.Resampling.BILINEAR)
            pixels += intensity * np.asarray(field)[:, :, None]
        Image.fromarray(np.uint8(np.clip(pixels, 0, 255))).save(output, quality=84, method=6)


if __name__ == "__main__":
    destination = Path(sys.argv[1]) if len(sys.argv) > 1 else SOURCE.parent / "wallpapers"
    destination.mkdir(parents=True, exist_ok=True)
    AlpinePrint(False, 91601).finish(destination / "alpine-nocturne.webp")
    AlpinePrint(True, 91602).finish(destination / "first-bloom.webp")
