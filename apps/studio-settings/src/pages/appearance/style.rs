// SPDX-License-Identifier: MIT
//! Style & Text: every desktop-wide choice on one page, beside a piece of the desktop that shows
//! them and stays in view.

mod cursor;
mod desktop;
mod fonts;
mod icons;
mod motion;
mod packs;
mod parts;
mod sample;
mod text;

use super::{AppearanceState, Tools, edit, tabs, tools::content_width};
use crate::{
    Settings, layout,
    pages::common::{tab_focus, toggled},
    theme::Palette,
};
use crowbar_actions::{appearance::AppearancePreferences, fulcrum::FulcrumBridge};
use crowbar_theme::{icons::AppIcons, typography::Typography};
use crowbar_ui::{FontBook, FontRole, Icon, SampleWallpaper};
#[cfg(test)]
pub(crate) use fonts::ROWS_DRAWN;
use gpui::{App, Context, Div, ExternalPaths, FocusHandle, ScrollHandle, Window, div, prelude::*, px, rgb};
use packs::{End, Notice, Shelf};
#[cfg(test)]
pub(crate) use packs::{Given, Library};
use parts::Measures;
use sample::Sample;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Desktop,
    Typography,
    Icons,
    Cursor,
}

pub(super) struct Controls {
    desktop: desktop::Controls,
    sizes: parts::Group,
    pickers: [fonts::Picker; 2],
    icons: icons::Controls,
    cursor: cursor::Controls,
    motion: FocusHandle,
    shelf: Shelf,
    fonts: Typography,
    apps: AppIcons,
    bridge: Arc<dyn FulcrumBridge>,
    arriving: Option<Section>,
    landing: Option<Section>,
}

struct Page<'a> {
    state: &'a AppearanceState,
    shelf: &'a Shelf,
    editable: bool,
    picking: bool,
}

const ROOM_FOR_STICKY: f32 = 460.;
const COVER: f32 = 24.;
const TALLEST: f32 = 720.;
pub(super) const PICTURE_WIDTH: f32 = TALLEST * 16. / 9.;
const STATUS_LINE: f32 = 17.;

fn controls(this: &mut Settings) -> &mut Controls {
    &mut this.pages.wallpapers.appearance.style
}

fn beside(p: Palette, window: &Window) -> bool {
    content_width(window, p.text_size()) >= f32::from(p.grow(660.))
}

fn room(p: Palette, window: &Window) -> f32 {
    layout::Layout::height(window) - tabs::kept_in_view(p, window)
}

fn strip_height(p: Palette) -> f32 {
    176. + (f32::from(p.grow(40.)) - 40.)
}

fn sticky_height(p: Palette, picking: bool, window: &Window) -> f32 {
    let strip = strip_height(p) + 16.;
    let choices = f32::from(p.grow(if picking { 290. } else { 200. }));
    if beside(p, window) || room(p, window) < (strip + choices).max(ROOM_FOR_STICKY) {
        0.
    } else {
        strip
    }
}

fn said(id: &'static str, notice: &Notice, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let (icon, ink) = match notice.end {
        End::Done => (Some(Icon::Check), p.muted),
        End::Stopped => (None, p.muted),
        End::Failed => (Some(Icon::Info), p.danger),
    };
    div()
        .flex()
        .gap(px(6.))
        .children(icon.map(|icon| {
            div()
                .flex_none()
                .h(p.interface.line(STATUS_LINE))
                .flex()
                .items_center()
                .child(p.icon(icon, ink, 14.))
        }))
        .child(
            tools
                .status(
                    id,
                    notice.text.clone(),
                    if notice.end == End::Failed { p.text } else { p.muted },
                )
                .line_height(p.interface.line(STATUS_LINE)),
        )
}

impl Controls {
    pub(super) fn new(bridge: Arc<dyn FulcrumBridge>, cx: &mut Context<Settings>) -> Self {
        Self {
            desktop: desktop::Controls::new(cx),
            sizes: text::sizes(cx),
            pickers: FontRole::ALL.map(|role| fonts::Picker::new(role, cx)),
            icons: icons::Controls::new(cx),
            cursor: cursor::Controls::new(cx),
            motion: tab_focus(cx),
            shelf: Shelf::new(),
            fonts: Typography::default(),
            apps: AppIcons::default(),
            bridge,
            arriving: None,
            landing: None,
        }
    }

    pub(super) fn enter(&mut self, cx: &mut Context<Settings>) {
        self.read_shelf(cx);
        self.cursor.check(self.bridge.clone(), cx);
    }

    pub(super) fn open(
        &mut self,
        section: Section,
        chosen: &AppearancePreferences,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        self.hide_choices(cx);
        self.enter(cx);
        self.arriving = Some(section);
        match section {
            Section::Desktop => self.desktop.focus(chosen.visuals, window, cx),
            Section::Typography => window.focus(self.pickers[0].trigger(), cx),
            Section::Icons => self.icons.focus(chosen.icons.treatment, window, cx),
            Section::Cursor => self.cursor.focus(chosen.cursor.family, window, cx),
        }
    }

    pub(super) fn hide_choices(&mut self, cx: &mut Context<Settings>) {
        for picker in &mut self.pickers {
            picker.hide(cx);
        }
    }

