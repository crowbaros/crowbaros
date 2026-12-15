// SPDX-License-Identifier: MIT

use crowbar_ui::{FONT_MONO, FONT_UI, FontBook, MANROPE_REGULAR_TTF, UiPalette, load_fonts};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, FontWeight, GlyphId, LineLayout, NoopTextSystem, Pixels,
    PlatformTextSystem, RenderGlyphParams, Result, Size, TestAppContext, TestDispatcher, TextRenderingMode, font,
};
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Default)]
enum Defect {
    #[default]
    None,
    Incomplete,
    Tall,
    TallSemibold,
    Proportional,
    Unreadable,
}

struct OfflineFonts {
    defect: Defect,
    available: &'static [u8],
    family: &'static str,
    loaded: AtomicBool,
}

impl PlatformTextSystem for OfflineFonts {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        for bytes in fonts {
            if bytes.as_ref() != self.available {
                return Err(std::io::Error::other("unavailable face").into());
            }
            self.loaded.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn all_font_names(&self) -> Vec<String> {
        let mut names = vec!["DejaVu Sans".to_owned()];
        if self.loaded.load(Ordering::Relaxed) {
            names.push(self.family.to_owned());
        }
        names
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.all_font_names()
            .iter()
            .position(|name| {
                name == descriptor.family.as_str()
                    && (name != self.family || !matches!(self.defect, Defect::Unreadable))
            })
            .map(|index| {
                let weight = descriptor.weight;
                match (index, self.family) {
                    (1, "Inter") if weight == FontWeight::BOLD => FontId(3),
                    (1, "Inter") if weight == FontWeight::SEMIBOLD => FontId(2),
                    (1, "Source Sans 3") if weight == FontWeight::BOLD => FontId(2),
                    (1, "Space Mono") if weight != FontWeight::NORMAL => FontId(2),
                    _ => FontId(index),
                }
            })
            .ok_or_else(|| std::io::Error::other("unknown family").into())
    }

    fn font_metrics(&self, id: FontId) -> FontMetrics {
        let mut metrics = NoopTextSystem.font_metrics(id);
        if id != FontId(0) {
            (metrics.ascent, metrics.descent) = match self.family {
                "Source Sans 3" => (1024., -400.),
                "Space Mono" => (1120., -361.),
                _ => (metrics.ascent, metrics.descent),
            };
        }
        if matches!(self.defect, Defect::Tall) || (matches!(self.defect, Defect::TallSemibold) && id == FontId(2)) {
            metrics.ascent *= 2.;
        }
        metrics
    }

    fn typographic_bounds(&self, id: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(id, glyph)
    }

    fn advance(&self, id: FontId, glyph: GlyphId) -> Result<Size<f32>> {
        NoopTextSystem.advance(id, glyph)
    }

    fn glyph_for_char(&self, id: FontId, ch: char) -> Option<GlyphId> {
        match (self.defect, ch) {
            (Defect::Incomplete, '…') => None,
            (Defect::Proportional, 'W') => Some(GlyphId(2)),
            _ => NoopTextSystem.glyph_for_char(id, ch),
        }
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        NoopTextSystem.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        NoopTextSystem.rasterize_glyph(params, bounds)
    }

    fn layout_line(&self, text: &str, size: Pixels, runs: &[FontRun]) -> LineLayout {
        NoopTextSystem.layout_line(text, size, runs)
    }

    fn recommended_rendering_mode(&self, id: FontId, size: Pixels) -> TextRenderingMode {
        NoopTextSystem.recommended_rendering_mode(id, size)
    }
}

fn check_single_face(available: &'static [u8], family: &'static str, missing: &'static str) {
    let platform = OfflineFonts {
        defect: Defect::None,
        available,
        family,
        loaded: AtomicBool::new(false),
    };
    let cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(platform));
    cx.update(|cx| {
        load_fonts(cx);
        let text = cx.text_system();
        let fallback = text.resolve_font(&font("DejaVu Sans"));
        assert_eq!(text.resolve_font(&font(missing)), fallback);
        assert_ne!(text.resolve_font(&font(family)), fallback);
    });
}

#[test]
fn each_mono_weight_works_alone_when_other_faces_are_unavailable() {
    for face in [
        include_bytes!("../fonts/IBMPlexMono-Regular.ttf").as_slice(),
        include_bytes!("../fonts/IBMPlexMono-SemiBold.ttf"),
        include_bytes!("../fonts/IBMPlexMono-Bold.ttf"),
    ] {
        check_single_face(face, FONT_MONO, FONT_UI);
    }
}

