// SPDX-License-Identifier: MIT

use super::{
    Filter, SwitcherControl as Control, ThemeSwitcher,
    browse::{Pin, TONES, visible},
    segments::{segment, track},
};
use crate::{
    model::Popover,
    ui::{Close, Edges, asset},
};
use crowbar_theme::{Appearance, accessibility::display_colors, typography::TextSize, wallpaper::Fit};
use crowbar_ui::compact::{choice_frame, focus_ring, quiet_action, search_field, shortcut, signal};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, Icon, SampleWallpaper, UiPalette, artwork_title, bind_activate, button,
    wallpaper_desktop_scene, wallpaper_label,
};
use gpui::{prelude::*, *};
use std::{ops::Range, sync::Arc};

mod compact;

const REOPEN: &str = "Some apps may need reopening.";
const NAME_ROW: f32 = 21.;
const TILE: f32 = 210.;
const TILE_INSET: f32 = 14.;
const TILE_GAP: f32 = 8.;
const TILES: f32 = 5.;
const AROUND_TILES: f32 = 106.;
const ARROW: f32 = 32.;
const HEADING: f32 = 34.;
const TITLE_LINE: f32 = 23.;
const STATUS_LINE: f32 = 24.;
const PIN_ROW: f32 = 32.;
const SMALL_HEADING: f32 = 28.;
const SMALL_ACTION: f32 = 24.;

struct Layout {
    width: f32,
    compact: bool,
    height: f32,
    themes: Vec<usize>,
    pictures: Range<usize>,
    results: usize,
    position: usize,
    limit: usize,
    wallpapers: bool,
    text: TextSize,
}

impl Layout {
    fn new(view: &ThemeSwitcher, w: &Window, edges: Edges) -> Self {
        let text = edges.text;
        let tile = named_tile(text) + TILE_GAP;
        let width: f32 = w.viewport_size().width.into();
        let width = if width > 0. { width } else { 800. };
        let height = f32::from(w.viewport_size().height);
        let height = if height > 0. { height } else { 640. };
        let compact = super::compact(w, edges);
        let limit = if compact {
            1
        } else {
            ((width - 32. - AROUND_TILES) / tile).floor().clamp(1., TILES) as usize
        };
        let wallpapers = view.browser.wallpapers && !view.backgrounds().is_empty();
        let results = view.browser.results();
        let index = view.browser.index();
        let position = results.iter().position(|&i| Some(i) == index).unwrap_or(0);
        let names = view.backgrounds();
        let selected = index.and_then(|i| view.browser.background(i));
        let picture = names
            .iter()
            .position(|name| Some(name.as_str()) == selected)
            .unwrap_or(0);
        Self {
            width: if compact {
                (width - 12.).clamp(1., 432.)
            } else {
                (width - 32.).min(TILES * tile + AROUND_TILES)
            },
            compact,
            height: if compact {
                let rows = taller(text, SMALL_HEADING) + taller(text, SMALL_ACTION);
                (height * 0.68)
                    .floor()
                    .clamp(101. + rows, 228. + rows + taller(text, NAME_ROW))
                    .min((height - 4.).max(1.))
            } else {
                height - 32.
            },
            themes: if wallpapers {
                Vec::new()
            } else {
                results[visible(results.len(), position, limit)].into()
            },
            pictures: if wallpapers {
                visible(names.len(), picture, limit)
            } else {
                0..0
            },
            results: if wallpapers { names.len() } else { results.len() },
            position: if wallpapers { picture } else { position },
            limit,
            wallpapers,
            text,
        }
    }

    fn holds(&self, designed: f32) -> bool {
        self.width >= self.text.grow(designed)
    }

    fn tile_height(&self) -> f32 {
        let name = taller(self.text, NAME_ROW);
        if self.compact {
            let rows = taller(self.text, SMALL_HEADING) + taller(self.text, SMALL_ACTION);
            let available = (self.height - 76. - rows).clamp(25., 152. + name);
            if available < 49. + name || available < 70. + name && self.tile_width() < 192. {
                available.min(34. + name)
            } else {
                available
            }
        } else {
            wide_tile_height(self.text)
        }
    }

    fn tile_width(&self) -> f32 {
        if self.compact {
            (self.width - 78.).clamp(1., self.text.grow(240.))
        } else {
            named_tile(self.text)
        }
    }

    fn notes_fit(&self) -> bool {
        !self.compact && self.tile_width() - TILE_INSET >= self.text.grow(168.)
    }

    fn tones_fit(&self) -> bool {
        !self.compact && self.width >= self.text.grow(290.) + 278.
    }

    fn wide_scene(&self) -> f32 {
        wide_scene(self.text)
    }

    fn inline(&self) -> bool {
        self.tile_width() >= 192. && self.tile_height() < 82. + taller(self.text, NAME_ROW)
    }

