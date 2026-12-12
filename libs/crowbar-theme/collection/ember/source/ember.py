# SPDX-License-Identifier: MIT

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

WIDTH, HEIGHT = 2560, 1440
ICE = (73, 215, 232)
FROST = (216, 229, 236)


def clamp(t):
    return np.clip(t, 0, 1)


def smooth(a, b, t):
    t = clamp((t - a) / (b - a))
    return t * t * (3 - 2 * t)


def bell(t):
    return np.exp(-t * t)


def tint(rgb, strength):
    return np.array(rgb, dtype=np.float32) * strength[..., None]


def mix(a, b, strength):
    a, b = np.asarray(a, dtype=np.float32), np.asarray(b, dtype=np.float32)
    return a + (b - a) * strength[..., None]


def ramp(t, stops):
    levels, colors = zip(*stops)
    return np.stack([np.interp(t, levels, c).astype(np.float32) for c in zip(*colors)], axis=-1)


class Study:
    def __init__(self, seed):
        self.rng = np.random.default_rng(seed)
        self.x = (np.arange(WIDTH, dtype=np.float32)[None, :] + 0.5) / WIDTH
        self.y = (np.arange(HEIGHT, dtype=np.float32)[:, None] + 0.5) / HEIGHT

    def _field(self, scale, octaves, falloff, stretch=None):
        height = HEIGHT if stretch else 1
        field = np.zeros((height, WIDTH), dtype=np.float32)
        for i in range(octaves):
            frequency = scale * 2**i
            rows = frequency if stretch else 1
            cols = max(2, round(frequency * WIDTH / HEIGHT / stretch)) if stretch else frequency
            grid = self.rng.standard_normal((rows, cols), dtype=np.float32)
            layer = Image.fromarray(grid).resize((WIDTH, height), Image.Resampling.BICUBIC)
            field += np.asarray(layer) * falloff**i
        return field

    def noise(self, scale, octaves, falloff=0.55, stretch=1):
        return self._field(scale, octaves, falloff, stretch)

    def profile(self, scale, octaves, falloff=0.55):
        return self._field(scale, octaves, falloff)

    def plates(self, u, v):
        points = self.rng.uniform(0.04, 0.96, (64, 64, 2)).astype(np.float32)
        col, row = np.floor(u).astype(np.int32), np.floor(v).astype(np.int32)
        u, v = u - col.astype(np.float32), v - row.astype(np.float32)
        near = far = np.full_like(u, 10)
        for j in (-1, 0, 1):
            for i in (-1, 0, 1):
                shift = points[(row + j) % 64, (col + i) % 64]
                d = (u - i - shift[..., 0]) ** 2 + (v - j - shift[..., 1]) ** 2
                far = np.minimum(far, np.maximum(d, near))
                near = np.minimum(near, d)
        return np.sqrt(far) - np.sqrt(near)

    def render(self, paint):
        pixels = paint(self)
        grain = self.rng.standard_normal((HEIGHT, WIDTH), dtype=np.float32)
        return Image.fromarray(np.clip(pixels + grain[..., None] * 1.6 + 0.5, 0, 255).astype(np.uint8))


def bloom(mask, radius):
    gray = Image.fromarray((255 * clamp(mask)).astype(np.uint8))
    return np.asarray(gray.filter(ImageFilter.GaussianBlur(radius * HEIGHT)), dtype=np.float32) / 255


