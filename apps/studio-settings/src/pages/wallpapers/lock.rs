// SPDX-License-Identifier: MIT
//! The lock screen: a live preview of it, its layout, the wallpaper it shows, and locking it now.

use super::{WallpapersPage, header, header::Control};
use crate::{
    Settings,
    pages::{appearance::tools::Tools, common::tab_focus},
    theme::Palette,
};
use chrono::Timelike;
use crowbar_actions::{appearance::WallpaperTarget, fulcrum::FulcrumBridge, power, time_format::clock};
use crowbar_theme::{
    lock_screen::LockScreenLayout,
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

const NOT_LOCKED: &str = "The desktop was not locked. Try again, or choose Lock Screen in the launcher.";
const DISPLAY: (f32, f32) = (1920., 1080.);
const CORNER: f32 = 8.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Locking {
    No,
    OnceSaved,
    Asked,
}

#[derive(PartialEq)]
struct Drawn {
    geometry: Geometry,
    palette: Palette,
    style: SurfaceStyle,
    picture: Option<(ImageId, (u32, u32))>,
    ground: Option<Ground>,
    veil: Option<Veil>,
    fit: Fit,
    display: Option<f32>,
}

pub(crate) struct LockScreen {
    pub(super) layouts: [FocusHandle; LockScreenLayout::ALL.len()],
    pub(super) follows: FocusHandle,
    pub(super) lock_now: FocusHandle,
    bridge: Arc<dyn FulcrumBridge>,
    locking: Locking,
    person: SharedString,
    face: Option<(Drawn, Face)>,
    ticking: Option<Task<()>>,
}

impl LockScreen {
    pub(in crate::pages) fn new(person: String, bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            layouts: std::array::from_fn(|_| tab_focus(cx)),
            follows: tab_focus(cx),
            lock_now: tab_focus(cx),
            bridge,
            locking: Locking::No,
            person: person.into(),
            face: None,
            ticking: None,
        }
    }

    pub(super) fn ask_to_lock(&mut self) {
        if self.locking == Locking::No {
            self.locking = Locking::OnceSaved;
        }
    }

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        let shown = [&self.follows, &self.lock_now];
        shown
            .into_iter()
            .chain(&self.layouts)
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
        window: &mut Window,
    ) {
        let drawn = Drawn {
            geometry,
            palette,
            style,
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
            ..Face::new(geometry, palette, style, wallpaper)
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
            .child(face.still(words))
            .child(edge);
        Some(picture)
    }
}

impl WallpapersPage {
    #[cfg(test)]
    pub(crate) fn drawn_lock_screen(&self) -> Option<&SampleWallpaper> {
        self.lock_screen.face.as_ref().map(|(_, face)| &face.wallpaper)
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
        self.lock_screen.draw(geometry, p, style, wallpaper, window);
    }

    pub(super) fn lock_once_saved(&mut self, cx: &mut Context<Settings>) {
        if self.lock_screen.locking != Locking::OnceSaved || self.appearance.state.unsaved() {
            return;
        }
        self.lock_screen.locking = Locking::Asked;
        let bridge = Arc::clone(&self.lock_screen.bridge);
        let asked = cx
            .background_executor()
            .spawn(async move { power::lock_with(bridge.as_ref()) });
        cx.spawn(async move |this, cx| {
            let locked = asked.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers;
                page.lock_screen.locking = Locking::No;
                match locked {
                    Ok(_) => log::info!("STUDIO event=locked"),
                    Err(error) => {
                        log::warn!("STUDIO event=lock-failed {error}");
                        page.appearance.state.refuse(NOT_LOCKED);
                    }
                }
                cx.notify();
            });
        })
        .detach();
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
    let layouts = Control {
        id: "lock-screen-layout",
        name: "Layout",
        enabled: page.appearance.state.editable(),
        focus: |page: &WallpapersPage| &page.lock_screen.layouts,
        label: LockScreenLayout::label,
        choose: WallpapersPage::set_layout,
    };
    let current = page.appearance.state.preferences().lock_layout;
    let control = header::segments(page, layouts, LockScreenLayout::ALL, current, tools);
    header::field("Layout", control, header::LAYOUT_LABEL, tools)
}

pub(super) fn header(page: &WallpapersPage, tools: &Tools<'_, '_>) -> Div {
    let (state, width, stacked) = (&page.appearance.state, tools.width(), page.controls.stacked);
    let name = state.wallpaper_name_on(WallpaperTarget::Lock);
    let sample = header::preview_width(width, stacked);
    let preview = page
        .lock_screen
        .preview(sample, &name, state.preferences().lock_layout, tools);
    if stacked {
        return header::stacked_header(page, preview, sample, lock_button(page, tools), tools)
            .child(layout_field(page, tools))
            .when(page.controls.open, |header| {
                header.child(header::adjustments(page, tools))
            });
    }
    let buttons = tools.palette.text_size().grow(116.);
    let below = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(layout_field(page, tools))
        .child(header::adjustments(page, tools));
    header::side_by_side(page, preview, sample, (lock_button(page, tools), buttons), below, tools)
}
