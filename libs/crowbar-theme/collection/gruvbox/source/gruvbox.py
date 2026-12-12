# SPDX-License-Identifier: MIT

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

OUTPUT = Path(__file__).resolve().parents[1] / "wallpapers"
WIDTH, HEIGHT = 2560, 1440
SCALE = 2
INK = "#262524"
BARK = "#572e26"
RUST = "#9e3f22"
COPPER = "#cb5726"
GINGER = "#ed802e"
HONEY = "#f4b24d"
BONE = "#e6c88c"
MILK = "#fff0be"


def place(points):
    placed = (np.asarray(points) - (1347, 720)) * 0.75 + (1280, 730)
    return (placed * SCALE).round().astype(int).ravel().tolist()


def cubic(points, t):
    a, b, c, d = np.asarray(points).reshape(4, 2)
    u = np.asarray(t)[..., None]
    v = 1 - u
    return v**3 * a + 3 * v**2 * u * b + 3 * v * u**2 * c + u**3 * d


class Block:
    def __init__(self, seed, night):
        self.rng = np.random.default_rng(seed)
        self.night = night
        self.image = Image.new("RGB", (WIDTH * SCALE, HEIGHT * SCALE), "#282828" if night else "#fbf1c7")
        self.draw = ImageDraw.Draw(self.image)

    def polygon(self, color, points):
        self.draw.polygon(place(points), color)

    def shape(self, color, start, *segments):
        points = [start]
        for segment in segments:
            if len(segment) == 2:
                points.append(segment)
            else:
                points.extend(cubic((*points[-1], *segment), np.linspace(0, 1, 41)[1:]))
        self.polygon(color, points)

    def dot(self, color, x, y, r):
        self.draw.ellipse(place([(x - r, y - r), (x + r, y + r)]), color)

    def cut(self, color, width, path, start=0, stop=1):
        t = np.linspace(0, 1, 25)
        spine = cubic(path, start + t * (stop - start))
        dx, dy = np.gradient(spine, axis=0).T
        radius = width * 0.5 * np.sin(np.pi * t) ** 0.7 / np.maximum(0.001, np.hypot(dx, dy))
        offset = np.column_stack((-dy * radius, dx * radius))
        self.polygon(color, np.vstack((spine + offset, (spine - offset)[::-1])))

    def hatch(self, colors, rows, width, outer, inner, segments=4):
        outer, inner = np.asarray(outer), np.asarray(inner)
        for i in range(rows):
            f = (i + self.rng.uniform(0.1, 0.9)) / rows
            path = outer * (1 - f) + inner * f
            path += self.rng.normal(0, 2.6, 8)
            t = self.rng.uniform(0.01, 0.18)
            while t < 0.94:
                stop = min(0.99, t + self.rng.uniform(0.35, 1.45) / segments)
                if stop - t > 0.055:
                    self.cut(self.rng.choice(colors), width * self.rng.uniform(0.4, 1.15), path, t, stop)
                t = stop + self.rng.uniform(0.01, 0.25) / segments


