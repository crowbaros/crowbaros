// SPDX-License-Identifier: MIT
//! Appearance page: applies each choice at once, and hosts the Themes and Style & Text tabs. The
//! Wallpapers page works on the same desktop, with this page's queue of changes, pictures and Undo.

pub(super) mod grid;
pub(super) mod pictures;
mod problem;
mod recovery;
mod sample;
pub(super) mod state;
mod style;
pub(super) mod tabs;
mod themes;
pub(super) mod tools;

pub(crate) use style::Section;
#[cfg(test)]
pub(crate) use style::{Given, Library, ROWS_DRAWN};
pub(crate) use tabs::Tab;
pub(crate) use tools::short_window;

use crate::{
    Settings,
    pages::{AppStarter, SettingsPage, common::tab_focus},
    theme::Palette,
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::{self, AppearancePaths, AppearancePreferences, WallpaperTarget},
    fulcrum::FulcrumBridge,
};
use crowbar_theme::wallpaper::Status;
use gpui::{App, Context, Div, FocusHandle, ScrollHandle, Window, div, prelude::*, px};
use state::{AppearanceState, Desktop, Entry, Listed, Loaded, PictureFile, Step, Written};
use std::sync::Arc;
use tools::Tools;

pub(crate) struct AppearancePage {
    pub(crate) state: AppearanceState,
    pub(super) paths: AppearancePaths,
    pub(super) pictures: pictures::Pictures,
    lists_wallpapers: bool,
    reading: bool,
    stale: bool,
    undo: FocusHandle,
    tabs: tabs::Tabs<Tab>,
    themes: themes::Themes,
    style: style::Controls,
    recovery: recovery::Controls,
    pub(crate) scroll: ScrollHandle,
}

fn moved(paths: &AppearancePaths, shown: Status) -> Option<ActionError> {
    let error = appearance::load_wallpaper_for_edit(paths, shown).err()?;
    (error.kind == ErrorKind::Conflict)
        .then(|| ActionError::conflict("The desktop changed a moment ago, so choose it again."))
}