    fn scene_width(&self) -> Option<f32> {
        let width = if self.inline() {
            ((self.tile_height() - 8.) * 16. / 9.).min(self.tile_width() - self.text.grow(146.))
        } else {
            ((self.tile_height() - 8. - self.text.grow(NAME_ROW)) * 16. / 9.).min(self.tile_width() - 10.)
        };
        (width >= 72.).then_some(width.min(self.wide_scene()))
    }

    fn beside_scene(&self) -> bool {
        self.inline() && self.scene_width().is_some()
    }

    fn name(&self, text: String, p: UiPalette) -> Div {
        let name = div()
            .min_w_0()
            .overflow_hidden()
            .font_weight(p.interface.emphasis())
            .child(text);
        if self.beside_scene() {
            name.line_height(p.interface.line(15.)).line_clamp(2).text_ellipsis()
        } else {
            name.whitespace_nowrap().text_ellipsis_middle()
        }
    }

    fn caption(&self, p: UiPalette) -> Div {
        row()
            .w_full()
            .min_w_0()
            .when(!self.beside_scene(), |row| row.h(p.grow(NAME_ROW)))
            .justify_between()
    }

    fn fit_tile(&self, ui: UiPalette, tile: Stateful<Div>) -> Stateful<Div> {
        tile.w(px(self.tile_width())).when(self.compact, |tile| {
            tile.h(px(self.tile_height()))
                .justify_center()
                .gap(px(3.))
                .when(self.inline(), |tile| tile.flex_row().gap(px(7.)))
                .p(px(2.))
                .text_size(ui.interface.px(11.5))
                .rounded(px(7.))
        })
    }
}

fn named_tile(text: TextSize) -> f32 {
    text.grow(165.).max(TILE)
}

fn wide_scene(text: TextSize) -> f32 {
    named_tile(text) - TILE_INSET
}

fn wide_tile_height(text: TextSize) -> f32 {
    wide_scene(text) * 9. / 16. + 42. + taller(text, NAME_ROW)
}

pub(super) fn strip_needs(edges: Edges) -> f32 {
    let Edges { text, bar, .. } = edges;
    let rows = text.grow(bar + HEADING + PIN_ROW + TITLE_LINE + STATUS_LINE);
    rows + wide_tile_height(text) + 78.
}

enum StatusLine {
    Notice(String),
    Reopen(String),
    Text(&'static str),
    Naming(&'static str, String, &'static str),
    Keys(Vec<(&'static str, &'static str)>),
}

impl StatusLine {
    fn line(self, p: UiPalette) -> Stateful<Div> {
        let line = div()
            .id("theme-status")
            .role(Role::Status)
            .min_w_0()
            .min_h(p.grow(STATUS_LINE))
            .flex()
            .items_center()
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted));
        match self {
            Self::Notice(text) => line.aria_label(text.clone()).child(div().min_w_0().child(text)),
            Self::Reopen(text) => line.aria_label(text.clone()).child(label(text)),
            Self::Text(text) => line.aria_label(text).child(label(text)),
            Self::Naming(before, name, after) => line
                .aria_label(format!("{before} {name} {after}").trim_end().to_owned())
                .child(naming(before, &name, after, p)),
            Self::Keys(keys) => {
                let spoken: Vec<_> = keys.iter().map(|(key, action)| format!("{key} {action}")).collect();
                line.aria_label(spoken.join("   ")).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x_4()
                        .h(p.grow(STATUS_LINE))
                        .overflow_hidden()
                        .children(
                            keys.into_iter()
                                .map(|(key, action)| shortcut(key, action, p).h(p.grow(STATUS_LINE))),
                        ),
                )
            }
        }
    }
}

fn naming(before: &'static str, name: &str, after: &'static str, p: UiPalette) -> Div {
    div()
        .flex()
        .min_w_0()
        .gap(p.interface.px(3.))
        .whitespace_nowrap()
        .child(div().flex_none().child(before))
        .when(!name.is_empty(), |line| {
            line.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis_middle()
                    .child(name.to_owned()),
            )
        })
        .when(!after.is_empty(), |line| line.child(div().flex_none().child(after)))
}

fn taller(text: TextSize, designed: f32) -> f32 {
    text.grow(designed) - designed
}

fn row() -> Div {
    div().flex().items_center().gap(px(8.))
}

