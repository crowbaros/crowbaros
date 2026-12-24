// SPDX-License-Identifier: MIT

use crate::{FONT_MONO, FONT_UI};
use crowbar_theme::typography::{Pairing, TextSize, Typography, Weight};
use gpui::{App, Font, FontId, FontWeight, Pixels, TextSystem, font, px};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typeface {
    pub family: &'static str,
    pub text_size: TextSize,
    /// The text size that line heights given in pixels follow.
    pub leading: TextSize,
    pub weight: Weight,
}

impl Typeface {
    pub(crate) const fn regular(family: &'static str) -> Self {
        Self {
            family,
            text_size: TextSize::DEFAULT,
            leading: TextSize::DEFAULT,
            weight: Weight::Regular,
        }
    }

    pub fn font(self) -> Font {
        let mut face = font(self.family);
        face.weight = self.weight();
        face
    }

    pub fn weight(self) -> FontWeight {
        match self.weight {
            Weight::Regular => FontWeight::NORMAL,
            Weight::Semibold => FontWeight::SEMIBOLD,
            Weight::Bold => FontWeight::BOLD,
        }
    }

    pub fn emphasis(self) -> FontWeight {
        if self.weight == Weight::Bold {
            FontWeight::BOLD
        } else {
            FontWeight::SEMIBOLD
        }
    }

    /// A size designed beside 13 px body text, at the person's text size.
    pub fn px(self, designed: f32) -> Pixels {
        px(self.text_size.scale(designed))
    }

    /// A line height designed beside 13 px body text, at the size this face's lines follow.
    pub fn line(self, designed: f32) -> Pixels {
        px(self.leading.scale(designed))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Family {
    name: &'static str,
    faces: [FontId; 3],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontBook(Arc<[Family]>);

impl gpui::Global for FontBook {}

impl FontBook {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// The fonts to draw, with the bundled family wherever the chosen one is not usable here.
    pub fn shown(&self, fonts: Typography) -> Typography {
        fonts.shown(|name| self.0.iter().any(|family| family.name == name))
    }

    pub fn weight_note(&self, name: &str) -> Option<&'static str> {
        let [regular, semibold, bold] = self.0.iter().find(|family| family.name == name)?.faces;
        match (regular == semibold, semibold == bold) {
            (true, true) => Some("All weights share one face"),
            (true, false) => Some("Regular and Semibold share a face"),
            (false, true) => Some("Semibold and Bold share a face"),
            (false, false) => None,
        }
    }

    pub(crate) fn load(cx: &mut App) {
        let text = cx.text_system().clone();
        let scan = cx.background_executor().spawn(async move { Self::scan(&text) });
        cx.spawn(async move |cx| {
            let book = scan.await;
            cx.update(|cx| {
                if Self::current(cx) != book {
                    cx.set_global(book);
                    cx.refresh_windows();
                }
            });
        })
        .detach();
    }

    fn scan(text: &TextSystem) -> Self {
        let names = text.all_font_names();
        let mut usable = Vec::new();
        for pairing in Pairing::ALL {
            let (interface, monospace) = pairing.families();
            for (family, mono) in [(interface.name(), false), (monospace.name(), true)] {
                if matches!(family, FONT_UI | FONT_MONO) || !names.iter().any(|name| name == family) {
                    continue;
                }
                let faces = [Weight::Regular, Weight::Semibold, Weight::Bold].map(|weight| {
                    let face = Typeface {
                        weight,
                        ..Typeface::regular(family)
                    };
                    checked_face(text, face.font(), mono)
                });
                if let [Some(regular), Some(semibold), Some(bold)] = faces {
                    usable.push(Family {
                        name: family,
                        faces: [regular, semibold, bold],
                    });
                }
            }
        }
        Self(usable.into())
    }
}

fn checked_face(text: &TextSystem, face: Font, mono: bool) -> Option<FontId> {
    let id = text.resolve_font(&face);
    if text
        .get_font_for_id(id)
        .is_none_or(|actual| actual.family != face.family)
        || text.units_per_em(id) == 0
    {
        return None;
    }
    let em = px(15.);
    let height = text.ascent(id, em) - text.descent(id, em);
    if !(px(10.)..=em * 1.5).contains(&height) {
        return None;
    }
    let zero = text.advance(id, em, '0').ok()?;
    (' '..='~')
        .chain("é·…".chars())
        .all(|ch| {
            text.advance(id, em, ch)
                .is_ok_and(|size| size.width > px(0.) && size.width <= px(30.) && (!mono || size.width == zero.width))
        })
        .then_some(id)
}
