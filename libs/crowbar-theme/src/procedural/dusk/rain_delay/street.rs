// SPDX-License-Identifier: MIT

use super::{Color, Frame, HEIGHT, Random, WIDTH, bell, clamp, filled, resample};

fn color(value: u32) -> Color {
    let [_, r, g, b] = value.to_be_bytes();
    [r, g, b].map(f32::from)
}

struct Lamp {
    x: f32,
    y: f32,
    reach: f32,
    radius: f32,
    glow: Color,
    blur: f32,
}

impl Lamp {
    fn intensity(&self, x: f32, y: f32) -> f32 {
        let u = (x - self.x) / self.radius;
        let v = (y - self.y) / (self.radius * 1.07);
        let r2 = (u + v * (self.x - WIDTH * 0.5) * 0.00012).powi(2) + v * v;
        let r = r2.sqrt();
        let edge = clamp((1.0 - r) / self.blur + 0.5);
        let ring = 0.26 * bell((r - 0.91) / (0.06 + self.blur * 0.4));
        edge * (0.68 + 0.18 * r + ring) + 0.24 * (-2.3 * r2).exp()
    }
}

fn lamps(rng: &mut Random) -> [Lamp; 96] {
    let groups = [
        (230.0, 510.0, 87.0, 0x857bff, 0.32),
        (493.0, 830.0, 93.0, 0xff5e49, 0.59),
        (760.0, 745.0, 56.0, 0xffb978, 0.44),
        (1240.0, 810.0, 29.0, 0xc4abff, 0.35),
        (1620.0, 790.0, 52.0, 0xb69eff, 0.43),
        (1893.0, 598.0, 127.0, 0xbc96ff, 0.44),
        (2280.0, 765.0, 91.0, 0x697fff, 0.37),
        (2110.0, 935.0, 105.0, 0xffc68e, 0.55),
    ];
    std::array::from_fn(|i| {
        let (cx, cy, radius, tone, strength) = groups[i / 12];
        let x = (cx + rng.normal64() * (radius * 1.6)).trunc() as f32;
        let y = (cy + rng.normal64() * (radius * 1.3)).trunc() as f32;
        let radius = radius * (0.39 + 0.81 * rng.uniform());
        let amount = (strength * (0.28 + 0.72 * rng.uniform())) as f32;
        Lamp {
            x,
            y,
            reach: (radius * 1.6).floor() as f32 + 1.0,
            radius: radius as f32,
            glow: color(tone).map(|v| v * amount),
            blur: (0.11 + 0.53 * rng.uniform()) as f32,
        }
    })
}

#[derive(Clone, Copy, Default)]
struct Axis {
    position: f32,
    mask: u128,
    broad: [f32; 3],
    fine: [f32; 6],
    light: [f32; 3],
    focus: [f32; 2],
}

fn bands<const N: usize, const M: usize>(
    frame: &Frame<'_>,
    rng: &mut Random,
    columns: &mut [Axis],
    rows: &mut [Axis],
    values: impl Fn(&mut Axis) -> &mut [f32; N],
) -> Option<()> {
    for i in 0..N {
        let grid: [f32; M] = std::array::from_fn(|_| rng.normal());
        let samples = resample(frame, &grid, columns.len(), frame.full_width)?;
        for (column, value) in columns.iter_mut().zip(samples) {
            values(column)[i] = value;
        }
        let mut basis = [0.0; N];
        basis[i] = 1.0;
        let weights = resample(frame, &basis, rows.len(), frame.full_height)?;
        for (row, weight) in rows.iter_mut().zip(weights) {
            values(row)[i] = weight;
        }
    }
    Some(())
}

fn dot<const N: usize>(a: [f32; N], b: [f32; N]) -> f32 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

pub(super) struct Street {
    columns: Vec<Axis>,
    rows: Vec<Axis>,
    lamps: [Lamp; 96],
    gradient: Vec<Color>,
    pavement: Vec<Option<Color>>,
    band: std::ops::Range<usize>,
    pub(super) left: usize,
    pub(super) top: usize,
}