    pub(super) fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let closed = self.pickers.iter_mut().any(|picker| picker.close(window, cx));
        if closed {
            self.shelf.forget_success();
        }
        closed
    }

    pub(super) fn step_back(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.close_choices(window, cx) || self.desktop.collapse(window, cx)
    }

    pub(super) fn keep_focus(&self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.pickers.iter().any(|picker| picker.keep_focus(window, cx))
            || self.icons.keep_focus(&self.shelf, self.apps, window, cx)
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.pickers.iter().any(|picker| picker.typing(window, cx))
    }

    pub(super) fn follow(&mut self, preferences: &AppearancePreferences, cx: &mut Context<Settings>) {
        let (fonts, apps) = (preferences.typography, preferences.icons.apps);
        if std::mem::replace(&mut self.apps, apps) != apps {
            self.seek(apps, cx);
        }
        if std::mem::replace(&mut self.fonts, fonts) != fonts {
            FontBook::follow(fonts, cx);
            self.ask_for_the_desktop(cx);
        }
    }

    pub(super) fn prepare(&mut self, p: Palette, window: &Window, cx: &mut Context<Settings>) {
        let picking = self.pickers.iter().any(fonts::Picker::is_open);
        let sticky = sticky_height(p, picking, window);
        self.landing = self.arriving;
        if !self.shelf.reading() {
            self.arriving = None;
        }
        for picker in &mut self.pickers {
            picker.prepare(p, sticky, window, cx);
        }
    }

    pub(super) fn page(
        &self,
        state: &AppearanceState,
        wallpaper: SampleWallpaper,
        scroll: &ScrollHandle,
        tools: &Tools<'_, '_>,
    ) -> Div {
        let p = tools.palette;
        let width = tools.width();
        let side = beside(p, tools.window);
        let view = f32::from(scroll.bounds().size.height);
        let view = if view > 0. { view } else { room(p, tools.window) };
        let gap = if width >= 1200. { 56. } else { 32. };
        let size = if side {
            let across = (width * if width >= 1800. { 0.38 } else { 0.42 }).clamp(264., 880.);
            let down = (across * 1.6).min(TALLEST).min((view - 32.).max(180.));
            (across, down)
        } else {
            (width, strip_height(p))
        };
        let choices = if side { width - size.0 - gap } else { width };
        let columns = if choices >= f32::from(p.grow(1040.)) { 2. } else { 1. };
        let m = Measures::new((choices - gap * (columns - 1.)) / columns, p);
        let page = Page {
            state,
            shelf: &self.shelf,
            editable: state.editable(),
            picking: self.pickers.iter().any(fonts::Picker::is_open),
        };
        let apps = page.shelf.dress(state.preferences().icons.apps);
        let sample = Sample {
            state,
            wallpaper,
            apps,
            p,
            size,
        };
        let sticky = sticky_height(p, page.picking, tools.window);
        let stays = if side { size.1 + 32. <= view } else { sticky > 0. };
        let down = if stays {
            (f32::from((-scroll.offset().y).min(scroll.max_offset().y)) - tabs::scrolled_away(p, tools.window)).max(0.)
        } else {
            0.
        };
        let landing = parts::Landing::default();
        let place = |section: Section, content: Div| {
            let here = self.landing == Some(section);
            content.relative().when(here, |d| d.child(parts::landmark(&landing)))
        };
        let column = || div().flex().flex_col().flex_none().w(px(m.choices)).gap(px(36.));
        let sections = div()
            .flex()
            .items_start()
            .gap(px(gap))
            .when(columns < 2., |d| d.flex_col().gap(px(36.)))
            .w(px(choices))
            .pb(px(24.))
            .child(
                column()
                    .child(place(Section::Desktop, self.desktop.render(&page, m, tools)))
                    .child(place(
                        Section::Typography,
                        text::render(&self.sizes, &self.pickers, &page, m, tools),
                    )),
            )
            .child(
                column()
                    .child(place(Section::Icons, self.icons.render(&page, m, tools)))
                    .child(place(Section::Cursor, self.cursor.render(&page, m, tools)))
                    .child(parts::section("Motion", p).child(motion::switch(&self.motion, state, tools))),
            );
        div()
            .relative()
            .w_full()
            .map(|d| {
                if side {
                    d.pl(px(size.0 + gap))
                } else {
                    d.pt(px(size.1 + 20.))
                }
            })
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(gpui::rgba(p.selection_bg())).rounded(px(10.)))
            .on_drop(tools.cx.listener(|this, files: &ExternalPaths, _, cx| {
                packs::add_files(this, files.paths().to_vec(), cx);
            }))
            .child(sections)
            .child(
                div()
                    .absolute()
                    .top(px(if side { down } else { down - COVER }))
                    .left_0()
                    .when(!side, |d| d.right_0().pt(px(COVER)).pb(px(12.)).bg(rgb(p.canvas)))
                    .block_mouse_except_scroll()
                    .child(sample.render()),
            )
            .child(parts::land(
                landing,
                scroll,
                if self.landing == Some(Section::Desktop) && !side {
                    size.1 + 20.
                } else {
                    sticky
                },
            ))
    }
}
