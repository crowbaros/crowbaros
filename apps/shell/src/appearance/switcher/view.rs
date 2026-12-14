// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher, browse::visible};
use crate::{model::Popover, theme::Wallpaper, ui::Close};
use crowbar_theme::wallpaper::Status;
use crowbar_ui::{ButtonVariant, UiPalette, bind_activate, button, desktop_scene, wallpaper_label};
use gpui::{prelude::*, *};
use std::{ops::Range, sync::Arc};

struct Layout {
    width: f32,
    themes: Vec<usize>,
    pictures: Range<usize>,
    results: usize,
}

impl Layout {
    fn new(view: &ThemeSwitcher, w: &Window) -> Self {
        let width: f32 = w.viewport_size().width.into();
        let width = if width > 0. { width } else { 800. };
        let limit = if width >= 784. {
            3
        } else if width >= 564. {
            2
        } else {
            1
        };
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
            width: (width - 24.).clamp(320., 760.),
            themes: results[visible(results.len(), position, limit)].into(),
            pictures: visible(names.len(), picture, limit),
            results: results.len(),
        }
    }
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
            return self.model.read(cx).wallpaper.as_ref().map(|p| p.image.clone());
        }
        if self.browser.active == Some(index) && (name.is_none() || self.browser.saved_picture.as_deref() == name) {
            return self.pictures.saved.clone();
        }
        None
    }

    fn prepare_tiles(&mut self, layout: &Layout, w: &mut Window, cx: &mut Context<Self>) {
        let mut keys = Vec::new();
        let model = self.model.read(cx);
        if model.trial_sequence.is_none() {
            self.pictures.saved = model.wallpaper.as_ref().map(|p| p.image.clone());
        }
        if self.browser.defaults || !model.preferences.studio {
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
        self.pictures.load(self.model.read(cx).launcher_client.clone(), cx);
    }

    fn link(&self, el: Stateful<Div>, control: Control, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.entity().downgrade();
        bind_activate(el, enabled && !self.busy, move |w, cx| {
            let _ = view.update(cx, |this, cx| this.activate(control.clone(), w, cx));
        })
    }

    fn action(
        &mut self,
        control: Control,
        title: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = self.model.read(cx).palette().ui;
        let selected = matches!(control, Control::Filter(f) if self.browser.filter == f)
            || matches!(control, Control::Defaults) && self.browser.defaults;
        let variant = match control {
            Control::Keep => ButtonVariant::Primary,
            Control::Favorite | Control::Cancel | Control::CreateTheme => ButtonVariant::Ghost,
            Control::Filter(_) if !selected => ButtonVariant::Ghost,
            _ => ButtonVariant::Secondary,
        };
        let handle = (enabled && !self.busy).then(|| self.controls.handle(control.clone(), cx));
        self.focus_visible |= handle.as_ref().is_some_and(|handle| handle.is_focused(w));
        let id = SharedString::from(format!("switcher-{control:?}"));
        let el = button(id, handle.as_ref(), title, palette, w, variant, enabled && !self.busy)
            .h(px(34.))
            .px(px(9.))
            .text_size(px(12.))
            .whitespace_nowrap()
            .when(selected, |el| el.border_color(rgb(palette.focus)));
        self.link(el, control, enabled, cx)
    }

    fn arrow(&mut self, control: Control, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (text, name) = match control {
            Control::PreviousBackground => ("‹", "Previous wallpaper"),
            Control::NextBackground => ("›", "Next wallpaper"),
            Control::PreviousTheme => ("‹", "Previous theme"),
            _ => ("›", "Next theme"),
        };
        self.action(control, text, true, w, cx)
            .w(px(28.))
            .px_0()
            .text_size(px(20.))
            .aria_label(name)
    }

    fn tile(
        &mut self,
        control: Control,
        title: String,
        selected: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.model.read(cx).palette();
        let focus = self.controls.handle(control.clone(), cx);
        let focused = focus.is_focused(w);
        self.focus_visible |= focused;
        let el = div()
            .id(SharedString::from(format!("switcher-{control:?}")))
            .role(Role::RadioButton)
            .aria_label(title)
            .aria_disabled(self.busy)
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
            .border_2()
            .border_color(rgb(if selected || focused { p.focus } else { p.line }))
            .when(focused, gpui::Styled::border_dashed)
            .bg(rgb(if selected { p.surface } else { p.canvas }))
            .hover(move |el| el.bg(rgb(p.surface_elevated)));
        self.link(el, control, true, cx)
    }

    fn theme_card(&mut self, index: usize, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.model.read(cx);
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
        let accents = self.browser.accents(index);
        let palette = if studio {
            m.palette().ui
        } else if let Some(accents) = accents {
            UiPalette::from_colors(&accents.colors(&theme.colors, false), theme.appearance.is_dark())
        } else {
            UiPalette::from_theme(theme)
        };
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
            .pending
            .as_ref()
            .is_some_and(|pending| pending.choice.index == index)
        {
            "Loading…"
        } else {
            source
        };
        let star = if hint.is_some_and(|h| h.favorite == Some(true)) {
            "★ "
        } else {
            ""
        };
        let title = format!("{star}{name}");
        let mut desc = format!("Theme: {title} · {source} · {id} · {status}");
        if let Some(accents) = accents {
            let accent = accents.resolve(&theme.colors, studio);
            desc.push_str(" · Accent: ");
            desc.push_str(&accent.explanation());
        }
        let muted = m.palette().muted;
        self.tile(Control::Theme(id), desc, selected, w, cx)
            .child(desktop_scene(image, palette))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(label(title).font_weight(FontWeight::SEMIBOLD))
                    .child(label(status).flex_shrink_0().text_size(px(11.)).text_color(rgb(muted))),
            )
    }

    fn picture_card(&mut self, index: usize, name: String, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let m = self.model.read(cx);
        let selected = if let Some(live) = self.displayed(cx) {
            live.choice.index == index && live.owner.info().background.as_ref() == Some(&name)
        } else {
            m.trial_sequence.is_none()
                && self.browser.active == Some(index)
                && self.browser.saved_picture.as_ref() == Some(&name)
        };
        let title = Wallpaper::ALL
            .iter()
            .find(|p| p.background_filename() == name)
            .map_or_else(|| name.clone(), |p| p.label().to_owned());
        let key = self.browser.key(index, &name);
        let mut picture = div()
            .w_full()
            .h(px(48.))
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(m.palette().canvas))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(m.palette().muted));
        if m.preferences.studio && !self.browser.defaults {
            picture = picture.child("Studio Mode");
        } else if let Some(image) = self.desktop_picture(index, Some(&name), cx) {
            picture = picture.child(img(image).size_full().object_fit(ObjectFit::Cover));
        } else if let Some(tile) = key.as_ref().and_then(|k| self.pictures.get(k)) {
            picture = picture.child(img(tile.image.clone()).size_full().object_fit(ObjectFit::Cover));
        } else if key.is_none() && self.loading.is_none() || key.as_ref().is_some_and(|k| self.pictures.failed(k)) {
            picture = picture.child("Unavailable");
        } else {
            picture = picture.child("Loading…");
        }
        self.tile(
            Control::Background(name),
            format!("Wallpaper: {title}"),
            selected,
            w,
            cx,
        )
        .child(picture)
        .child(
            label(if selected { format!("✓ {title}") } else { title })
                .w_full()
                .text_size(px(12.)),
        )
    }

    fn gallery(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut content = div().flex().flex_col().gap(px(10.));
        if layout.results == 0 {
            let empty = if self.browser.themes.is_empty() {
                "Loading installed themes…"
            } else if self.browser.query.is_empty() && self.browser.filter == Filter::Favorites {
                "No favorite themes yet"
            } else if self.browser.query.is_empty() && self.browser.filter == Filter::Recent {
                "No recent themes yet"
            } else {
                "No matching themes"
            };
            return content.child(
                row()
                    .justify_center()
                    .h(px(156.))
                    .child(
                        div()
                            .id("theme-empty")
                            .role(Role::Status)
                            .aria_label(empty)
                            .child(empty),
                    )
                    .child(self.action(Control::Clear, "Clear search", true, w, cx)),
            );
        }
        let mut themes = row()
            .id("theme-list")
            .role(Role::RadioGroup)
            .aria_label("Themes")
            .justify_center();
        themes = themes.child(self.arrow(Control::PreviousTheme, w, cx));
        for &index in &layout.themes {
            themes = themes.child(self.theme_card(index, w, cx));
        }
        content = content.child(themes.child(self.arrow(Control::NextTheme, w, cx)));
        if let Some(index) = self.browser.index()
            && let Some(accents) = self.browser.accents(index)
        {
            let accent = accents.resolve(
                &self.browser.themes[index].colors,
                self.model.read(cx).preferences.studio,
            );
            let text = format!("Accent: {}", accent.explanation());
            content = content.child(
                div()
                    .id("accent-hint")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .text_size(px(12.))
                    .text_center()
                    .child(text),
            );
        }
        if let Some(info) = &self.browser.pin {
            let source = wallpaper_label(Some(Status {
                revision: self.browser.revision,
                origin: Some(info.origin),
            }));
            let available = self.can_follow();
            content = content.child(
                row()
                    .justify_center()
                    .flex_wrap()
                    .child(label(source))
                    .child(self.action(Control::Follow, "Follow theme wallpaper", available, w, cx))
                    .when(!available, |d| d.child("Keep a theme before releasing the pin.")),
            );
        } else if let Some(index) = self.browser.index()
            && !layout.pictures.is_empty()
        {
            let mut strip = row()
                .id("theme-backgrounds")
                .role(Role::RadioGroup)
                .aria_label("Wallpapers")
                .justify_center()
                .child(self.arrow(Control::PreviousBackground, w, cx));
            for i in layout.pictures.clone() {
                strip = strip.child(self.picture_card(index, self.backgrounds()[i].clone(), w, cx));
            }
            content = content.child(strip.child(self.arrow(Control::NextBackground, w, cx)));
        } else {
            let hint = if self
                .browser
                .index()
                .is_some_and(|i| self.browser.themes[i].backgrounds.is_empty())
            {
                "This design has no wallpapers."
            } else {
                "Preview this theme to browse its wallpapers."
            };
            content = content.child(label(hint).id("wallpaper-hint").role(Role::Status).aria_label(hint));
        }
        content
    }

    fn status(&self, cx: &App) -> String {
        if let Some((_, warning)) = &self.warning {
            return warning.clone();
        }
        if let Some(message) = &self.message {
            return message.clone();
        }
        if self.pending.is_some() || self.live.is_some() && self.displayed(cx).is_none() {
            return "Waiting for the desktop preview…".into();
        }
        if self.browser.defaults {
            return "The cards show the author’s defaults. Your desktop keeps its locks.".into();
        }
        if self.model.read(cx).preferences.studio {
            return "Studio Mode keeps the desktop neutral.".into();
        }
        if self.live.is_some() {
            return "Enter keeps this preview. Terminals and GTK apps update on save and may need reopening.".into();
        }
        "← →  Try themes     ↓  Wallpapers     ↑  Themes     Enter  Keep     Esc  Cancel".into()
    }
}

