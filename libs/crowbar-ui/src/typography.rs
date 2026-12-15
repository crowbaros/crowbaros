// SPDX-License-Identifier: MIT

use crate::{FONT_MONO, FONT_UI};
use crowbar_theme::typography::{Pairing, ResolvedFonts, Size, Typography, Weight};
use gpui::{App, Font, FontWeight, Pixels, TextSystem, font, px};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Typeface {
    pub family: &'static str,
    pub size: Size,
    pub weight: Weight,
}

impl Typeface {
    pub(crate) const fn regular(family: &'static str) -> Self {
        Self {
            family,
            size: Size::Medium,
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

    pub fn px(self, base: f32) -> Pixels {
        px(match self.size {
            Size::Small => (base - 1.).max(10.).min(base),
            Size::Medium => base,
            Size::Large => base + 2.,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontBook(Arc<[(&'static str, Weight)]>);

impl gpui::Global for FontBook {}

impl FontBook {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn resolve(&self, fonts: Typography) -> ResolvedFonts {
        fonts.resolve(|name, weight| self.0.iter().any(|&(family, w)| family == name && w == weight))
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
                for weight in [Weight::Regular, Weight::Semibold, Weight::Bold] {
                    let face = Typeface {
                        family,
                        weight,
                        size: Size::Medium,
                    };
                    if fits(text, face.font(), mono) {
                        usable.push((family, weight));
                    }
                }
            }
        }
        Self(usable.into())
    }
}

fn fits(text: &TextSystem, face: Font, mono: bool) -> bool {
    let id = text.resolve_font(&face);
    if text
        .get_font_for_id(id)
        .is_none_or(|actual| actual.family != face.family)
        || text.units_per_em(id) == 0
    {
        return false;
    }
    let em = px(15.);
    let height = text.ascent(id, em) - text.descent(id, em);
    if !(px(10.)..=px(21.)).contains(&height) {
        return false;
    }
    let Ok(zero) = text.advance(id, em, '0') else {
        return false;
    };
    (' '..='~').chain("é·…".chars()).all(|ch| {
        text.advance(id, em, ch)
            .is_ok_and(|size| size.width > px(0.) && size.width <= px(30.) && (!mono || size.width == zero.width))
    })
}