def open_vein(study):
    x, y = study.x, study.y
    stone = study.noise(5, 6, 0.62)
    folds = study.noise(26, 6, 0.68)
    grit = study.noise(135, 4, 0.72)
    u = 0.78 * x + 0.22 * (1 - y)
    v = y - 0.91 + 0.77 * x + 0.076 * np.sin(10 * u - 0.7) + 0.024 * np.sin(23 * u)
    bend = study.noise(8, 7, 0.58)
    v += 0.037 * bend + 0.005 * folds
    heat = bell((u - 0.61) / 0.23)
    width = 0.022 + 0.057 * heat + 0.017 * stone + 0.004 * folds
    depth = width - abs(v)
    cracks = study.plates(14 * x + 0.18 * stone + 0.016 * folds, 9 * y + 0.14 * bend + 0.009 * grit)
    lava = study.noise(17, 6, 0.57, 1.7)
    blocks = study.plates(35 * x + 0.5 * lava, 26 * y + 0.5 * bend + 0.17 * stone)
    seams = bell(cracks / 0.035)
    flint = study.noise(53, 5, 0.69)
    relief = 0.023 * stone + 0.007 * abs(folds) + 0.0012 * abs(flint) + 0.00058 * grit
    relief += 0.018 * smooth(0.0, 0.16, cracks) - 0.028 * smooth(-0.03, 0.025, depth)
    dy, dx = np.gradient(relief, 1 / HEIGHT)
    normal = (1 + dx * dx + dy * dy) ** -0.5
    light = clamp((0.23 + 0.28 * dx + 0.9 * dy) * normal)
    exposure = 0.1 + 0.90 * bell((v + 0.12) / 0.37)
    ash = (0.23 + 0.11 * stone + 0.04 * grit + 0.05 * flint + 0.84 * light**2) * exposure
    rock = tint((32, 36, 43), ash * (1 - 0.8 * seams)) + np.array((5, 5, 7), dtype=np.float32)
    light = clamp((0.4 - np.sign(v) * (0.9 * dy + 0.27 * dx)) * normal)
    rock += tint((119, 25, 4), bell(np.minimum(depth, 0) / 0.038) * (0.04 + light**2))
    pockets = smooth(0.25, 0.77, 1.7 * blocks + 0.56 * lava + 0.12 * flint - 2.6 * depth)
    surge = 0.05 * np.cos(176 * v + 2 * lava + 0.4 * folds)
    liquid = 0.51 + 0.31 * heat + 0.067 * folds + surge - 0.62 * pockets
    edge = depth + 0.013 * seams - 0.019 * pockets
    fire = smooth(-0.002, 0.003, edge)
    temperature = liquid * (0.54 + 0.46 * smooth(0, 0.048, edge))
    fissures = bell(cracks / 0.027) * clamp(0.82 + 0.29 * stone + 0.1 * grit + depth * 4.7)
    temperature = np.maximum(temperature * fire, 0.65 * fissures)
    molten = ramp(temperature, [
        (0.0, (0, 0, 0)), (0.13, (70, 3, 0)), (0.28, (180, 12, 1)),
        (0.45, (248, 41, 2)), (0.65, (255, 94, 6)), (0.84, (255, 169, 28)),
        (1.06, (255, 239, 137)),
    ])
    rock += tint((139, 20, 2), bloom(temperature, 0.052))
    rock += tint((45, 5, 1), bloom(fissures, 0.004))
    glow = tint((82, 27, 3), bloom(temperature, 0.008))
    return rock * (1 - 0.84 * fire[..., None]) + molten + glow


def sparks(study, cx, cy):
    droplets = Image.new("L", (WIDTH, HEIGHT))
    pen = ImageDraw.Draw(droplets)
    for _ in range(720):
        rise = min(0.125, study.rng.exponential(0.026))
        span = study.rng.normal(0, 0.026)
        start = cx + study.rng.normal(0, 0.007)
        t = study.rng.random()
        x = start + span * t
        y = cy - rise * 4 * t * (1 - t)
        energy = int(study.rng.uniform(70, 255))
        pen.line(
            (x * WIDTH, y * HEIGHT, (x + span * 0.012) * WIDTH, (y - rise * (1 - 2 * t) * 0.048) * HEIGHT),
            fill=energy, width=1 + (energy > 225),
        )
    return np.asarray(droplets, dtype=np.float32) / 255