pub(super) fn load(paths: &AppearancePaths, lists_wallpapers: bool) -> Loaded {
    let store = paths.theme_store();
    let entry = |listed: crowbar_theme::store::LibraryTheme| {
        let file = |name: &String| store.resolve_background_path(&listed.theme, Some(name));
        let pictures = listed
            .theme
            .backgrounds
            .iter()
            .map(|name| file(name).map(PictureFile::read));
        Entry {
            shipped: store.shipped_backgrounds(&listed.theme),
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
        wallpapers: lists_wallpapers.then(|| {
            let listed = |file: appearance::WallpaperFile| Listed {
                picture: PictureFile::read(file.file.clone()),
                file,
            };
            appearance::wallpapers(paths).into_iter().map(listed).collect()
        }),
    }
}

fn save(paths: &AppearancePaths, step: &Step) -> Result<Written, ActionError> {
    let saved = match step {
        Step::Apply(change, shown) => appearance::apply(paths, change).map_err(|error| {
            let depends = change.expected_revision.is_some();
            moved(paths, *shown).filter(|_| depends).unwrap_or(error)
        }),
        Step::Undo(revision) => appearance::undo(paths, Some(*revision)),
        Step::Reset => appearance::reset(paths),
    };
    saved.map(|saved| Written::read(paths, saved)).map_err(|error| {
        log::warn!("STUDIO event={}-failed {error}", step.event());
        problem::explained(paths, error)
    })
}

fn edit(this: &mut Settings, cx: &mut Context<Settings>, change: impl FnOnce(&mut AppearancePreferences)) {
    let page = &mut this.pages.wallpapers.appearance;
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
            themes: themes::Themes::new(start_app, window, cx),
            pictures: pictures::Pictures::new(draw_pictures.then_some(&paths), cx),
            lists_wallpapers: false,
            undo: tab_focus(cx),
            paths,
            reading: false,
            stale: false,
            tabs: tabs::Tabs::new(cx),
            style: style::Controls::new(bridge, cx),
            recovery: recovery::Controls::new(cx),
            scroll: ScrollHandle::new(),
        }
    }

    pub(super) fn list_wallpapers(&mut self, cx: &mut Context<Settings>) {
        self.lists_wallpapers = true;
        self.read_store(cx);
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
        let (paths, lists_wallpapers) = (self.paths.clone(), self.lists_wallpapers);
        let task = cx
            .background_executor()
            .spawn(async move { load(&paths, lists_wallpapers) });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers.appearance;
                page.reading = false;
                if page.state.sending() {
                    page.stale = true;
                } else if !page.stale {
                    let opening = page.state.latest().is_none();
                    page.state.observe(loaded);
                    if opening {
                        page.state.log("opened");
                    }
                    page.find_themes(cx);
                    this.pages.wallpapers.library_read(cx);
                }
                this.pages.wallpapers.go_on(cx);
            });
        })
        .detach();
    }

    pub(super) fn go_on(&mut self, cx: &mut Context<Settings>) {
        self.follow_preferences(cx);
        self.send(cx);
        self.catch_up(cx);
    }

    fn follow_preferences(&mut self, cx: &mut Context<Settings>) {
        self.style.follow(&self.state.preferences(), cx);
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
        let event = step.event();
        let task = cx.background_executor().spawn(async move { save(&paths, &step) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers.appearance;
                let refused = result.is_err();
                page.stale |= refused;
                page.state.finish(result);
                if !refused {
                    page.state.log(event);
                }
                this.pages.wallpapers.go_on(cx);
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

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Settings>) -> bool {
        let opens = self.tabs.current != tab;
        if opens {
            self.tabs.current = tab;
            self.style.hide_choices(cx);
            self.scroll.set_offset(gpui::Point::default());
        }
        cx.notify();
        opens
    }

    pub(crate) fn open_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Settings>) {
        if self.show_tab(tab, cx) && tab == Tab::Style {
            self.style.enter(cx);
        }
        window.focus(self.tabs.focus(), cx);
    }

    pub(crate) fn open_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Settings>) {
        self.show_tab(Tab::Style, cx);
        self.style.open(section, &self.state.preferences(), window, cx);
    }

    pub(crate) fn initial_focus(&self) -> &FocusHandle {
        self.tabs.focus()
    }

    pub(super) fn undo_focus(&self) -> &FocusHandle {
        &self.undo
    }

    pub(super) fn top_bar(&self, start: impl IntoElement, tools: &Tools<'_, '_>) -> Div {
        tabs::bar(&self.state, &self.undo, start, tools)
    }

    pub(super) fn recovery(&self, tools: &Tools<'_, '_>) -> Option<Div> {
        let problem = self.state.unreadable()?;
        Some(self.recovery.render(problem, &self.state, tools))
    }

    pub(super) fn recovery_focus(&self) -> Option<&FocusHandle> {
        Some(self.recovery.first(self.state.unreadable()?))
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.searching(window, cx) || self.style.typing(window, cx)
    }

    pub(crate) fn palette(&self, book: &crowbar_ui::FontBook) -> Palette {
        let preferences = self.state.preferences();
        Palette::from_display(&self.state.colors())
            .with_fonts(book.shown(preferences.typography))
            .with_text_size(preferences.text_size)
            .with_icons(preferences.icons)
    }
}

impl SettingsPage for AppearancePage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.tabs.current == Tab::Style {
            self.style.enter(cx);
        }
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.style.hide_choices(cx);
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        match self.tabs.current {
            Tab::Themes => self.dismiss_search(window, cx),
            Tab::Style => self.style.step_back(window, cx),
        }
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let recovery = self.recovery_focus().cloned();
        let kept = recovery.is_none()
            && match self.tabs.current {
                Tab::Themes => self.keep_focus_in_header(window, cx),
                Tab::Style => self.style.keep_focus(window, cx),
            };
        if !kept {
            window.focus(recovery.as_ref().unwrap_or(self.tabs.focus()), cx);
        }
        window.defer(cx, |window, _| window.refresh());
    }

    fn prepare_render(&mut self, palette: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        self.state.drawn();
        self.prepare_themes(self.tabs.current == Tab::Themes, window, cx);
        self.follow_preferences(cx);
        self.style.prepare(palette, window, cx);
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
        tabs::stays_in_view(window).then(|| self.top_bar(self.tabs.list(&tools), &tools))
    }

    fn render(&self, palette: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let tools = Tools { palette, window, cx };
        let body = self.recovery(&tools).unwrap_or_else(|| match self.tabs.current {
            Tab::Themes => self.themes(&tools),
            Tab::Style => {
                let wallpaper = self.sample_wallpaper(WallpaperTarget::Desktop, style::PICTURE_WIDTH, window, cx);
                self.style.page(&self.state, wallpaper, &self.scroll, &tools)
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(tabs::BELOW))
            .when(!tabs::stays_in_view(window), |d| {
                d.child(self.top_bar(self.tabs.list(&tools), &tools))
            })
            .child(body)
    }
}