fn label(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

impl ThemeSwitcher {
    fn desktop_picture(&self, index: usize, name: Option<&str>, cx: &App) -> Option<Arc<RenderImage>> {
        if self.browser.pin.is_some() {
            return self.pictures.saved.clone();
        }
        if let Some(preview) = self.displayed(cx)
            && preview.choice.index == index
            && (name.is_none() || preview.owner.info().background.as_deref() == name)
        {
            return self.browser.model.read(cx).wallpaper.as_ref().map(|p| p.image.clone());
        }
        if self.browser.active == Some(index) && (name.is_none() || self.browser.saved_picture.as_deref() == name) {
            return self.pictures.saved.clone();
        }
        None
    }

    fn prepare_tiles(&mut self, layout: &Layout, w: &mut Window, cx: &mut Context<Self>) {
        let mut keys = Vec::new();
        let model = self.browser.model.read(cx);
        if model.trial_sequence.is_none() && !self.browser.saving {
            self.pictures.saved = model.wallpaper.as_ref().map(|p| p.image.clone());
        }
        if self.pictures.saved.is_none()
            && let Some(builtin) = self.browser.pin.as_ref().and_then(Pin::builtin)
        {
            let source = asset(builtin.asset_name()).into();
            self.pictures.saved = w.use_asset::<ImgResourceLoader>(&source, cx).and_then(Result::ok);
        }
        if layout.scene_width().is_some() {
            for &index in &layout.themes {
                if let Some(key) = self.browser.tile_key(index)
                    && self.desktop_picture(index, None, cx).is_none()
                {
                    keys.push(key);
                }
            }
            if let Some(index) = self.browser.index() {
                for name in &self.backgrounds()[layout.pictures.clone()] {
                    if let Some(key) = self.browser.key(index, name)
                        && self.desktop_picture(index, Some(name), cx).is_none()
                        && !keys.contains(&key)
                    {
                        keys.push(key);
                    }
                }
            }
        }
        self.pictures.retain(keys, w);
        self.pictures
            .load(self.browser.model.read(cx).launcher_client.clone(), cx);
    }

    fn link(&self, el: Stateful<Div>, control: Control, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.entity().downgrade();
        bind_activate(el, enabled && !self.browser.busy, move |w, cx| {
            let _ = view.update(cx, |this, cx| this.activate(control.clone(), w, cx));
        })
    }

    fn action(
        &mut self,
        control: Control,
        title: impl Into<ButtonLabel>,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.browser.model.read(cx).palette().ui;
        let variant = if control == Control::Keep {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Ghost
        };
        let stop = !matches!(control, Control::Tone(tone) if tone != self.browser.tone);
        let handle = (enabled && !self.browser.busy).then(|| self.controls.handle(control.clone(), cx).tab_stop(stop));
        let focused = handle.as_ref().is_some_and(|handle| handle.is_focused(w));
        self.focus_visible |= focused;
        let id = SharedString::from(format!("switcher-{control:?}"));
        let el = button(
            id,
            handle.as_ref(),
            title,
            palette,
            w,
            variant,
            enabled && !self.browser.busy,
        )
        .px(px(9.))
        .text_size(palette.interface.px(13.))
        .whitespace_nowrap()
        .when(
            !matches!(
                control,
                Control::Keep | Control::Themes | Control::Wallpapers | Control::Tone(_)
            ),
            |el| quiet_action(el, palette),
        )
        .h(palette.grow(32.))
        .when(focused, |el| focus_ring(el, palette));
        self.link(el, control, enabled, cx)
    }

    fn arrow(&mut self, control: Control, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (icon, name) = match control {
            Control::PreviousBackground => (Icon::ChevronLeft, "Previous wallpaper"),
            Control::NextBackground => (Icon::ChevronRight, "Next wallpaper"),
            Control::PreviousTheme => (Icon::ChevronLeft, "Previous theme"),
            _ => (Icon::ChevronRight, "Next theme"),
        };
        self.action(control, ButtonLabel::icon(icon, name), true, w, cx)
            .w(px(ARROW))
            .px_0()
            .flex_none()
    }

    fn tile(
        &mut self,
        control: Control,
        title: String,
        selected: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.browser.model.read(cx).palette();
        let focus = self.controls.handle(control.clone(), cx);
        let focused = focus.is_focused(w);
        self.focus_visible |= focused;
        let el = div()
            .id(SharedString::from(format!("switcher-{control:?}")))
            .role(Role::RadioButton)
            .aria_label(title)
            .aria_disabled(self.browser.busy)
            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
            .track_focus(&focus)
            .cursor_pointer()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(5.))
            .p(px(5.))
            .rounded(px(12.))
            .hover(move |el| el.bg(rgb(p.surface_elevated)));
        let el = choice_frame(el, p.ui, selected, focused && w.last_input_was_keyboard());
        self.link(el, control, true, cx)
    }

    fn enter_previews_theme(&self, index: usize, w: &Window, cx: &App) -> bool {
        !self.browser.busy
            && !self.menu_open
            && self.browser.index() == Some(index)
            && (self.input.focus_handle(cx).is_focused(w)
                || self
                    .controls
                    .get(&Control::Theme(self.browser.themes[index].id.clone()))
                    .is_some_and(|focus| focus.is_focused(w)))
    }

    fn theme_card(&mut self, index: usize, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.browser.model.read(cx);
        let theme = &self.browser.themes[index];
        let hint = self.browser.hint(index);
        let image = if let Some(image) = self.desktop_picture(index, None, cx) {
            Some(image)
        } else if self.browser.pin.is_some() {
            m.wallpaper
                .as_ref()
                .filter(|p| {
                    self.browser
                        .pin
                        .as_ref()
                        .is_some_and(|pin| pin.info.as_ref() == Some(&p.info))
                })
                .map(|p| p.image.clone())
        } else {
            self.browser
                .tile_key(index)
                .and_then(|key| self.pictures.get(&key))
                .map(|tile| tile.image.clone())
        };
        let display = display_colors(theme.appearance, &theme.colors);
        let palette = UiPalette::from_display(&display);
        let setup = m.themes.as_ref().map(|catalog| &catalog.active.wallpaper);
        let wallpaper = SampleWallpaper {
            ground: setup
                .and_then(|setup| setup.plain)
                .map(|plain| plain.ground(&display.colors)),
            veil: setup.and_then(|setup| setup.veil(&display.colors)),
            image: image.map(|image| {
                let size = image.size(0);
                (image, (size.width.0 as u32, size.height.0 as u32))
            }),
            fit: match setup.map(|setup| setup.adjustments.fit) {
                Some(Fit::Fit) => Fit::Fit,
                _ => Fit::Fill,
            },
            ..SampleWallpaper::default()
        };
        let title = theme.name.clone();
        let id = theme.id.clone();
        let shown = self.displayed(cx).map(|live| live.choice.index);
        let preview = shown == Some(index);
        let selected = preview || shown.is_none() && m.trial_sequence.is_none() && self.browser.active == Some(index);
        let status = if preview {
            Some(if self.browser.saving { "Saving…" } else { "Preview" })
        } else if Some(index) == self.browser.active {
            Some(self.browser.saved_mark())
        } else if self
            .browser
            .pending
            .as_ref()
            .is_some_and(|pending| pending.choice.index == index)
        {
            Some("Loading…")
        } else {
            None
        };
        let favorite = hint.is_some_and(|h| h.favorite == Some(true));
        let mut desc = format!("Theme: {title} · {id}");
        if let Some(status) = status {
            desc.push_str(" · ");
            desc.push_str(status);
        }
        if favorite {
            desc.push_str(" · Favorite");
        }
        if let Some(note) = display.contrast.notice() {
            desc.push_str(" · ");
            desc.push_str(note);
        }
        let candidate = !selected && self.enter_previews_theme(index, w, cx);
        let note = status
            .filter(|&status| layout.notes_fit() && (!selected || status == "Edited"))
            .or(candidate.then_some("↵"));
        let hover = m.palette().surface;
        let muted = m.palette().muted;
        let ui = m.palette().ui;
        let visuals = m.visuals();
        let palette_text = signal(ui);
        layout
            .fit_tile(ui, self.tile(Control::Theme(id), desc, selected, w, cx))
            .when(candidate, |el| el.bg(rgb(hover)))
            .when_some(layout.scene_width(), |el, width| {
                el.child(wallpaper_desktop_scene(
                    wallpaper,
                    palette,
                    width,
                    palette.surface_style(visuals),
                ))
            })
            .child(
                layout
                    .caption(ui)
                    .child(
                        row()
                            .min_w_0()
                            .gap(px(6.))
                            .when(favorite, |caption| {
                                caption.child(crowbar_ui::compact::favorite_star(ui))
                            })
                            .child(layout.name(title, ui)),
                    )
                    .child(
                        row()
                            .flex_none()
                            .when_some(note, |row, note| {
                                row.child(label(note).text_size(ui.interface.px(12.)).text_color(rgb(muted)))
                            })
                            .when(selected, |row| row.child(ui.icon(Icon::Check, palette_text, 15.))),
                    ),
            )
    }

    fn picture_card(
        &mut self,
        index: usize,
        file: String,
        layout: &Layout,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let m = self.browser.model.read(cx);
        let selected = if let Some(live) = self.displayed(cx) {
            live.choice.index == index && live.owner.info().background.as_ref() == Some(&file)
        } else {
            m.trial_sequence.is_none()
                && self.browser.active == Some(index)
                && self.browser.saved_picture.as_ref() == Some(&file)
        };
        let title = artwork_title(&file);
        let ui = m.palette().ui;
        let check = signal(ui);
        let key = self.browser.key(index, &file);
        let mut picture = div()
            .w_full()
            .h(px(layout.wide_scene() * 9. / 16.))
            .border_1()
            .border_color(rgba((m.palette().text << 8) | 0x30))
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(m.palette().canvas))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(m.palette().muted));
        if let Some(image) = self.desktop_picture(index, Some(&file), cx) {
            picture = picture.child(img(image).rounded(px(6.)).size_full().object_fit(ObjectFit::Cover));
        } else if let Some(tile) = key.as_ref().and_then(|k| self.pictures.get(k)) {
            picture = picture.child(
                img(tile.image.clone())
                    .rounded(px(6.))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if key.is_none() && self.browser.loading.is_none()
            || key.as_ref().is_some_and(|k| self.pictures.failed(k))
        {
            picture = picture.child("Unavailable");
        } else {
            picture = picture.child("Loading…");
        }
        layout
            .fit_tile(
                ui,
                self.tile(
                    Control::Background(file.clone()),
                    format!("Wallpaper: {title}"),
                    selected,
                    w,
                    cx,
                ),
            )
            .aria_description(file)
            .when_some(layout.scene_width(), |tile, width| {
                tile.child(picture.when(layout.compact, |picture| {
                    picture.flex_none().w(px(width)).h(px(width * 9. / 16.))
                }))
            })
            .child(
                layout
                    .caption(ui)
                    .child(layout.name(title, ui))
                    .when(selected, |el| el.child(ui.icon(Icon::Check, check, 15.).flex_none())),
            )
    }

    pub(super) fn empty_message(&self, compact: bool) -> String {
        let browser = &self.browser;
        let scope = browser.scope();
        if browser.themes.is_empty() {
            "Loading installed themes…".into()
        } else if browser.loading_marks() {
            format!("Loading {scope}…")
        } else if !browser.query.is_empty() {
            if compact {
                format!("No matching {scope}")
            } else {
                format!("No {scope} match “{}”", browser.query)
            }
        } else if browser.filter == Filter::All {
            format!("No {scope}")
        } else {
            format!("No {scope} yet")
        }
    }

    fn widen_label(&self) -> &'static str {
        if self.browser.hides_matches() {
            "Search all themes"
        } else {
            "Show all themes"
        }
    }

    fn clear_label(&self, tones_shown: bool) -> Option<&'static str> {
        let browser = &self.browser;
        if !browser.query.is_empty() {
            Some("Clear search")
        } else if browser.filter != Filter::All || browser.tone.is_some() && !tones_shown {
            Some("Clear filters")
        } else {
            None
        }
    }

    fn strip(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut content = row()
            .justify_center()
            .h(px(layout.tile_height()))
            .when(layout.compact, |row| row.gap(px(7.)))
            .flex_shrink_0();
        if layout.compact && self.browser.wallpapers && self.can_follow() {
            return content.child(self.small_action(Control::Follow, "Follow theme wallpaper", true, w, cx));
        }
        if layout.results == 0 {
            let widen = self.widen_label();
            let p = self.browser.model.read(cx).palette();
            if layout.compact {
                return content.when(!self.browser.themes.is_empty(), |row| {
                    row.child(self.small_action(Control::ShowAll, widen, true, w, cx))
                });
            }
            let message = self.empty_message(false);
            return content
                .flex_col()
                .gap_3()
                .child(
                    label(message.clone())
                        .id("theme-empty")
                        .role(Role::Status)
                        .aria_label(message)
                        .max_w_full()
                        .text_size(p.interface.px(15.))
                        .font_weight(p.interface.emphasis()),
                )
                .when(!self.browser.themes.is_empty(), |row| {
                    row.child(self.action(Control::ShowAll, widen, true, w, cx))
                });
        }
        let (id, title, previous, next) = if layout.wallpapers {
            (
                "theme-backgrounds",
                "Wallpapers",
                Control::PreviousBackground,
                Control::NextBackground,
            )
        } else {
            ("theme-list", "Themes", Control::PreviousTheme, Control::NextTheme)
        };
        let arrows = layout.results > layout.limit;
        let arrow = |this: &mut Self, control, cx: &mut Context<Self>| {
            this.arrow(control, w, cx)
                .when(layout.compact, |el| el.size(px(25.)).flex_none().text_size(px(21.)))
        };
        let mut strip = row()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label(title)
            .when(layout.compact, |strip| {
                strip.aria_description(format!("{} of {}", layout.position + 1, layout.results))
            })
            .when(!layout.compact, |strip| {
                strip.w(px(layout.limit as f32 * (layout.tile_width() + TILE_GAP) - TILE_GAP))
            })
            .on_scroll(cx.listener(Self::scroll_strip));
        let gutter = || (!layout.compact).then(|| div().flex_none().w(px(ARROW)));
        content = if arrows {
            content.child(arrow(self, previous, cx))
        } else {
            content.children(gutter())
        };
        for &index in &layout.themes {
            strip = strip.child(self.theme_card(index, layout, w, cx));
        }
        if let Some(index) = self.browser.index() {
            for i in layout.pictures.clone() {
                strip = strip.child(self.picture_card(index, self.backgrounds()[i].clone(), layout, w, cx));
            }
        }
        let content = content.child(strip);
        if arrows {
            content.child(arrow(self, next, cx))
        } else {
            content.children(gutter())
        }
    }

    fn desktop_index(&self, cx: &App) -> Option<usize> {
        self.displayed(cx).map(|live| live.choice.index).or(self.browser.active)
    }

    fn status(&self, layout: &Layout, note_by_keep: bool, brief: bool, w: &Window, cx: &App) -> StatusLine {
        let browser = &self.browser;
        let live = self.displayed(cx);
        if let Some((_, warning)) = &browser.warning {
            return StatusLine::Notice(warning.clone());
        }
        if let Some(text) = &browser.message {
            return StatusLine::Notice(text.clone());
        }
        if browser.saving {
            return StatusLine::Reopen(REOPEN.into());
        }
        let trial = browser.live.is_some() || browser.pending.is_some();
        let escape = ("Esc", if trial { "Cancel" } else { "Close" });
        if browser.themes.is_empty() {
            return StatusLine::Keys(vec![escape]);
        }
        if self.tone_focused(w) && !self.menu_open {
            let mut keys = vec![("← →", "Change tone")];
            if layout.results > 0 {
                keys.push(("Enter", "Themes"));
            }
            keys.push(("Ctrl+T", "From anywhere"));
            return StatusLine::Keys(keys);
        }
        if browser.pending.is_some() || browser.live.is_some() && live.is_none() {
            return StatusLine::Text("Loading preview…");
        }
        if browser.index().is_none() {
            let typing = self.input.focus_handle(cx).is_focused(w);
            return StatusLine::Keys(vec![if typing && self.offers_more() {
                ("Enter", self.widen_label())
            } else {
                escape
            }]);
        }
        if self.follow_focused(w) {
            return StatusLine::Notice("Enter unpins this wallpaper and restores the saved theme’s own.".into());
        }
        if let Some(index) = browser.index()
            && self.desktop_index(cx) != Some(index)
        {
            let name = browser.themes[index].name.clone();
            return if self.enter_previews_theme(index, w, cx) {
                StatusLine::Naming("Press Enter to preview", name, "")
            } else {
                StatusLine::Naming("Choose", name, "to preview it.")
            };
        }
        if browser.edited
            && browser.live.is_none()
            && browser
                .index()
                .is_some_and(|index| self.enter_previews_theme(index, w, cx))
        {
            return StatusLine::Text("Edited. Press Enter to preview the changes.");
        }
        if let Some(note) = browser.model.read(cx).palette().ui.contrast.notice() {
            return if live.is_some() && !note_by_keep && !brief {
                StatusLine::Reopen(format!("{note} · {REOPEN}"))
            } else {
                StatusLine::Text(note)
            };
        }
        if let Some(live) = live {
            if brief || browser.busy || self.menu_open || !self.cursor_focused(w) || !layout.holds(798.) {
                return StatusLine::Reopen(REOPEN.into());
            }
            let mut keys = Vec::new();
            if layout.holds(984.) {
                keys.push((
                    "← →",
                    if layout.wallpapers {
                        "Try wallpapers"
                    } else {
                        "Try themes"
                    },
                ));
            }
            if !self.backgrounds().is_empty() && layout.holds(904.) {
                keys.push(if layout.wallpapers {
                    ("↑", "Themes")
                } else {
                    ("↓", "Wallpapers")
                });
            }
            if browser.cursor.as_ref().is_some_and(|choice| live.matches(choice)) {
                keys.push(("Enter", "Keep"));
            }
            keys.push(escape);
            return StatusLine::Keys(keys);
        }
        if browser.wallpapers && !self.backgrounds().is_empty() {
            return StatusLine::Keys(vec![("← →", "Try wallpapers"), ("↑", "Themes")]);
        }
        if browser.pin.is_some() {
            return StatusLine::Text("Your pinned wallpaper stays across themes.");
        }
        if self.backgrounds().is_empty() {
            return StatusLine::Text(
                if browser
                    .index()
                    .is_some_and(|i| browser.themes[i].backgrounds.is_empty())
                {
                    "This design has no wallpapers."
                } else {
                    "Preview this theme to browse its wallpapers."
                },
            );
        }
        StatusLine::Keys(vec![("← →", "Try themes"), ("↓", "Wallpapers")])
    }

    fn follow_focused(&self, w: &Window) -> bool {
        self.can_follow()
            && self
                .controls
                .get(&Control::Follow)
                .is_some_and(|handle| handle.is_focused(w))
    }

    pub(super) fn tones_shown(&self, w: &Window, cx: &App) -> bool {
        let edges = self.browser.model.read(cx).palette().into();
        Layout::new(self, w, edges).tones_fit()
    }

    fn tones(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.browser.model.read(cx).palette().ui;
        let group = track(p)
            .id("theme-tones")
            .role(Role::RadioGroup)
            .aria_label("Tone")
            .aria_description("Ctrl+T changes the tone")
            .flex_none()
            .h(p.grow(HEADING))
            .mr_1();
        TONES.into_iter().fold(group, |group, tone| {
            let selected = self.browser.tone == tone;
            let title = tone.map_or("All", Appearance::label);
            let option = self
                .action(Control::Tone(tone), title, true, w, cx)
                .role(Role::RadioButton)
                .aria_toggled(selected.into())
                .h_full();
            group.child(segment(option, selected, p))
        })
    }

    fn heading(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.browser.model.read(cx).palette();
        let tab = |view: &mut Self, control, text: String, selected, cx: &mut Context<Self>| {
            let enabled = control != Control::Wallpapers || !view.backgrounds().is_empty();
            view.action(control, text, enabled, w, cx)
                .role(Role::Tab)
                .aria_selected(selected)
                .px_2()
                .text_size(p.interface.px(14.))
                .line_height(p.interface.line(20.))
                .text_color(rgb(if selected { p.text } else { p.muted }))
                .when(selected, |el| {
                    el.bg(rgba((signal(p.ui) << 8) | 0x1c)).text_color(rgb(signal(p.ui)))
                })
        };
        let tones = layout.tones_fit();
        let filter = match self.browser.filter {
            _ if !tones => self.browser.scope_label().unwrap_or_else(|| "Themes".into()),
            Filter::All => "Themes".into(),
            Filter::Favorites => "Favorites".into(),
            Filter::Recent => "Recent".into(),
        };
        let tabs = row()
            .id("theme-modes")
            .role(Role::TabList)
            .aria_label("Browse")
            .child(tab(self, Control::Themes, filter, !layout.wallpapers, cx))
            .child(tab(
                self,
                Control::Wallpapers,
                "Wallpapers".into(),
                layout.wallpapers,
                cx,
            ));
        let field = if layout.wallpapers
            && let Some(index) = self.browser.index()
        {
            naming("Wallpapers for", &self.browser.themes[index].name, "", p.ui)
                .text_size(p.interface.px(14.))
                .font_weight(p.interface.emphasis())
        } else {
            let clear = self
                .clear_label(tones)
                .map(|title| self.action(Control::Clear, ButtonLabel::icon(Icon::Close, title), true, w, cx));
            self.focus_visible |= self.input.focus_handle(cx).is_focused(w);
            search_field(&self.input, clear, p.ui, w, cx)
                .h(p.grow(HEADING))
                .w(p.grow(216.))
        };
        let search = row()
            .flex_1()
            .min_w_0()
            .min_h(p.grow(HEADING))
            .justify_end()
            .when(tones && !layout.wallpapers, |row| row.child(self.tones(w, cx)))
            .child(field)
            .child(
                self.action(
                    Control::More,
                    ButtonLabel::icon(Icon::More, "Theme options"),
                    true,
                    w,
                    cx,
                )
                .flex_none()
                .aria_description("Favorites, recent themes and Theme Studio"),
            );
        let count = (layout.results > 0 && layout.holds(if tones { 640. } else { 480. }))
            .then(|| format!("{} of {}", layout.position + 1, layout.results));
        row()
            .flex_shrink_0()
            .child(
                row()
                    .flex_none()
                    .child(tabs)
                    .children(count.map(|count| label(count).text_size(p.interface.px(12.)).text_color(rgb(p.muted)))),
            )
            .child(search)
    }

    fn summary(&self, layout: &Layout, note_by_keep: bool, w: &Window, cx: &App) -> Div {
        let browser = &self.browser;
        let p = browser.model.read(cx).palette().ui;
        let live = self.displayed(cx);
        let title = if let Some(live) = live {
            let doing = if browser.saving { "Saving" } else { "Previewing" };
            let mut title = format!("{doing} {}", browser.themes[live.choice.index].name);
            if browser.pin.is_none()
                && let Some(name) = &live.owner.info().background
            {
                title.push_str(" · ");
                title.push_str(&artwork_title(name));
            }
            title
        } else {
            browser
                .saved_name
                .as_ref()
                .map_or_else(|| "Browsing themes".into(), |name| format!("Saved · {name}"))
        };
        let aside = |before: &'static str, name: &str| {
            naming(before, name, "", p)
                .h(p.grow(STATUS_LINE))
                .items_center()
                .id("theme-aside")
                .role(Role::Status)
                .aria_label(format!("{before} {name}").trim_end().to_owned())
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
        };
        let marked = layout.notes_fit() && browser.active.is_some_and(|index| layout.themes.contains(&index));
        let returns = browser
            .saved_name
            .as_ref()
            .filter(|_| live.is_some() && !browser.saving && !marked)
            .map(|saved| aside("Cancel returns to", saved));
        let gone = live.is_none()
            && browser.saved_name.is_some()
            && !browser.themes.is_empty()
            && !browser.themes.iter().any(|theme| theme.id == browser.saved_id);
        let (beside, below) = if layout.holds(984.) {
            (returns, None)
        } else {
            (None, returns)
        };
        let status = self.status(layout, note_by_keep, below.is_some(), w, cx);
        let wraps = matches!(status, StatusLine::Notice(_));
        let leads = matches!(status, StatusLine::Reopen(_));
        let status = status.line(p);
        let (first, second) = if leads {
            (below, Some(status))
        } else {
            (Some(status), below.filter(|_| !wraps))
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                row()
                    .h(p.grow(TITLE_LINE))
                    .gap_4()
                    .child(
                        label(title)
                            .font_weight(p.interface.emphasis())
                            .text_size(p.interface.px(14.)),
                    )
                    .children(beside)
                    .when(gone, |row| row.child(aside("No longer in the library", "").flex_none())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x_4()
                    .when(!wraps, |line| line.h(p.grow(STATUS_LINE)).overflow_hidden())
                    .children(first)
                    .children(second),
            )
    }

    fn footer(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.browser.model.read(cx).palette();
        let ready = self.displayed(cx).is_some();
        let customize = self.customize_target(cx).is_some();
        let note_by_keep = ready
            && layout.holds(984.)
            && !self.browser.busy
            && !self.menu_open
            && (self.cursor_focused(w) || self.tone_focused(w));
        let summary = self.summary(layout, note_by_keep, w, cx);
        let dismiss = if self.browser.live.is_some() || self.browser.pending.is_some() {
            "Cancel"
        } else {
            "Close"
        };
        let actions = row()
            .flex_none()
            .when(note_by_keep, |el| {
                el.child(
                    label(REOPEN)
                        .id("reopen-apps")
                        .role(Role::Status)
                        .aria_label(REOPEN)
                        .mr_2()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted)),
                )
            })
            .when(ready, |el| {
                el.child(self.action(Control::Keep, "Keep", true, w, cx).px_4())
            })
            .child(self.action(Control::Customize, "Customize", customize, w, cx))
            .child(self.action(Control::Cancel, dismiss, true, w, cx).w(p.grow(68.)));
        row().flex_shrink_0().child(summary).child(actions)
    }
}

