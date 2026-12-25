// SPDX-License-Identifier: MIT

mod input;
#[cfg(test)]
mod interaction_tests;
mod menu;
mod pictures;
mod segments;
#[cfg(test)]
mod tests;
mod view;

use self::pictures::Pictures;
use super::{
    browse::{self, Browser, Choice, Filter},
    preview::{Live, Operation, Start, ThemeView},
};
use crate::{
    launcher_client::LauncherClient,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    ui::layer,
};
use crowbar_theme::{Appearance, typography::TextSize};
use crowbar_ui::{FocusPool, TextInput, TextInputEvent};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SwitcherControl {
    Themes,
    Wallpapers,
    More,
    Theme(String),
    Background(String),
    PreviousTheme,
    NextTheme,
    PreviousBackground,
    NextBackground,
    Filter(Filter),
    Tone(Option<Appearance>),
    Clear,
    ShowAll,
    Favorite,
    Follow,
    Customize,
    Keep,
    Cancel,
    CreateTheme,
}

pub(crate) struct ThemeSwitcher {
    browser: Browser,
    input: Entity<TextInput>,
    controls: FocusPool<SwitcherControl>,
    focus_visible: bool,
    pictures: Pictures,
    initial_focus: bool,
    menu_open: bool,
    menu_focus: FocusHandle,
    menu_scroll: ScrollHandle,
    wheel_delta: f32,
    _input_events: Subscription,
}

impl Popover for ThemeSwitcher {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.cancel(cx);
        self.dismiss(w, cx);
    }
}

fn compact(w: &Window, text: TextSize) -> bool {
    let size = w.viewport_size();
    (size.width > px(0.) && size.width < px(600.))
        || (size.height > px(0.) && size.height < px(view::strip_needs(text)))
}

impl ThemeSwitcher {
    fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.browser.loading = None;
        self.pictures.clear(w);
        clear_active_popover_if(&self.browser.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
        cx.refresh_windows();
    }

    pub(crate) fn rapid_preview(&self, saved: &crate::theme::Appearance) -> bool {
        self.browser.rapid_preview(saved)
    }

    fn displayed(&self, cx: &App) -> Option<&Live> {
        self.browser.displayed(cx)
    }

    fn backgrounds(&self) -> &[String] {
        let Some(index) = self.browser.index() else { return &[] };
        if self.browser.pin.is_some()
            || (self.browser.active != Some(index)
                && !self.browser.live.as_ref().is_some_and(|v| v.choice.index == index)
                && !self.browser.pending.as_ref().is_some_and(|v| v.choice.index == index))
        {
            return &[];
        }
        &self.browser.themes[index].backgrounds
    }

    fn can_follow(&self) -> bool {
        self.browser.pin.is_some()
            && self.browser.index().is_some()
            && self.browser.live.is_none()
            && self.browser.pending.is_none()
            && !self.browser.busy
    }

    fn compact(&self, w: &Window, cx: &App) -> bool {
        compact(w, self.browser.model.read(cx).palette().text_size())
    }

    fn favorite_target(&self, w: &Window, cx: &App) -> Option<(usize, bool)> {
        let index = self.browser.index()?;
        if self.compact(w, cx) && self.browser.wallpapers && self.can_follow() && self.browser.active != Some(index) {
            return None;
        }
        Some((index, self.browser.favorite(index)?))
    }

    fn customize_target(&self, cx: &App) -> Option<usize> {
        match self.displayed(cx) {
            Some(live) => Some(live.choice.index),
            None if self.browser.live.is_none() && self.browser.pending.is_none() => self.browser.active,
            None => None,
        }
    }

    fn keep_target(&self, w: &Window, cx: &App) -> Option<&Live> {
        let live = self.displayed(cx)?;
        if self.compact(w, cx) {
            let choice = self.browser.cursor.as_ref()?;
            if !live.matches(choice)
                || self.browser.wallpapers
                    && !self.backgrounds().is_empty()
                    && self.browser.background(choice.index) != live.owner.info().background.as_deref()
            {
                return None;
            }
        }
        Some(live)
    }

    fn cursor_control(&self) -> Option<SwitcherControl> {
        let index = self.browser.index()?;
        if self.browser.wallpapers && self.can_follow() {
            return Some(SwitcherControl::Follow);
        }
        if self.browser.wallpapers
            && !self.backgrounds().is_empty()
            && let Some(name) = self.browser.background(index)
        {
            return Some(SwitcherControl::Background(name.into()));
        }
        Some(SwitcherControl::Theme(self.browser.themes[index].id.clone()))
    }

    fn cursor_focused(&self, w: &Window) -> bool {
        self.cursor_control()
            .and_then(|control| self.controls.get(&control))
            .is_some_and(|handle| handle.is_focused(w))
    }