def volcanic_sky(study, cx, cy, radial):
    x, y = study.x, study.y
    sky = ramp(y, [
        (0, (21, 23, 36)), (0.28, (58, 57, 78)), (0.46, (152, 102, 105)),
        (0.57, (255, 148, 90)), (0.68, (245, 142, 88)),
    ])
    haze = study.noise(8, 6, 0.57, 5)
    clouds = study.noise(5, 7, 0.57, 2)
    sky = sky + tint((9, 8, 7), haze * 0.75 + clouds)
    wind = study.noise(7, 7, 0.61)
    smoke = study.noise(16, 6, 0.6)
    distance = x - cx
    rise = np.maximum(0, cy - y)
    drift = distance + 1.2 * rise**1.35 + (0.01 + 0.065 * rise) * wind
    mass = abs(drift) / (0.025 + 0.37 * rise) + 0.27 * smoke + 0.15 * clouds
    plume = smooth(1.66, 0.5, mass) * smooth(cy + 0.02, cy - 0.03, y)
    ash = tint((17, 17, 23), 1.24 + 0.19 * smoke + 0.1 * wind)
    ash += tint((90, 28, 13), bell(rise / 0.19) * (0.66 + 0.3 * smoke + 0.2 * wind))
    sky = mix(sky, ash, plume)
    sky += tint((91, 11, 0), bell(radial / 0.19) * (0.9 + 0.17 * smoke))
    sky += tint((206, 45, 1), bell(radial / 0.085) * (0.87 + 0.29 * smoke))
    sky += tint((255, 91, 12), bell(radial / 0.031))
    droplets = sparks(study, cx, cy)
    sky += tint((240, 113, 29), droplets)
    sky += tint((172, 46, 3), bloom(droplets, 0.004))
    for i, color in enumerate([(144, 87, 84), (91, 60, 70), (54, 43, 57)]):
        ridge = 0.51 + 0.046 * i + 0.021 * study.profile(10 + i, 7, 0.53)
        ridge += 0.028 * np.sin(13 * x + i * 1.7) + (0.1 if i == 0 else -0.08) * (x - 0.5)
        mist = smooth(0.455 + i * 0.055, 0.635 + i * 0.041, y + 0.008 * haze)
        rocks = mix(color, (238, 127, 84), mist * 0.68)
        sky = mix(sky, rocks, smooth(-0.001, 0.001, y - ridge))

    return sky, haze, wind


def caldera(study):
    x, y = study.x, study.y
    cx, cy = 0.594, 0.36
    distance = x - cx
    radial = np.hypot(distance * 1.62, y - cy)
    sky, haze, wind = volcanic_sky(study, cx, cy, radial)
    slope = 0.414 * (1 - np.exp(-3.05 * np.maximum(abs(distance) - 0.016, 0)))
    lip = cy + slope + study.profile(42, 6, 0.59) * (0.0031 + 0.029 * slope)
    lip += slope * (0.056 * np.sin(41 * distance) + 0.042 * np.cos(29 * distance))
    base = y - cy
    grain = study.noise(81, 4, 0.66)
    erosion = study.noise(22, 6, 0.64)
    bearing = distance / np.maximum(base + 0.03, 0.028)
    flutes = bearing + 0.025 * erosion + 0.04 * wind
    rock = np.interp(flutes, np.linspace(-2, 2, WIDTH), study.profile(66, 5, 0.64)[0]).astype(np.float32)
    face = 0.28 + 0.1 * erosion + 0.14 * rock + 0.04 * grain
    face += smooth(0.2, 1.2, bearing) * (0.34 + 0.19 * rock + 0.11 * wind)
    cone = tint((38, 32, 41), face) + np.array((7, 7, 12), dtype=np.float32)
    cone += tint((53, 11, 2), bell(radial / 0.126) * (0.7 + 0.29 * rock))
    cone += tint((111, 56, 43), smooth(0.15, 0.36, base + 0.013 * haze) * 0.42)
    canvas = mix(sky, cone, smooth(-0.0008, 0.0008, y - lip))

    stream = np.zeros_like(wind)
    t = clamp(base / 0.295)
    for angle, length, width in [
        (-0.74, 0.76, 0.0008), (-0.54, 0.91, 0.0016), (-0.42, 1.32, 0.0032),
        (-0.33, 0.81, 0.0009), (-0.15, 0.62, 0.0012), (0.084, 0.93, 0.0016),
        (0.31, 0.66, 0.0008), (0.44, 0.46, 0.0014),
    ]:
        channel = distance - angle * base * (0.76 + 0.24 * t)
        channel += 0.009 * t * np.sin(t * 16 + angle * 18) + 0.004 * wind + 0.0021 * erosion
        fall = bell(channel / width) * smooth(length, length * 0.7, t)
        stream = np.maximum(stream, fall)
    stream *= smooth(-0.004, 0.002, y - lip)
    stream += 1.4 * bell((y - lip) / 0.005) * bell(distance / 0.022)

    shore = 0.653 + 0.007 * study.profile(8, 7, 0.61)
    plain = tint((19, 15, 19), 0.78 + 0.21 * haze + 0.11 * grain)
    plain += tint((39, 20, 19), bell((y - shore) / 0.073))
    valley = smooth(-0.014, 0.016, y - shore)
    canvas = mix(canvas, plain, valley)
    z = y - 0.653
    bend = 56 * z - 0.14 - 14 * z**2
    meander = 0.47 - 0.77 * z + (0.023 + z * 0.39) * np.sin(bend)
    bed = study.noise(63, 5, 0.62, 4)
    bank = abs(x - meander + 0.006 * haze + 0.005 * erosion + 0.004 * bed)
    width = np.maximum(0.004, 0.006 + 0.124 * z) * (1 + 1.4 * np.cos(bend)**2)
    flow = smooth(1.1, 0.53, bank / width)
    flow *= 1 - 0.86 * smooth(1.06, 1.91, 0.61 * grain + 0.54 * bed + 0.45 * erosion)
    braid = bank / width + 0.22 * wind + bed * 0.097
    flow += 0.73 * bell((braid - 1.51) / 0.17) * smooth(-0.35, 0.89, haze)
    plain_light = bell(bank / (width + 0.065)) * (0.71 + 0.31 * bed + 0.19 * grain)
    canvas += tint((32, 5, 0), plain_light * valley)
    stream = stream * (1 - valley) + flow * valley
    stream *= clamp(0.84 + 0.32 * grain + 0.22 * erosion)
    canvas += tint((201, 21, 1), smooth(0, 0.7, stream))
    canvas += tint((65, 92, 11), stream**2)
    canvas += tint((150, 37, 3), bloom(stream, 0.006))
    canvas += tint((180, 25, 2), bloom(stream, 0.036))

    for i, sign in enumerate((1, -1, 1)):
        crest = 0.807 + i * 0.105 - sign * 0.5 * (x - 0.5) + study.profile(8, 9, 0.6) * 0.016
        color = (15 - 5 * i, 14 - 4 * i, 22 - 7 * i)
        ridge = tint(color, 1.09 + 0.11 * wind + 0.11 * grain)
        rim = bell((y - crest) / 0.032) * bell((x - 0.46) / 0.135)
        ridge += tint((25, 5, 1), rim * smooth(0.925, 0.79, y) * (0.61 + 0.32 * grain + 0.22 * erosion))
        canvas = mix(canvas, ridge, smooth(-0.001, 0.001, y - crest))
    return canvas