#[test]
fn each_ui_weight_works_alone_when_other_faces_are_unavailable() {
    for face in [
        MANROPE_REGULAR_TTF,
        include_bytes!("../fonts/Manrope-SemiBold.ttf"),
        include_bytes!("../fonts/Manrope-Bold.ttf"),
    ] {
        check_single_face(face, FONT_UI, FONT_MONO);
    }
}

fn scan(family: &'static str, defect: Defect) -> FontBook {
    let platform = OfflineFonts {
        defect,
        available: MANROPE_REGULAR_TTF,
        family,
        loaded: AtomicBool::new(false),
    };
    let app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(platform));
    app.update(load_fonts);
    app.run_until_parked();
    app.update(|cx| FontBook::current(cx))
}

#[test]
fn source_sans_3_and_space_mono_pass_the_line_height_check() {
    use crowbar_ui::crowbar_theme::typography::{Pairing, Typography};
    let pairs = [
        ("Source Sans 3", Pairing::Traditional),
        ("Space Mono", Pairing::Geometric),
    ]
    .map(|(family, pairing)| {
        let mut fonts = Typography::default();
        fonts.adjustment.pair(pairing);
        let p = UiPalette::default().with_fonts(scan(family, Defect::None).resolve(fonts));
        (p.interface.family, p.mono.family)
    });
    assert_eq!(pairs, [("Source Sans 3", FONT_MONO), (FONT_UI, "Space Mono")]);
}

#[test]
fn the_font_book_identifies_weight_choices_that_draw_the_same_face() {
    for (family, note) in [
        ("Space Mono", Some("Semibold and Bold share a face")),
        ("Source Sans 3", Some("Regular and Semibold share a face")),
        ("JetBrains Mono", Some("All weights share one face")),
        ("Inter", None),
    ] {
        assert_eq!(scan(family, Defect::None).weight_note(family), note, "{family}");
    }
    let book = scan("Space Mono", Defect::None);
    assert_eq!(book.weight_note(FONT_MONO), None);
    assert_eq!(book.weight_note("Inter"), None);
}

#[test]
fn a_regular_choice_cannot_put_an_unusable_emphasis_face_on_controls() {
    use crowbar_ui::crowbar_theme::typography::{Pairing, Typography, Weight};
    let mut fonts = Typography::default();
    fonts.adjustment.pair(Pairing::Modern);
    let resolved = scan("Inter", Defect::TallSemibold).resolve(fonts);
    assert_eq!(resolved.interface.choice.family.name(), "Inter");
    assert_eq!(resolved.interface.choice.weight, Weight::Regular);
    let interface = UiPalette::default().with_fonts(resolved).interface;
    assert_eq!(interface.emphasis(), FontWeight::SEMIBOLD);
    assert_eq!(interface.family, FONT_UI);
}

#[test]
fn only_usable_local_families_replace_the_two_bundled_roles() {
    use crowbar_ui::crowbar_theme::{
        personalization::Source,
        typography::{FontEdits, Pairing, Size, Typography, Weight},
    };
    let mut fonts = Typography::default();
    FontEdits {
        pairing: Some(Pairing::Modern),
        interface_size: Some(Size::Large),
        interface_weight: Some(Weight::Bold),
        monospace_size: Some(Size::Small),
        monospace_weight: Some(Weight::Semibold),
        lock_monospace: Some(true),
        ..FontEdits::default()
    }
    .apply(&mut fonts);
    for (family, defect, usable) in [
        ("Inter", Defect::None, true),
        ("Inter Display", Defect::None, false),
        ("Inter", Defect::Incomplete, false),
        ("Inter", Defect::Tall, false),
        ("Inter", Defect::Unreadable, false),
        ("JetBrains Mono", Defect::Proportional, false),
    ] {
        let resolved = scan(family, defect).resolve(fonts);
        assert_eq!(resolved.pairing(), Some(Pairing::Modern));
        assert_eq!(
            resolved.interface.source,
            if usable { Source::Adjustment } else { Source::Fallback }
        );
        assert_eq!(resolved.monospace.source, Source::Fallback);
        assert_eq!(resolved.monospace.choice_source, Source::Locked);
        let p = UiPalette::default().with_fonts(resolved);
        assert_eq!(p.interface.family, if usable { "Inter" } else { FONT_UI });
        assert_eq!(p.mono.family, FONT_MONO);
        assert_eq!(p.interface.px(13.), gpui::px(15.));
        assert_eq!(p.interface.font().weight, FontWeight::BOLD);
        assert_eq!(p.mono.px(11.), gpui::px(10.));
        assert_eq!(p.mono.font().weight, FontWeight::SEMIBOLD);
    }
}