def body(p):
    p.shape(INK, (1020, 732), (1065, 527, 1294, 388, 1520, 439),
            (1758, 489, 1871, 700, 1776, 891), (1640, 1060, 1090, 1031, 1020, 732))
    p.shape(COPPER, (1063, 660), (1160, 482, 1344, 412, 1515, 449),
            (1725, 495, 1839, 664, 1781, 825), (1720, 960, 1510, 815, 1382, 754))
    p.shape(RUST, (1212, 573), (1452, 429, 1680, 604, 1666, 804),
            (1581, 798), (1385, 858), (1213, 763))
    p.shape(BARK, (1201, 645), (1392, 509, 1579, 633, 1547, 805),
            (1432, 867), (1200, 866))
    p.shape("#73301e", (1273, 695), (1378, 611, 1518, 680, 1494, 793),
            (1436, 860), (1162, 834))
    p.hatch((GINGER, GINGER, HONEY, RUST), 15, 5,
            (1260, 475, 1480, 385, 1719, 497, 1771, 682),
            (1200, 624, 1360, 434, 1624, 547, 1696, 713))
    p.hatch((RUST, BARK, COPPER, INK), 19, 5,
            (1241, 560, 1420, 464, 1607, 542, 1675, 753),
            (1200, 700, 1371, 563, 1509, 705, 1486, 838))
    p.hatch((RUST, COPPER), 7, 3,
            (1290, 632, 1393, 666, 1430, 739, 1444, 817),
            (1391, 637, 1440, 650, 1488, 729, 1486, 839))
    p.shape(INK, (1453, 809), (1441, 671, 1632, 593, 1737, 722),
            (1806, 799, 1671, 942, 1606, 905))
    p.shape(COPPER, (1466, 814), (1457, 677, 1631, 609, 1734, 733),
            (1811, 823, 1653, 914, 1610, 898))
    p.shape(RUST, (1467, 816), (1494, 718, 1632, 716, 1685, 794), (1676, 851), (1459, 862))
    p.hatch((GINGER, GINGER, HONEY, RUST), 9, 5,
            (1476, 781, 1512, 658, 1649, 642, 1730, 738),
            (1476, 812, 1595, 698, 1667, 772, 1691, 793))
    p.hatch((BARK, COPPER, RUST), 8, 5,
            (1467, 792, 1514, 700, 1657, 704, 1703, 800),
            (1476, 851, 1595, 771, 1667, 833, 1662, 852))


def face(p):
    p.shape(INK, (1142, 578), (1209, 468, 1297, 412, 1310, 414),
            (1321, 499, 1282, 591, 1251, 614))
    p.shape(RUST, (1174, 547), (1210, 491, 1277, 441, 1303, 429),
            (1298, 485, 1263, 561, 1242, 587))
    p.hatch((GINGER, BARK, INK), 8, 5,
            (1197, 548, 1231, 519, 1262, 464, 1289, 445),
            (1241, 573, 1257, 550, 1289, 485, 1298, 432), 2)
    p.shape(INK, (1041, 608), (993, 511, 993, 400, 999, 382),
            (1058, 395, 1158, 492, 1187, 531),
            (1303, 554, 1284, 655, 1406, 751), (1413, 778, 1386, 815, 1346, 827),
            (1214, 868, 1047, 814, 995, 720), (1023, 733), (1002, 693), (1024, 705))
    p.shape(GINGER, (1057, 603), (1010, 520, 1002, 432, 1009, 397),
            (1094, 442, 1136, 518, 1171, 544),
            (1295, 565, 1282, 676, 1406, 760), (1370, 810),
            (1202, 872, 1023, 759, 1022, 719), (1041, 725))
    p.shape(COPPER, (1041, 705), (1085, 646, 1044, 603, 1071, 558),
            (1159, 571, 1228, 611, 1301, 722), (1243, 773), (1022, 719))
    p.shape(INK, (1081, 610), (1036, 553, 1018, 472, 1022, 431),
            (1075, 469, 1115, 534, 1139, 555), (1094, 587, 1089, 589, 1081, 610))
    p.hatch((RUST, RUST, GINGER, BARK), 13, 4.5,
            (1148, 575, 1094, 582, 1083, 675, 1046, 711),
            (1216, 586, 1223, 626, 1147, 674, 1087, 736), 2)
    p.hatch((GINGER, GINGER, HONEY), 8, 4,
            (1193, 555, 1301, 589, 1260, 642, 1377, 741),
            (1116, 551, 1201, 584, 1261, 701, 1360, 749), 3)
    p.hatch((COPPER, BONE, GINGER), 7, 3.5,
            (1029, 467, 1035, 506, 1038, 522, 1077, 605),
            (1062, 508, 1084, 524, 1107, 551, 1133, 558), 2)
    p.cut(HONEY, 6, (1011, 411, 1076, 462, 1116, 518, 1160, 544))
    p.shape(MILK, (1035, 720), (1105, 718, 1133, 645, 1199, 679),
            (1276, 714, 1302, 762, 1398, 764), (1391, 790, 1380, 807, 1345, 817),
            (1243, 839, 1098, 809, 1035, 720))
    p.hatch((BONE, BONE, COPPER), 8, 3,
            (1043, 728, 1106, 749, 1140, 689, 1205, 688),
            (1064, 748, 1126, 789, 1159, 756, 1221, 759), 3)
    p.hatch((BONE, BONE, HONEY), 6, 3,
            (1108, 780, 1176, 771, 1248, 825, 1351, 806),
            (1149, 753, 1227, 756, 1289, 797, 1337, 795))
    p.cut(MILK, 11, (1206, 611, 1226, 603, 1246, 619, 1256, 635))
    p.cut(BARK, 8, (1204, 558, 1296, 609, 1275, 664, 1402, 754))
    p.shape(INK, (1367, 750), (1377, 745, 1405, 748, 1412, 755),
            (1416, 768, 1407, 786, 1395, 789), (1383, 787, 1368, 764, 1367, 750))
    p.cut(BONE, 4, (1378, 756, 1382, 753, 1394, 752, 1401, 756))
    p.cut(INK, 3, (1202, 629, 1211, 644, 1219, 651, 1242, 662))
    p.cut(INK, 13, (1196, 636, 1215, 663, 1241, 678, 1278, 670))
    p.cut(BARK, 4, (1335, 794, 1358, 798, 1384, 792, 1398, 781))

    for x, y, r in [(1321, 750, 3), (1303, 753, 2), (1329, 764, 3), (1314, 777, 2), (1340, 754, 2)]:
        p.dot(BARK, x, y, r)
    p.cut(BARK, 2, (1310, 747, 1282, 733, 1240, 722, 1195, 723))
    p.cut(BARK, 2, (1321, 759, 1278, 740, 1233, 740, 1187, 753))
    p.cut(BARK, 2, (1307, 764, 1280, 749, 1246, 758, 1223, 770))