def lava_glass(study):
    x, y = study.x, study.y
    u = 1.51 * (x - 0.52) + 0.56 * (y - 0.43)
    v = 0.99 * (y - 0.394) - 0.67 * (x - 0.48) + 0.086 * np.cos(1.42 + 5.2 * y - 2.5 * x)
    ripple = study.noise(6, 5, 0.48, 2)
    silk = study.noise(55, 4, 0.55, 3)
    canvas = tint((28, 29, 38), 0.22 + 0.91 * bell((u + 0.52) / 0.69) * bell((v + 0.46) / 0.28))
    for i, a in enumerate((0.14, 0.24, 0.46, 0.55, 0.78, 0.91, 1.03)):
        wave = 0.41 * np.tanh(3.1 * u - 1.72 + a * 3.0)
        wave -= 0.137 * np.sin(4.1 * u + 2.47 * a)
        edge = v - 1.44 * a + 0.763 + wave + 0.072 * np.cos(5.8 * a + 6.1 * u)
        edge += 0.00065 * ripple
        width = 0.147 + 0.069 * np.sin(3 * u + 1 + 5 * a)
        depth = np.maximum(edge, 0) / width
        gloss = np.cos(3.2 * u - i * 1.4 + 0.66 * depth)
        mirror = bell((depth - 0.91 - 0.34 * gloss) / 0.71) * (0.61 - 0.45 * gloss)
        reflection = bell((depth - 0.46 + 0.26 * gloss) / 0.1)
        glint = bell((depth - 0.038) / 0.013)
        glow = bell((u - 0.32 * np.sin(i * 2.14) + 0.009) / (0.23 + 0.13 * a))
        sheen = 0.5 + 0.5 * np.sin(8.91 * i + u * 6.5 + 0.07 * ripple)
        threads = (0.5 + 0.5 * np.sin(89 * depth**0.95 + 4.5 * gloss + 0.24 * ripple))**4
        ridge = tint((51, 51, 60), 0.09 + 0.52 * mirror + 0.5 * reflection * (1 - glow))
        ridge += tint((136, 142, 167), (0.19 + 0.41 * sheen) * (1 - glow) * np.exp(-depth * 8))
        ridge += tint((216, 27, 3), glow * np.exp(-depth * 3.5))
        ridge += tint((140, 112, 34), glow * glint)
        ridge += tint((127, 10, 4), glow * bell((depth - 0.43) / 0.092))
        ridge += tint((36, 28, 30), (mirror + 0.4 * glow) * threads * np.exp(-depth * 1.45))
        caustic = 0.85 * bell((depth - 0.14 - 0.13 * sheen) / 0.008) + 0.4 * bell((depth - 0.075) / 0.009)
        ridge += tint((127, 77, 36), caustic * glow**2)
        ridge += tint((17, 9, 7), silk * 0.07 + ripple * 0.13)
        canvas += tint((117, 11, 0), glow * bell(edge / 0.037))
        canvas = mix(canvas, ridge, smooth(-0.00089, 0.00089, edge))
    return canvas