impl Street {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let left = ((frame.full_width - frame.width as f32) * 0.5).round() as usize;
        let top = ((frame.full_height - frame.height as f32) * 0.5).round() as usize;
        let mut columns = filled(frame.width + 2 * left, Axis::default())?;
        let mut rows = filled(frame.height + 2 * top, Axis::default())?;
        bands::<3, 29>(frame, rng, &mut columns, &mut rows, |a| &mut a.broad)?;
        let lamps = lamps(rng);
        bands::<6, 202>(frame, rng, &mut columns, &mut rows, |a| &mut a.fine)?;
        let step = HEIGHT / frame.full_height;
        let origin = |length: usize, size: f32| (size - length as f32 * step) * 0.5;
        let x0 = origin(columns.len(), WIDTH);
        let y0 = origin(rows.len(), HEIGHT);
        for (i, column) in columns.iter_mut().enumerate() {
            if i % 128 == 0 {
                frame.check()?;
            }
            let x = x0 + (i as f32 + 0.5) * step - 0.5;
            column.position = x;
            column.light = [
                bell((x - 1770.0) / 520.0),
                bell((x - 489.0) / 342.0),
                bell((x - 681.0) / 403.0),
            ];
            column.focus = [bell((x - 1600.0) / 1070.0), bell((x - 342.0) / 391.0)];
            for (k, lamp) in lamps.iter().enumerate() {
                if x >= lamp.x - lamp.reach && x < lamp.x + lamp.reach {
                    column.mask |= 1 << k;
                }
            }
        }
        let mut gradient = filled(rows.len(), [0.0; 3])?;
        for (i, row) in rows.iter_mut().enumerate() {
            if i % 128 == 0 {
                frame.check()?;
            }
            let y = y0 + (i as f32 + 0.5) * step - 0.5;
            row.position = y;
            row.light = [
                bell((y - 720.0) / 508.0),
                bell((y - 799.0) / 258.0),
                bell((y - 783.0) / 95.0),
            ];
            row.focus = [0.7 * bell((y - 626.0) / 703.0), 0.6 * bell((y - 641.0) / 521.0)];
            for (k, lamp) in lamps.iter().enumerate() {
                if y >= lamp.y - lamp.reach && y < lamp.y + lamp.reach {
                    row.mask |= 1 << k;
                }
            }
            let (a, b, t) = if y < 590.0 {
                (0x13152f, 0x343062, y / 590.0)
            } else if y < 920.0 {
                (0x343062, 0x201e40, (y - 590.0) / 330.0)
            } else {
                (0x201e40, 0x0e1226, (y - 920.0) / 520.0)
            };
            let (a, b) = (color(a), color(b));
            gradient[i] = std::array::from_fn(|c| a[c] + (b[c] - a[c]) * clamp(t));
        }
        let start = rows.partition_point(|row| row.position < 700.0).min(rows.len() - 1);
        let end = rows.partition_point(|row| row.position < 920.0).max(start + 1);
        Some(Self {
            pavement: filled(columns.len(), None)?,
            columns,
            rows,
            lamps,
            gradient,
            band: start..end,
            left,
            top,
        })
    }

    fn radiance(&self, col: usize, row: usize) -> Color {
        let x = &self.columns[col];
        let y = &self.rows[row];
        let coarse = dot(x.broad, y.broad) * 6.0;
        let fine = dot(x.fine, y.fine) * 1.3;
        let cool = x.light[0] * y.light[0];
        let warm = x.light[1] * y.light[1];
        let mut value: Color = std::array::from_fn(|c| {
            self.gradient[row][c] + coarse + color(0x432b59)[c] * cool + color(0x572134)[c] * warm
        });
        let mut active = x.mask & y.mask;
        while active != 0 {
            let lamp = &self.lamps[active.trailing_zeros() as usize];
            let light = lamp.intensity(x.position, y.position);
            for (v, tint) in value.iter_mut().zip(lamp.glow) {
                *v += tint * light;
            }
            active &= active - 1;
        }
        value.map(|v| v + fine)
    }

    pub(super) fn sample(&mut self, frame: &Frame<'_>, col: usize, row: usize) -> Option<Color> {
        let col = col.min(self.columns.len() - 1);
        let row = row.min(self.rows.len() - 1);
        let y = self.rows[row].position;
        let mut value = self.radiance(col, row);
        if y > 893.0 {
            let reflected = if let Some(average) = self.pavement[col] {
                average
            } else {
                frame.check()?;
                let mut sum = [0.0; 3];
                for i in self.band.clone() {
                    for (total, light) in sum.iter_mut().zip(self.radiance(col, i)) {
                        *total += light;
                    }
                }
                let average = sum.map(|v| v / self.band.len() as f32);
                self.pavement[col] = Some(average);
                average
            };
            let pavement = clamp((y - 893.0) / 427.0) * bell((y - 1023.0) / 338.0);
            for (v, light) in value.iter_mut().zip(reflected) {
                *v += light * pavement * 0.57;
            }
        }
        let flare = self.columns[col].light[2] * self.rows[row].light[2];
        Some(std::array::from_fn(|c| {
            let intensity = value[c] + flare * color(0x472310)[c];
            311.0 * (1.0 - (-intensity / 269.0).exp())
        }))
    }

    pub(super) fn focus(&self, col: usize, row: usize) -> f32 {
        0.28 + dot(self.columns[self.left + col].focus, self.rows[self.top + row].focus)
    }
}
