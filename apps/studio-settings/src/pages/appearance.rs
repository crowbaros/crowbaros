// SPDX-License-Identifier: MIT
//! Appearance page: loads and saves the desktop, and hosts its themes, style and wallpaper controls.

mod state;
mod style;
mod themes;
mod tools;
mod wallpaper;

pub(crate) use state::PreviewScope;
pub(crate) use style::Section;
pub(crate) use tools::{content_width, short_window};

use crate::{
    Settings,
    pages::{AppStarter, FooterMode, SettingsPage},
    theme::Palette,
};
use crowbar_actions::{
    ActionError,
    appearance::{self, AppearancePaths, AppearancePreferences, LivePreview, SaveResult},
    fulcrum::FulcrumBridge,
};
use gpui::{Context, Div, FocusHandle, Role, ScrollHandle, Window, div, prelude::*, rgb};
use state::{AppearanceState, Loaded};
use std::sync::Arc;
use tools::Tools;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Details,
    Style(Section),
}

pub(crate) struct AppearancePage {
    pub(crate) state: AppearanceState,
    paths: AppearancePaths,
    reading: bool,
    stale: bool,
    live: LivePreview,
    panel: Option<Panel>,
    from_gallery: bool,
    reader: FocusHandle,
    themes: themes::Themes,
    style: style::Controls,
    wallpaper: wallpaper::Controls,
    pub(crate) scroll: ScrollHandle,
}

fn load(paths: &AppearancePaths) -> Loaded {
    let store = paths.theme_store();
    Loaded {
        latest: appearance::load_for_edit(paths).map(|(latest, _)| latest),
        library: store.library(),
        favorites: store.favorites().unwrap_or_default(),
    }
}

fn edit(this: &mut Settings, cx: &mut Context<Settings>, change: impl FnOnce(&mut AppearancePreferences)) {
    let state = &mut this.pages.appearance.state;
    if !state.editable() || this.close_guard.confirming_close {
        return;
    }
    state.edit(change);
    state.log("preview");
    this.navigation.reveal = true;
    this.close_guard.keep_editing();
    cx.notify();
}