def ash_isle(study):
    x, y = study.x, study.y
    horizon = 0.628
    sky = ramp(y, [
        (0, (191, 190, 192)), (0.31, (224, 221, 217)), (0.58, (248, 240, 230)),
        (horizon, (243, 234, 221)), (0.72, (226, 219, 211)), (1.0, (166, 164, 165)),
    ])
    veil = study.noise(8, 5, 0.54, 6)
    cloud = study.noise(3, 6, 0.46, 2)
    d = y - horizon
    wave = study.noise(162, 4, 0.64, 23)
    flecks = study.noise(375, 3, 0.67, 12)
    water = smooth(-0.0008, 0.0008, d)
    sketch = 4.3 * veil + 2.7 * cloud
    sketch += water * (2.5 + 7 * d) * (wave + 0.75 * flecks)
    sky = sky + tint((1, 1, 1), sketch)
    sky += tint((7, 6, 3), bell((x - 0.58) / 0.23))
    sun_x, sun_y = 0.565, 0.403
    disc = np.hypot((x - sun_x) * WIDTH / HEIGHT, y - sun_y)
    sun = mix((239, 60, 18), (250, 111, 65), smooth(-0.04, 0.04, y - sun_y))
    sky = mix(sky, sun, smooth(0.046, 0.0445, disc))
    glitter = bell((x - sun_x + 0.007 * wave) / (0.015 + 0.024 * abs(d)))
    sky = mix(sky, (252, 97, 45), water * glitter * smooth(0.46, 1.65, wave - 0.6 * flecks) * bell(d / 0.21))

    mist = study.noise(19, 5, 0.55, 9)
    for center, height in [(0.14, 0.066), (0.91, 0.045)]:
        coastline = horizon - height * (x - center) ** 2 * 5
        coastline += 0.008 * study.profile(22, 6)
        land = smooth(-0.0009, 0.0009, y - coastline) * smooth(0, 0.055, horizon - y + mist * 0.008)
        sky = mix(sky, (115, 109, 114), land * 0.16)

    rock_x = x + water * (0.0023 + 0.073 * d) * (wave + 0.4 * flecks)
    rock_y = horizon - abs(d) + water * (0.0025 + 0.095 * d) * (wave + flecks)
    erosion = study.noise(75, 4, 0.67, 0.38)
    columns = study.profile(279, 4, 0.74)
    rock_x += 0.00039 * erosion + 0.00058 * mist
    contour = [
        (0.19, 0.67), (0.22, 0.624), (0.25, 0.616), (0.268, 0.599),
        (0.292, 0.588), (0.323, 0.549), (0.341, 0.539), (0.349, 0.516),
        (0.364, 0.504), (0.381, 0.457), (0.388, 0.454), (0.394, 0.463),
        (0.402, 0.452), (0.415, 0.49), (0.428, 0.503), (0.438, 0.57),
        (0.443, 0.586), (0.456, 0.62), (0.46, 0.64),
        (0.474, 0.62), (0.478, 0.567), (0.483, 0.553), (0.486, 0.56),
        (0.495, 0.619), (0.51, 0.643), (0.529, 0.62), (0.562, 0.67),
    ]
    outline = np.interp(rock_x, *zip(*contour)).astype(np.float32)
    outline += study.profile(126, 5, 0.6) * 0.0031 + columns * 0.001
    arch = np.hypot((rock_x - 0.397) / 0.021, (rock_y - 0.632) / 0.069)
    arch += 0.011 * erosion + 0.017 * columns + 0.081 * np.sin(74 * rock_y + 99 * rock_x)
    mask = smooth(-0.001, 0.001, rock_y - outline) * smooth(0.98, 1.04, arch)
    basalt = study.noise(23, 4, 0.6, 0.22)
    rock = tint((24, 25, 29), 0.91 + 0.14 * columns + 0.12 * erosion + 0.11 * cloud + 0.22 * basalt)
    face = smooth(0.332, 0.421, rock_x) * smooth(0.608, 0.516, rock_y + 0.025 * columns)
    face *= smooth(-1.1, 1.1, columns + 0.7 * basalt + 0.48 * erosion)
    rock += tint((57, 31, 17), face * smooth(0.38, 0.436, rock_x))
    mask *= 1 - 0.37 * bell((rock_y - horizon + 0.004 * mist) / 0.018)
    mask *= 1 - water * (0.43 + 0.57 * smooth(0, 0.18, d))
    return mix(sky, rock, mask)