def tail(p):
    p.shape(INK, (1789, 677), (1869, 858, 1772, 982, 1605, 1035),
            (1374, 1110, 1082, 1041, 980, 889), (928, 819, 931, 767, 871, 706),
            (1041, 708, 1178, 833, 1371, 813), (1574, 779, 1646, 925, 1789, 677))
    p.shape(COPPER, (1798, 696), (1841, 916, 1656, 1039, 1427, 1047),
            (1169, 1053, 1010, 960, 955, 801), (928, 740),
            (1077, 736, 1188, 854, 1372, 825), (1553, 793, 1662, 924, 1798, 696))
    p.shape(RUST, (1801, 749), (1819, 968, 1424, 1077, 1091, 966),
            (1373, 1139, 1845, 1023, 1801, 749))
    p.hatch((GINGER, GINGER, HONEY, RUST), 17, 6,
            (1210, 845, 1390, 778, 1664, 936, 1791, 750),
            (1175, 928, 1381, 1011, 1665, 1024, 1804, 764))
    p.hatch((BARK, RUST, COPPER, RUST), 12, 6,
            (1125, 914, 1410, 1046, 1715, 957, 1806, 768),
            (1186, 1003, 1418, 1108, 1764, 1022, 1801, 818))
    p.shape(BONE, (894, 715), (1056, 733, 1101, 809, 1318, 827),
            (1264, 850), (1345, 861), (1257, 880), (1317, 914), (1239, 900),
            (1295, 955), (1205, 927), (1264, 994), (1178, 962), (1215, 1022),
            (1011, 956, 989, 827, 894, 715))
    p.shape(MILK, (894, 715), (1056, 733, 1101, 809, 1318, 827),
            (1251, 843), (1294, 858), (1228, 865), (1287, 901), (1175, 879),
            (1221, 930), (992, 862, 979, 790, 894, 715))

    p.hatch((BONE, BONE, HONEY, MILK), 12, 4,
            (911, 727, 1054, 752, 1122, 813, 1311, 839),
            (931, 759, 1036, 881, 1090, 886, 1230, 931))
    p.hatch((RUST, HONEY, COPPER, MILK), 10, 5,
            (982, 801, 1041, 923, 1151, 904, 1283, 952),
            (973, 827, 1045, 960, 1119, 981, 1244, 1016))
    p.hatch((MILK, BONE), 10, 5,
            (1088, 777, 1191, 820, 1246, 838, 1365, 826),
            (1109, 941, 1142, 982, 1210, 1015, 1293, 1025), 3)


