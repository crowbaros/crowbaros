// SPDX-License-Identifier: MIT
//! Appearance page: applies each choice at once, and hosts the Themes and Style & Text tabs.

mod problem;
mod recovery;
mod state;
mod style;
mod tabs;
mod themes;
mod tools;
mod wallpaper;

pub(crate) use style::Section;
pub(crate) use tabs::Tab;
pub(crate) use tools::short_window;

use crate::{
    Settings,
    pages::{AppStarter, PageId, SettingsPage},
    theme::Palette,
};
use crowbar_actions::{
    appearance::{self, AppearancePaths, AppearancePreferences},
    fulcrum::FulcrumBridge,
};
use gpui::{Context, Div, FocusHandle, ScrollHandle, Window, div, prelude::*, px};
use state::{AppearanceState, Desktop, Entry, Loaded, PictureFile, Step, Written};
use std::sync::Arc;
use tools::Tools;

const STYLE_WIDTH: f32 = 1056.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WallpaperSection {
    All,
    Generate,
}

impl WallpaperSection {
    fn page() -> Option<PageId> {
        PageId::from_arg("wallpapers")
    }

    fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Generate => "generate",
        }
    }
}

fn open_wallpapers(this: &mut Settings, section: WallpaperSection, window: &mut Window, cx: &mut Context<Settings>) {
    if let Some(page) = WallpaperSection::page() {
        log::info!("STUDIO event=open-wallpapers section={}", section.slug());
        this.select_page(page, window, cx);
    }
}

pub(crate) struct AppearancePage {
    pub(crate) state: AppearanceState,
    paths: AppearancePaths,
    reading: bool,
    stale: bool,
    closing: bool,
    tabs: tabs::Tabs,
    themes: themes::Themes,
    style: style::Controls,
    wallpaper: wallpaper::Controls,
    recovery: recovery::Controls,
    readers: [FocusHandle; 3],
    pub(crate) scroll: ScrollHandle,
}

fn load(paths: &AppearancePaths) -> Loaded {
    let store = paths.theme_store();
    let entry = |listed: crowbar_theme::store::LibraryTheme| {
        let file = |name: &String| store.resolve_background_path(&listed.theme, Some(name));
        let pictures = listed
            .theme
            .backgrounds
            .iter()
            .map(|name| file(name).map(PictureFile::read));
        Entry {
            pictures: pictures.collect(),
            listed,
        }
    };
    Loaded {
        latest: appearance::load_for_edit(paths)
            .map(|(latest, _)| Desktop::read(paths, latest))
            .map_err(|error| problem::explained(paths, error)),
        library: store.library().into_iter().map(entry).collect(),
        favorites: store.favorites().unwrap_or_default(),
    }
}

fn edit(this: &mut Settings, cx: &mut Context<Settings>, change: impl FnOnce(&mut AppearancePreferences)) {
    let page = &mut this.pages.appearance;
    if !page.state.editable() {
        return;
    }
    page.state.edit(change);
    page.send(cx);
    this.navigation.reveal = true;
}

impl AppearancePage {
    pub(crate) fn new(
        paths: AppearancePaths,
        start_app: AppStarter,
        bridge: Arc<dyn FulcrumBridge>,
        draw_pictures: bool,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        Self {
            state: AppearanceState::new(),
            themes: themes::Themes::new(start_app, draw_pictures.then_some(&paths), window, cx),
            paths,
            reading: false,
            stale: false,
            closing: false,
            tabs: tabs::Tabs::new(cx),
            style: style::Controls::new(bridge, cx),
            wallpaper: wallpaper::Controls::new(cx),
            recovery: recovery::Controls::new(cx),
            readers: std::array::from_fn(|_| cx.focus_handle()),
            scroll: ScrollHandle::new(),
        }
    }

    pub(crate) fn read_store(&mut self, cx: &mut Context<Settings>) {
        self.stale = true;
        self.catch_up(cx);
    }

