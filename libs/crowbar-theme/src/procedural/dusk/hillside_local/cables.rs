// SPDX-License-Identifier: MIT

use super::Drawing;

const STEEL: u32 = 0x232340;

fn height(x: f64) -> f64 {
    181.0 + 0.324 * x - 0.000083 * x * x
}

pub(super) fn draw(draw: &mut Drawing<'_>) -> Option<()> {
    for (lift, width) in [(0.0, 6), (-9.0, 3), (-54.0, 3)] {
        let point = |x: f64| (2.0 * x, 2.0 * (height(x) + lift * (1.0 - x / 3200.0)));
        let mut last = point(0.0);
        for x in (4..=2560).step_by(4) {
            if x % 128 == 0 {
                draw.frame.check()?;
            }
            let next = point(f64::from(x));
            draw.line(last, next, width, STEEL)?;
            last = next;
        }
    }
    car(draw, 1527.0, 0.47)?;
    car(draw, 978.0, 1.0)
}

fn car(draw: &mut Drawing<'_>, center: f64, scale: f64) -> Option<()> {
    let project = |x: f64, y: f64| (2.0 * (center + x * scale), 2.0 * (height(center) + y * scale));
    let point = |x: i32, y: i32| project(f64::from(x), f64::from(y));
    let panel = |(x, y)| point(x, y);
    for x in (-20..23).step_by(10) {
        let x = f64::from(x);
        let y = (0.324 - 0.000166 * center) * x;
        draw.ellipse(project(x - 4.0, y - 5.0), project(x + 4.0, y + 3.0), STEEL)?;
    }
    draw.line(point(-22, -2), point(20, 5), (11.0 * scale) as i32, STEEL)?;
    for segment in [(0, 0), (0, 22), (-12, 35), (-12, 59)].map(panel).windows(2) {
        draw.line(segment[0], segment[1], (10.0 * scale) as i32, STEEL)?;
    }
    draw.panel([(-12, 32), (18, 58), (-12, 52)].map(panel), STEEL)?;
    draw.panel(
        [
            (-61, 57),
            (-37, 51),
            (44, 51),
            (66, 61),
            (73, 88),
            (63, 137),
            (42, 146),
            (-44, 146),
            (-63, 132),
            (-69, 85),
        ]
        .map(panel),
        STEEL,
    )?;
    draw.panel([(-58, 60), (40, 55), (67, 65), (-15, 65)].map(panel), 0x393452)?;
    draw.silhouette(
        &[(-62, 63), (-10, 64), (66, 63), (66, 66), (-62, 66)].map(panel),
        0xad7483,
    )?;
    draw.panel(
        [(-59, 69), (31, 69), (35, 85), (32, 109), (-60, 109), (-64, 86)].map(panel),
        0xffce95,
    )?;
    draw.panel(
        [(37, 69), (60, 70), (66, 87), (61, 105), (38, 108), (40, 86)].map(panel),
        0xcc8780,
    )?;
    draw.panel(
        [(-60, 114), (31, 114), (28, 139), (-46, 139), (-58, 131)].map(panel),
        0x534366,
    )?;
    draw.panel([(-57, 71), (-39, 71), (-60, 94), (-62, 86)].map(panel), 0xffdfae)?;
    draw.panel([(-12, 71), (8, 71), (-12, 93)].map(panel), 0xffe0ad)?;
    let riders: &[_] = if scale > 0.5 {
        &[(-49, 90, 1), (-29, 95, 1), (20, 87, -1)]
    } else {
        &[(-3, 91, -1), (19, 89, -1)]
    };
    let shadow = 0x5b4358;
    for &(x, y, look) in riders {
        draw.ellipse(point(x - 4, y - 5), point(x + 4, y + 5), shadow)?;
        draw.panel(
            [(x + 3 * look, y - 2), (x + 6 * look, y + 2), (x + 3 * look, y + 3)].map(panel),
            shadow,
        )?;
        draw.panel(
            [
                (x - 10, 110),
                (x - 8, y + 9),
                (x - 2, y + 5),
                (x - 2, y + 3),
                (x + 2, y + 3),
                (x + 2, y + 6),
                (x + 7, y + 8),
                (x + 10, 110),
            ]
            .map(panel),
            shadow,
        )?;
    }
    for x in [-38, -15, 9, 49] {
        draw.line(point(x, 67), point(x, 111), ((8.0 * scale) as i32).max(2), STEEL)?;
    }
    draw.line(point(-54, 117), point(30, 117), (4.0 * scale) as i32, 0xc4828b)?;
    draw.line(point(-42, 141), point(35, 141), 2, 0x8b687a)?;
    for x in [-15, 9] {
        draw.line(point(x, 111), point(x, 140), 2, STEEL)?;
    }
    draw.ellipse(point(-55, 122), point(-51, 126), 0xff9577)?;
    draw.ellipse(point(21, 122), point(25, 126), 0xff9577)
}