impl Render for ThemeSwitcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(w, cx);
        self.focus_visible = false;
        let p = self.browser.model.read(cx).palette();
        let layout = Layout::new(self, w, p.into());
        self.prepare_tiles(&layout, w, cx);
        self.input.update(cx, |input, _| input.set_palette(p.ui));
        let panel = div()
            .id("theme-panel")
            .role(Role::Dialog)
            .aria_label("Quick Theme Switcher")
            .w(px(layout.width))
            .max_h(px(layout.height))
            .rounded(px(if layout.compact { 10. } else { 16. }))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let panel = if layout.compact {
            self.compact_panel(panel, &layout, w, cx)
        } else {
            let mut panel = panel
                .overflow_y_scroll()
                .px_4()
                .py_3()
                .gap(px(10.))
                .child(self.heading(&layout, w, cx))
                .child(self.strip(&layout, w, cx));
            if let Some(pin) = &self.browser.pin {
                let source = wallpaper_label(Some(pin.status));
                let available = self.can_follow();
                panel = panel.child(
                    row()
                        .flex_wrap()
                        .flex_shrink_0()
                        .child(label(source))
                        .child(self.action(Control::Follow, "Follow theme wallpaper", available, w, cx))
                        .when(!available, |d| d.child("Keep a theme before unpinning the wallpaper.")),
                );
            }
            panel.child(self.footer(&layout, w, cx))
        };
        let menu = self.menu_open.then(|| {
            let (menu, focused) = super::menu::render(self, layout.width, p.ui, w, cx);
            self.focus_visible = focused;
            menu
        });
        if !self.focus_visible {
            if self.menu_open {
                w.focus(&self.controls.handle(Control::Filter(self.browser.filter), cx), cx);
            } else {
                if self.backgrounds().is_empty() && !self.can_follow() {
                    self.browser.wallpapers = false;
                }
                self.focus_cursor(w, cx);
            }
        }
        div()
            .id("theme-backdrop")
            .size_full()
            .relative()
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .text_color(rgb(p.text))
            .flex()
            .items_end()
            .pb(px(if layout.compact { 4. } else { 14. }))
            .justify_center()
            .key_context("ThemeSwitcher")
            .on_action(cx.listener(|s, _: &Close, w, cx| s.escape(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.close(w, cx)))
            .children((!layout.compact || !self.menu_open).then_some(panel))
            .children(menu)
    }
}