def frond(p, stem, leaf, midrib, pairs, size):
    p.cut(leaf, 7, stem)
    for i in range(pairs + 1):
        sides = (-1, 1) if i < pairs else (0,)
        for side in sides:
            t = 0.09 + 0.88 * (i + 0.12 * side) / pairs
            base = cubic(stem, t)
            axis = cubic(stem, t + 0.01) - base
            axis /= np.linalg.norm(axis)
            cross = np.array((-axis[1], axis[0])) * side
            length = size * (1 - 0.46 * t) * p.rng.uniform(0.85, 1.12)
            bend = p.rng.uniform(0.40, 0.64)
            a = base + length * (axis * 0.24 + cross * bend)
            b = base + length * (axis * 0.52 + cross * 0.54)
            tip = base + length * (axis * 0.92 + cross * p.rng.uniform(0.48, 1.02))
            path = np.array((base, a, b, tip))
            p.cut(leaf, length * p.rng.uniform(0.20, 0.32), path)
            p.cut(midrib, length * 0.036, path, 0.04, 0.83)


def rose_hips(p, stem, branch, color, size):
    p.cut(branch, 4.5, stem, 0, 0.93)
    for i in range(8):
        t = 0.19 + 0.1 * i
        base = cubic(stem, t)
        side = 1 if i % 2 else -1
        tip = base + size * np.array((side * p.rng.uniform(1.3, 2.5), -p.rng.uniform(2.6, 4.1)))
        r = size * p.rng.uniform(0.58, 1.0)
        p.cut(branch, 3, (base, base, tip + (0, size), tip))
        p.dot(color, *tip, r)
        p.dot(BONE, *(tip - r * 0.35), r * 0.18)


def bracken(p):
    if p.night:
        pine, sage, bronze, straw, soil = "#3c5348", "#719282", "#928344", "#c79948", "#1d2021"
    else:
        pine, sage, bronze, straw, soil = "#364f44", "#627d65", "#838240", "#bf7726", "#403732"
    p.shape(soil, (664, 1025), (1002, 947, 1575, 907, 2060, 1007),
            (1715, 1064, 1331, 1120, 664, 1025))
    p.hatch((pine, soil), 15, 4, (585, 1029, 1002, 967, 1661, 939, 2156, 1006),
            (669, 1056, 1210, 1116, 1502, 1110, 2094, 1030), 7)
    frond(p, (1223, 948, 825, 929, 1052, 598, 787, 463), pine, sage, 10, 118)
    rose_hips(p, (1844, 726, 1801, 596, 1866, 502, 1735, 408), bronze, COPPER, 14)
    frond(p, (1690, 970, 1921, 793, 1782, 553, 1986, 397), pine, sage, 11, 134)
    frond(p, (1683, 986, 1934, 976, 1868, 719, 2078, 679), sage, soil, 8, 112)
    rose_hips(p, (903, 862, 810, 783, 761, 685, 675, 599), bronze, COPPER, 15)
    frond(p, (1110, 960, 808, 975, 836, 749, 574, 732), sage, soil, 8, 108)
    frond(p, (1067, 1025, 858, 912, 706, 1018, 589, 890), bronze, soil, 9, 78)
    rose_hips(p, (1851, 1009, 1971, 869, 2108, 924, 2134, 792), straw, GINGER, 11)
    frond(p, (1612, 1024, 1839, 927, 1950, 1049, 2111, 924), pine, sage, 8, 101)
    frond(p, (1177, 1033, 970, 990, 930, 1117, 763, 1032), pine, sage, 7, 78)
    frond(p, (1608, 1044, 1735, 1036, 1909, 1102, 2033, 1006), straw, soil, 10, 65)


