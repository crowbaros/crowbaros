// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher, browse::visible};
use crate::{model::Popover, ui::Close};
use crowbar_theme::wallpaper::Status;
use crowbar_ui::{ButtonVariant, UiPalette, artwork_title, bind_activate, button, desktop_scene, wallpaper_label};
use gpui::{prelude::*, *};
use std::{ops::Range, sync::Arc};

struct Layout {
    width: f32,
    themes: Vec<usize>,
    pictures: Range<usize>,
    results: usize,
    position: usize,
    limit: usize,
    wallpapers: bool,
}

impl Layout {
    fn new(view: &ThemeSwitcher, w: &Window) -> Self {
        let width: f32 = w.viewport_size().width.into();
        let width = if width > 0. { width } else { 800. };
        let limit = ((width - 138.) / 218.).floor().clamp(1., 5.) as usize;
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
            width: (width - 32.).clamp(268., 1190.),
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
        let variant = if control == Control::Keep {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Ghost
        };
        let handle = (enabled && !self.busy).then(|| self.controls.handle(control.clone(), cx));
        self.focus_visible |= handle.as_ref().is_some_and(|handle| handle.is_focused(w));
        let id = SharedString::from(format!("switcher-{control:?}"));
        let el = button(id, handle.as_ref(), title, palette, w, variant, enabled && !self.busy)
            .h(px(34.))
            .px(px(9.))
            .text_size(px(13.))
            .whitespace_nowrap();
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
            .w(px(32.))
            .px_0()
            .text_size(px(24.))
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
            .border_color(transparent_black())
            .when(selected || focused, |el| el.border_color(rgb(p.focus)))
            .when(focused && w.last_input_was_keyboard(), gpui::Styled::border_dashed)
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
        let candidate = !selected && self.browser.index() == Some(index);
        let hover = m.palette().surface;
        let muted = m.palette().muted;
        let palette_text = m.palette().focus;
        self.tile(Control::Theme(id), desc, selected, w, cx)
            .when(candidate, |el| el.bg(rgb(hover)))
            .child(desktop_scene(image, palette, 196.))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(label(title).font_weight(FontWeight::SEMIBOLD))
                    .when(selected || candidate || status != "Installed", |row| {
                        row.child(
                            label(if selected {
                                "✓"
                            } else if candidate && status == "Installed" {
                                "↵"
                            } else {
                                status
                            })
                            .flex_shrink_0()
                            .text_size(px(if selected { 15. } else { 12. }))
                            .text_color(rgb(if selected { palette_text } else { muted })),
                        )
                    }),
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
        let title = if self.browser.hint(index).is_some_and(|h| h.personal_theme) {
            name.clone()
        } else {
            artwork_title(&name)
        };
        let key = self.browser.key(index, &name);
        let mut picture = div()
            .w_full()
            .h(px(110.))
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
            picture = picture.child(img(image).rounded(px(7.)).size_full().object_fit(ObjectFit::Cover));
        } else if let Some(tile) = key.as_ref().and_then(|k| self.pictures.get(k)) {
            picture = picture.child(
                img(tile.image.clone())
                    .rounded(px(7.))
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
        } else if key.is_none() && self.loading.is_none() || key.as_ref().is_some_and(|k| self.pictures.failed(k)) {
            picture = picture.child("Unavailable");
        } else {
            picture = picture.child("Loading…");
        }
        self.tile(
            Control::Background(name.clone()),
            format!("Wallpaper: {title}"),
            selected,
            w,
            cx,
        )
        .aria_description(name)
        .child(picture)
        .child(
            label(if selected { format!("✓ {title}") } else { title })
                .w_full()
                .font_weight(FontWeight::SEMIBOLD),
        )
    }

