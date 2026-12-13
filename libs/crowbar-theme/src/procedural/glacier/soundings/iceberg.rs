// SPDX-License-Identifier: MIT

use super::super::super::{color::unit, field::filled};
use super::super::{Field, Frame, HEIGHT, Rgb, Study, facets::Facets, glow, layers, noise, ramp, terrain::shear, x, y};

fn iceberg(frame: Frame<'_>) -> Option<Facets<'_>> {
    let mut ice = Facets::new(frame)?;
    let (summit, saddle, spur) = ((1474, 263), (1234, 388), (1120, 366));
    let (foot, tip) = ((1345, 650), (1160, 1230));
    ice.plane(
        172,
        [
            (636, 650),
            (717, 566),
            (926, 498),
            saddle,
            summit,
            (1664, 518),
            (1933, 593),
            (2005, 673),
            (1840, 942),
            (1503, 999),
            tip,
            (782, 973),
        ],
    )?;
    ice.plane(172, [(926, 498), spur, saddle])?;
    ice.plane(172, [(1664, 518), (1793, 488), (1933, 593)])?;
    ice.plane(220, [(665, 655), (926, 498), (845, 643)])?;
    ice.plane(247, [(824, 650), (926, 498), spur, (1032, 505), (970, 660)])?;
    ice.plane(131, [(974, 660), (1032, 505), spur, (1186, 660)])?;
    ice.plane(69, [spur, saddle, (1227, 658), (1154, 558)])?;
    ice.plane(224, [(1090, 638), (1182, 411), saddle, summit, foot])?;
    ice.plane(185, [(1070, 641), (1343, 434), summit, foot])?;
    ice.plane(244, [(1295, 577), summit, (1406, 652), (1230, 667)])?;
    ice.plane(92, [summit, (1618, 418), (1726, 655), foot])?;
    ice.plane(51, [summit, (1522, 460), (1477, 634), foot])?;
    ice.plane(126, [(1618, 418), (1680, 563), (1548, 645)])?;
    ice.plane(213, [(1562, 655), (1694, 527), (1793, 488), (1722, 672)])?;
    ice.plane(102, [(1793, 488), (1933, 593), (2005, 673), (1706, 663)])?;
    ice.plane(90, [(689, 646), (866, 642), (1025, 1133), (771, 930)])?;
    ice.plane(219, [(845, 643), (970, 660), (1079, 972)])?;
    ice.plane(118, [(970, 647), (1222, 644), tip, (1041, 1050)])?;
    ice.plane(210, [(1222, 644), foot, tip])?;
    ice.plane(58, [foot, (1720, 646), (1583, 1045), tip])?;
    ice.plane(114, [foot, (1413, 646), (1472, 845), tip])?;
    ice.plane(160, [(1720, 646), (1955, 683), (1720, 959), (1480, 1080)])?;
    ice.plane(68, [(1920, 643), (2026, 695), (1819, 972), (1660, 1004)])?;
    ice.plane(130, [(760, 922), (1111, 1090), tip, (882, 1082)])?;
    ice.plane(99, [(1111, 1090), (1472, 845), (1348, 1155), tip])?;
    Some(ice)
}

#[derive(Clone, Copy, Default)]
struct Face {
    value: u8,
    ridge: f32,
    chisel: f32,
    dy: f32,
    top: Option<f32>,
}

pub(super) struct Iceberg<'a> {
    frame: &'a Frame<'a>,
    columns: &'a Frame<'a>,
    facets: Facets<'a>,
    left: usize,
    top: usize,
    chisel: Field<'a>,
    horizontal: Field<'a>,
    vertical: Field<'a>,
    grooves: Field<'a>,
    strata: Field<'a>,
    light: Field<'a>,
    history: Vec<u8>,
    faces: Vec<Face>,
    lines: Vec<f32>,
}

