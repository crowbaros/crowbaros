# SPDX-License-Identifier: MIT

import sys
from math import cos, pi, sin
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

SIZE = (2560, 1440)
SCALE = 2
HORIZON = 745
ANGLE = 0.31
FOCAL = 1840
EDGE = 1.11
CAB = 13.65
TRACK = 1.57


def rgb(code):
    return tuple(bytes.fromhex(code))


def mix(a, b, amount):
    return tuple(round(x + (y - x) * amount) for x, y in zip(a, b))


def rounded(x1, y1, x2, y2, radius):
    for k, (x, y) in enumerate(((x2 - radius, y2 - radius), (x1 + radius, y2 - radius),
                                (x1 + radius, y1 + radius), (x2 - radius, y1 + radius))):
        for i in range(9):
            a = (k + i / 8) * pi / 2
            yield x + radius * cos(a), y + radius * sin(a)


class Platform:
    def __init__(self, morning, seed):
        self.morning = morning
        self.reflected = False
        self.rng = np.random.default_rng(seed)
        self.image = Image.new("RGB", tuple(n * SCALE for n in SIZE))
        self.draw = ImageDraw.Draw(self.image)
        self.ink = self.color("101322", "343b58")
        self.steel = self.color("24283b", "818ba6")
        self.rim = self.color("48567d", "c5c8d6")
        self.lamp = self.color("b4f9f8", "fffbed")
        self.amber = self.color("ffb479", "e0af68")
        self.red = self.color("f7768e", "8c4351")
        self.glow = Image.new("RGB", self.image.size)
        self.emit = ImageDraw.Draw(self.glow)

    def color(self, night, light):
        return rgb(light if self.morning else night)

    def project(self, x, y, z):
        if self.reflected:
            y = 2 * EDGE - y
        x += 4.6
        depth = x * sin(ANGLE) + z * cos(ANGLE)
        return (1280 + FOCAL * (x * cos(ANGLE) - z * sin(ANGLE)) / depth,
                HORIZON + FOCAL * (2.67 - y) / depth)

    def polygon(self, points, color, glow=False):
        pts = [(round(x * SCALE), round(y * SCALE)) for x, y in points]
        self.draw.polygon(pts, color)
        if glow:
            self.emit.polygon(pts, color)

    def line(self, points, color, thickness=1):
        pts = [(round(x * SCALE), round(y * SCALE)) for x, y in points]
        width = max(1, round(thickness * SCALE))
        self.draw.line(pts, color, width, joint="curve")

    def rect(self, x, y, w, h, color):
        self.polygon([(x, y), (x + w, y), (x + w, y + h), (x, y + h)], color)

    def panel(self, x0, x1, y0, y1, z0, z1, color, glow=False):
        if y0 == y1:
            corners = [(x0, y0, z0), (x1, y0, z0), (x1, y0, z1), (x0, y0, z1)]
        else:
            corners = [(x0, y0, z0), (x0, y1, z0), (x1, y1, z1), (x1, y0, z1)]
        self.polygon([self.project(*p) for p in corners], color, glow)

    def beam(self, a, b, color, width=1):
        self.line([self.project(*a), self.project(*b)], color, width)

    def sky(self):
        sky = [
            self.color("111529", "8ca9cd"), self.color("242f58", "b9c8dc"),
            self.color("466a9f", "e6e7ed"), self.color("887baf", "f6e0c6"),
            self.color("5a6188", "e6cfc1"),
        ]
        y = np.arange(SIZE[1])
        ramp = np.stack([np.interp(y, [0, 330, 570, 690, 760], row) for row in zip(*sky)], axis=1)
        self.image.paste(Image.fromarray(ramp[:, None].astype("uint8")).resize(self.image.size))
        for _ in range(75):
            x, y = self.rng.uniform(0, 2560), self.rng.uniform(200, 650)
            w = self.rng.uniform(40, 900)
            shade = mix(ramp[int(y)], sky[3], self.rng.uniform(.02, .11))
            self.polygon([(x, y), (x + .62 * w, y - self.rng.uniform(2, 12)),
                          (x + w, y - 5), (x + .4 * w, y + 2)], shade)
        if self.morning:
            self.draw.ellipse(tuple(v * SCALE for v in (2110, 405, 2240, 535)), rgb("fffde4"))
        buildings = [self.color("3d4871", "bdbece"), self.color("2b3458", "939eb7"), self.color("1d2542", "7586a5")]
        for layer, color in enumerate(buildings):
            x = 0
            while x < 2560:
                w = int(self.rng.integers(30, 130))
                h = int(self.rng.integers(55, 195 - 30 * layer))
                self.rect(x, 770 - h, w, h, color)
                self.rect(x + w * .4, 755 - h, w * .33, 18, color)
                if self.rng.random() < .3:
                    self.rect(x + w * .45, 723 - h, 2, 34, color)
                for col in range(7, w - 10, 14):
                    for row in range(8, h - 5, 13):
                        if self.rng.random() < .17:
                            light = self.amber if self.rng.random() < .4 else self.lamp
                            self.rect(x + col, 770 - h + row, 7, 4, mix(color, light, .42))
                x += w - 2

    def wires(self):
        metal = self.color("171e36", "65728c")
        for z in (62, 35, 18, 7.8):
            for x in (-.3, 7.6):
                self.panel(x, x + .13, 0, 6.9, z, z, metal)
            for height in (6.36, 6.75):
                self.panel(-.3, 7.7, height, height + .07, z, z, metal)
            for x in np.arange(-.3, 7.45, .6):
                self.beam((x, 6.36, z), (x + .3, 6.75, z), metal, 2)
                self.beam((x + .3, 6.75, z), (x + .6, 6.36, z), metal, 2)
            for x in (TRACK, TRACK + 4):
                self.panel(x - .025, x + .025, 5.15, 6.38, z, z, self.steel)
                self.beam((x, 5.16, z), (x + 1, 6.36, z), metal, 2)
                self.panel(x - .11, x + .11, 5.9, 6.24, z, z, metal)
                for i in range(4):
                    y = 5.93 + i * .08
                    self.panel(x - .12, x + .12, y, y + .018, z, z, self.rim)
        for x in (TRACK, TRACK + 4):
            for z0, z1 in ((3, 7.8), (7.8, 18), (18, 35), (35, 62), (62, 160)):
                self.beam((x, 5.15, z0), (x, 5.15, z1), metal, 1.6)
                curve = []
                for i in range(41):
                    t = i / 40
                    z = z0 + t * (z1 - z0)
                    h = 5.88 - 1.72 * t * (1 - t)
                    curve.append(self.project(x, h, z))
                    if i % 10 == 0:
                        self.beam((x, 5.15, z), (x, h, z), metal, .85)
                self.line(curve, metal, 2)
        for h, sag in ((7.4, 1.65), (7.55, 1.6), (7.9, 1.85)):
            self.line([self.project(x, h - sag * (1 - (x / 9) ** 2), 14) for x in np.arange(-6, 15, .25)], metal, 1.4)

    def tracks(self):
        self.rect(0, HORIZON, 2560, 800, self.color("14182a", "606a85"))
        for x in (TRACK, TRACK + 4):
            for z in np.arange(4.2, 58, .68):
                self.panel(x - 1.09, x + 1.09, -.1, -.1, z, z + .21, self.ink)
            for offset in (-.54, .54):
                a = x + offset
                self.panel(a, a, -.11, 0, 3, 96, self.ink)
                self.panel(a, a + .09, 0, 0, 3, 96, self.rim)
                self.beam((a, 0, 3), (a, 0, 96), self.color("839cb7", "f4f5f8"), 1.5)

    def opposite_platform(self):
        self.panel(7.45, 10, 1.1, 1.1, 5, 100, self.rim)
        for z in np.arange(64, 5, -2):
            self.panel(9.1, 9.1, 1.15, 2.47, z, z + .04, self.steel)
            self.panel(9.1, 9.1, 2.44, 2.48, z, z + 2, self.rim)
            self.panel(9.1, 9.1, 2.22, 2.24, z, z + 2, self.rim)
        self.panel(7.45, 7.45, 0, 1.1, 5, 100, self.steel)
        self.panel(7.4, 7.4, .92, 1.1, 5, 100, self.rim)
        for z in range(72, 5, -5):
            self.panel(8.2, 8.2, 1.1, 3.7, z, z + .13, self.steel)
            self.panel(8.2, 8.2, 1.24, 1.34, z, z + .15, self.amber)
            for mount in (z + .25, z + 3.45):
                self.beam((7.8, 3.61, mount), (7.8, 3.9, mount), self.steel, 2)
            self.panel(7.8, 7.8, 3.57, 3.63, z, z + 3.7, self.lamp, True)
            self.panel(8.2, 8.2, 3.65, 3.82, z, z + 4.9, self.steel)
        self.panel(7.55, 7.55, 3.8, 4.13, 5, 98, self.ink)
        self.panel(7.55, 7.55, 4.1, 4.13, 5, 98, self.rim)

    def train(self):
        silver = self.color("7e90b1", "d9dce4")
        trim = self.color("455779", "a8b1c3")
        glass = self.color("192743", "3e5578")
        stripe = self.color("47c6ca", "187d88")
        cabin = self.color("ffdfb5", "bad4de")
        for car in reversed(range(5)):
            z = CAB + 19.8 * car
            for y, top, paint in [
                (.45, 1.12, self.ink), (1.08, 3.77, silver), (3.76, 3.93, trim), (3.87, 3.92, silver),
                (1.1, 1.34, trim), (1.58, 1.76, stripe), (1.8, 1.84, self.ink),
                (3.48, 3.56, stripe), (3.56, 3.64, self.rim)
            ]:
                self.panel(.1, .1, y, top, z, z + 19.63, paint)
            for k in range(4):
                start = z + .6 + k * 4.76
                for a, b, door in ((.05, .78, True), (.79, 1.52, True), (1.76, 4.57, False)):
                    lo = 1.89 if door else 2
                    if door:
                        self.panel(.1, .1, 1.14, 3.4, start + a, start + b, trim)
                        self.panel(.1, .1, 1.2, 3.37, start + a + .03, start + b - .03, silver)
                        self.panel(.1, .1, 1.58, 1.76, start + a, start + b, stripe)
                    for inset, color in ((.07, self.ink), (.12, glass), (.15, cabin)):
                        points = rounded(start + a + inset, lo + inset, start + b - inset, 3.32 - inset, .07)
                        self.polygon([self.project(.1, y, f) for f, y in points], color)
                    if not door:
                        shade = mix(cabin, trim, .45)
                        self.panel(.1, .1, 2.36, 2.48, start + a + .15, start + b - .15, shade)
                        self.panel(.1, .1, 2.99, 3.03, start + a + .15, start + b - .15, shade)
                        for t in (start + a + .75, start + b - .68):
                            self.panel(.1, .1, 2.3, 3.18, t, t + .035, shade)
                        for n in range(6):
                            t = start + a + .4 + .37 * n
                            self.panel(.1, .1, 2.94, 3.2, t, t + .025, trim)
                            self.line([self.project(.1, y, u) for y, u in
                                       ((2.95, t), (2.85, t - .063), (2.85, t + .085), (2.95, t))], trim, 1.3)
                        self.panel(.1, .1, 2.08, 3.2, start + a + 1.36, start + a + 1.46, trim)
                    self.panel(.1, .1, lo + .16, lo + .38, start + a + .14, start + b - .14, trim)
                    self.panel(.1, .1, 3.09, 3.16, start + a + .14, start + b - .14, self.lamp, True)
            self.panel(.35, .35, 3.92, 4.11, z + 2.2, z + 11, trim)
            self.panel(.35, .35, 4.07, 4.11, z + 2.2, z + 11, silver)
            self.panel(.35, 1.94, 3.92, 4.1, z + 2.2, z + 2.2, self.steel)
        self.line([self.project(TRACK, y, z) for y, z in ((3.96, 16), (4.54, 17.8), (5.15, 16.25))],
                  self.ink, 5)
        self.beam((TRACK - .64, 5.15, 16.25), (TRACK + .64, 5.15, 16.25), self.ink, 4)

        self.cab(silver, trim, glass, stripe, cabin)

    def cab(self, silver, trim, glass, stripe, cabin):
        def front(x, y, w, h, color, r=.01, glow=False):
            self.polygon([self.project(a, b, CAB) for a, b in rounded(x, y, x + w, y + h, r)], color, glow)

        front(.25, .24, 2.66, 1.25, self.ink, .12)
        front(.15, .33, 2.83, .89, trim, .12)
        front(.22, .42, 2.69, .57, self.steel, .06)
        front(1.21, .24, .72, .66, self.ink, .08)
        front(1.29, .42, .56, .25, trim, .025)
        front(1.34, .46, .46, .14, self.ink)
        front(.09, 1, 2.96, 2.96, self.rim, .24)
        front(.115, 1, 2.91, 2.93, silver, .22)
        front(.135, 1.58, 2.87, 2.3, self.ink, .2)
        front(.17, 1.66, 2.8, 2.16, glass, .18)
        front(.175, 3.23, 2.79, .59, self.ink, .14)
        front(.17, 1.7, 2.8, .62, self.ink, .08)
        front(.19, 1.74, 2.76, .12, stripe, .03)
        front(.13, 1.42, 2.88, .25, stripe, .06)
        front(.18, 1.23, 2.78, .04, trim)
        front(.25, 1.05, 2.64, .07, self.ink)
        front(.24, 2.36, 2.65, .9, self.color("283f64", "476a8b"), .035)
        front(.24, 3.18, 2.65, .07, self.rim)
        for x in (.31, 1.37, 2.37):
            front(x, 2.48, .4, .61, glass, .03)
            front(x, 2.95, .4, .14, mix(cabin, glass, .42))
        for x in (.86, 2.04):
            front(x, 2.31, .21, .52, self.ink, .06)
        for a, b in ((.39, .52), (.56, .63), (1.24, 1.41), (2.11, 2.45)):
            self.polygon([self.project(x, y, CAB) for x, y in
                          ((a, 2.36), (b, 2.36), (b + .35, 3.18), (a + .35, 3.18))],
                         mix(glass, silver, .20))
        for x in (.22, 1.16, 1.95, 2.86):
            front(x, 2.25, .053, 1.03, self.ink)
        for x in (.28, 1.39, 2.03):
            self.beam((x, 2.29, CAB), (x + .42, 2.52, CAB), self.ink, 3)
            self.beam((x + .19, 2.34, CAB), (x + .51, 2.61, CAB), self.ink, 2)
        for x in (.24, 2.43):
            front(x, 1.95, .46, .12, self.red, .035, True)
            front(x + .025, 1.976, .41, .068, self.color("ffd4bd", "ff9071"), .025, True)
            front(x, 3.43, .46, .07, trim)
        front(.91, 3.37, 1.29, .31, rgb("111421"), .04)
        for x, digit in ((1.17, ("111", "101", "101", "101", "111")),
                         (1.37, ("111", "001", "010", "010", "010"))):
            for i, row in enumerate(digit):
                for j, on in enumerate(row):
                    if on == "1":
                        front(x + j * .044, 3.6 - i * .044, .035, .035, self.amber, glow=True)
        front(1.64, 3.46, .32, .125, stripe, .02, True)
        self.beam((.28, 3.88, CAB), (2.84, 3.88, CAB), self.lamp, 1.5)

    def canopy(self):
        roof = self.color("171b2d", "7585a7")
        support = self.color("2e3955", "c1c8d7")
        self.panel(-8, -.48, 5.18, 5.18, 3.6, 122, roof)
        for x in np.arange(-7.85, -.49, .17):
            self.beam((x, 5.18, 3.6), (x, 5.18, 122), mix(roof, self.ink, .55), 1.8)
        for x in (-7.5, -5.8, -4.6, -3.2, -1.8, -.56):
            self.panel(x, x, 4.99, 5.18, 3.6, 122, self.ink)
            self.panel(x - .05, x + .08, 4.99, 4.99, 3.6, 122, support)
        for z in range(103, 3, -4):
            self.panel(-7.9, -.52, 4.84, 5.14, z, z, self.ink)
            self.panel(-7.9, -.52, 4.84, 4.84, z, z + .12, support)
            self.beam((-7.9, 4.86, z), (-.52, 4.86, z), self.steel, 2.5)
            for x in (-3.82, -2.09):
                self.panel(x - .1, x + .1, 4.74, 4.74, z, z + 3.7, support)
                self.panel(x - .08, x + .08, 4.72, 4.72, z + .06, z + 3.64, self.lamp, True)
                self.beam((x, 4.71, z + .06), (x, 4.71, z + 3.64), self.rim, 1.8)
        self.panel(-.48, -.48, 4.84, 5.41, 3.6, 122, self.ink)
        self.panel(-.47, -.47, 5.25, 5.39, 3.6, 122, self.steel)
        self.panel(-.47, -.47, 4.86, 4.91, 3.6, 122, self.rim)
        self.beam((-.47, 5.4, 3.6), (-.47, 5.4, 122), self.color("7aa2f7", "fff4d3"), 3)

    def floor(self):
        ground = self.color("24283b", "b1bccf")
        self.panel(0, 0, 0, EDGE, 2, 120, self.ink)
        self.panel(-6.2, 0, EDGE, EDGE, 2, 120, ground)
        self.panel(-11, -6.2, EDGE, EDGE, 3.5, 120, ground)
        if self.morning:
            self.sunlight()
        for z in range(111, 4, -8):
            self.panel(-6.35, -5.52, EDGE, EDGE, z - .04, z + .47, mix(ground, self.ink, .52))
        for z in np.arange(3.5, 85, 1.2):
            self.beam((-6.4, EDGE, z), (0, EDGE, z), mix(ground, self.ink, .42), 1.1)
        for x in np.arange(-8.35, 0, 1.2):
            self.beam((x, EDGE, 3), (x, EDGE, 100), mix(ground, self.ink, .42), 1.3)
        self.panel(-.34, 0, EDGE, EDGE, 2, 110, self.rim)
        self.panel(-.33, -.295, EDGE, EDGE, 2, 110, self.ink)
        self.panel(-.18, 0, EDGE, EDGE, 2, 110, self.color("7789a9", "ebe4d2"))
        gold = self.color("c08b54", "dba454")
        self.panel(-1.05, -.75, EDGE, EDGE, 2, 110, gold)
        self.panel(-1.11, -1.075, EDGE, EDGE, 2, 110, self.color("7dcfff", "f4f5f8"))
        for z in np.arange(2.9, 40, .3):
            self.beam((-.34, EDGE, z), (0, EDGE, z), self.steel)
            self.beam((-1.05, EDGE, z), (-.75, EDGE, z), mix(gold, self.ink, .5))
            if z < 20:
                for x in np.arange(-1.02, -.75, .06):
                    for pos in np.arange(z + .03, z + .3, .06):
                        u, v = self.project(x, EDGE, pos)
                        s = 12 / z
                        self.rect(u - s, v, 2 * s, s, mix(gold, self.ink, .4))
                        self.rect(u - s, v - s, 2 * s, s, mix(gold, self.lamp, .45))
        self.beam((0, EDGE, 2), (0, EDGE, 122), self.lamp, 1.4)

    def columns(self):
        body = self.color("29334f", "93a3bf")
        self.panel(-7.9, -7.9, EDGE, 2.11, 3.3, 112, self.steel)
        self.panel(-7.9, -7.9, 2.1, 2.16, 3.3, 112, self.rim)
        for z in range(111, 4, -8):
            x = -5.84
            for a, b, color in ((-.22, .22, self.ink), (-.175, .16, body), (.12, .21, self.rim)):
                self.panel(x + a, x + b, EDGE, 4.87, z, z, color)
            self.panel(x + .22, x + .22, EDGE, 4.87, z, z + .37, self.steel)
            for side in (-1, 1):
                self.polygon([self.project(x + dx * side, y, z) for dx, y in
                              ((.12, 4.38), (.12, 4.05), (1.73, 4.86), (.95, 4.86))], self.ink)
            for y in (1.14, 1.46, 3.93, 4.25):
                self.panel(x - .245, x + .245, y, y + .045, z, z, self.ink)
            self.panel(x - .22, x + .22, 1.5, 1.62, z, z, self.amber)
            self.panel(x - .25, x + .25, 1.11, 1.19, z, z, self.ink)
            self.panel(x - .14, x - .08, 1.85, 3.9, z, z, self.steel)
            self.panel(x + .08, x + .13, 3.58, 3.68, z, z, self.red)

    def clock(self):
        x, y = self.project(-4.87, 3.87, 7.07)
        self.rect(x - 7, y - 254, 14, 218, self.ink)
        for r, color in ((78, self.ink), (72, self.rim), (68, self.ink), (63, self.color("bacbe3", "ecedf3"))):
            bounds = tuple(round(n * SCALE) for n in (x - r, y - r, x + r, y + r))
            self.draw.ellipse(bounds, color)

        def hand(a, r):
            return x + r * sin(a * pi / 6), y - r * cos(a * pi / 6)

        for i in range(12):
            self.line([hand(i, 48), hand(i, 58)], self.ink, 4)
        for a, r, w in ((5.2 if self.morning else 11.8, 34, 6), (2 if self.morning else 10, 47, 4)):
            self.line([(x, y), hand(a, r)], self.ink, w)
        self.line([hand(9, 12), hand(3, 53)], self.red, 2)

    def sunlight(self):
        shade = rgb("8999b6")
        self.panel(-8, 0, EDGE, EDGE, 3, 100, rgb("efe1c8"))
        for z in np.arange(6, 18, 3.2):
            self.polygon([self.project(x, EDGE, z + dz) for x, dz in
                          ((0, 0), (0, .18), (-7.9, -1.62), (-7.9, -1.8))], shade)
        self.polygon([self.project(x, EDGE, z) for x, z in
                      ((0, CAB), (-6.9, CAB - 3.9), (-6.9, 90), (0, 90))], shade)
        self.panel(-9, -4.2, EDGE, EDGE, 3.6, 100, shade)
        for z in range(7, 65, 8):
            self.polygon([self.project(x, EDGE, z + dz) for x, dz in
                          ((-5.63, .24), (-6.06, 0), (-9, -2.25), (-9, -.88))], self.steel)

    def reflection(self):
        self.reflected = True
        self.draw.rectangle((0, 0, *self.image.size), self.steel)
        self.train()
        self.canopy()
        self.columns()
        mirror = self.image.resize(SIZE, Image.Resampling.LANCZOS)
        self.emit.rectangle((0, 0, *self.image.size), 0)
        self.reflected = False
        return mirror.filter(ImageFilter.GaussianBlur(2))

    def wet_tiles(self, mirror):
        y, x = np.ogrid[:SIZE[1], :SIZE[0]]
        y = y.astype(np.float32)

        def noise(w, h):
            return np.asarray(Image.fromarray(self.rng.standard_normal((h, w), dtype=np.float32)).resize(SIZE))

        ripple = noise(52, 133) * 6 + noise(180, 730) * 3 + noise(750, 1440) * 2
        v = y + ripple * np.clip((y - HORIZON) / 380, 0, 1)
        water = np.asarray(mirror)[np.clip(v.astype(int), 0, SIZE[1] - 1), x]
        shine = np.clip(.31 + .08 * noise(15, 46) + .038 * noise(83, 423), .07, .56)
        mask = Image.new("L", SIZE)
        ImageDraw.Draw(mask).polygon([self.project(-9, EDGE, 3.5), self.project(-.34, EDGE, 3.5),
                                      self.project(-.34, EDGE, 90), self.project(-9, EDGE, 90)], 255)
        alpha = Image.fromarray((shine * np.asarray(mask)).astype("uint8"))
        self.image.paste(Image.fromarray(water).resize(self.image.size), mask=alpha.resize(self.image.size))

    def finish(self):
        picture = self.image.resize(SIZE, Image.Resampling.LANCZOS)
        light = self.glow.resize((1280, 720))
        frame = np.array(picture, dtype=np.float32)
        y, x = np.ogrid[:SIZE[1], :SIZE[0]]
        x, y = x.astype(np.float32), y.astype(np.float32)

        def pool(cx, cy, width, height):
            return np.exp(-((x - cx) / width) ** 2 - ((y - cy) / height) ** 2)[:, :, None]

        fog = pool(700, 752, 270, 116)
        frame += fog * (np.array(self.color("9c99d9", "eeedf2"), dtype=np.float32) - frame) * .64
        for blur, gain in ((3, .38), (12, .86), (50, 2.1)):
            emission = np.asarray(light.filter(ImageFilter.GaussianBlur(blur)).resize(SIZE), dtype=np.float32)
            frame += emission * gain * (.21 if self.morning else 1)
        if self.morning:
            frame += pool(2175, 470, 630, 440) * [66, 44, 15]
            frame += pool(1550, 650, 480, 142) * [31, 18, 8]
        else:
            frame += pool(969, 783, 518, 83) * [29, 18, 22]
            frame += pool(1540, 509, 690, 212) * [12, 19, 37]
            for x0 in (.46, 2.66):
                a, b = self.project(x0, 2, CAB)
                frame += pool(a, b, 45, 31) * [120, 12, 18]
        frame *= .74 + .26 * pool(1320, 680, 1480, 820)
        if not self.morning:
            frame += pool(1000, 1110, 610, 90) * [5, 10, 24]
            frame += pool(2050, 640, 430, 120) * [29, 9, 30]
            frame += pool(610, 440, 152, 152) * [22, 31, 50]
        frame += self.rng.standard_normal((*SIZE[::-1], 1), dtype=np.float32) * 1.3
        return Image.fromarray(np.clip(frame + .5, 0, 255).astype("uint8"))

    def render(self):
        mirror = None if self.morning else self.reflection()
        self.sky()
        self.tracks()
        self.wires()
        self.opposite_platform()
        self.train()
        self.canopy()
        self.floor()
        if mirror is not None:
            self.wet_tiles(mirror)
        self.columns()
        self.clock()
        return self.finish()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(f"Usage: {Path(sys.argv[0]).name} OUTPUT_DIRECTORY")
    folder = Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    for name, morning, seed in (("last-local", False, 23157), ("first-local", True, 51107)):
        study = Platform(morning, seed).render()
        study.save(folder / f"{name}.webp", quality=92, method=6)