def sky(p):
    pigment = "#ebdbb2" if p.night else "#eea333"
    streaks = ("#f9f5d7", "#d5c4a1") if p.night else ("#fabc45", "#cf8d2d")
    cx, cy, radius = 1342, 506, 200
    p.dot(pigment, cx, cy, radius)
    for _ in range(70):
        y = p.rng.uniform(cy - radius + 3, cy + 12)
        span = np.sqrt(radius**2 - (y - cy) ** 2)
        x = cx + p.rng.uniform(-0.97, 0.42) * span
        end = min(cx + span - 2, x + p.rng.uniform(50, 290))
        p.cut(p.rng.choice(streaks), p.rng.uniform(0.8, 4.3),
              (x, y, x + 20, y + 1, end - 30, y - 1, end, y))
    if p.night:
        for x, y, r in [(740, 352, 11), (933, 332, 6), (1108, 343, 10), (1542, 320, 6),
                        (1665, 355, 14), (1835, 326, 6), (2164, 487, 9), (503, 605, 6)]:
            p.cut(HONEY, r / 2, (x, y - r * 1.6, x, y, x, y, x, y + r * 1.6))
            p.cut(HONEY, r / 2, (x - r, y, x, y, x, y, x + r, y))


def paper(p):
    def grain(w, h):
        lattice = p.rng.standard_normal((h, w), dtype=np.float32)
        return np.asarray(Image.fromarray(lattice).resize((WIDTH, HEIGHT), Image.Resampling.BICUBIC))

    def register():
        shift = 1.25 * grain(115, 83) + grain(510, 320) + 0.55 * grain(WIDTH, HEIGHT)
        return shift.round().astype(np.int32)

    x = np.clip(SCALE * np.arange(WIDTH, dtype=np.int32) + register(), 0, SCALE * (WIDTH - 1))
    y = np.clip(SCALE * np.arange(HEIGHT, dtype=np.int32)[:, None] + register(), 0, SCALE * (HEIGHT - 1))
    block = np.asarray(p.image)
    impression = np.zeros((HEIGHT, WIDTH, 3), dtype=np.float32)
    for dx in range(SCALE):
        for dy in range(SCALE):
            impression += block[y + dy, x + dx]
    impression /= SCALE**2

    fibres = grain(92, 1270)
    grit = grain(WIDTH, HEIGHT)
    tooth = 0.62 * grain(1290, 760) + 0.9 * grit + 0.32 * fibres
    wear = np.clip((tooth - 2.35) * 0.65, 0, 0.94)
    stock = np.array([246, 225, 172] if p.night else [255, 245, 212], dtype=np.float32)
    impression += (stock - impression) * wear[..., None] * (0.2 if p.night else 0.9)
    fibres = fibres + 0.8 * grain(25, 506) + 0.8 * grain(170, 493)
    texture = 2.4 * grain(16, 14) + 1.3 * grain(178, 106) + 1.1 * fibres + 1.9 * grit
    impression += texture[..., None]
    return Image.fromarray(impression.clip(0, 255).astype(np.uint8))


def print_study(name, seed, night):
    p = Block(seed, night)
    sky(p)
    bracken(p)
    body(p)
    face(p)
    tail(p)
    image = paper(p)
    image.save(OUTPUT / f"{name}.webp", quality=80, method=6)


if __name__ == "__main__":
    OUTPUT.mkdir(exist_ok=True)
    print_study("hearth", 91501, True)
    print_study("bracken", 91502, False)
