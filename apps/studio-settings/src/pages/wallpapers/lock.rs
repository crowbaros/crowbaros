// SPDX-License-Identifier: MIT
//! The lock screen: a live preview of it, its layout, the wallpaper it shows, and locking it now.

use super::{WallpapersPage, header, header::Control};
use crate::{
    Settings,
    pages::{appearance::tools::Tools, common::tab_focus},
    theme::Palette,
};
use chrono::Timelike;
use crowbar_actions::{
    ActionError,
    appearance::{AppearancePreferences, WallpaperTarget},
    fulcrum::FulcrumBridge,
    power::{self, PowerLocked},
    time_format::clock,
};
use crowbar_theme::{
    lock_screen::{CardReveal, CardTimeout, ClockDim, LockScreenLayout},
    style::SurfaceStyle,
    typography::TextSize,
    wallpaper::{Fit, Ground, Veil},
};
use crowbar_ui::{
    ButtonLabel, Icon, SampleWallpaper,
    lock_screen::{Face, Geometry, Words},
    time_format,
};
use gpui::{Context, Div, FocusHandle, ImageId, Role, SharedString, Stateful, Task, Window, div, prelude::*, px, rgb};
use std::{sync::Arc, time::Duration};

const LOCK_NOW: f32 = 116.;
const NOT_LOCKED: &str = "The desktop was not locked. Try again, or choose Lock Screen in the launcher.";
const DISPLAY: (f32, f32) = (1920., 1080.);
const CORNER: f32 = 8.;

#[derive(PartialEq)]
struct Drawn {
    geometry: Geometry,
    palette: Palette,
    style: SurfaceStyle,
    clock_dim: ClockDim,
    picture: Option<(ImageId, (u32, u32))>,
    ground: Option<Ground>,
    veil: Option<Veil>,
    fit: Fit,
    display: Option<f32>,
}

pub(crate) struct LockScreen {
    layouts: [FocusHandle; LockScreenLayout::ALL.len()],
    timeouts: [FocusHandle; CardTimeout::ALL.len()],
    reveals: [FocusHandle; CardReveal::ALL.len()],
    pub(super) clock_dim: FocusHandle,
    pub(super) follows: FocusHandle,
    pub(super) lock_now: FocusHandle,
    bridge: Arc<dyn FulcrumBridge>,
    pub(super) locking: bool,
    person: SharedString,
    face: Option<(Drawn, Face)>,
    ticking: Option<Task<()>>,
}

impl LockScreen {
    pub(in crate::pages) fn new(person: String, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            layouts: std::array::from_fn(|_| tab_focus(cx)),
            timeouts: std::array::from_fn(|_| tab_focus(cx)),
            reveals: std::array::from_fn(|_| tab_focus(cx)),
            clock_dim: tab_focus(cx),
            follows: tab_focus(cx),
            lock_now: tab_focus(cx),
            bridge,
            locking: false,
            person: person.into(),
            face: None,
            ticking: None,
        }
    }

    pub(super) fn ask_to_lock(&mut self, cx: &mut Context<Settings>) -> Option<Task<Result<PowerLocked, ActionError>>> {
        if std::mem::replace(&mut self.locking, true) {
            return None;
        }
        let bridge = Arc::clone(&self.bridge);
        let asked = async move { power::lock_with(bridge.as_ref()) };
        Some(cx.background_executor().spawn(asked))
    }

    pub(super) fn answered(&mut self, answer: Result<PowerLocked, ActionError>) -> Option<&'static str> {
        self.locking = false;
        match answer {
            Ok(_) => {
                log::info!("STUDIO event=locked");
                None
            }
            Err(error) => {
                log::warn!("STUDIO event=lock-failed {error}");
                Some(NOT_LOCKED)
            }
        }
    }

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        self.adjusting(window) || self.lock_now.is_focused(window) || self.layouts.iter().any(|f| f.is_focused(window))
    }

    pub(super) fn adjusting(&self, window: &Window) -> bool {
        [&self.follows, &self.clock_dim]
            .into_iter()
            .chain(&self.timeouts)
            .chain(&self.reveals)
            .any(|focus| focus.is_focused(window))
    }

    pub(super) fn show(&mut self, shown: bool, cx: &mut Context<Settings>) {
        self.ticking = shown.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let left = 60 - chrono::Local::now().second().min(59);
                    cx.background_executor().timer(Duration::from_secs(left.into())).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });
    }

    fn draw(
        &mut self,
        geometry: Geometry,
        palette: Palette,
        style: SurfaceStyle,
        wallpaper: SampleWallpaper,
        clock_dim: ClockDim,
        window: &mut Window,
    ) {
        let drawn = Drawn {
            geometry,
            palette,
            style,
            clock_dim,
            picture: wallpaper.image.as_ref().map(|(image, own)| (image.id, *own)),
            ground: wallpaper.ground,
            veil: wallpaper.veil,
            fit: wallpaper.fit,
            display: wallpaper.display,
        };
        if let Some((_, face)) = self.face.as_mut().filter(|(shown, _)| *shown == drawn) {
            face.wallpaper = wallpaper;
            return;
        }
        let face = Face {
            corner: CORNER,
            ..Face::new(geometry, palette, style, wallpaper, clock_dim)
        };
        let replaced = self.face.replace((drawn, face));
        if let Some(shade) = replaced.and_then(|(_, face)| face.backing.image().cloned()) {
            let _ = window.drop_image(shade);
        }
    }

    fn preview(
        &self,
        width: f32,
        name: &str,
        layout: LockScreenLayout,
        tools: &Tools<'_, '_>,
    ) -> Option<Stateful<Div>> {
        let p = tools.palette;
        let (_, face) = self.face.as_ref()?;
        let (across, down) = face.geometry.display;
        let scale = (width / across).min(width * 0.75 / down);
        let now = chrono::Local::now();
        let words = Words {
            time: clock(time_format::current(tools.cx), &now).into(),
            date: now.format("%A, %B %-d").to_string().into(),
            person: self.person.clone(),
        };
        let face = Face { scale, ..face.clone() };
        let edge = div()
            .absolute()
            .inset_0()
            .rounded(px(CORNER))
            .border_1()
            .border_color(rgb(p.line));
        let picture = div()
            .id("lock-screen-preview")
            .role(Role::Image)
            .aria_label(format!("Lock screen preview: {} · {name}", layout.label()))
            .debug_selector(|| "Lock screen preview".into())
            .relative()
            .flex_none()
            .self_start()
            .child(face.still(words))
            .child(edge);
        Some(picture)
    }
}

