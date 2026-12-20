// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher, browse::visible};
use crate::{model::Popover, ui::Close};
use crowbar_theme::{typography::TextSize, wallpaper::Status};
use crowbar_ui::compact::{accent_caption, choice_frame, focus_ring, quiet_action, search_field, shortcut, signal};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, Icon, UiPalette, artwork_title, bind_activate, button, styled_desktop_scene,
    wallpaper_label,
};
use gpui::{prelude::*, *};
use std::{ops::Range, sync::Arc};

mod compact;

const REOPEN: &str = "Some apps may need reopening.";
const NAME_ROW: f32 = 21.;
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
    fn new(view: &ThemeSwitcher, w: &Window, text: TextSize) -> Self {
        let width: f32 = w.viewport_size().width.into();
        let width = if width > 0. { width } else { 800. };
        let height = f32::from(w.viewport_size().height);
        let height = if height > 0. { height } else { 640. };
        let compact = super::compact(w);
        let limit = if compact {
            1
        } else {
            ((width - 138.) / 218.).floor().clamp(1., 5.) as usize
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
                (width - 32.).min(1190.)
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
            152. + name
        }
    }

    fn tile_width(&self) -> f32 {
        if self.compact {
            (self.width - 78.).clamp(1., 210.)
        } else {
            210.
        }
    }

    fn inline(&self) -> bool {
        self.tile_width() >= 192. && self.tile_height() < 82. + taller(self.text, NAME_ROW)
    }

    fn scene_width(&self) -> Option<f32> {
        let width = if self.inline() {
            ((self.tile_height() - 8.) * 16. / 9.).min(self.tile_width() - 120.)
        } else {
            ((self.tile_height() - 8. - self.text.grow(NAME_ROW)) * 16. / 9.).min(self.tile_width() - 10.)
        };
        (width >= 72.).then_some(width.min(196.))
    }

    fn fit_tile(&self, ui: UiPalette, tile: Stateful<Div>) -> Stateful<Div> {
        tile.when(self.compact, |tile| {
            tile.w(px(self.tile_width()))
                .h(px(self.tile_height()))
                .justify_center()
                .gap(px(3.))
                .when(self.inline(), |tile| tile.flex_row().gap(px(7.)))
                .p(px(2.))
                .text_size(ui.interface.px(11.5))
                .rounded(px(7.))
        })
    }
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
        if self.browser.defaults {
            return None;
        }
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
        if model.trial_sequence.is_none() {
            self.pictures.saved = model.wallpaper.as_ref().map(|p| p.image.clone());
        }
        if layout.scene_width().is_some() && (self.browser.defaults || !model.preferences.studio) {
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
        let handle = (enabled && !self.browser.busy).then(|| self.controls.handle(control.clone(), cx));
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
            !matches!(control, Control::Keep | Control::Themes | Control::Wallpapers),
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
            .w(px(32.))
            .px_0()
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
            .w(px(210.))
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

    fn preview_colors(&self, index: usize, cx: &App) -> crowbar_theme::accessibility::DisplayColors {
        let mut prefs = self.browser.model.read(cx).preferences.clone();
        prefs.studio &= !self.browser.defaults;
        let theme = &self.browser.themes[index];
        prefs.display_colors(
            theme.appearance,
            &theme.colors,
            self.browser.accents(index).unwrap_or_default().into(),
        )
    }

    fn theme_card(&mut self, index: usize, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.browser.model.read(cx);
        let theme = &self.browser.themes[index];
        let hint = self.browser.hint(index);
        let pinned = self.browser.pin.is_some() && !self.browser.defaults;
        let studio = m.preferences.studio && !self.browser.defaults;
        let image = if studio {
            None
        } else if let Some(image) = self.desktop_picture(index, None, cx) {
            Some(image)
        } else if pinned {
            m.wallpaper
                .as_ref()
                .filter(|p| Some(&p.info) == self.browser.pin.as_ref())
                .map(|p| p.image.clone())
        } else {
            self.browser
                .tile_key(index)
                .and_then(|key| self.pictures.get(&key))
                .map(|tile| tile.image.clone())
        };
        let display = self.preview_colors(index, cx);
        let palette = UiPalette::from_display(&display);
        let name = theme.name.clone();
        let id = theme.id.clone();
        let preview = self.displayed(cx).is_some_and(|live| live.choice.index == index);
        let selected = preview || m.trial_sequence.is_none() && self.browser.active == Some(index);
        let source = if hint.is_some_and(|h| h.personal_theme) {
            "Personal"
        } else {
            "Installed"
        };
        let status = if preview {
            "Preview"
        } else if Some(index) == self.browser.active {
            "Saved"
        } else if self
            .browser
            .pending
            .as_ref()
            .is_some_and(|pending| pending.choice.index == index)
        {
            "Loading…"
        } else {
            source
        };
        let favorite = hint.is_some_and(|h| h.favorite == Some(true));
        let mut desc = format!("Theme: {name} · {source} · {id} · {status}");
        if favorite {
            desc.push_str(" · Favorite");
        }
        if let Some(note) = display.contrast.notice() {
            desc.push_str(" · ");
            desc.push_str(note);
        }
        if self.browser.accents(index).is_some() {
            desc.push_str(" · Accent: ");
            desc.push_str(&display.accent.explanation());
        }
        let candidate = !selected && self.enter_previews_theme(index, w, cx);
        let hover = m.palette().surface;
        let muted = m.palette().muted;
        let ui = m.palette().ui;
        let visuals = if self.browser.defaults {
            Default::default()
        } else {
            m.visuals()
        };
        let palette_text = signal(ui);
        layout
            .fit_tile(ui, self.tile(Control::Theme(id), desc, selected, w, cx))
            .when(candidate, |el| el.bg(rgb(hover)))
            .when_some(layout.scene_width(), |el, width| {
                el.child(styled_desktop_scene(
                    image,
                    palette,
                    width,
                    palette.surface_style(visuals),
                ))
            })
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .h(ui.grow(NAME_ROW))
                    .justify_between()
                    .child(
                        row()
                            .min_w_0()
                            .gap(px(6.))
                            .when(favorite, |caption| {
                                caption.child(crowbar_ui::compact::favorite_star(ui))
                            })
                            .child(label(name).font_weight(ui.interface.emphasis())),
                    )
                    .when(selected, |row| {
                        row.child(ui.icon(Icon::Check, palette_text, 15.).flex_none())
                    })
                    .when(
                        !selected && (candidate || !layout.compact && status != "Installed"),
                        |row| {
                            let text = if candidate && (layout.compact || status == "Installed") {
                                "↵"
                            } else {
                                status
                            };
                            row.child(
                                label(text)
                                    .flex_shrink_0()
                                    .text_size(ui.interface.px(12.))
                                    .text_color(rgb(muted)),
                            )
                        },
                    ),
            )
    }

    fn picture_card(
        &mut self,
        index: usize,
        name: String,
        layout: &Layout,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let m = self.browser.model.read(cx);
        let selected = if let Some(live) = self.displayed(cx) {
            live.choice.index == index && live.owner.info().background.as_ref() == Some(&name)
        } else {
            m.trial_sequence.is_none()
                && self.browser.active == Some(index)
                && self.browser.saved_picture.as_ref() == Some(&name)
        };
        let title = if self.browser.hint(index).is_some_and(|h| h.personal_theme) {
            name.clone()
        } else {
            artwork_title(&name)
        };
        let ui = m.palette().ui;
        let check = signal(ui);
        let key = self.browser.key(index, &name);
        let mut picture = div()
            .w_full()
            .h(px(110.))
            .border_1()
            .border_color(rgba((m.palette().text << 8) | 0x30))
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(m.palette().canvas))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(m.palette().muted));
        if m.preferences.studio && !self.browser.defaults {
            picture = picture.child("Studio Mode");
        } else if let Some(image) = self.desktop_picture(index, Some(&name), cx) {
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
                    Control::Background(name.clone()),
                    format!("Wallpaper: {title}"),
                    selected,
                    w,
                    cx,
                ),
            )
            .aria_description(name)
            .when_some(layout.scene_width(), |tile, width| {
                tile.child(picture.when(layout.compact, |picture| {
                    picture.flex_none().w(px(width)).h(px(width * 9. / 16.))
                }))
            })
            .child(
                row()
                    .w_full()
                    .min_w_0()
                    .h(ui.grow(NAME_ROW))
                    .justify_between()
                    .child(label(title).font_weight(ui.interface.emphasis()))
                    .when(selected, |el| el.child(ui.icon(Icon::Check, check, 15.).flex_none())),
            )
    }

    fn empty_message(&self) -> &'static str {
        if self.browser.themes.is_empty() {
            "Loading installed themes…"
        } else if self.browser.query.is_empty() && self.browser.filter == Filter::Favorites {
            "No favorite themes yet"
        } else if self.browser.query.is_empty() && self.browser.filter == Filter::Recent {
            "No recent themes yet"
        } else {
            "No matching themes"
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
            let empty = self.empty_message();
            let p = self.browser.model.read(cx).palette();
            if layout.compact {
                return content.when(!self.browser.themes.is_empty(), |row| {
                    row.child(self.small_action(Control::ShowAll, "Show all themes", true, w, cx))
                });
            }
            let message = if self.browser.query.is_empty() {
                empty.to_owned()
            } else {
                format!("No themes match “{}”", self.browser.query)
            };
            return content
                .flex_col()
                .gap_3()
                .child(
                    label(message)
                        .id("theme-empty")
                        .role(Role::Status)
                        .aria_label(empty)
                        .max_w_full()
                        .text_size(p.interface.px(15.))
                        .font_weight(p.interface.emphasis()),
                )
                .when(!self.browser.themes.is_empty(), |row| {
                    row.child(self.action(Control::ShowAll, "Show all themes", true, w, cx))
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
        if !arrows && !layout.compact {
            content = content.justify_start();
        }
        let mut strip = row()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label(title)
            .when(layout.compact, |strip| {
                strip.aria_description(format!("{} of {}", layout.position + 1, layout.results))
            })
            .when(!layout.compact && !arrows && layout.results == layout.limit, |strip| {
                strip.w_full().justify_between()
            })
            .on_scroll(cx.listener(Self::scroll_strip));
        if arrows {
            content = content.child(arrow(self, previous, cx));
        }
        for &index in &layout.themes {
            strip = strip.child(self.theme_card(index, layout, w, cx));
        }
        if let Some(index) = self.browser.index() {
            for i in layout.pictures.clone() {
                strip = strip.child(self.picture_card(index, self.backgrounds()[i].clone(), layout, w, cx));
            }
        }
        content
            .child(strip)
            .when(arrows, |row| row.child(arrow(self, next, cx)))
    }

    fn desktop_index(&self, cx: &App) -> Option<usize> {
        self.displayed(cx).map(|live| live.choice.index).or(self.browser.active)
    }

    fn status(&self, layout: &Layout, note_by_keep: bool, w: &Window, cx: &App) -> Stateful<Div> {
        let p = self.browser.model.read(cx).palette().ui;
        let line = || {
            div()
                .id("theme-status")
                .role(Role::Status)
                .min_h(p.grow(24.))
                .flex()
                .items_center()
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
        };
        let message = |text: String| line().aria_label(text.clone()).child(text);
        if let Some((_, warning)) = &self.browser.warning {
            return message(warning.clone());
        }
        if let Some(text) = &self.browser.message {
            return message(text.clone());
        }
        if self.browser.pending.is_some() || self.browser.live.is_some() && self.displayed(cx).is_none() {
            return message("Loading preview…".into());
        }
        if self.browser.index().is_none() && !self.browser.themes.is_empty() {
            return line()
                .aria_label("Ctrl+L  Show all themes")
                .child(shortcut("Ctrl+L", "Show all themes", p));
        }
        if self.can_follow()
            && self
                .controls
                .get(&Control::Follow)
                .is_some_and(|handle| handle.is_focused(w))
        {
            return message("Enter unpins your picture and restores the saved theme’s wallpaper.".into());
        }
        if let Some(index) = self.browser.index()
            && self.desktop_index(cx) != Some(index)
        {
            let name = &self.browser.themes[index].name;
            return message(if self.enter_previews_theme(index, w, cx) {
                format!("Press Enter to preview {name}")
            } else {
                format!("Choose {name} to preview it.")
            });
        }
        if let Some(note) = p.contrast.notice() {
            return message(if self.displayed(cx).is_some() && !note_by_keep {
                format!("{note} · {REOPEN}")
            } else {
                note.into()
            });
        }
        if self.browser.defaults {
            return message("Showing original designs. Your desktop keeps its locks.".into());
        }
        if self.browser.model.read(cx).preferences.studio {
            return message("Studio Mode keeps the desktop neutral.".into());
        }
        if let Some(live) = self.displayed(cx) {
            if self.browser.busy || self.menu_open || !self.cursor_focused(w) || !layout.holds(798.) {
                return message(REOPEN.into());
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
            if self.browser.cursor.as_ref().is_some_and(|choice| live.matches(choice)) {
                keys.push(("Enter", "Keep"));
            }
            keys.push(("Esc", "Cancel"));
            let hints = keys
                .iter()
                .map(|(key, action)| format!("{key} {action}"))
                .collect::<Vec<_>>()
                .join("   ");
            let guides = row()
                .gap_4()
                .children(keys.into_iter().map(|(key, action)| shortcut(key, action, p)));
            return if note_by_keep {
                line().aria_label(hints).child(guides)
            } else {
                line()
                    .aria_label(format!("{hints}   {REOPEN}"))
                    .child(guides.child(label(REOPEN)))
            };
        }
        if self.browser.wallpapers && !self.backgrounds().is_empty() {
            return line().aria_label("← →  Try wallpapers     ↑  Themes").child(
                row()
                    .gap_4()
                    .child(shortcut("← →", "Try wallpapers", p))
                    .child(shortcut("↑", "Themes", p)),
            );
        }
        if self.browser.pin.is_some() {
            return message("Your pinned picture stays across themes.".into());
        }
        if self
            .browser
            .index()
            .is_some_and(|i| self.browser.themes[i].backgrounds.is_empty())
        {
            return message("This design has no wallpapers.".into());
        }
        if self.backgrounds().is_empty() && self.browser.index().is_some() {
            return message("Preview this theme to browse its wallpapers.".into());
        }
        line().aria_label("← →  Try themes     ↓  Wallpapers").child(
            row()
                .gap_4()
                .child(shortcut("← →", "Try themes", p))
                .child(shortcut("↓", "Wallpapers", p)),
        )
    }

    fn heading(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.browser.model.read(cx).palette();
        let tab = |view: &mut Self, control, text, selected, cx: &mut Context<Self>| {
            let enabled = control != Control::Wallpapers || !view.backgrounds().is_empty();
            view.action(control, text, enabled, w, cx)
                .role(Role::Tab)
                .aria_selected(selected)
                .px_2()
                .text_size(p.interface.px(14.))
                .text_color(rgb(if selected { p.text } else { p.muted }))
                .when(selected, |el| {
                    el.bg(rgba((signal(p.ui) << 8) | 0x1c)).text_color(rgb(signal(p.ui)))
                })
        };
        let filter = match self.browser.filter {
            Filter::All => "Themes",
            Filter::Favorites => "Favorites",
            Filter::Recent => "Recent",
        };
        let tabs = row()
            .id("theme-modes")
            .role(Role::TabList)
            .aria_label("Browse")
            .child(tab(self, Control::Themes, filter, !layout.wallpapers, cx))
            .child(tab(self, Control::Wallpapers, "Wallpapers", layout.wallpapers, cx));
        let field = if layout.wallpapers
            && let Some(index) = self.browser.index()
        {
            label(format!("Wallpapers for {}", self.browser.themes[index].name))
                .text_size(p.interface.px(14.))
                .font_weight(p.interface.emphasis())
                .text_right()
        } else {
            let clear = (!self.browser.query.is_empty() || self.browser.filter != Filter::All).then(|| {
                self.action(
                    Control::Clear,
                    ButtonLabel::icon(Icon::Close, "Clear search"),
                    true,
                    w,
                    cx,
                )
            });
            search_field(&self.input, clear, p.ui, w, cx).h(p.grow(34.))
        };
        let search = row()
            .min_h(p.grow(34.))
            .child(field.w(p.grow(if layout.holds(700.) { 216. } else { 144. })))
            .child(
                self.action(
                    Control::More,
                    ButtonLabel::icon(Icon::More, "Theme options"),
                    true,
                    w,
                    cx,
                )
                .aria_description("Favorites, recent themes, defaults and Theme Studio"),
            );
        let count = match layout.results {
            0 => "0 matches".to_owned(),
            total => format!("{} of {total}", layout.position + 1),
        };
        row()
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .child(
                row()
                    .child(tabs)
                    .child(label(count).text_size(p.interface.px(12.)).text_color(rgb(p.muted))),
            )
            .child(search)
    }

    fn footer(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.browser.model.read(cx).palette();
        let ready = self.displayed(cx).is_some();
        let customize = ready || self.browser.live.is_none() && self.browser.pending.is_none();
        let title = if let Some(live) = self.displayed(cx) {
            let index = live.choice.index;
            let mut title = format!("Previewing {}", self.browser.themes[index].name);
            if self.browser.pin.is_none()
                && !self.browser.model.read(cx).preferences.studio
                && let Some(name) = &live.owner.info().background
                && !self.browser.hint(index).is_some_and(|hint| hint.personal_theme)
            {
                title.push_str(" · ");
                title.push_str(&artwork_title(name));
            }
            title
        } else {
            self.browser
                .saved_name
                .as_ref()
                .map_or_else(|| "Browsing themes".into(), |name| format!("Saved · {name}"))
        };
        let note_by_keep = ready
            && layout.holds(984.)
            && !self.browser.busy
            && !self.menu_open
            && self.cursor_focused(w)
            && !self.browser.model.read(cx).preferences.studio
            && !self.browser.defaults;
        let status = self.status(layout, note_by_keep, w, cx);
        let mut heading = row().gap_4().flex_wrap().child(
            label(title)
                .font_weight(p.interface.emphasis())
                .text_size(p.interface.px(14.)),
        );
        if let Some(index) = self.desktop_index(cx)
            && self.browser.accents(index).is_some()
        {
            let accent = self.preview_colors(index, cx).accent;
            let text = format!("Accent: {}", accent.explanation());
            heading = heading.child(
                row()
                    .id("accent-hint")
                    .role(Role::Status)
                    .aria_label(text)
                    .bg(rgba((p.ui.text << 8) | 0x10))
                    .rounded(px(5.))
                    .px_2()
                    .py(px(1.))
                    .gap(px(6.))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted))
                    .child(div().size(px(10.)).rounded_full().bg(rgb(accent.value.rgb())))
                    .child(accent_caption(accent)),
            );
        }
        if ready
            && let Some(saved) = &self.browser.saved_name
            && !self.browser.active.is_some_and(|index| layout.themes.contains(&index))
        {
            let message = format!("Cancel returns to {saved}");
            heading = heading.child(
                label(message.clone())
                    .id("saved-theme-return")
                    .role(Role::Status)
                    .aria_label(message)
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.muted)),
            );
        }
        let summary = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(2.))
            .when(layout.holds(560.), gpui::Styled::flex_1)
            .child(heading)
            .child(status);
        let dismiss = if self.browser.live.is_some() || self.browser.pending.is_some() {
            "Cancel"
        } else {
            "Close"
        };
        let actions = row()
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
        row()
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .child(summary)
            .child(actions)
    }
}

impl Render for ThemeSwitcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(w, cx);
        self.focus_visible = self.input.focus_handle(cx).is_focused(w);
        let p = self.browser.model.read(cx).palette();
        let layout = Layout::new(self, w, p.text_size());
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
            if let Some(info) = &self.browser.pin {
                let source = wallpaper_label(Some(Status {
                    revision: self.browser.revision,
                    origin: Some(info.origin),
                }));
                let available = self.can_follow();
                panel = panel.child(
                    row()
                        .flex_wrap()
                        .flex_shrink_0()
                        .child(label(source))
                        .child(self.action(Control::Follow, "Follow theme wallpaper", available, w, cx))
                        .when(!available, |d| d.child("Keep a theme before releasing the pin.")),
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
