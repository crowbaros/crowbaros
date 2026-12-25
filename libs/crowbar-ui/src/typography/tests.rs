// SPDX-License-Identifier: MIT

use crate::{
    FONT_MONO, FONT_UI, FontBook, FontFiles, FontRole, FontState, MANROPE_REGULAR_TTF, NoFont, UiPalette,
    crowbar_theme::typography::{FontName, TextSize, Typography},
    load_fonts,
};
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, FontWeight, GlyphId, LineLayout, NoopTextSystem, Pixels,
    PlatformTextSystem, RenderGlyphParams, Result, Size, TestAppContext, TestDispatcher, TextRenderingMode, font,
};
use std::{
    borrow::Cow,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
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
        include_bytes!("../../fonts/IBMPlexMono-Regular.ttf").as_slice(),
        include_bytes!("../../fonts/IBMPlexMono-SemiBold.ttf"),
        include_bytes!("../../fonts/IBMPlexMono-Bold.ttf"),
    ] {
        check_single_face(face, FONT_MONO, FONT_UI);
    }
}

#[test]
fn each_ui_weight_works_alone_when_other_faces_are_unavailable() {
    for face in [
        MANROPE_REGULAR_TTF,
        include_bytes!("../../fonts/Manrope-SemiBold.ttf"),
        include_bytes!("../../fonts/Manrope-Bold.ttf"),
    ] {
        check_single_face(face, FONT_UI, FONT_MONO);
    }
}

const ROLES: [FontRole; 2] = [FontRole::Interface, FontRole::Monospace];

fn platform(family: &'static str, defect: Defect, installed: bool) -> TestAppContext {
    let platform = OfflineFonts {
        defect,
        available: MANROPE_REGULAR_TTF,
        family,
        loaded: AtomicBool::new(installed),
    };
    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(platform))
}

fn chosen(interface: &str, monospace: &str) -> Typography {
    Typography {
        interface: FontName::new(interface).unwrap(),
        monospace: FontName::new(monospace).unwrap(),
    }
}

fn look(app: &mut TestAppContext, fonts: Typography) -> FontBook {
    app.update(|cx| FontBook::follow(fonts, cx));
    app.run_until_parked();
    app.update(|cx| FontBook::current(cx))
}

#[test]
fn a_chosen_family_that_can_draw_the_interface_replaces_the_bundled_one() {
    for (family, defect, state) in [
        ("Source Sans 3", Defect::None, FontState::Ready),
        ("Inter", Defect::Incomplete, FontState::Unusable),
        ("Inter", Defect::Tall, FontState::Unusable),
        ("Inter", Defect::TallSemibold, FontState::Unusable),
        ("Inter", Defect::Unreadable, FontState::Unusable),
        ("Inter", Defect::Proportional, FontState::Ready),
    ] {
        let mut app = platform(family, defect, true);
        let fonts = chosen(family, "IBM Plex Mono");
        let before = app.update(|cx| FontBook::current(cx));
        assert_eq!(before.state(FontRole::Interface, fonts.interface), None);
        assert_eq!(before.shown(fonts).interface, FONT_UI);
        let book = look(&mut app, fonts);
        assert_eq!(
            book.state(FontRole::Interface, fonts.interface),
            Some(state),
            "{family}"
        );
        let p = UiPalette::default()
            .with_fonts(book.shown(fonts))
            .with_text_size(TextSize::new(15).unwrap());
        assert_eq!(
            p.interface.family,
            if state == FontState::Ready { family } else { FONT_UI }
        );
        assert_eq!((p.mono.family, p.interface.px(13.)), (FONT_MONO, gpui::px(15.)));
        assert_eq!(p.interface.font().weight, FontWeight::NORMAL);
    }
}

#[test]
fn only_a_family_with_even_characters_is_drawn_as_monospace() {
    for (defect, state) in [
        (Defect::None, FontState::Ready),
        (Defect::Proportional, FontState::Unusable),
    ] {
        let mut app = platform("Space Mono", defect, true);
        let fonts = chosen("Space Mono", "Space Mono");
        let book = look(&mut app, fonts);
        assert_eq!(book.state(FontRole::Monospace, fonts.monospace), Some(state));
        assert_eq!(book.state(FontRole::Interface, fonts.interface), Some(FontState::Ready));
    }
}

#[test]
fn a_font_installed_while_the_program_runs_is_read_from_its_files_and_a_missing_one_is_looked_for_again() {
    let there = Arc::new(AtomicBool::new(false));
    let mut app = platform("Inter", Defect::None, false);
    let answer = there.clone();
    app.update(|cx| {
        cx.set_global(FontFiles::new(move |name| {
            assert_eq!(name.as_str(), "Inter");
            if answer.load(Ordering::Relaxed) {
                Ok(vec![MANROPE_REGULAR_TTF.to_vec()])
            } else {
                Err(NoFont::Missing)
            }
        }));
    });
    let fonts = chosen("Inter", "IBM Plex Mono");
    let book = look(&mut app, fonts);
    assert_eq!(
        book.state(FontRole::Interface, fonts.interface),
        Some(FontState::Missing)
    );
    assert_eq!(book.shown(fonts).interface, FONT_UI);
    there.store(true, Ordering::Relaxed);
    let book = look(&mut app, fonts);
    assert_eq!(book.state(FontRole::Interface, fonts.interface), Some(FontState::Ready));
    assert_eq!(book.shown(fonts).interface, "Inter");
    app.update(|cx| cx.set_global(FontFiles::new(|_| panic!("a font that is drawn is not looked for"))));
    assert_eq!(look(&mut app, fonts), book);
}