    fn focus_cursor(&mut self, w: &mut Window, cx: &mut App) {
        let handle = match self.cursor_control() {
            Some(control) => self.controls.handle(control, cx),
            None => self.input.focus_handle(cx),
        };
        w.focus(&handle, cx);
    }

    fn show_scope(&mut self, cx: &mut Context<Self>) {
        self.browser.message = None;
        self.browser.narrow();
        let search = format!("Search {}", self.browser.scope());
        self.input.update(cx, |input, cx| input.set_placeholder(search, cx));
    }

    fn narrow(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.show_scope(cx);
        self.focus_cursor(w, cx);
        cx.notify();
    }

    fn sync(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.browser.model.read(cx);
        if !self.browser.busy && self.browser.changed(model) {
            let focused = self.cursor_focused(w)
                || self
                    .controls
                    .get(&SwitcherControl::Follow)
                    .is_some_and(|handle| handle.is_focused(w));
            self.browser.refresh(cx);
            if self.browser.pin.is_some() {
                self.browser.wallpapers = false;
            }
            self.pictures.clear(w);
            self.browser.load_guide(w, cx);
            if focused {
                self.focus_cursor(w, cx);
            }
        } else if self.browser.sync_preview(cx) {
            self.preview_ended(w, cx);
        }
    }

    fn try_choice(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.busy {
            return;
        }
        self.browser.cursor = Some(choice.clone());
        self.focus_cursor(w, cx);
        cx.notify();
        self.browser.preview(choice, w, cx);
    }
}

impl ThemeView for ThemeSwitcher {
    fn browser(&mut self) -> &mut Browser {
        &mut self.browser
    }

    fn prepare_preview(&self, cx: &App) -> Option<Start> {
        self.browser
            .prepare_preview(cx, |key| self.pictures.get(key).map(|tile| tile.digest))
    }

    fn guide_loaded(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.browser.cursor_listed() {
            return;
        }
        let focused = self.cursor_focused(w);
        let waiting = self.browser.cursor.is_none()
            && self.browser.query.is_empty()
            && !self.menu_open
            && self.input.focus_handle(cx).is_focused(w);
        self.browser.narrow();
        if focused || waiting && self.browser.cursor.is_some() {
            self.focus_cursor(w, cx);
        }
    }

    fn preview_ended(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let focused = self.cursor_focused(w);
        if self.browser.pending.is_some() || self.browser.busy {
            return;
        }
        self.browser.reselect();
        if self.backgrounds().is_empty() {
            self.browser.wallpapers = false;
        }
        if focused {
            self.focus_cursor(w, cx);
        }
    }

    fn finished(&mut self, action: Operation, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Operation::Favorite(..) => self.narrow(w, cx),
            Operation::Keep(_) => self.dismiss(w, cx),
            _ => self.close(w, cx),
        }
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<ThemeSwitcher>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    show(model, false, cx);
}

pub(crate) fn open_backgrounds(model: Entity<Model>, cx: &mut App) {
    show(model, true, cx);
}

fn show(model: Entity<Model>, wallpapers: bool, cx: &mut App) {
    close_active_popover(&model, cx);
    let shared = model.clone();
    match cx.open_window(
        layer(
            "theme-switcher",
            Layer::Overlay,
            Anchor::all(),
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let input = cx.new(|cx| {
                TextInput::new("Search themes", 128, cx)
                    .with_aria_label("Search themes")
                    .with_style(crowbar_ui::TextInputStyle::Bare)
                    .with_line_height(20.)
                    .with_text_size(13.)
                    .with_submit_cancel_keys(false)
            });
            cx.new(|cx| {
                let subscription = cx.subscribe(&input, |this: &mut ThemeSwitcher, input, event, cx| {
                    if event == &TextInputEvent::Changed {
                        this.browser.query = input.read(cx).text().into();
                        this.browser.message = None;
                        this.browser.narrow();
                        cx.notify();
                    }
                });
                let browser = Browser::new(shared, wallpapers, cx);
                let mut this = ThemeSwitcher {
                    browser,
                    input,
                    controls: FocusPool::new(),
                    focus_visible: false,
                    pictures: Pictures::default(),
                    initial_focus: true,
                    menu_open: false,
                    menu_focus: cx.focus_handle(),
                    menu_scroll: ScrollHandle::new(),
                    wheel_delta: 0.,
                    _input_events: subscription,
                };
                this.focus_cursor(w, cx);
                this.browser.load_guide(w, cx);
                this
            })
        },
    ) {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(w)));
            cx.refresh_windows();
            log::info!("SHELL theme-switcher open=true");
        }
        Err(e) => log::error!("Opening theme switcher: {e}"),
    }
}