    fn catch_up(&mut self, cx: &mut Context<Settings>) {
        if !self.stale || self.reading || self.state.sending() {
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
                if page.state.sending() {
                    page.stale = true;
                } else if !page.stale {
                    let opening = page.state.latest().is_none();
                    page.state.observe(loaded);
                    if opening {
                        page.state.log("opened");
                    }
                    page.themes.refresh();
                    page.send(cx);
                    page.closing &= page.unsaved();
                }
                page.catch_up(cx);
            });
        })
        .detach();
    }

    pub(super) fn send(&mut self, cx: &mut Context<Settings>) {
        cx.notify();
        if let Some(step) = self.state.next() {
            self.write(step, cx);
        }
    }

    fn write(&mut self, step: Step, cx: &mut Context<Settings>) {
        self.stale |= self.reading;
        let paths = self.paths.clone();
        let revision = self.state.revision();
        let event = if step == Step::Undo { "undone" } else { "saved" };
        let task = cx.background_executor().spawn(async move {
            let saved = match step {
                Step::Apply(change) => appearance::apply(&paths, &change),
                Step::Undo => appearance::undo(&paths, Some(revision)),
                Step::Reset => appearance::reset(&paths),
            }
            .map_err(|error| {
                log::warn!("STUDIO event={event}-failed {error}");
                problem::explained(&paths, error)
            })?;
            let picture = PictureFile::read(saved.revision.wallpaper_file(&paths));
            Ok(Written { saved, picture })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.appearance;
                let refused = result.is_err();
                page.stale |= refused;
                page.state.finish(result);
                if !refused {
                    page.state.log(event);
                }
                page.send(cx);
                page.catch_up(cx);
                if page.closing && !page.state.sending() {
                    page.closing = false;
                    if !refused {
                        cx.quit();
                    }
                }
            });
        })
        .detach();
    }

    fn reset(&mut self, cx: &mut Context<Settings>) {
        if let Some(step) = self.state.reset() {
            self.write(step, cx);
            cx.notify();
        }
    }

    fn unsaved(&self) -> bool {
        self.wallpaper.reading || self.state.unsaved()
    }

    pub(crate) fn close_after_saving(&mut self) -> bool {
        self.closing = self.unsaved();
        self.closing
    }

    pub(crate) fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Settings>) {
        if self.tabs.current != tab {
            self.tabs.current = tab;
            self.style.hide_choices();
            self.scroll.set_offset(gpui::Point::default());
            if tab == Tab::Style {
                self.style.check_cursor(cx);
            }
        }
        window.focus(self.tabs.focus(), cx);
        cx.notify();
    }

    pub(crate) fn open_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Settings>) {
        self.open_tab(Tab::Style, window, cx);
        self.style.open(section, window, cx);
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        self.tabs.focus()
    }

    pub(crate) fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let on_themes = self.tabs.current == Tab::Themes;
        if let Some(problem) = self.state.unreadable() {
            window.focus(self.recovery.first(problem), cx);
        } else if !(on_themes && self.keep_focus_in_header(window, cx)) {
            window.focus(self.tabs.focus(), cx);
        }
        window.defer(cx, |window, _| window.refresh());
    }

    pub(crate) fn palette(&self, book: &crowbar_ui::FontBook) -> Palette {
        let preferences = self.state.preferences();
        Palette::from_display(&self.state.colors())
            .with_fonts(book.shown(preferences.typography))
            .with_text_size(preferences.text_size)
            .with_icons(preferences.icons)
    }

    fn style_and_text(&self, tools: &Tools<'_, '_>) -> Div {
        let sections = [Section::Desktop, Section::Typography, Section::Icons];
        div()
            .max_w(px(STYLE_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .children(sections.into_iter().zip(&self.readers).map(|(section, reader)| {
                let image = self.desktop_picture();
                self.style
                    .render(section, &self.state, image, (&self.scroll, reader), tools)
            }))
            .child(self.style.motion(&self.state, tools))
    }
}

impl SettingsPage for AppearancePage {
    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.style.hide_choices();
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        match self.tabs.current {
            Tab::Themes => self.dismiss_search(window, cx),
            Tab::Style => self.style.step_back(window, cx),
        }
    }

    fn close_choices(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.style.close_choices(window, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        self.prepare_themes(self.tabs.current == Tab::Themes, window, cx);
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

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        let undone = self.state.undo();
        if undone {
            self.send(cx);
        }
        undone
    }

    fn has_footer(&self) -> bool {
        false
    }

    fn can_refresh(&self) -> bool {
        self.state.ready() && !self.state.sending()
    }

    fn footer_status(&self) -> String {
        String::new()
    }

    fn error(&self) -> Option<String> {
        self.state.error.clone()
    }

    fn scroll(&self) -> Option<&ScrollHandle> {
        Some(&self.scroll)
    }

    fn top_row(&self, palette: Palette, window: &Window, cx: &Context<Settings>) -> Option<Div> {
        let tools = Tools { palette, window, cx };
        tabs::stays_in_view(window).then(|| self.tabs.row(&self.state, &tools))
    }

    fn render(&self, palette: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let tools = Tools { palette, window, cx };
        let body = match (self.state.unreadable(), self.tabs.current) {
            (Some(problem), _) => self.recovery.render(problem, &self.state, &tools),
            (None, Tab::Themes) => self.themes(&tools),
            (None, Tab::Style) => self.style_and_text(&tools),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!tabs::stays_in_view(window), |d| {
                d.child(self.tabs.row(&self.state, &tools))
            })
            .child(body)
    }
}