def basalt_columns(study, cx, cy):
    facets = Image.new("I", (WIDTH, HEIGHT))
    draw = ImageDraw.Draw(facets)
    data = [(0, 0, 0, 0, 0)]
    radius = 0.115
    corners = ((0, -2), (1, -1), (1, 1), (0, 2), (-1, 1), (-1, -1))
    offsets = study.rng.uniform(-0.17, 0.17, (100, 100, 2))

    def project(i, j, h, jitter=True):
        dx, dy = offsets[i, j] if jitter else (0, 0)
        a = (0.866 * i + dx) * radius
        b = (0.5 * j + dy) * radius
        u = 0.97 * a - 0.245 * b
        v = 0.245 * a + 0.97 * b
        scale = 1 / (1 - 0.39 * v)
        return cx + (HEIGHT / WIDTH) * u * scale, cy + 0.038 + (0.55 * v - h) * scale

    def facet(points, top, slope, side, tone, level):
        pixels = [(round(p * WIDTH), round(q * HEIGHT)) for p, q in points]
        draw.polygon(pixels, fill=len(data))
        data.append((top, slope, side, tone, level))

    grid = [(2 * col + row % 2, 3 * row) for row in range(-15, 11) for col in range(-11, 12)]
    for i, j in sorted(grid, key=lambda p: project(*p, 0, False)[1]):
        x, y = project(i, j, 0, False)
        h = 0.064 * np.sin(9 * x + 5 * y) + 0.065 * np.cos(9 * y - 5 * x)
        h += study.rng.normal(0, 0.058)
        if (i, j) == (0, 0):
            h = 0.038
        tone = study.rng.uniform(0.7, 1.23)
        cap = [project(i + di, j + dj, h) for di, dj in corners]
        for (x1, y1), (x2, y2) in zip(cap, cap[1:] + cap[:1]):
            if x1 > x2:
                slope = (y2 - y1) / (x2 - x1)
                side = 0.48 + 0.3 * np.tanh(slope)
                facet([(x1, y1), (x2, y2), (x2, 2), (x1, 2)], y1 - x1 * slope, slope, side, tone, h)
        facet(cap, y - h, 0, 0, tone, h)
    return np.asarray(facets), np.array(data, dtype=np.float32)


