# SPDX-License-Identifier: MIT

import json
import sys
from math import cos, sin, tau
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

SOURCE = Path(__file__).resolve().parent
SWATCHES = json.loads((SOURCE / "solarized.json").read_text())["ansi"]
COLORS = {s["name"]: np.array(list(bytes.fromhex(s["srgb"][1:])), np.float32) for s in SWATCHES}
W, H = 2560, 1440
CX, CY, R = 1360, 665, 209
X = np.arange(W, dtype=np.float32)[None, :] - CX
Y = np.arange(H, dtype=np.float32)[:, None] - CY


def noise(rng, w, h):
    grid = rng.standard_normal((h, w), dtype=np.float32)
    return np.array(Image.fromarray(grid).resize((W, H), Image.Resampling.BICUBIC))


def tint(pixels, ink, strength):
    pixels += (ink - pixels) * np.clip(strength, 0, 1)[..., None]


def angular(rng, angle, count):
    knots = rng.standard_normal(count, dtype=np.float32)
    pos = angle * (count / tau)
    index = np.floor(pos).astype(np.int32)
    t = pos - np.floor(pos)
    return knots[index] + (knots[index + 1] - knots[index]) * t * t * (3 - 2 * t)


def sky(rng, dark):
    paper = COLORS["base03" if dark else "base3"]
    wash = COLORS["cyan" if dark else "yellow"]
    grain = noise(rng, 12, 8) + 0.55 * noise(rng, 39, 21) + 0.24 * noise(rng, 140, 87)
    band = np.exp(-((Y + X * 0.29) / 390) ** 2 - (X / 1160) ** 2)
    field = band * (0.82 + 0.10 * grain) + 0.05 * grain
    pixels = np.broadcast_to(paper, (H, W, 3)).copy()
    tint(pixels, wash, field * (0.27 if dark else 0.10))
    if dark:
        pixels *= 1 - 0.41 * np.clip((X / 1520) ** 2 + (Y / 950) ** 2, 0, 1)[..., None]
    else:
        tint(pixels, COLORS["base1"], 0.035 * (1.4 + grain - band))
    dots = Image.new("L", (W * 2, H * 2))
    draw = ImageDraw.Draw(dots)
    for _ in range(1700 if dark else 530):
        x, y = rng.uniform((0, 0), dots.size)
        s = rng.pareto(3.1)
        value = int(rng.uniform(50, 170))
        r = min(4.0, 0.5 + s)
        draw.ellipse((x - r, y - r, x + r, y + r), value)
        if s > 3:
            draw.line((x - 10, y, x + 10, y), value)
            draw.line((x, y - 11, x, y + 11), value)
    dust = np.asarray(dots.resize((W, H), Image.Resampling.LANCZOS), np.float32)
    tint(pixels, COLORS["base3" if dark else "base01"], dust / 255)
    return pixels


def orbit(pixels, dark, a, b, tilt, offset, phase, size, hue):
    c, s = cos(tilt), sin(tilt)
    x = (X * c + Y * s - offset) / a
    y = (Y * c - X * s) / b
    distance = (x * x + y * y - 1) / (2 * np.hypot(x / a, y / b) + 1e-9)
    ink = COLORS["base2" if dark else "base01"]
    fade = (0.33 if dark else 0.42) + 0.12 * np.cos(np.arctan2(y, x) * 2 - a)
    tint(pixels, ink, fade * np.maximum(0, 1.1 - abs(distance)))
    if a in (710, 1250):
        tint(pixels, ink, fade * np.maximum(0, 0.64 - abs(distance - 8)))
    u, v = offset + cos(phase) * a, sin(phase) * b
    return u * c - v * s, u * s + v * c, size, hue


def satellite(pixels, dark, x, y, r, hue):
    col, row = round(CX + x), round(CY + y)
    cols = slice(col - 4 * r, col + 4 * r)
    rows = slice(row - 4 * r, row + 4 * r)
    patch = pixels[rows, cols]
    u, v = (X[:, cols] - x) / r, (Y[rows] - y) / r
    dist = np.hypot(u, v)
    z = np.sqrt(np.maximum(0, 1 - dist**2))
    light = np.clip((-u * x - v * y) / np.hypot(x, y) + 0.38 * z, 0, 1)
    ink = COLORS[hue]
    shade = COLORS["base03"] * (0.64 if dark else 1.8)
    body = shade + (ink - shade) * light[..., None]
    tint(body, COLORS["base3"], np.maximum(0, light - 0.76) * 1.7)
    tint(patch, ink, 0.12 * np.exp(-dist**2 / 4))
    if hue != "orange":
        tint(patch, body, (1 - dist) * r + 0.5)
        return

    m, n = 0.93 * u - 0.37 * v, 0.37 * u + 0.93 * v
    latitude = n - 0.19 * z
    band = np.sin(23 * latitude) + np.sin(54 * latitude + 0.5)
    tint(body, COLORS["base3"], 0.12 * (band + 0.9) * light)
    circling = np.hypot(m, 4.2 * n)
    rings = np.exp(-((circling - 1.65) / 0.18) ** 2)
    rings += 0.72 * np.exp(-((circling - 1.99) / 0.08) ** 2)
    rings *= 0.48 + 0.26 * np.cos(34 * circling) + 0.15 * m
    tint(patch, body, (1 - dist) * r + 0.5)
    visible = (dist > 1) | (n > 0)
    tint(patch, COLORS["base3" if dark else "yellow"], visible * rings)


