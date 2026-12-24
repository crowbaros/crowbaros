# SPDX-License-Identifier: MIT
"""Render the original Nullkeel backgrounds with Pycairo."""

from math import pi, sin
from pathlib import Path

import cairo


THEMES = Path(__file__).resolve().parents[2] / "base/desktop/themes"


def rgb(hex_color):
    return tuple(value / 255 for value in bytes.fromhex(hex_color))


def vane(ctx, x, y, angle, length, width, paper, ink, spine):
    ctx.save()
    ctx.translate(x, y)
    ctx.rotate(angle)
    ctx.move_to(0, 0)
    ctx.curve_to(length * .35, -width * 1.15, length * .76, -width * .80, length, 0)
    ctx.curve_to(length * .70, width * .22, length * .48, width * 1.35, 0, 0)
    ctx.close_path()
    ctx.clip()
    shade = cairo.LinearGradient(0, -width, 0, width)
    shade.add_color_stop_rgb(0, *paper)
    shade.add_color_stop_rgb(1, *ink)
    ctx.set_source(shade)
    ctx.paint()
    for i in range(230):
        t = i / 229
        base = t * length
        bend = sin(t * pi) * width
        for side in [-1, 1]:
            ctx.move_to(base, -.10 * bend)
            reach = length * (.12 + .20 * t)
            edge = side * width
            ctx.curve_to(base + reach * .45, edge * .11 - .10 * bend,
                         base + reach * .8, edge * .8, base + reach, edge)
            ctx.set_source_rgba(*paper, .25 + .18 * sin(i * .23))
            ctx.set_line_width(1 + .35 * sin(i * .57))
            ctx.stroke()
    ctx.move_to(0, 0)
    ctx.curve_to(length / 3, -width * .13, 2 * length / 3, -width * .13, length, 0)
    ctx.set_source_rgb(*spine)
    ctx.set_line_width(3)
    ctx.stroke()
    ctx.restore()


def study(variant, filename, ground, ink, accent, tilt):
    surface = cairo.ImageSurface(cairo.FORMAT_RGB24, 2560, 1440)
    ctx = cairo.Context(surface)
    ctx.set_source_rgb(*rgb(ground))
    ctx.paint()
    for i in (0, 1, 2, 7, 6, 5, 4, 3):
        vane(ctx, 840 + i * 170, 1700 + i * 20, tilt + i * .069,
             2000 - i * 56, 485 - i * 14, rgb(ground), rgb(ink),
             rgb(accent if i == 3 else ground))
    folder = THEMES / f"nullkeel-{variant}" / "backgrounds"
    folder.mkdir(exist_ok=True)
    surface.write_to_png(str(folder / filename))


def plain(theme, filename, ground):
    surface = cairo.ImageSurface(cairo.FORMAT_RGB24, 1920, 1080)
    ctx = cairo.Context(surface)
    ctx.set_source_rgb(*rgb(ground))
    ctx.paint()
    folder = THEMES / theme / "backgrounds"
    folder.mkdir(exist_ok=True)
    surface.write_to_png(str(folder / filename))


if __name__ == "__main__":
    plain("nullkeel-black", "black.png", "000000")
    plain("high-contrast-dark", "black.png", "000000")
    plain("high-contrast-light", "white.png", "ffffff")
    study("light", "hoarfrost.png", "eaf2f6", "87aebf", "086a78", -1.17)
    study("paper", "rag-paper.png", "f6f3eb", "b7a88c", "14645f", -1.24)
    study("mono", "silverpoint.png", "090909", "484848", "c0c0c0", -1.29)
