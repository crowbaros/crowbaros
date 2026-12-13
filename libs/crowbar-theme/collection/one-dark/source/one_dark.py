# SPDX-License-Identifier: MIT

import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image


SOURCE = Path(__file__).parent
WIDTH, HEIGHT = 2560, 1440
CX, CY = 1360, 715
RADIUS = 257
ANGLE = np.deg2rad(18)
TILT = np.deg2rad(13)
COS, SIN = np.float32(np.cos(TILT)), np.float32(np.sin(TILT))


def mix(a, b, coverage):
    weight = np.asarray(coverage, dtype=np.float32).clip(0, 1)[..., None]
    return a + (b - a) * weight


def ramp(field, knots):
    positions, colors = zip(*knots)
    result = np.empty((*field.shape, 3), np.float32)
    for index, channel in enumerate(zip(*colors)):
        result[..., index] = np.interp(field, positions, channel)
    return result


def noise(rng, width, height, scale, layers):
    field = np.zeros((height, width), np.float32)
    for _ in range(layers):
        grid = rng.standard_normal((height // scale + 1, width // scale + 1), dtype=np.float32)
        layer = Image.fromarray(grid).resize((width, height), Image.Resampling.BICUBIC)
        field = 1.95 * field + np.asarray(layer)
        scale = max(1, scale // 2)
    return field * 1.95 ** (1 - layers)


def sky(rng, colors, day):
    x = (np.arange(WIDTH, dtype=np.float32)[None, :] - CX) / WIDTH
    y = (np.arange(HEIGHT, dtype=np.float32)[:, None] - CY) / WIDTH
    clouds = noise(rng, WIDTH, HEIGHT, 320, 7)
    radius = np.hypot(x - 0.06, y + 0.04)
    air = np.exp(-8 * radius) * (1 + 0.08 * clouds)
    base = colors["syntax-bg"]
    if day:
        field = mix(base, colors["hue-2"], (0.1 - 0.2 * y) - 0.16 * air + 0.009 * clouds)
        return mix(field, colors["hue-6-2"], 0.1 * (1 + 2 * y) * np.exp(-5 * np.abs(x + 0.28)))
    field = mix(base * 0.40, colors["syntax-accent"], 0.17 * air + 0.035 * clouds)
    field = mix(field, colors["hue-3"], 0.13 * np.exp(-24 * (y + 0.37 * x) ** 2) * (1 + 0.20 * clouds))
    field += colors["hue-2"] * (0.16 * np.exp(-44 * np.abs(radius - 0.05)))[..., None]
    stars = np.zeros((HEIGHT, WIDTH), np.float32)
    dist = np.arange(-5, 6, dtype=np.float32)
    squared = dist ** 2 + dist[:, None] ** 2
    for _ in range(1200):
        u, v = rng.integers([6, 6], [WIDTH - 6, HEIGHT - 6])
        strength = rng.random() ** 5
        dot = np.exp(-squared / (0.7 + 1.6 * strength ** 10))
        stars[v - 5:v + 6, u - 5:u + 6] = (0.10 + 0.85 * strength) * dot
    return mix(field, colors["mono-1"], stars)


def ring_profile(radius):
    radii = [
        1.24, 1.30, 1.48, 1.60, 1.67, 1.675, 1.69, 1.695, 1.82, 2.01, 2.03, 2.07,
        2.20, 2.235, 2.24, 2.34, 2.35, 2.55, 2.57, 2.58, 2.85, 2.86, 2.91, 2.93, 3.15
    ]
    opacity = [
        0, 0.06, 0.15, 0.27, 0.58, 0.20, 0.20, 0.68, 0.84, 0.90, 0.63, 0.82,
        0.93, 1, 0.02, 0.03, 0.60, 0.37, 0.10, 0.53, 0.76, 0.03, 0.02, 0.12, 0
    ]
    density = np.interp(radius, radii, opacity).astype(np.float32)
    for frequency, amount in [(51, 0.11), (103, 0.09), (228, 0.09), (411, 0.08)]:
        density *= 1 + amount * np.sin(frequency * radius + 3 * np.sin(13 * radius))
    for orbit, width in [(1.38, 0.004), (1.59, 0.006), (2.30, 0.006), (3.11, 0.008), (3.35, 0.003)]:
        density += 0.52 * np.exp(-((radius - orbit) / width) ** 2)
    return density


def rings(u, v):
    radius = np.hypot(u, v / SIN)
    half = 0.5 * np.hypot(u, v / SIN ** 2) / (RADIUS * np.maximum(0.01, radius))
    samples = np.linspace(0, 3.5, 32769)
    integral = np.cumsum(ring_profile(samples), dtype=np.float64) * samples[1]
    hi = np.interp(radius + half, samples, integral)
    lo = np.interp(radius - half, samples, integral)
    return ((hi - lo) / np.maximum(0.0001, 2 * half)).astype(np.float32)


def bands(rng, u, latitude, colors, day):
    size = u.shape[0]
    turbulence = noise(rng, size, size, 35, 5)
    flow = latitude + 0.011 * turbulence + 0.016 * np.sin(7 * u + 20 * latitude)
    fold = np.exp(-((u + 0.32) / 0.26) ** 2 - ((latitude - 0.45) / 0.10) ** 2)
    flow += 0.06 * fold * np.sin(11 * u - 40 * latitude)
    strata = 0.09 * turbulence + 0.045 * np.sin(flow * 163)
    for freq, amplitude in [(13, 0.25), (30, 0.13), (71, 0.07), (350, 0.025)]:
        strata += amplitude * np.sin(freq * flow + rng.uniform(0, 2 * np.pi))
    field = 0.46 + strata + 0.14 * np.sin(4 * latitude)
    return ramp(field, [
        (0, mix(colors["hue-3"], colors["hue-2"], 0.56)),
        (0.4, colors["hue-2"]),
        (0.68, colors["hue-1"]),
        (1, colors["syntax-bg"] if day else colors["syntax-illegal-fg"])
    ])


def sphere(image, cx, cy, radius, sun, colors, rng, day, moon=False):
    size = radius + 3
    patch = image[cy - size:cy + size, cx - size:cx + size]
    u, v = coordinates(size, size, radius, patch.shape)
    distance = np.hypot(u, v)
    z = np.sqrt(np.maximum(1 - distance ** 2, 0))
    latitude = -COS * v + SIN * z
    lit = sun[0] * u + sun[1] * v + sun[2] * z
    if moon:
        albedo = mix(colors["hue-5"], colors["hue-6-2"], 0.78)
        craters = noise(rng, size * 2, size * 2, 9, 4)
        albedo = mix(albedo, colors["syntax-illegal-fg"], (0.38 if day else 0.14) + 0.09 * craters)
    else:
        albedo = bands(rng, u, latitude, colors, day)
        travel = -latitude / (-COS * sun[1] + SIN * sun[2])
        shadow = rings(u + travel * sun[0], v + travel * sun[1])
        lit *= 1 - 0.88 * shadow * (travel > 0)
    dark = colors["mono-1"] if day else colors["syntax-bg"] * 0.26
    body = mix(dark, albedo, (0.17 if day else 0.112) + np.maximum(lit, 0) ** 0.72)
    bounce = colors["hue-6"] if moon else colors["hue-3"]
    if not moon:
        gleam = np.exp(-5 * np.abs(latitude + 0.08)) * np.maximum(0, -lit)
        body = mix(body, colors["hue-6-2"], 0.07 * gleam)
        if day:
            body = mix(body, colors["syntax-bg"], 0.28 * (lit + 0.3))
    body = mix(body, bounce, (0.13 if day else 0.075) * (1 - z) ** 2)
    rim = colors["hue-6-2"] if moon else colors["hue-2"]
    body = mix(body, rim, 0.66 * (1 - z) ** 3 * (lit + 0.25))
    body = mix(body, colors["syntax-illegal-fg"], (1 - z) ** 4 * lit * 1.5)
    patch[:] = mix(patch, body, 0.5 + (1 - distance) * radius)


def coordinates(cx, cy, radius, shape):
    x = (np.arange(shape[1], dtype=np.float32)[None, :] - cx) / radius
    y = (np.arange(shape[0], dtype=np.float32)[:, None] - cy) / radius
    c, s = np.float32(np.cos(ANGLE)), np.float32(np.sin(ANGLE))
    return c * x - s * y, s * x + c * y


def disk(image, sun, colors, day):
    u, v = coordinates(CX, CY, RADIUS, image.shape)
    radius = np.hypot(u, v / SIN)
    along = sun[0] * u + sun[1] * v + sun[2] * v * COS / SIN
    shadow = np.clip((1.03 - np.sqrt(np.maximum(0, radius ** 2 - along ** 2))) * 18, 0, 1) * (along < 0)
    visible = np.maximum(np.clip(0.5 + (np.hypot(u, v) - 1) * RADIUS, 0, 1), v > 0)
    dust = ramp(radius, [
        (1.30, colors["hue-3"]), (1.74, colors["hue-6"]), (2.08, colors["hue-6-2"]),
        (2.30, colors["mono-1"]), (2.43, colors["hue-1"]), (2.86, colors["hue-2"]),
        (3.10, colors["hue-3"])
    ])
    dust = mix(dust, colors["syntax-illegal-fg"], 0.26 if day else 0.15)
    backlight = np.maximum(0, along / np.maximum(radius, 0.01))
    dust = mix(dust, colors["syntax-illegal-fg"], 0.31 * backlight ** 3)
    dust *= (1 - 0.80 * shadow)[..., None]
    image[:] = mix(image, dust, (0.87 if day else 0.80) * rings(u, v) * visible)


def render(tone, title, seed, output):
    day = tone == "light"
    swatches = json.loads((SOURCE / "palette.json").read_text())["atom"][tone]["swatches"]
    colors = {name: np.array(tuple(bytes.fromhex(row[3][1:])), np.float32) for name, row in swatches.items()}
    rng = np.random.default_rng(seed)
    sun = np.array([0.5, -0.55, 0.62] if day else [0.69, -0.57, -0.32], np.float32)
    sun /= np.linalg.norm(sun)
    image = sky(rng, colors, day)
    sphere(image, CX, CY, RADIUS, sun, colors, rng, day)
    disk(image, sun, colors, day)
    sphere(image, 1064, 477, 39, sun, colors, rng, day, moon=True)
    image += rng.normal(0, 1.4, (HEIGHT, WIDTH, 1)).astype(np.float32)
    out = output / f"{title}.webp"
    Image.fromarray((image + 0.5).clip(0, 255).astype(np.uint8)).save(out, quality=90, method=6)


if __name__ == "__main__":
    output = Path(sys.argv[1]) if len(sys.argv) > 1 else SOURCE.parent / "wallpapers"
    output.mkdir(parents=True, exist_ok=True)
    render("dark", "nightside", 91801, output)
    render("light", "dayside", 91802, output)