#[test]
fn the_bundled_families_are_ready_from_the_start() {
    let book = FontBook::default();
    let fonts = Typography::default();
    for role in ROLES {
        assert_eq!(book.state(role, role.of(fonts)), Some(FontState::Ready));
        assert_eq!(role.of(fonts).as_str(), role.bundled());
    }
}

const FAMILY: &str = "Mankind";

fn installed_font() -> Vec<u8> {
    let wide = |name: &str| name.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    let mut font = MANROPE_REGULAR_TTF.to_vec();
    for (from, to) in [(wide(FONT_UI), wide(FAMILY)), (FONT_UI.into(), FAMILY.into())] {
        while let Some(at) = font.windows(from.len()).position(|part| part == from) {
            font[at..at + to.len()].copy_from_slice(&to);
        }
    }
    font
}

fn wider(font: &[u8]) -> Vec<u8> {
    let tables = u16::from_be_bytes([font[4], font[5]]);
    let head = (0..usize::from(tables))
        .map(|at| &font[12 + at * 16..][..16])
        .find(|record| record.starts_with(b"head"))
        .unwrap();
    let offset = u32::from_be_bytes(head[8..12].try_into().unwrap()) as usize;
    let mut font = font.to_vec();
    let units = u16::from_be_bytes([font[offset + 18], font[offset + 19]]);
    font[offset + 18..offset + 20].copy_from_slice(&(units * 9 / 10).to_be_bytes());
    font
}

struct Shell {
    app: TestAppContext,
    files: Arc<Mutex<Result<Vec<Vec<u8>>, NoFont>>>,
    asked: Arc<AtomicUsize>,
}

impl Shell {
    fn new() -> Self {
        let text = gpui_wgpu::CosmicTextSystem::new_without_system_fonts("IBM Plex Mono");
        let app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
        let files = Arc::new(Mutex::new(Err(NoFont::Missing)));
        let asked = Arc::<AtomicUsize>::default();
        let (answer, count) = (files.clone(), asked.clone());
        app.update(|cx| {
            load_fonts(cx);
            cx.set_global(FontFiles::new(move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                answer.lock().unwrap().clone()
            }));
        });
        Self { app, files, asked }
    }

    fn holds(&self, files: Result<&[&[u8]], NoFont>) {
        *self.files.lock().unwrap() = files.map(|files| files.iter().map(|file| file.to_vec()).collect());
    }

    fn changed(&mut self) -> Option<FontState> {
        self.app.update(FontBook::look_again);
        self.app.run_until_parked();
        self.state()
    }

    fn state(&mut self) -> Option<FontState> {
        let name = FontName::new(FAMILY).unwrap();
        self.app
            .update(|cx| FontBook::current(cx).state(FontRole::Interface, name))
    }

    fn width(&mut self) -> gpui::Pixels {
        self.app.update(|cx| {
            let text = cx.text_system();
            let id = text.resolve_font(&font(FAMILY));
            text.advance(id, gpui::px(100.), 'm').unwrap().width
        })
    }
}

#[test]
fn a_font_whose_files_change_is_drawn_as_it_is_now_and_one_that_goes_gives_way_until_it_returns() {
    let mut shell = Shell::new();
    let font = installed_font();
    let changed = wider(&font);
    look(&mut shell.app, chosen(FAMILY, FONT_MONO));
    assert_eq!(shell.state(), Some(FontState::Missing));

    shell.holds(Ok(&[&font]));
    assert_eq!(shell.changed(), Some(FontState::Ready));
    let before = shell.width();
    shell.holds(Ok(&[&changed]));
    shell.changed();
    let after = shell.width();
    assert!(after > before * 1.05, "{before:?} {after:?}");
    shell.holds(Ok(&[&font]));
    shell.changed();
    assert_eq!(shell.width(), before);

    shell.holds(Err(NoFont::Missing));
    assert_eq!(shell.changed(), Some(FontState::Missing));
    shell.holds(Err(NoFont::Unusable));
    assert_eq!(shell.changed(), Some(FontState::Unusable));
}

#[test]
fn a_font_nobody_could_be_asked_for_is_asked_for_again_while_it_is_chosen() {
    let mut shell = Shell::new();
    let font = installed_font();
    shell.holds(Err(NoFont::NotNow));
    let fonts = chosen(FAMILY, FONT_MONO);
    look(&mut shell.app, fonts);
    assert_eq!((shell.state(), shell.asked.load(Ordering::Relaxed)), (None, 1));
    shell.app.executor().advance_clock(Duration::from_secs(3));
    assert_eq!(shell.asked.load(Ordering::Relaxed), 2);
    shell.holds(Ok(&[&font]));
    shell.app.executor().advance_clock(Duration::from_secs(5));
    assert_eq!(shell.state(), Some(FontState::Ready));

    shell.holds(Err(NoFont::NotNow));
    shell.changed();
    look(&mut shell.app, Typography::default());
    shell.app.executor().advance_clock(Duration::from_secs(5));
    let asked = shell.asked.load(Ordering::Relaxed);
    shell.app.executor().advance_clock(Duration::from_secs(600));
    assert_eq!(shell.asked.load(Ordering::Relaxed), asked);
}