impl AppearancePage {
    pub(crate) fn new(
        paths: AppearancePaths,
        start_app: AppStarter,
        bridge: Arc<dyn FulcrumBridge>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        let live = LivePreview::new(move || {
            let _ = tx.try_send(());
        });
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                let updated = this.update(cx, |this, cx| {
                    let page = &mut this.pages.appearance;
                    page.state.preview_shown(page.live.showing());
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            state: AppearanceState::new(),
            paths,
            reading: false,
            stale: false,
            live,
            panel: None,
            from_gallery: false,
            reader: cx.focus_handle(),
            themes: themes::Themes::new(start_app, window, cx),
            style: style::Controls::new(bridge, cx),
            wallpaper: wallpaper::Controls::new(cx),
            scroll: ScrollHandle::new(),
        }
    }

    pub(crate) fn read_store(&mut self, cx: &mut Context<Settings>) {
        self.stale = true;
        self.catch_up(cx);
    }

    fn catch_up(&mut self, cx: &mut Context<Settings>) {
        if !self.stale || self.reading || self.state.busy {
            return;
        }
        self.reading = true;
        self.stale = false;
        let paths = self.paths.clone();
        let task = cx.background_executor().spawn(async move { load(&paths) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                page.reading = false;
                if page.state.busy {
                    page.stale = true;
                } else if !page.stale {
                    let opening = !page.state.ready();
                    page.state.observe(loaded);
                    if opening {
                        page.state.log("opened");
                    }
                    page.themes.refresh();
                    cx.notify();
                }
                page.catch_up(cx);
            });
        })
        .detach();
    }

    fn write(
        &mut self,
        event: &'static str,
        (done, failed): (&'static str, &'static str),
        action: impl FnOnce(&AppearancePaths) -> Result<SaveResult, ActionError> + Send + 'static,
        cx: &mut Context<Settings>,
    ) {
        self.themes.clear_notice();
        self.stale |= self.reading;
        let paths = self.paths.clone();
        let task = cx.background_executor().spawn(async move { action(&paths) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                match &result {
                    Ok(_) => {
                        page.live.cancel();
                        this.close_guard.keep_editing();
                    }
                    Err(error) => log::warn!("STUDIO event={event}-failed {error}"),
                }
                let saved = result.is_ok();
                page.state.finish(result, done, failed);
                if saved {
                    page.state.log(event);
                }
                page.catch_up(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn undo_saved(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.editable() || !self.state.offers_undo() {
            return false;
        }
        self.state.begin("Undoing…");
        let revision = self.state.saved().revision();
        self.write(
            "undone",
            ("Last change undone.", "The last change is still in place."),
            move |paths| appearance::undo(paths, Some(revision)),
            cx,
        );
        true
    }

    fn pause_preview(&mut self) {
        self.live.cancel();
        self.state.pause_preview();
    }

    pub(crate) fn inspect(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.style.close_choices(window, cx);
        if self.panel.is_none() {
            self.panel = Some(Panel::Details);
            self.from_gallery = self.themes.browsing(window);
            window.focus(self.themes.customize(), cx);
            self.scroll.set_offset(gpui::Point::default());
        } else {
            self.panel = None;
            if self.from_gallery && self.themes.customize().is_focused(window) {
                self.focus_choice(window, cx);
            } else if self.themes.tools_focused(window) || self.style.focused(window) || self.reader.is_focused(window)
            {
                window.focus(self.themes.customize(), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn focus_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Settings>) {
        if self.panel.is_none() {
            self.inspect(window, cx);
        }
        self.panel = Some(Panel::Style(section));
        self.scroll.set_offset(gpui::Point::default());
        self.style.open(section, window, cx);
        cx.notify();
    }

    fn step_out(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        match self.panel {
            None => return false,
            Some(Panel::Details) => self.inspect(window, cx),
            Some(Panel::Style(section)) => {
                self.style.hide_choices();
                window.focus(self.style.link(section), cx);
                self.panel = Some(Panel::Details);
                cx.notify();
            }
        }
        true
    }

    pub(crate) fn keep_focus_on_save(&self, window: &Window) -> bool {
        matches!(self.panel, Some(Panel::Style(_))) && self.style.focused(window)
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        self.themes.first_choice()
    }

    pub(crate) fn palettes(&self, book: &crowbar_ui::FontBook) -> (Palette, Palette) {
        let preferences = self.state.preferences();
        let preview = state::palette(&self.state.colors(), &preferences, book);
        if self.state.previewed_on_desktop() {
            return (preview, preview);
        }
        let saved = self.state.saved();
        let frame = state::palette(&saved.display_colors(), saved.preferences(), book);
        (frame.with_text_size(preferences.text_size), preview)
    }

    pub(crate) fn status_line(status: String, p: Palette) -> Div {
        div().flex_shrink_0().flex().items_center().gap_3().child(
            div()
                .id("appearance-status")
                .role(Role::Status)
                .aria_label(status.clone())
                .flex_1()
                .min_w_0()
                .text_size(p.interface.px(14.))
                .text_color(rgb(p.text))
                .child(status),
        )
    }

    pub(crate) fn needs_footer(&self) -> bool {
        self.state.needs_footer()
    }

    fn panel(&self, panel: Panel, tools: &Tools<'_, '_>) -> Div {
        let p = tools.palette;
        let content = match panel {
            Panel::Details => self
                .details(&self.reader, self.style.links(tools), tools)
                .into_any_element(),
            Panel::Style(section) => {
                let place = (&self.scroll, &self.reader);
                let image = self.themes.desktop_picture();
                self.style
                    .render(section, &self.state, image, place, tools)
                    .into_any_element()
            }
        };
        let reading = self.reader.is_focused(tools.window) && tools.window.last_input_was_keyboard();
        div()
            .rounded(gpui::px(10.))
            .when(reading, |d| crowbar_ui::compact::focus_ring(d, p))
            .child(content)
    }
}

impl SettingsPage for AppearancePage {
    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.pause_preview();
        self.style.hide_choices();
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.style.step_back(window, cx) || self.step_out(window, cx) || self.dismiss_search(window, cx)
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.style.close_choices(window, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        let edit = self.state.live_edit();
        if edit.is_none() {
            self.state.preview_ended();
        }
        self.live.update(&self.paths, edit);
        self.style.prepare(&self.state, window, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.reload() {
            return false;
        }
        self.read_store(cx);
        cx.notify();
        true
    }

    fn dirty(&self) -> bool {
        self.state.can_save()
    }

    fn has_unsaved_edits(&self) -> bool {
        self.state.has_unsaved_edits()
    }

    fn save(&mut self, cx: &mut Context<Settings>) -> bool {
        let Some(change) = self.state.begin_save() else {
            return false;
        };
        self.write(
            "saved",
            ("Saved.", "Changes not saved."),
            move |paths| appearance::apply(paths, &change),
            cx,
        );
        true
    }

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.has_unsaved_edits() {
            return self.undo_saved(cx);
        }
        if self.state.in_flight() {
            return false;
        }
        self.state.discard();
        self.live.cancel();
        self.themes.clear_notice();
        if self.state.readable() {
            self.state.status = format!("Back to {}.", self.state.saved_name());
        }
        log::info!("STUDIO event=undo");
        cx.notify();
        true
    }

    fn footer_mode(&self) -> FooterMode {
        FooterMode::SaveUndo
    }

    fn primary_label(&self) -> &'static str {
        if self.state.busy { "Saving…" } else { "Save changes" }
    }

    fn can_primary(&self) -> bool {
        self.state.can_save()
    }

    fn can_refresh(&self) -> bool {
        !self.state.in_flight()
    }

    fn blocks_close(&self) -> bool {
        self.state.busy
    }

    fn reload_label(&self) -> &'static str {
        "Reload saved"
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.error.clone()
    }

    fn clear_transient_status(&mut self) {
        self.themes.clear_notice();
        self.state.status.clear();
    }

    fn render(&self, palette: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let tools = Tools { palette, window, cx };
        let panel = self.panel.map(|panel| self.panel(panel, &tools));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(short_window(window), gpui::Styled::gap_2)
            .child(self.header(panel, &tools).flex_shrink_0())
            .child(self.gallery(palette, window, cx).flex_shrink_0())
            .child(self.style.motion(&self.state, &tools))
    }
}
