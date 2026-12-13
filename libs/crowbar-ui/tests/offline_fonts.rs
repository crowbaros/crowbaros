// SPDX-License-Identifier: MIT

use crowbar_ui::{FONT_MONO, FONT_UI, MANROPE_REGULAR_TTF, load_fonts};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, LineLayout, NoopTextSystem, Pixels,
    PlatformTextSystem, RenderGlyphParams, Result, Size, TestAppContext, TestDispatcher, TextRenderingMode, font,
};
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct OfflineFonts {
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
            .position(|name| name == descriptor.family.as_str())
            .map(FontId)
            .ok_or_else(|| std::io::Error::other("unknown family").into())
    }

    fn font_metrics(&self, id: FontId) -> FontMetrics {
        NoopTextSystem.font_metrics(id)
    }

    fn typographic_bounds(&self, id: FontId, glyph: GlyphId) -> Result<Bounds<f32>> {
        NoopTextSystem.typographic_bounds(id, glyph)
    }

    fn advance(&self, id: FontId, glyph: GlyphId) -> Result<Size<f32>> {
        NoopTextSystem.advance(id, glyph)
    }

    fn glyph_for_char(&self, id: FontId, ch: char) -> Option<GlyphId> {
        NoopTextSystem.glyph_for_char(id, ch)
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
fn rejected_ui_faces_fall_back_to_base_and_leave_bundled_mono_usable() {
    check_single_face(include_bytes!("../fonts/IBMPlexMono-Regular.ttf"), FONT_MONO, FONT_UI);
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