impl Render for ThemeSwitcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(w, cx);
        self.focus_visible = self.input.focus_handle(cx).is_focused(w);
        let layout = Layout::new(self, w);
        self.prepare_tiles(&layout, w, cx);
        let p = self.model.read(cx).palette();
        self.input.update(cx, |input, _| input.set_palette(p.ui));
        let status = self.status(cx);
        let favorite = self
            .browser
            .index()
            .and_then(|index| self.browser.hint(index))
            .and_then(|h| h.favorite);
        let ready = self.displayed(cx).is_some();
        let customize = ready || self.live.is_none() && self.pending.is_none();
        let query = !self.browser.query.is_empty() || self.browser.filter != Filter::All;
        let comparison = self.browser.defaults;
        let title = if let Some(live) = self.displayed(cx) {
            format!("Previewing {}", self.browser.themes[live.choice.index].name)
        } else {
            self.browser
                .saved_name
                .as_ref()
                .map_or_else(|| "Browsing themes".to_owned(), |name| format!("Saved · {name}"))
        };
        let mut filters = row().flex_wrap();
        for (filter, title) in [
            (Filter::All, "All"),
            (Filter::Favorites, "Favorites"),
            (Filter::Recent, "Recent"),
        ] {
            filters = filters.child(self.action(Control::Filter(filter), title, true, w, cx));
        }
        filters = filters
            .child(self.action(
                Control::Favorite,
                if favorite == Some(true) {
                    "Unfavorite"
                } else {
                    "Favorite"
                },
                favorite.is_some(),
                w,
                cx,
            ))
            .child(self.action(
                Control::Defaults,
                if comparison {
                    "Show my choices"
                } else {
                    "See theme defaults"
                },
                true,
                w,
                cx,
            ));
        if query && layout.results > 0 {
            filters = filters.child(self.action(Control::Clear, "Clear search", true, w, cx));
        }
        let gallery = self.gallery(&layout, w, cx);
        let footer = row()
            .justify_between()
            .flex_wrap()
            .child(self.action(Control::CreateTheme, "Create theme…", true, w, cx))
            .child(
                row()
                    .flex_wrap()
                    .child(self.action(Control::Customize, "Customize", customize, w, cx))
                    .child(self.action(Control::Cancel, "Cancel", true, w, cx))
                    .child(self.action(Control::Keep, "Keep", ready, w, cx)),
            );
        if !self.focus_visible {
            if self.backgrounds().is_empty() {
                self.browser.wallpapers = false;
            }
            self.focus_cursor(w, cx);
        }
        let height = f32::from(w.viewport_size().height);
        let panel = div()
            .id("theme-panel")
            .role(Role::Dialog)
            .aria_label("Quick Theme Switcher")
            .w(px(layout.width))
            .max_h(px(if height > 0. { (height - 20.).max(220.) } else { 640. }))
            .overflow_y_scroll()
            .p(px(16.))
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                row()
                    .flex_shrink_0()
                    .justify_between()
                    .flex_wrap()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .child(label("Themes").text_size(px(21.)).font_weight(FontWeight::BOLD))
                            .child(label(title).text_color(rgb(p.muted))),
                    )
                    .child(div().w(px(224.)).child(self.input.clone())),
            )
            .child(filters.flex_shrink_0())
            .child(gallery.flex_shrink_0())
            .child(
                div()
                    .id("theme-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(status),
            )
            .child(footer.flex_shrink_0());
        div()
            .id("theme-backdrop")
            .size_full()
            .font_family(crowbar_ui::FONT_UI)
            .text_size(px(13.))
            .bg(rgba(0x080d124d))
            .text_color(rgb(p.text))
            .flex()
            .items_center()
            .justify_center()
            .key_context("ThemeSwitcher")
            .on_action(cx.listener(|s, _: &Close, w, cx| s.close(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.close(w, cx)))
            .child(panel)
    }
}
