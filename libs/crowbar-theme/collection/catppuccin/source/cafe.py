# SPDX-License-Identifier: MIT
import json
from argparse import ArgumentParser
from math import atan2, cos, pi, sin
from pathlib import Path
from random import Random

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

WIDTH, HEIGHT = 2560, 1440
PALETTE = json.loads(Path(__file__).with_name("palette.json").read_text(encoding="utf-8"))


def points(start, *segments):
    x, y = start
    yield (x, y)
    for segment in segments:
        if len(segment) == 6:
            a, b, c, d, e, f = segment
            for i in range(1, 40):
                t = i / 40
                s = 1 - t
                yield (
                    s**3 * x + 3 * t * s * (s * a + t * c) + t**3 * e,
                    s**3 * y + 3 * t * s * (s * b + t * d) + t**3 * f,
                )
            x, y = e, f
        else:
            x, y = segment
        yield (x, y)


def arc(x, y, w, h, start=0, end=2):
    return [(x + w * cos(t), y + h * sin(t)) for t in np.linspace(start * pi, end * pi, 121)]


class Study:
    def __init__(self, flavor, seed):
        self.night = flavor == "mocha"
        self.palette = PALETTE[flavor]["colors"]
        self.rng = Random(seed)
        self.seed = seed
        self.image = Image.new("RGB", (2 * WIDTH, 2 * HEIGHT))
        self.pen = ImageDraw.Draw(self.image, "RGBA")

    def ink(self, color, opacity=1):
        if isinstance(color, tuple):
            color = color[0 if self.night else 1]
        code = self.palette.get(color, color).lstrip("#")
        return (*bytes.fromhex(code), round(opacity * 255))

    def shape(self, path, color, opacity=1, width=0):
        p = [(round(2 * x), round(2 * y)) for x, y in points(*path)]
        if width:
            self.pen.line(p, self.ink(color, opacity), round(2 * width), joint="curve")
        else:
            self.pen.polygon(p, self.ink(color, opacity))

    def oval(self, x, y, w, h, color, opacity=1):
        self.pen.ellipse((2 * (x - w), 2 * (y - h), 2 * (x + w), 2 * (y + h)), self.ink(color, opacity))

    def wash(self, path, stops, horizontal=False):
        p = [(round(2 * x), round(2 * y)) for x, y in points(*path)]
        xs, ys = zip(*p)
        x, y = min(xs), min(ys)
        w, h = max(xs) - x + 1, max(ys) - y + 1
        mask = Image.new("L", (w, h))
        ImageDraw.Draw(mask).polygon([(a - x, b - y) for a, b in p], 255)
        offsets, colors = zip(*stops)
        pos = (np.arange(w) + x if horizontal else np.arange(h) + y) / 2
        ramp = np.stack(
            [np.interp(pos, offsets, channel) for channel in zip(*(self.ink(c)[:3] for c in colors))], axis=1
        )
        strip = ramp.reshape((1, w, 3) if horizontal else (h, 1, 3))
        self.image.paste(Image.fromarray(strip.round().astype("uint8")).resize((w, h)), (x, y), mask)

    def glow(self, x, y, w, h, color, opacity):
        left, right = max(0, x - 2 * w), min(WIDTH, x + 2 * w)
        top, bottom = max(0, y - 2 * h), min(HEIGHT, y + 2 * h)
        u = (np.arange(2 * left, 2 * right, dtype=np.float32) / 2 - x) / w
        v = (np.arange(2 * top, 2 * bottom, dtype=np.float32) / 2 - y) / h
        alpha = np.exp(-(v**2))[:, None] * np.exp(-(u**2))[None, :]
        floor = np.float32(np.exp(-4))
        alpha = np.maximum(alpha - floor, 0) / (1 - floor)
        mask = Image.fromarray((255 * opacity * alpha).round().astype("uint8"))
        self.image.paste(self.ink(color)[:3], (2 * left, 2 * top), mask)

    def sky(self):
        self.wash(
            [(0, 0), (WIDTH, 0), (WIDTH, 1020), (0, 1020)],
            [
                (0, ("242644", "8fbde6")),
                (360, ("454473", "bed8f1")),
                (635, ("9078a9", "f9d7d1")),
                (850, ("peach", "fff3d6")),
            ],
        )
        self.glow(1050, 564, 750, 380, ("f5a4be", "fff5cd"), 0.35)
        if self.night:
            for _ in range(195):
                x, y = self.rng.uniform(410, 2110), self.rng.uniform(80, 630)
                size = 0.55 + self.rng.random() ** 5 * 2.4
                self.oval(x, y, size, size, "rosewater", self.rng.uniform(0.2, 0.94))
            for x, y, size in [(810, 324, 11), (1315, 398, 8), (1630, 273, 13), (1548, 523, 7)]:
                self.glow(x, y, 20, 20, "pink", 0.25)
                self.shape(
                    [(x + cos(t) ** 3 * size, y + sin(t) ** 3 * size * 1.4) for t in np.linspace(0, 2 * pi, 49)],
                    "yellow",
                )
            self.glow(1080, 388, 165, 165, "yellow", 0.16)
            self.shape(
                [
                    (1114, 314),
                    (1033, 347, 1068, 464, 1153, 439),
                    (1097, 516, 978, 445, 1017, 358),
                    (1035, 321, 1079, 302, 1114, 314),
                ],
                "yellow",
            )
        else:
            self.glow(1080, 424, 320, 288, "fff0ba", 0.88)
            self.oval(1080, 424, 94, 94, "ffffed")
            for x, y, w in [(1320, 416, 17), (1372, 385, 23), (1444, 396, 13), (1420, 440, 10)]:
                self.shape(
                    [
                        (x - w, y - 5),
                        (x - 9, y - 7, x - 5, y - 5, x, y),
                        (x + 6, y - 8, x + 9, y - 10, x + w, y - 11),
                        (x + 7, y - 7, x + 3, y - 2, x, y + 4),
                        (x - 5, y, x - 8, y - 3, x - w, y - 5),
                    ],
                    "text",
                    0.8,
                )
        for x, y, w, h in [
            (406, 427, 550, 44),
            (1300, 515, 896, 90),
            (560, 560, 660, 55),
            (1025, 640, 531, 31),
            (1470, 355, 620, 39),
        ]:
            self.shape(
                [
                    (x, y),
                    (x + w * 0.3, y - 5, x + w * 0.38, y - h * 0.15, x + w * 0.46, y - h * 0.55),
                    (x + w * 0.51, y - h * 0.74, x + w * 0.55, y - h * 0.39, x + w * 0.6, y - h * 0.7),
                    (x + w * 0.72, y - 1.25 * h, x + w * 0.75, y - h * 0.1, x + w, y - 4),
                    (x + w * 0.75, y + 1, x + w * 0.27, y + 3, x, y),
                ],
                ("pink", "fffaf3"),
                0.21 if self.night else 0.65,
            )
            self.shape(
                [(x + w * 0.25, y + 15), (x + w * 0.7, y + 10), (x + w * 0.39, y + 17)], ("rosewater", "fffaf3"), 0.43
            )

    def town(self):
        for layer, ink in enumerate([("85769f", "d9b9ce"), ("615882", "bea9c3"), ("48446d", "a39bbb")]):
            p = []
            for x in range(0, WIDTH + 1, 4):
                y = (
                    790
                    + layer * 75
                    - abs(1250 - x) * 0.25
                    + sin(x * 0.009 + layer * 2) * 27
                    + 13 * sin(x * 0.023 + layer)
                )
                p.append((x, y))
            self.shape([*p, (WIDTH, 1020), (0, 1020)], ink, 0.72)
        self.glow(1150, 780, 490, 135, ("peach", "fff6df"), 0.66)
        tower = ("625782", "ba95a4")
        copper = ("52496e", "9e849d")
        self.shape([(958, 938), (958, 705), (1023, 705), (1023, 938)], tower)
        self.shape([(1002, 705), (1022, 705), (1022, 880), (1002, 880)], copper)
        self.shape([(948, 721), (957, 705), (1024, 705), (1033, 721)], copper)
        self.oval(990, 673, 33, 35, copper)
        self.shape([(952, 674), (1029, 674)], copper, width=7)
        self.shape([(991, 609), (991, 648)], copper, width=5)
        for x in (969, 990, 1011):
            self.shape([(x, 701), (x, 688)], ("peach", "765f89"), width=11)
            self.oval(x, 688, 5.5, 6, ("peach", "765f89"))
        for row in range(2):
            x = 310
            while x < 2240:
                w = self.rng.randint(52, 113) * (1 + row * 0.46)
                y = 866 - 0.17 * abs(x - 1140) + self.rng.randint(-40, 42) + row * 67
                h = self.rng.uniform(0.14, 0.34) * w
                facade = self.rng.choice([("514669", "d6a99f"), ("38375d", "bbb1ce"), ("635178", "efc6af")])
                roof = ("333253", "837d9c")
                self.shape([(x, y), (x + w, y), (x + w, 985), (x, 985)], facade)
                self.shape([(x - 5, y), (x + w * 0.17, y - h), (x + w * 0.85, y - h), (x + w + 5, y)], roof)
                if self.rng.random() < 0.6:
                    self.shape(
                        [
                            (x + w * 0.72, y - 6),
                            (x + w * 0.72, y - h - 13),
                            (x + w * 0.81, y - h - 13),
                            (x + w * 0.81, y - 6),
                        ],
                        roof,
                    )
                for a in range(round(x + 12), round(x + w - 10), 25 + row * 6):
                    for b in range(round(y + 14), 975, 30 + row * 8):
                        glow = self.night and self.rng.random() < 0.38
                        self.shape(
                            [(a, b), (a + 8, b), (a + 8, b + 14), (a, b + 14)],
                            "peach" if glow else roof,
                            self.rng.uniform(0.32, 0.82),
                        )
                x += w
        self.glow(1125, 864, 500, 185, ("flamingo", "ffdfc4"), 0.49)
        if self.night:
            for x, y, size in [(486, 857, 7), (536, 876, 5), (852, 852, 4), (959, 903, 6), (1767, 867, 6)]:
                self.glow(x, y, 34, 40, "peach", 0.36)
                self.oval(x, y, size, size, "yellow", 0.92)
        self.image = self.image.filter(ImageFilter.GaussianBlur(3))
        self.pen = ImageDraw.Draw(self.image, "RGBA")

    def window(self):
        for x in (727, 1833):
            self.shape([(x, 180), (x, 962)], ("211c33", "8b7184"), width=26)
            self.shape([(x + 9, 180), (x + 9, 962)], ("986d82", "ffdab9"), width=4)
        for radius, color in [
            (910, ("181725", "7c6680")),
            (925, ("937080", "f2b783")),
            (930, ("403249", "aa7c77")),
            (962, ("261e35", "bd958c")),
            (978, ("171726", "826781")),
            (993, ("242038", "e2baad")),
        ]:
            self.shape([(0, 0), (0, 970), *arc(1280, 961, radius, radius, 1, 2), (WIDTH, 970), (WIDTH, 0)], color)
        self.glow(20, 470, 600, 590, ("crust", "fff5cb"), 0.55)
        self.glow(2460, 587, 514, 1021, ("crust", "a27594"), 0.47)
        self.shape([(0, 972), (WIDTH, 972)], ("141322", "976e76"), width=40)
        self.shape([(0, 951), (WIDTH, 951)], ("a16b7a", "f8d4b4"), width=5)
        self.glow(1050, 815, 580, 260, ("f79596", "ffe5b9"), 0.14)

    def lamp(self):
        dark = ("1e192a", "715069")
        self.shape([(265, 0), (265, 370)], dark, width=9)
        self.shape([(268, 0), (268, 370)], ("9e715b", "b17063"), width=2)
        self.glow(265, 493, 227, 245, ("peach", "ffdb97"), 0.47)
        self.oval(265, 364, 12, 18, dark)
        self.wash(
            [(221, 404), (230, 365), (300, 365), (309, 404)],
            [(221, "794553"), (243, "f0ae6e"), (263, "ae6760"), (308, "452c46")],
            True,
        )
        self.oval(265, 365, 35, 4, "ca8365")
        self.wash(
            arc(265, 502, 113, 121),
            [(382, ("ffb230", "ffd6b4")), (480, ("ffe1ab", "fff5e3")), (601, "fff8d5"), (623, "f4ba96")],
        )
        for shift in range(-81, 90, 27):
            self.shape(
                [
                    (265 + shift * 0.32, 388),
                    (265 + shift * 1.39, 433, 265 + shift * 1.42, 573, 265 + shift * 0.32, 617),
                ],
                "ffb36f",
                0.35,
                3,
            )
        self.oval(265, 388, 43, 7, "ca8365")
        self.oval(265, 618, 26, 5, "cc905d")
        self.glow(265, 512, 158, 169, "ffecbb", 0.5)
        self.glow(574, 538, 105, 141, ("peach", "fff3c8"), 0.14)

    def branch(self, x, y, a, b, bend, count):
        dx, dy = a - x, b - y

        def stem(t, side=0):
            px = x + t * dx + 2 * t * (1 - t) * bend
            py = y + t * dy
            angle = atan2(dy, dx + 2 * bend * (1 - 2 * t))
            half = side * (5 - 3.6 * t)
            return (px - half * sin(angle), py + half * cos(angle))

        steps = np.linspace(0, 1, 61)
        self.shape([*(stem(t, 1) for t in steps), *(stem(t, -1) for t in steps[::-1])], ("39374f", "394b5d"))
        for i in range(count):
            t = 0.21 + 0.79 * i / (count - 1)
            px, py = stem(t)
            angle = atan2(dy, dx + 2 * bend * (1 - 2 * t))
            if i < count - 1:
                angle += (-1) ** i * self.rng.uniform(0.74, 1.28)
            self.leaf(px, py, angle, t)

    def leaf(self, px, py, angle, t):
        size = self.rng.uniform(95, 171) * (1.34 - 0.62 * t)
        broad = self.rng.uniform(0.14, 0.26) * size
        twist = self.rng.uniform(-1.55, 1.55) * broad

        def point(u, v):
            return (px + size * u * cos(angle) - v * sin(angle), py + size * u * sin(angle) + v * cos(angle))

        tone = self.rng.choice([("242538", "3d626e"), ("181e30", "284d61"), ("252c46", "63837f")])
        tip = (*point(0.34, broad + twist), *point(0.7, broad), *point(1, 0))
        edge = (*point(0.7, -broad), *point(0.34, -broad + twist), px, py)
        vein = (*point(0.7, 0), *point(0.34, twist), px, py)
        self.shape([(px, py), tip, edge], tone)
        self.shape([(px, py), tip, vein], ("teal", "b1d5a6"), 0.14)
        self.shape([(px, py), (*point(0.34, twist), *point(0.7, 0), *point(1, 0))], "ffde98", 0.3, 1.5)

    def plant(self):
        for x, y, a, b, bend, count in [
            (2210, 895, 2240, 354, -127, 9),
            (2230, 888, 1895, 442, 74, 10),
            (2250, 891, 2385, 191, 179, 12),
            (2178, 882, 1594, 634, -103, 10),
            (2280, 881, 2548, 616, 86, 6),
        ]:
            self.branch(x, y, a, b, bend, count)
        self.glow(2251, 1053, 151, 14, ("crust", "573456"), 0.95)
        self.wash(
            [(2091, 857), (2395, 857), (2375, 1040), (2356, 1065, 2136, 1065, 2110, 1040)],
            [(2091, ("69405b", "eba881")), (2166, ("3d2a47", "cc856d")), (2395, ("22192b", "935e66"))],
            True,
        )
        self.shape([(2079, 852), (2407, 852), (2404, 893), (2082, 893)], ("493049", "d89773"))
        self.shape([(2079, 852), (2407, 852)], ("f1a775", "ffe2b0"), width=4)
        self.shape([(2098, 897), (2388, 897)], ("221930", "834959"), 0.37, 8)
        self.glow(2116, 924, 77, 141, ("peach", "fffdd4"), 0.19)

    def table(self):
        self.wash(
            [(0, 987), (WIDTH, 987), (WIDTH, HEIGHT), (0, HEIGHT)],
            [
                (987, ("3d2d45", "dfa391")),
                (1040, ("483246", "f4bea5")),
                (1310, ("242033", "d09487")),
                (1440, ("mantle", "b97e7c")),
            ],
        )
        self.glow(647, 1022, 472, 155, ("peach", "fff1bf"), 0.32)
        self.glow(1262, 1018, 270, 214, ("pink", "fff9d3"), 0.25)
        self.glow(2230, 1054, 320, 50, ("crust", "text"), 0.7)
        for _ in range(530):
            x, y = self.rng.randrange(WIDTH), self.rng.randrange(991, HEIGHT)
            length = self.rng.uniform(30, 380)
            self.shape(
                [(x, y), (x + length, y + self.rng.uniform(-3, 3))],
                self.rng.choice([("rosewater", "base"), ("crust", "text")]),
                self.rng.uniform(0.015, 0.07),
                self.rng.uniform(0.5, 2.5),
            )
        self.shape([(709, 987), (744, 987), (313, 1440), (227, 1440)], ("crust", "text"), 0.13)
        self.shape([(1817, 987), (1852, 987), (2476, 1440), (2390, 1440)], ("crust", "text"), 0.13)
        self.glow(1458, 1129, 431, 76, ("crust", "603e55"), 0.84)
        self.glow(265, 1080, 224, 175, ("peach", "fff5bd"), 0.2)
        self.glow(1378, 1245, 226, 125, ("lavender", "9284b0"), 0.11)
        self.glow(1190, 1182, 111, 161, ("f7cadc", "fee5a0"), 0.12)
        for x, y, tilt in [(705, 1101, -0.35), (789, 1120, 0.75), (655, 1143, 0.3)]:
            self.coffee_bean(x, y, tilt)

    def coffee_bean(self, x, y, tilt):
        self.glow(x + 18, y + 12, 42, 13, ("crust", "5d363d"), 0.86)

        def bean(u, v):
            return (x + u * cos(tilt) - v * sin(tilt), y + u * sin(tilt) * 0.5 + v * cos(tilt))

        self.wash(
            [bean(35 * cos(t), 20 * sin(t)) for t in np.linspace(0, 2 * pi, 65)],
            [(y - 22, "cf886c"), (y - 10, "76404a"), (y + 9, "432c3c"), (y + 20, "271d32")],
        )
        self.shape([bean(-32, -6), (*bean(-4, 6), *bean(6, -18), *bean(33, 0))], "331829", width=5)
        self.shape([bean(-30, -3), (*bean(-4, 10), *bean(6, -14), *bean(28, 1))], "bc755c", 0.65, 2)

    def cup(self):
        deep = ("29233d", "675978")
        shade = ("565277", "8d83a9")
        light = ("lavender", "e7e3f0")
        shine = ("rosewater", "fff8df")
        gold = ("peach", "c88037")
        self.oval(1298, 1119, 317, 66, deep, 0.75)
        self.wash(
            arc(1288, 1097, 323, 69), [(988, light), (1108, shade), (1388, deep), (1568, shade), (1610, light)], True
        )
        self.wash(arc(1288, 1088, 327, 65), [(978, shine), (1188, light), (1398, shade), (1608, light)], True)
        self.shape(arc(1288, 1088, 317, 61), gold, width=3)
        self.oval(1288, 1090, 273, 47, shade, 0.51)
        self.shape(arc(1288, 1090, 271, 47, 0.93, 1.8), deep, 0.55, 3)
        self.shape(arc(1288, 1090, 269, 47, 0, 0.72), shine, 0.72, 3)
        self.glow(1308, 1089, 183, 35, deep, 0.92)
        handle = [(1440, 919), (1587, 818, 1615, 1000, 1418, 1024)]
        self.shape(handle, deep, width=40)
        self.shape(handle, shade, width=31)
        self.shape([(1440, 908), (1587, 807, 1615, 989, 1418, 1013)], light, width=11)
        self.shape([(1480, 885), (1504, 876, 1530, 878, 1545, 894)], shine, width=4)
        self.oval(1288, 1076, 103, 26, deep)
        self.wash(
            [(1183, 1042), (1393, 1042), (1390, 1077), (1368, 1105, 1208, 1105, 1186, 1077)],
            [(1183, light), (1268, shade), (1348, deep), (1393, shade)],
            True,
        )
        self.shape(arc(1288, 1075, 102, 20, 0, 1), gold, width=3)
        body = [(1089, 873), (1089, 1017, 1171, 1078, 1288, 1078), (1405, 1078, 1487, 1017, 1487, 873)]
        self.wash(body, [(1089, shine), (1104, light), (1183, shade), (1338, deep), (1462, shade), (1487, light)], True)
        for u in range(-9, 10):
            r = u / 10
            start = 873 + 55 * (1 - r * r) ** 0.5
            self.shape(
                [
                    (1288 + 197 * r - 4, start),
                    (1282 + 183 * r, 992, 1286 + 147 * r, 1045, 1288 + 84 * r, 1072 - r * r * 10),
                    (1290 + 147 * r, 1045, 1294 + 183 * r, 992, 1288 + 197 * r + 4, start),
                ],
                light,
                0.14,
            )
        self.shape([(1123, 904), (1122, 944, 1136, 974, 1152, 989), (1148, 969, 1144, 942, 1145, 917)], shine, 0.28)
        self.shape([(1152, 921), (1151, 943, 1158, 980, 1167, 990), (1163, 965, 1160, 935, 1161, 921)], shine, 0.23)
        self.shape([(1100, 921), (1141, 988, 1436, 988, 1476, 921)], gold, 0.85, 4)
        self.shape([(1101, 928), (1142, 995, 1435, 995, 1475, 928)], gold, 0.85, 1.5)
        self.oval(1288, 873, 201, 54, light)
        self.shape(arc(1288, 873, 200, 54), shine, width=5)
        self.wash(arc(1288, 873, 188, 46), [(1100, deep), (1318, shade), (1476, shine)], True)
        self.foam()
        self.shape(arc(1288, 874, 198, 51, 0, 1), gold, width=4)
        self.shape(arc(1288, 874, 198, 51, 0.56, 0.91), shine, width=5)
        self.steam()

    def foam(self):
        self.oval(1288, 881, 181, 37, "632f38")
        self.oval(1288, 883, 175, 33, "c27a54")
        self.oval(1291, 881, 159, 30, "995039")
        self.shape(arc(1288, 883, 175, 33, 0.54, 1.18), "f6b579", width=4)
        self.shape(arc(1291, 882, 146, 27, 1.68, 2.18), "e69660", width=3)
        for size in (1, 0.77, 0.53):
            w = size * 95
            y = 858 + 16 * size
            self.shape(
                [
                    (1288, y),
                    (1288 - w * 0.35, y - 17, 1288 - w * 1.6, y - 6, 1288 - w * 0.6, y + 11),
                    (1288 - w * 0.28, y + 16, 1282, y + 17, 1288, y + 21),
                    (1294, y + 17, 1288 + w * 0.28, y + 16, 1288 + w * 0.6, y + 11),
                    (1288 + w * 1.6, y - 6, 1288 + w * 0.35, y - 17, 1288, y),
                ],
                "ffebc3",
            )
            self.shape(
                [
                    (1288, y),
                    (1288 - w * 0.46, y - 12, 1288 - w * 1.35, y - 6, 1288, y + 14),
                    (1288 + w * 1.35, y - 6, 1288 + w * 0.46, y - 12, 1288, y),
                ],
                "c98962",
            )
        self.shape([(1288, 870), (1258, 856, 1218, 874, 1288, 884), (1358, 874, 1318, 856, 1288, 870)], "fff1cf")
        self.shape([(1283, 878), (1288, 906), (1293, 878)], "fff1cf")

    def steam(self):
        self.glow(1258, 753, 110, 144, ("flamingo", "cd847f"), 0.19)
        self.shape(
            [
                (1263, 858),
                (1299, 770, 1125, 759, 1244, 668),
                (1298, 626, 1325, 587, 1268, 523),
                (1363, 588, 1297, 639, 1265, 678),
                (1180, 769, 1325, 752, 1263, 858),
            ],
            "fff2df",
            0.54 if self.night else 0.83,
        )
        self.shape([(1322, 826), (1362, 758, 1249, 751, 1337, 674), (1281, 751, 1394, 746, 1322, 826)], "fff7ea", 0.41)
        self.shape([(1217, 796), (1194, 774, 1110, 752, 1150, 694), (1135, 748, 1202, 764, 1217, 796)], "fff8f1", 0.27)

    def render(self, output):
        self.sky()
        self.town()
        self.window()
        self.lamp()
        self.table()
        self.plant()
        self.cup()
        pixels = np.asarray(self.image.resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS), dtype=np.float32)
        rng = np.random.default_rng(self.seed)
        pixels += 1.45 * rng.standard_normal((HEIGHT, WIDTH, 1), dtype=np.float32)
        Image.fromarray(np.clip(pixels.round(), 0, 255).astype("uint8")).save(output, quality=90, method=6)


if __name__ == "__main__":
    parser = ArgumentParser()
    parser.add_argument("output", type=Path)
    folder = parser.parse_args().output
    folder.mkdir(parents=True, exist_ok=True)
    Study("latte", 56307).render(folder / "first-pour.webp")
    Study("mocha", 83062).render(folder / "last-pour.webp")