def corona(rng, pixels, dark, distance, angle):
    outside = np.maximum(0, distance - R)
    ray = angle + 0.00018 * outside * np.sin(2 * angle + 0.8)
    halo = 0.6 * angular(rng, ray, 20) + 0.28 * angular(rng, ray, 87)
    strands = 0.26 * angular(rng, ray, 380) + 0.18 * angular(rng, ray, 1120)
    wind = np.exp(-outside / (92 + 110 * np.cos(angle + 0.4) ** 4))
    stream = wind * (1.1 + halo + strands)
    tint(pixels, COLORS["cyan" if dark else "yellow"], stream * (0.36 if dark else 0.15))
    edge = np.exp(-outside / 34) * (1 + 0.42 * halo + strands)
    tint(pixels, COLORS["base2" if dark else "orange"], edge * (0.75 if dark else 0.17))
    rays = np.maximum(0, 0.96 - abs(np.sin(ray * 168)) * distance / 168)
    reach = 60 + 30 * np.cos(12 * angle) + 25 * angular(rng, ray, 430)
    lines = rays * np.clip((reach - outside) / 20, 0, 1)
    tint(pixels, COLORS["base3" if dark else "orange"], lines * (0.22 if dark else 0.55))


def disk(rng, pixels, dark, distance, angle):
    edge = distance - R
    d = np.maximum(0, -edge)
    rough = 0.52 * noise(rng, 80, 45) + 0.36 * noise(rng, 278, 172) + 0.26 * noise(rng, 1100, 620)
    if dark:
        body = COLORS["base03"] * (0.43 + 0.1 * Y / R + 0.016 * rough)[..., None]
        tint(pixels, COLORS["base3"], np.exp(-abs(edge) / 5.0))
        tint(pixels, body, 0.5 - edge)
        flash = np.hypot(X - R * cos(-0.72), Y - R * sin(-0.72))
        arc = np.exp(-abs(edge) / 3 - flash / 175)
        tint(pixels, COLORS["yellow"], 1.9 * arc + 0.48 * np.exp(-flash / 42))
        tint(pixels, COLORS["base3"], np.exp(-flash / 19) * 1.75 + 1.2 * arc)
    else:
        body = np.broadcast_to(COLORS["yellow"], pixels.shape).copy()
        shade = 0.50 + 0.43 * Y / R + 0.16 * rough
        tint(body, COLORS["orange"], shade + 0.18 * np.exp(-d / 16))
        tint(body, COLORS["base3"], np.clip(0.15 - 0.18 * Y / R + 0.09 * rough, 0, 1))
        lines = np.cos((Y - X * 0.11 + 0.00072 * X**2) * 1.5)
        tint(body, COLORS["orange"], np.clip(1.9 * lines - 1.0, 0, 1) * (0.24 + 0.15 * Y / R))
        for dx, dy, radius in [(-92, -76, 4), (-82, -80, 2), (-60, 62, 5), (-44, 68, 2), (-56, 67, 3)]:
            speck = np.hypot(X - dx, Y - dy) / radius + 0.21 * rough
            tint(body, COLORS["red"], 0.52 * np.exp(-0.4 * speck**2))
            tint(body, COLORS["base03"], 0.65 * np.exp(-2 * speck**2))
        tint(pixels, body, 0.5 - edge)
        tint(pixels, COLORS["base3"], 0.72 * np.maximum(0, 1 - abs(edge)))
    ring = np.maximum(0, 1 - abs(edge - 113))
    ticks = np.maximum(0, 1.08 - abs(np.sin(angle * 90)) * distance / 90)
    length = np.where(np.cos(angle * 36) > 0.99, 13, 5)
    ticks *= (edge > 116) & (edge < 116 + length)
    tint(pixels, COLORS["base2" if dark else "yellow"], (ring + ticks) * 0.5)


def study(seed, dark):
    rng = np.random.default_rng(seed)
    pixels = sky(rng, dark)
    distance = np.hypot(X, Y)
    angle = np.arctan2(Y, X)
    bodies = [
        orbit(pixels, dark, 494, 135, -0.30, 32, -0.37, 12, "base2"),
        orbit(pixels, dark, 710, 248, -0.30, -48, 2.52, 45, "orange"),
        orbit(pixels, dark, 962, 388, -0.30, -78, 0.61, 24, "cyan"),
        orbit(pixels, dark, 1250, 507, -0.30, -129, -2.50, 19, "yellow"),
    ]
    corona(rng, pixels, dark, distance, angle)
    disk(rng, pixels, dark, distance, angle)
    for body in bodies:
        satellite(pixels, dark, *body)
    pixels += rng.standard_normal((H, W, 1), dtype=np.float32) * 1.85
    return Image.fromarray(np.uint8(np.clip(pixels + 0.5, 0, 255)))


def main():
    folder = Path(sys.argv[1]) if len(sys.argv) > 1 else SOURCE.parent / "wallpapers"
    folder.mkdir(parents=True, exist_ok=True)
    for name, seed, dark in [("totality", 91901, True), ("photosphere", 91902, False)]:
        study(seed, dark).save(folder / f"{name}.webp", quality=89, method=6)


if __name__ == "__main__":
    main()