    fn strip(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut content = row().justify_center().h(px(152.)).flex_shrink_0();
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
            return content
                .flex_wrap()
                .child(
                    div()
                        .id("theme-empty")
                        .role(Role::Status)
                        .aria_label(empty)
                        .child(empty),
                )
                .when(!self.browser.themes.is_empty(), |row| {
                    row.child(self.action(
                        Control::Clear,
                        if self.browser.query.is_empty() {
                            "Show all themes"
                        } else {
                            "Clear search"
                        },
                        true,
                        w,
                        cx,
                    ))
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
        let arrows = layout.results > layout.limit && layout.width >= 326.;
        let mut strip = row()
            .id(id)
            .role(Role::RadioGroup)
            .aria_label(title)
            .justify_center()
            .on_scroll(cx.listener(Self::scroll_strip));
        if arrows {
            content = content.child(self.arrow(previous, w, cx));
        }
        for &index in &layout.themes {
            strip = strip.child(self.theme_card(index, w, cx));
        }
        if let Some(index) = self.browser.index() {
            for i in layout.pictures.clone() {
                strip = strip.child(self.picture_card(index, self.backgrounds()[i].clone(), w, cx));
            }
        }
        content
            .child(strip)
            .when(arrows, |row| row.child(self.arrow(next, w, cx)))
    }

    fn desktop_index(&self, cx: &App) -> Option<usize> {
        self.displayed(cx).map(|live| live.choice.index).or(self.browser.active)
    }

    fn status(&self, cx: &App) -> String {
        if let Some((_, warning)) = &self.warning {
            return warning.clone();
        }
        if let Some(message) = &self.message {
            return message.clone();
        }
        if self.pending.is_some() || self.live.is_some() && self.displayed(cx).is_none() {
            return "Loading preview…".into();
        }
        if self.browser.index().is_none() && !self.browser.themes.is_empty() {
            return "Ctrl L  Show all themes".into();
        }
        if let Some(index) = self.browser.index()
            && self.desktop_index(cx) != Some(index)
        {
            return format!("Press Enter to preview {}", self.browser.themes[index].name);
        }
        if self.browser.defaults {
            return "Showing original designs. Your desktop keeps its locks.".into();
        }
        if self.model.read(cx).preferences.studio {
            return "Studio Mode keeps the desktop neutral.".into();
        }
        if self.live.is_some() {
            return "Some apps may need reopening after you save.".into();
        }
        if self.browser.wallpapers && !self.backgrounds().is_empty() {
            return "← →  Try wallpapers     ↑  Themes".into();
        }
        if self.browser.pin.is_some() {
            return "Your pinned picture stays across themes.".into();
        }
        if self
            .browser
            .index()
            .is_some_and(|i| self.browser.themes[i].backgrounds.is_empty())
        {
            return "This design has no wallpapers.".into();
        }
        if self.backgrounds().is_empty() && self.browser.index().is_some() {
            return "Preview this theme to browse its wallpapers.".into();
        }
        "← →  Try themes     ↓  Wallpapers".into()
    }

    fn heading(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.model.read(cx).palette();
        let tab = |view: &mut Self, control, text, selected, cx: &mut Context<Self>| {
            view.action(control, text, true, w, cx)
                .role(Role::Tab)
                .aria_selected(selected)
                .px_2()
                .text_size(px(15.))
                .text_color(rgb(if selected { p.text } else { p.muted }))
                .when(selected, |el| el.bg(rgb(p.surface_elevated)).text_color(rgb(p.focus)))
        };
        let filter = match self.browser.filter {
            Filter::All => "Themes",
            Filter::Favorites => "Favorites",
            Filter::Recent => "Recent",
        };
        let mut tabs = row()
            .id("theme-modes")
            .role(Role::TabList)
            .aria_label("Browse")
            .child(tab(self, Control::Themes, filter, !layout.wallpapers, cx));
        if !self.backgrounds().is_empty() {
            tabs = tabs.child(tab(self, Control::Wallpapers, "Wallpapers", layout.wallpapers, cx));
        }
        let search = row()
            .child(
                div()
                    .w(px(if layout.width < 700. { 144. } else { 216. }))
                    .child(self.input.clone()),
            )
            .when(
                layout.results > 0 && (!self.browser.query.is_empty() || self.browser.filter != Filter::All),
                |el| {
                    el.child(
                        self.action(Control::Clear, "×", true, w, cx)
                            .aria_label("Clear search")
                            .text_size(px(20.)),
                    )
                },
            )
            .child(
                self.action(Control::More, "•••", true, w, cx)
                    .aria_label("Theme options")
                    .aria_description("Favorites, recent themes, defaults and Theme Studio"),
            );
        row()
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .child(row().child(tabs).when(layout.results > 0, |el| {
                el.child(
                    label(format!("{} of {}", layout.position + 1, layout.results))
                        .text_size(px(12.))
                        .text_color(rgb(p.muted)),
                )
            }))
            .child(search)
    }

    fn footer(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.model.read(cx).palette();
        let ready = self.displayed(cx).is_some();
        let customize = ready || self.live.is_none() && self.pending.is_none();
        let title = if let Some(live) = self.displayed(cx) {
            format!("Previewing {}", self.browser.themes[live.choice.index].name)
        } else {
            self.browser
                .saved_name
                .as_ref()
                .map_or_else(|| "Browsing themes".into(), |name| format!("Saved · {name}"))
        };
        let status = self.status(cx);
        let mut heading = row()
            .flex_wrap()
            .child(label(title).font_weight(FontWeight::SEMIBOLD).text_size(px(14.)));
        if let Some(index) = self.desktop_index(cx)
            && let Some(accents) = self.browser.accents(index)
        {
            let accent = accents.resolve(
                &self.browser.themes[index].colors,
                self.model.read(cx).preferences.studio,
            );
            let text = format!("Accent: {}", accent.explanation());
            heading = heading.child(
                div()
                    .id("accent-hint")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(text),
            );
        }
        let summary = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(2.))
            .when(layout.width >= 560., gpui::Styled::flex_1)
            .child(heading)
            .child(
                div()
                    .id("theme-status")
                    .role(Role::Status)
                    .aria_label(status.clone())
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child(status),
            );
        let actions = row()
            .child(self.action(Control::Customize, "Customize", customize, w, cx))
            .child(self.action(Control::Cancel, "Cancel", true, w, cx))
            .when(ready, |el| {
                el.child(self.action(Control::Keep, "Keep", true, w, cx).px_4())
            });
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
        let layout = Layout::new(self, w);
        self.prepare_tiles(&layout, w, cx);
        let p = self.model.read(cx).palette();
        self.input.update(cx, |input, _| input.set_palette(p.ui));
        let height = f32::from(w.viewport_size().height);
        let mut panel = div()
            .id("theme-panel")
            .role(Role::Dialog)
            .aria_label("Quick Theme Switcher")
            .w(px(layout.width))
            .max_h(px(if height > 0. { (height - 32.).max(220.) } else { 640. }))
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(p.line))
            .bg(rgb(p.canvas))
            .flex()
            .flex_col()
            .gap(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        panel = panel.child(self.footer(&layout, w, cx));
        let menu = self.menu_open.then(|| {
            let (menu, focused) = super::menu::render(&self.browser, &mut self.controls, layout.width, p.ui, w, cx);
            self.focus_visible |= focused;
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
            .font_family(crowbar_ui::FONT_UI)
            .text_size(px(13.))
            .text_color(rgb(p.text))
            .flex()
            .items_end()
            .pb(px(4.))
            .justify_center()
            .key_context("ThemeSwitcher")
            .on_action(cx.listener(|s, _: &Close, w, cx| s.escape(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.close(w, cx)))
            .child(panel)
            .children(menu)
    }
}