impl WallpapersPage {
    #[cfg(test)]
    pub(crate) fn drawn_lock_screen(&self) -> Option<&Face> {
        self.lock_screen.face.as_ref().map(|(_, face)| face)
    }

    pub(super) fn draw_lock_screen(&mut self, p: Palette, text: TextSize, window: &mut Window, cx: &Context<Settings>) {
        let state = &self.appearance.state;
        let width = header::picture_width(self, window, text);
        let shown = self.appearance.shown_on_lock_screen(width, window);
        let wallpaper = self.appearance.sample_wallpaper(shown, width, window, cx);
        let display = crate::display_size(window, cx).map_or(DISPLAY, |size| (size.width.into(), size.height.into()));
        let preferences = state.preferences();
        let geometry = Geometry::new(preferences.lock_layout, display, time_format::current(cx));
        let style = p.surface_style(preferences.visuals);
        self.lock_screen
            .draw(geometry, p, style, wallpaper, preferences.lock_clock_dim, window);
    }

    fn edit_lock(&mut self, cx: &mut Context<Settings>, edit: impl FnOnce(&mut AppearancePreferences)) {
        self.release_dim(cx);
        self.move_on();
        self.appearance.state.edit(edit);
        self.appearance.send(cx);
    }
}

fn lock_button(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Stateful<Div> {
    let label = ButtonLabel::leading(Icon::Lock, "Lock Now");
    tools
        .link("lock-now", &page.lock_screen.lock_now, label, true, |this, _, cx| {
            this.pages.wallpapers.lock_now(cx);
        })
        .aria_description("Lock the desktop to see the lock screen")
}

fn layout_field(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let state = &page.appearance.state;
    let layouts = Control {
        id: "lock-screen-layout",
        name: "Layout",
        enabled: state.editable(),
        focus: |page: &WallpapersPage| &page.lock_screen.layouts,
        label: LockScreenLayout::label,
        choose: |page, layout, cx| page.edit_lock(cx, |preferences| preferences.lock_layout = layout),
    };
    let current = state.preferences().lock_layout;
    let control = header::segments(page, layouts, LockScreenLayout::ALL, current, tools);
    header::field("Layout", control, header::LAYOUT_LABEL, state.editable(), tools)
}

fn adjustments(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    const LABEL: f32 = 124.;
    let state = &page.appearance.state;
    let enabled = state.editable();
    let preferences = state.preferences();
    let timeout = Control {
        id: "card-timeout",
        name: "Hide sign-in card",
        enabled,
        focus: |page: &WallpapersPage| &page.lock_screen.timeouts,
        label: CardTimeout::label,
        choose: |page, timeout, cx| page.edit_lock(cx, |preferences| preferences.lock_card_timeout = timeout),
    };
    let reveal = Control {
        id: "card-reveal",
        name: "Show card with",
        enabled,
        focus: |page: &WallpapersPage| &page.lock_screen.reveals,
        label: CardReveal::label,
        choose: |page, reveal, cx| page.edit_lock(cx, |preferences| preferences.lock_card_reveal = reveal),
    };
    let (hide, show) = (timeout.name, reveal.name);
    let timeout_field = header::segments(page, timeout, CardTimeout::ALL, preferences.lock_card_timeout, tools);
    let reveal_field = header::segments(page, reveal, CardReveal::ALL, preferences.lock_card_reveal, tools);
    let clock = header::dim_slider(page, header::Dimmer::Clock, tools);
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(header::adjustments(page, tools))
        .child(header::field("Dim clock", clock, LABEL, enabled, tools))
        .child(header::field(hide, timeout_field, LABEL, enabled, tools))
        .child(header::field(show, reveal_field, LABEL, enabled, tools))
        .when(preferences.lock_card_reveal == CardReveal::Mouse, |fields| {
            fields.child(tools.status(
                "card-reveal-hint",
                "Move or click the mouse, or press Enter to show the card.",
                tools.palette.muted,
            ))
        })
}

pub(super) fn header(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let (state, width, stacked) = (&page.appearance.state, tools.width(), page.controls.stacked);
    let name = state.wallpaper_name_on(WallpaperTarget::Lock);
    let sample = header::preview_width(width, stacked);
    let preview = page
        .lock_screen
        .preview(sample, &name, state.preferences().lock_layout, tools);
    if stacked {
        return header::stacked_header(page, preview, sample, (lock_button(page, tools), LOCK_NOW), tools)
            .child(layout_field(page, tools))
            .when(page.controls.open, |header| header.child(adjustments(page, tools)));
    }
    let buttons = tools.palette.text_size().grow(LOCK_NOW);
    let below = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(layout_field(page, tools))
        .child(adjustments(page, tools));
    header::side_by_side(page, preview, sample, (lock_button(page, tools), buttons), below, tools)
}

#[cfg(test)]
mod tests {
    use super::{
        super::{WallpapersPage, header::Dimmer},
        NOT_LOCKED,
    };
    use crate::{
        Settings,
        pages::PageId,
        tree_tests::tests::{FakeSettingsBridge, fake_backends},
    };
    use crowbar_actions::{appearance, fulcrum::FulcrumError};
    use crowbar_theme::{lock_screen::LockScreenLayout, wallpaper::Dim};
    use gpui::{Context, Entity, TestAppContext, VisualTestContext};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn open(
        refuses: bool,
        cx: &mut TestAppContext,
    ) -> (
        tempfile::TempDir,
        appearance::AppearancePaths,
        Arc<AtomicUsize>,
        Entity<Settings>,
        &mut VisualTestContext,
    ) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let (paths, mut backends) = fake_backends(&dir);
        let (bridge, asked) = (FakeSettingsBridge::default(), Arc::new(AtomicUsize::new(0)));
        let count = asked.clone();
        *bridge.on_lock.lock().unwrap() = Some(Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            if refuses {
                return Err(FulcrumError::Unavailable("nobody answers".into()));
            }
            Ok(())
        }));
        backends.settings_bridge = Arc::new(bridge);
        let kept = paths.clone();
        let page = PageId::Wallpapers;
        let (view, cx) = cx.add_window_view(|window, cx| Settings::new_at_page(paths, backends, page, window, cx));
        cx.run_until_parked();
        (dir, kept, asked, view, cx)
    }

    fn act(
        view: &Entity<Settings>,
        cx: &mut VisualTestContext,
        act: impl FnOnce(&mut WallpapersPage, &mut Context<Settings>),
    ) {
        cx.update(|_, cx| view.update(cx, |this, cx| act(&mut this.pages.wallpapers, cx)));
    }

    #[gpui::test]
    fn a_lock_waits_for_no_write_and_a_dim_that_is_held_is_saved_with_it(cx: &mut TestAppContext) {
        let (_dir, paths, asked, view, cx) = open(false, cx);
        act(&view, cx, |page, cx| {
            page.hold_dim(Dimmer::Wallpaper, 10, None, cx);
            page.lock_now(cx);
            page.lock_now(cx);
        });
        cx.run_until_parked();
        assert_eq!(asked.load(Ordering::SeqCst), 1, "one request is under way at a time");
        let dim = appearance::get(&paths).unwrap().wallpaper_adjustments.dim;
        assert_eq!(dim.percent(), 10);

        act(&view, cx, |page, cx| {
            let state = &mut page.appearance.state;
            state.edit(|preferences| preferences.lock_layout = LockScreenLayout::Split);
            assert!(state.next().is_some() && state.sending());
            page.lock_now(cx);
        });
        cx.run_until_parked();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
        cx.read(|cx| assert!(view.read(cx).pages.wallpapers.appearance.state.sending()));
    }

    #[gpui::test]
    fn closing_waits_for_a_lock_that_is_not_answered_and_comes_back_when_it_is_refused(cx: &mut TestAppContext) {
        for refuses in [false, true] {
            let (_dir, _, asked, view, cx) = open(refuses, cx);
            act(&view, cx, WallpapersPage::lock_now);
            let close = |cx: &mut VisualTestContext| {
                cx.update(|window, cx| view.update(cx, |this, cx| this.request_window_close(window, cx)))
            };
            cx.update(|window, cx| view.update(cx, |this, cx| this.select_page(PageId::About, window, cx)));
            assert!(!close(cx), "the answer has not come");
            cx.run_until_parked();
            assert_eq!(asked.load(Ordering::SeqCst), 1);
            cx.read(|cx| {
                let this = view.read(cx);
                let told = this.pages.wallpapers.appearance.state.error.as_deref();
                assert_eq!(told, refuses.then_some(NOT_LOCKED));
                let page = if refuses { PageId::Wallpapers } else { PageId::About };
                assert_eq!(this.page, page);
            });
            assert!(close(cx));
        }
    }
}