def blue_vent(study):
    x, y = study.x, study.y
    cx, cy = 0.395, 0.502
    facets, data = basalt_columns(study, cx, cy)
    mineral = study.noise(14, 6, 0.67)
    basalt = study.noise(62, 5, 0.62, 0.39)
    grit = study.noise(153, 4, 0.65)
    dx = np.arange(WIDTH) + np.rint(HEIGHT * (0.00087 * mineral + 0.00032 * grit)).astype(np.int32)
    dy = np.arange(HEIGHT)[:, None] + np.rint(HEIGHT * (0.00042 * basalt + 0.00031 * grit)).astype(np.int32)
    facets = facets[dy.clip(0, HEIGHT - 1), dx.clip(0, WIDTH - 1)]
    top, slope, side, tone, level = data[facets].transpose(2, 0, 1)
    cap = side == 0
    depth = np.maximum(y - top - slope * x, 0)
    altitude = np.where(cap, level, level - depth)
    occlusion = np.zeros_like(altitude)
    for offset in (0.012, 0.04, 0.087):
        delta = round(offset * HEIGHT)
        for axis in (0, 1):
            for sign in (-1, 1):
                indices = np.arange(altitude.shape[axis]) + sign * delta
                neighbor = np.take(altitude, indices, axis=axis, mode="clip")
                occlusion += clamp((neighbor - altitude) / offset)
    shade = np.exp(-occlusion * 0.21)
    rim = (facets != np.roll(facets, 1, axis=0)).astype(np.float32)
    rim += (facets != np.roll(facets, 1, axis=1)).astype(np.float32)
    rim[0, :] = rim[:, 0] = 0
    bevel = bloom(rim, 0.0014)
    joints = study.noise(5, 5, 0.51, 0.47)
    breaks = bell((joints + 0.09 * mineral) / 0.041) * smooth(-0.23, 1.31, mineral + 0.18 * grit)
    texture = 0.085 * mineral + 0.049 * grit + 0.035 * basalt - 0.29 * breaks
    relief = 0.0018 * abs(mineral) + 0.00045 * grit - 0.018 * bevel - 0.003 * breaks
    ny, nx = np.gradient(relief, 1 / HEIGHT)
    highlight = clamp((0.34 + 0.76 * nx + 0.61 * ny) / np.sqrt(1 + nx * nx + ny * ny))
    light = tone * np.where(cap, 1, side * np.exp(-depth * 4.2))
    surface = (0.75 + 0.68 * highlight**5 + texture) * light * shade
    canvas = tint((45, 46, 53), surface) + np.array((4, 4, 6), dtype=np.float32)
    canvas += tint((77, 79, 91), bevel * (0.65 + 1.93 * highlight**3 + texture) * light * shade)
    canvas += tint((16, 17, 22), (~cap) * (0.17 + 0.14 * basalt + 0.12 * mineral) * shade)
    fissure = y - 0.59 + (x - 0.45) * 0.32 + 0.085 * np.sin(10 * x)
    heat = bell(fissure / 0.078) * (0.83 + 0.24 * np.sin(14 * x))
    embers = heat * smooth(0.008, 0.12, depth) * (1 - 0.27 * side + 0.53 * texture) * (~cap)
    base = bloom(cap, 0.014)
    fire = embers * (0.51 + 2.47 * base)
    canvas += tint((246, 43, 3), fire)
    canvas += tint((90, 60, 5), fire**2)
    canvas += tint((194, 22, 2), heat * bevel * (0.58 + highlight))
    canvas += tint((179, 22, 2), bloom(fire, 0.038))
    distance = smooth(0.12, 0.47, abs(y - 0.513))
    lens = Image.fromarray(np.clip(canvas, 0, 255).astype(np.uint8))
    canvas = mix(canvas, lens.filter(ImageFilter.GaussianBlur(0.004 * HEIGHT)), distance)
    canvas *= (0.34 + 0.66 * bell((y - 0.54) / 0.36))[..., None]

    u = (x - cx) * WIDTH / HEIGHT
    radius = np.hypot(u, (y - cy) * 1.76)
    canvas += tint((22, 89, 108), bell(radius / 0.12) * (surface + bevel))
    height = (cy - y) / 0.111
    t = clamp(height)
    center = u + 0.016 * t**2 + 0.0055 * np.sin(10 * t) + 0.0028 * mineral
    flame = 0.016 * (1 - t) ** 0.84 * (1.07 + 0.07 * basalt + 0.14 * mineral)
    mask = smooth(-0.0005, 0.004, flame - abs(center)) * smooth(-0.024, 0.065, height)
    crack = bell((y - cy + 0.0016 * basalt + 0.0012 * mineral) / 0.002) * bell(u / 0.046)
    fringe = bell((abs(center) - 0.019 + 0.007 * np.sin(17 * t) + 0.002 * basalt) / 0.0036)
    fringe *= smooth(0.011, 0.11, height) * smooth(0.73, 0.26, height) * clamp(0.78 + 0.18 * mineral)
    mask = np.maximum(np.maximum(crack, mask * smooth(1.0, 0.95, t)), fringe)
    ice = mix(ICE, FROST, bell(center / 0.007) * smooth(0.69, 0.03, t))
    canvas += tint((9, 127, 149), bloom(mask, 0.016))
    return mix(canvas, ice, mask)


if __name__ == "__main__":
    output = Path(__file__).resolve().parents[1] / "wallpapers"
    output.mkdir(exist_ok=True)
    for name, seed, paint in [
        ("open-vein", 9101, open_vein),
        ("caldera", 9102, caldera),
        ("lava-glass", 9103, lava_glass),
        ("ash-isle", 9104, ash_isle),
        ("blue-vent", 9105, blue_vent),
    ]:
        image = Study(seed).render(paint)
        image.save(output / f"{name}.webp", quality=90, method=6)
