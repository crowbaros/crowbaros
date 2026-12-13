// SPDX-License-Identifier: MIT

use super::{Frame, Random, clamp, shape};
use crate::procedural::field::filled;

const CORNERS: [(i32, i32); 6] = [(0, -2), (1, -1), (1, 1), (0, 2), (-1, 1), (-1, -1)];

fn project(i: i32, j: i32, height: f64, (dx, dy): (f64, f64)) -> (f64, f64) {
    let a = (0.866 * f64::from(i) + dx) * 0.115;
    let b = (0.5 * f64::from(j) + dy) * 0.115;
    let u = 0.97 * a - 0.245 * b;
    let v = 0.245 * a + 0.97 * b;
    let scale = 1.0 / (1.0 - 0.39 * v);
    (
        0.395 + (9.0 / 16.0) * u * scale,
        0.502 + 0.038 + (0.55 * v - height) * scale,
    )
}

#[derive(Clone, Copy, Default)]
pub(super) struct Facet {
    top: f32,
    slope: f32,
    level: f32,
    pub(super) side: f32,
    pub(super) tone: f32,
}

impl Facet {
    pub(super) fn cap(self) -> bool {
        self.side <= 0.0
    }

    pub(super) fn depth(self, x: f32, y: f32) -> f32 {
        (y - self.top - self.slope * x).max(0.0)
    }

    fn altitude(self, x: f32, y: f32) -> f32 {
        if self.cap() {
            self.level
        } else {
            self.level - self.depth(x, y)
        }
    }
}

pub(super) struct Columns {
    pub(super) ids: Vec<u16>,
    facets: Vec<Facet>,
    offsets: [(usize, f32); 3],
}

impl Columns {
    pub(super) fn new(frame: &Frame<'_>, rng: &mut Random) -> Option<Self> {
        let mut columns = Self {
            ids: frame.plane(0)?,
            facets: filled(1, Facet::default())?,
            offsets: [0.012, 0.04, 0.087]
                .map(|offset| ((offset * frame.full_height).round_ties_even() as usize, offset)),
        };
        let mut jitter = Vec::new();
        jitter.try_reserve_exact(100 * 100).ok()?;
        for _ in 0..100 {
            frame.check()?;
            jitter.extend((0..100).map(|_| (0.34 * rng.uniform() - 0.17, 0.34 * rng.uniform() - 0.17)));
        }
        let mut grid = Vec::new();
        grid.try_reserve_exact(26 * 23).ok()?;
        for row in -15_i32..=10 {
            for col in -11..=11 {
                let (i, j) = (2 * col + row.rem_euclid(2), 3 * row);
                let (x, y) = project(i, j, 0.0, (0.0, 0.0));
                grid.push((i, j, x, y));
            }
        }
        grid.sort_unstable_by(|a, b| a.3.total_cmp(&b.3).then(a.1.cmp(&b.1)).then(a.0.cmp(&b.0)));
        for (i, j, x, y) in grid {
            frame.check()?;
            let mut h = 0.064 * (9.0 * x + 5.0 * y).sin() + 0.065 * (9.0 * y - 5.0 * x).cos() + 0.058 * rng.normal64();
            if (i, j) == (0, 0) {
                h = 0.038;
            }
            let cap = Facet {
                top: (y - h) as f32,
                level: h as f32,
                tone: (0.7 + 0.53 * rng.uniform()) as f32,
                ..Facet::default()
            };
            let corners = CORNERS.map(|(di, dj)| {
                let (i, j) = (i + di, j + dj);
                let k = i.rem_euclid(100) * 100 + j.rem_euclid(100);
                project(i, j, h, jitter[k as usize])
            });
            for n in 0..6 {
                let (x1, y1) = corners[n];
                let (x2, y2) = corners[(n + 1) % 6];
                if x1 > x2 {
                    let slope = (y2 - y1) / (x2 - x1);
                    let side = Facet {
                        top: (y1 - x1 * slope) as f32,
                        slope: slope as f32,
                        side: (0.48 + 0.3 * slope.tanh()) as f32,
                        ..cap
                    };
                    columns.draw(frame, [(x1, y1), (x2, y2), (x2, 2.0), (x1, 2.0)], side)?;
                }
            }
            columns.draw(frame, corners, cap)?;
        }
        Some(columns)
    }

    fn draw<const N: usize>(&mut self, frame: &Frame<'_>, points: [(f64, f64); N], face: Facet) -> Option<()> {
        let vertices = points.map(|(x, y)| {
            let (col, row) = frame.project(x, y);
            (col.round_ties_even() as i32, row.round_ties_even() as i32)
        });
        let id = u16::try_from(self.facets.len()).ok()?;
        self.facets.try_reserve(1).ok()?;
        self.facets.push(face);
        shape::fill_convex(frame, &mut self.ids, &vertices, id)
    }

    pub(super) fn face(&self, offset: usize) -> Facet {
        self.facets[usize::from(self.ids[offset])]
    }

    pub(super) fn shade(&self, frame: &Frame<'_>, col: usize, row: usize) -> f32 {
        let altitude = |x, y| self.face(y * frame.width + x).altitude(frame.x(x), frame.y(y));
        let center = altitude(col, row);
        let mut occlusion = 0.0;
        for (delta, offset) in self.offsets {
            for (x, y) in [
                (col, row.saturating_sub(delta)),
                (col, (row + delta).min(frame.height - 1)),
                (col.saturating_sub(delta), row),
                ((col + delta).min(frame.width - 1), row),
            ] {
                occlusion += clamp((altitude(x, y) - center) / offset);
            }
        }
        (-0.21 * occlusion).exp()
    }
}