impl<'a> Iceberg<'a> {
    pub(super) fn new<'b: 'a>(frame: &'a Frame<'a>, columns: &'a Frame<'a>, study: &mut Study<'b>) -> Option<Self> {
        let scale = frame.full_height / HEIGHT;
        let left = ((frame.full_width - frame.width as f32) * 0.5).min((64.0 * scale).ceil()) as usize;
        let top = ((frame.full_height - frame.height as f32) * 0.5).min((112.0 * scale).ceil()) as usize;
        let facets = iceberg(Frame {
            width: frame.width + left * 2,
            height: frame.height + top * 2,
            ..*frame
        })?;
        let lag = (2.0 * scale).round().max(1.0) as usize;
        Some(Self {
            frame,
            columns,
            facets,
            left,
            top,
            chisel: noise(study, 123, 12, 5)?,
            horizontal: noise(study, 20, 9, 5)?,
            vertical: noise(study, 36, 17, 5)?,
            grooves: study.field_at(columns, layers(440, 19, 3))?,
            strata: noise(study, 12, 5, 4)?,
            light: noise(study, 12, 6, 4)?,
            history: filled(frame.width * lag, 0)?,
            faces: filled(frame.width, Face::default())?,
            lines: filled(frame.width, 0.0)?,
        })
    }

    pub(super) fn displace(&mut self, row: usize, water: &[super::Water]) -> Option<bool> {
        let frame = self.frame;
        let y = y(frame, row);
        if !(190.0..=1310.0).contains(&y) {
            return Some(false);
        }
        let scale = frame.full_height / HEIGHT;
        let chisel = self.chisel.row(row)?;
        let horizontal = self.horizontal.row(row)?;
        let vertical = self.vertical.row(row)?;
        let start = row * frame.width % self.history.len();
        let mut visible = false;
        for (col, face) in self.faces.iter_mut().enumerate() {
            let dx = 6.0 * horizontal[col] + 1.6 * chisel[col];
            let dy = 6.0 * vertical[col];
            let distance = water[col].distance;
            let shift = if distance > 0.0 { 65.0 } else { -50.0 };
            let ix = ((col + self.left) as f32 + dx * scale) as usize;
            let displaced = (row + self.top) as f32 + dy * scale;
            let iy = (displaced + shift * (-distance.abs() / 84.0).exp() * scale) as usize;
            let value = self.facets.at(
                ix.min(frame.width + self.left * 2 - 1),
                iy.min(frame.height + self.top * 2 - 1),
            );
            let above = std::mem::replace(&mut self.history[start + col], value);
            face.value = value;
            self.lines[col] = x(frame, col) + y * 0.54 + dx;
            if value > 0 {
                visible = true;
                face.top.get_or_insert(if row == 0 { 0.0 } else { y });
                face.ridge = (unit(value) - unit(above)).max(0.0);
                face.chisel = chisel[col];
                face.dy = dy;
            }
        }
        Some(visible)
    }

    pub(super) fn shade(&mut self, row: usize, ice: &mut [Option<Rgb>]) -> Option<()> {
        let frame = self.frame;
        let y = y(frame, row);
        shear(self.columns, &mut self.grooves, row, &mut self.lines)?;
        let left = (self.columns.width - frame.width) / 2;
        let grooves = self.grooves.span(row, left..left + frame.width)?;
        let strata = self.strata.row(row)?;
        let light = self.light.row(row)?;
        for (col, face) in self.faces.iter().enumerate() {
            if face.value == 0 {
                continue;
            }
            let x = x(frame, col);
            let lines = self.lines[col];
            let grain = 0.027 * lines + 0.044 * face.chisel + 0.026 * grooves[col];
            let cracks = (lines.abs() - 1.36).max(0.0) * 0.08;
            let band = (0.081 * (y + 0.26 * x + face.dy) + strata[col]).cos();
            let mut t = 0.77 * unit(face.value) + grain - cracks + face.ridge * 0.44 + 0.015 * band;
            t += 0.059 * light[col] + 0.056 * (x / 75.0 + y / 193.0).sin();
            t += 0.16 * glow(x, y, 1280.0, 341.0, 425.0, 184.0) + 0.09 * glow(x, y, 1488.0, 590.0, 160.0, 155.0);
            t += 0.25 * (-(y - face.top?).abs() / 21.0).exp();
            ice[col] = Some(ramp(t, &[0x061839, 0x074078, 0x157eae, 0x55cedd, 0xb6eef6, 0xf6ffff]));
        }
        Some(())
    }
}
