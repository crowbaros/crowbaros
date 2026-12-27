// SPDX-License-Identifier: MIT
//! Wallpapers page: every wallpaper of every theme and the person's own, new ones from the Agent,
//! and how the desktop and the lock screen show them. It changes the same desktop as Appearance,
//! through its queue.

mod create;
#[cfg(test)]
mod focus_tests;
mod gallery;
mod header;
mod library;
mod lock;

pub(super) use lock::LockScreen;

use super::appearance::{
    AppearancePage,
    grid::{FRAME, Grid},
    state::{Choice, title},
    tabs,
    tools::{Hint, Tools, content_width},
};
use crate::{
    Settings,
    layout::{self, Layout},
    pages::{
        AppStarter, SettingsPage, WallpaperSection,
        common::{PageAction, page_action_button, tab_focus},
    },
    theme::Palette,
};
use crowbar_actions::{
    ActionError,
    appearance::{WallpaperAddArgs, WallpaperFile, WallpaperTarget, add_wallpaper, remove_wallpaper},
    apps::AppsStartArgs,
};
use crowbar_protocol::settings::LeverSettingsPage;
use crowbar_theme::{
    lock_screen::LockScreenLayout,
    wallpaper::{Fit, SetupEdits, Source},
};
use crowbar_ui::{TextInput, confirm_bar, status_footer};
use gpui::{
    AnyView, App, Context, Div, ExternalPaths, FocusHandle, Focusable, FontWeight, Pixels, Role, ScrollHandle,
    Stateful, Task, TextRun, Window, div, point, prelude::*, px, rgba,
};
use library::{Filter, Item, Library};
use std::{collections::VecDeque, path::PathBuf, time::Duration};

const STATUS_SHOWS: Duration = Duration::from_secs(6);

#[derive(Default)]
struct Adding {
    waiting: VecDeque<PathBuf>,
    kept: Vec<Source>,
    refused: Vec<(String, ActionError)>,
}

#[derive(PartialEq)]
struct Place {
    scrolled: Pixels,
    filter: Filter,
    query: String,
    words: String,
}

struct Made {
    source: Source,
    waits: bool,
}

pub(crate) struct WallpapersPage {
    pub(crate) appearance: AppearancePage,
    tabs: tabs::Tabs<WallpaperTarget>,
    lock_screen: LockScreen,
    start_app: AppStarter,
    scroll: ScrollHandle,
    adding: Option<Adding>,
    removing: VecDeque<Source>,
    leaving: bool,
    opening: bool,
    entered: bool,
    library: Library,
    gallery: gallery::Gallery,
    controls: header::Controls,
    create: create::Create,
    removal: Option<Source>,
    keep_picture: FocusHandle,
    remove_picture: FocusHandle,
    asked_from: Option<Place>,
    made: Option<Made>,
    show_made: FocusHandle,
    status: String,
    _fading: Option<Task<()>>,
}

fn is_cut(text: &str, size: f32, weight: FontWeight, room: f32, tools: &Tools<'_, '_>) -> bool {
    text_width(text, size, weight, tools) > room
}

fn text_width(text: &str, size: f32, weight: FontWeight, tools: &Tools<'_, '_>) -> f32 {
    let interface = tools.palette.interface;
    let run = TextRun {
        len: text.len(),
        font: gpui::Font {
            weight,
            ..interface.font()
        },
        ..Default::default()
    };
    let system = tools.window.text_system();
    let line = system.shape_line(text.to_owned().into(), interface.px(size), &[run], None);
    line.width().into()
}

fn full_text(name: &str, detail: &str, p: Palette) -> impl Fn(&mut Window, &mut App) -> AnyView + use<> {
    let text = if detail.is_empty() {
        name.to_owned()
    } else {
        format!("{name}\n{detail}")
    };
    move |_, cx| cx.new(|_| Hint(text.clone().into(), p)).into()
}

impl WallpapersPage {
    pub(crate) fn new(
        appearance: AppearancePage,
        start_app: AppStarter,
        lock_screen: LockScreen,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Self {
        Self {
            appearance,
            tabs: tabs::Tabs::new(cx),
            lock_screen,
            start_app,
            scroll: ScrollHandle::new(),
            adding: None,
            removing: VecDeque::new(),
            leaving: false,
            opening: false,
            entered: false,
            library: Library::default(),
            gallery: gallery::Gallery::new(window, cx),
            controls: header::Controls::new(cx),
            create: create::Create::new(window, cx),
            removal: None,
            keep_picture: tab_focus(cx),
            remove_picture: tab_focus(cx),
            asked_from: None,
            made: None,
            show_made: tab_focus(cx),
            status: String::new(),
            _fading: None,
        }
    }

    fn target(&self) -> WallpaperTarget {
        self.tabs.current
    }

    fn follows_desktop(&self) -> bool {
        self.target() == WallpaperTarget::Lock && self.appearance.state.lock_screen_follows()
    }

    fn show_tab(&mut self, tab: WallpaperTarget, cx: &mut Context<Settings>) {
        if self.tabs.current != tab {
            self.release_dim(cx);
            self.tabs.current = tab;
            self.lock_screen.show(tab == WallpaperTarget::Lock, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_tab(&mut self, tab: WallpaperTarget, window: &mut Window, cx: &mut Context<Settings>) {
        self.show_tab(tab, cx);
        window.focus(self.tabs.focus(), cx);
    }

    pub(crate) fn leave_lock_screen(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.target() == WallpaperTarget::Lock {
            self.open_tab(WallpaperTarget::Desktop, window, cx);
        }
    }

    pub(crate) fn open(&mut self, section: WallpaperSection, window: &mut Window, cx: &mut Context<Settings>) {
        self.show_tab(WallpaperTarget::Desktop, cx);
        match section {
            WallpaperSection::Generate => {
                self.scroll.set_offset(point(px(0.), px(0.)));
                window.focus(&self.create.first(cx), cx);
            }
            WallpaperSection::All => {
                self.bring_up(Filter::All, self.appearance.state.wallpaper(), cx);
                self.gallery.aim.set(true);
                if self.revealed().is_none() {
                    self.reveal_first_card();
                }
            }
        }
        cx.notify();
    }

    pub(super) fn library_read(&mut self, cx: &mut Context<Settings>) {
        self.read_library();
        if std::mem::take(&mut self.entered) {
            let count = self.appearance.state.wallpapers().map_or(0, <[_]>::len);
            log::info!("STUDIO event=wallpapers-loaded count={count}");
        }
        if self.revealed().is_none() {
            self.gallery.reveal = None;
            if self.gallery.aim.get() {
                self.reveal_first_card();
            }
        }
        cx.notify();
    }

    fn revealed(&self) -> Option<usize> {
        self.gallery.reveal.as_ref().and_then(|choice| self.position(choice))
    }

    fn reveal_first_card(&mut self) {
        if let Some(&first) = self.library.results().first() {
            self.gallery.reveal = self.choice(first);
        }
    }

    fn read_library(&mut self) {
        let state = &self.appearance.state;
        if let Some(listed) = state.wallpapers() {
            self.library.read(listed, state.theme_id());
        }
    }

    pub(super) fn go_on(&mut self, cx: &mut Context<Settings>) {
        self.appearance.go_on(cx);
        self.remove_next(cx);
        if self.appearance.state.closes(self.busy()) {
            cx.quit();
        }
    }

    fn busy(&self) -> bool {
        self.adding.is_some() || !self.removing.is_empty() || self.create.running() || self.lock_screen.locking
    }

    pub(crate) fn close_once_idle(&mut self, cx: &mut Context<Settings>) -> bool {
        let busy = self.busy();
        let waits = self.appearance.state.close_once_saved(busy);
        if self.appearance.state.closing() {
            self.create.cancel(cx);
            self.appearance.send(cx);
        }
        cx.notify();
        waits
    }

    fn say(&mut self, status: impl Into<String>, cx: &mut Context<Settings>) {
        self.status = status.into();
        self._fading = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_SHOWS).await;
            let _ = this.update(cx, |this, cx| {
                this.pages.wallpapers.status.clear();
                cx.notify();
            });
        }));
    }

    fn move_on(&mut self) {
        if self.adding.is_none() {
            self.status.clear();
            self._fading = None;
        }
        self.appearance.state.clear_error();
        self.made.take_if(|made| made.waits);
    }

    fn adjust(&mut self, setup: SetupEdits, cx: &mut Context<Settings>) {
        self.release_dim(cx);
        self.move_on();
        self.appearance.state.adjust_on(self.target(), setup);
        self.appearance.send(cx);
    }

    fn position(&self, choice: &Choice) -> Option<usize> {
        self.library.position(choice, self.appearance.state.wallpapers()?)
    }

    fn file(&self, item: Item) -> Option<&WallpaperFile> {
        match item {
            Item::Plain(_) => None,
            Item::Picture(index) => Some(&self.appearance.state.wallpapers()?.get(index)?.file),
        }
    }

    fn choice(&self, item: Item) -> Option<Choice> {
        match item {
            Item::Plain(kind) => Some(Choice::Plain(kind)),
            Item::Picture(_) => Some(Choice::Picture(self.file(item)?.source().clone())),
        }
    }

    fn in_theme_on_show(&self, item: Item) -> Option<Choice> {
        let theme = &self.appearance.state.theme()?.id;
        let mut places = self.file(item)?.places.iter();
        let place = places.find(|place| matches!(place, Source::Theme { id, .. } if id == theme))?;
        Some(Choice::Picture(place.clone()))
    }

    pub(crate) fn typing(&self, window: &Window, cx: &App) -> bool {
        let fields = [&self.create.prompt, &self.gallery.search];
        fields
            .into_iter()
            .any(|field| field.focus_handle(cx).is_focused(window))
            || self.appearance.typing(window, cx)
    }

    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(&self.gallery.search.focus_handle(cx), cx);
        cx.notify();
    }

    fn studio_file(&self) -> Option<&WallpaperFile> {
        match self.appearance.state.wallpaper_on(self.target())? {
            Choice::Plain(_) => None,
            Choice::Picture(source) => Some(&self.appearance.state.listed(&source)?.file),
        }
    }

    fn create_theme(&mut self, cx: &mut Context<Settings>) {
        let file = self
            .studio_file()
            .and_then(|file| file.file.to_str().map(str::to_owned));
        let Some(file) = file.filter(|_| !self.opening) else {
            return;
        };
        self.opening = true;
        let start = self.start_app.clone();
        let open = cx.background_executor().spawn(async move {
            start(&AppsStartArgs {
                id: "com.crowbaros.ThemeStudio.desktop".into(),
                files: vec![file],
                link: None,
                start_for: None,
            })
        });
        cx.spawn(async move |this, cx| {
            let opened = open.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers;
                page.opening = false;
                if opened.is_err() {
                    let state = &mut page.appearance.state;
                    state.refuse("Theme Studio did not open. Try again, or open it from the launcher.");
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn choose_files(&mut self, cx: &mut Context<Settings>) {
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = picker.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers;
                match chosen {
                    Ok(Ok(Some(paths))) => page.add(paths, cx),
                    Ok(Ok(None)) => {}
                    _ => page
                        .appearance
                        .state
                        .refuse("Could not choose a file. Try again or drop images on this page."),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn add(&mut self, files: Vec<PathBuf>, cx: &mut Context<Settings>) {
        if files.is_empty() {
            return;
        }
        if let Some(adding) = &mut self.adding {
            adding.waiting.extend(files);
            return;
        }
        self.move_on();
        self.adding = Some(Adding {
            waiting: files.into(),
            ..Default::default()
        });
        let paths = self.appearance.paths.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(Some(path)) = this.update(cx, |this, cx| this.pages.wallpapers.next_to_add(cx)) {
                let paths = paths.clone();
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
                let copy = cx.background_executor().spawn(async move {
                    let args = WallpaperAddArgs { path, generated: false };
                    add_wallpaper(&paths, &args)
                });
                let added = copy.await;
                let _ = this.update(cx, |this, _| {
                    let Some(adding) = &mut this.pages.wallpapers.adding else {
                        return;
                    };
                    match added {
                        Ok(source) => adding.kept.push(source),
                        Err(error) => adding.refused.push((name.unwrap_or_default(), error)),
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn next_to_add(&mut self, cx: &mut Context<Settings>) -> Option<PathBuf> {
        let adding = self.adding.as_mut()?;
        let done = adding.kept.len() + adding.refused.len();
        let all = done + adding.waiting.len();
        let next = adding.waiting.pop_front();
        if next.is_some() {
            self.status = if all == 1 {
                "Adding…".into()
            } else {
                format!("Adding {} of {all}…", done + 1)
            };
            self._fading = None;
        } else if let Some(adding) = self.adding.take() {
            self.added(adding, cx);
        }
        cx.notify();
        next
    }

    fn added(&mut self, Adding { kept, refused, .. }: Adding, cx: &mut Context<Settings>) {
        let state = &mut self.appearance.state;
        match refused.as_slice() {
            [] => {}
            [(name, error)] => state.refuse(&format!("{name} was not added. {}", error.message)),
            [(name, error), rest @ ..] => state.refuse(&format!(
                "{name} and {} more were not added. {}",
                rest.len(),
                error.message
            )),
        }
        match kept.as_slice() {
            [] => self.status.clear(),
            [only] => self.say(format!("Added {}. Choose it to use it.", title(only)), cx),
            many => self.say(format!("Added {} images.", many.len()), cx),
        }
        if let Some(first) = kept.into_iter().next() {
            self.bring_up(Filter::Added, Some(Choice::Picture(first)), cx);
        }
        self.appearance.read_store(cx);
        self.go_on(cx);
    }

    fn bring_up(&mut self, filter: Filter, choice: Option<Choice>, cx: &mut Context<Settings>) {
        self.gallery.search.update(cx, TextInput::clear);
        self.library.query.clear();
        self.library.filter = filter;
        self.read_library();
        self.gallery.reveal = choice;
    }

    fn ask_to_remove(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        let item = self.library.results().get(index).copied();
        let own = item.and_then(|item| self.file(item)).and_then(WallpaperFile::own);
        if let Some(source) = own.filter(|source| !self.removing.contains(source)).cloned() {
            self.focus_card(index, window, cx);
            self.removal = Some(source);
            window.focus(&self.keep_picture, cx);
            cx.notify();
        }
    }

    fn answer(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(source) = self.removal.take() else { return };
        let choice = Choice::Picture(source.clone());
        let back = self.position(&choice).unwrap_or_else(|| self.cursor());
        self.focus_card(back, window, cx);
        cx.notify();
        if remove {
            self.move_on();
            self.removing.push_back(source);
            self.remove_next(cx);
        }
    }

    fn remove_next(&mut self, cx: &mut Context<Settings>) {
        let state = &self.appearance.state;
        let next = self.removing.front().filter(|source| !state.needs(source));
        let Some(source) = next.filter(|_| !self.leaving).cloned() else {
            return;
        };
        self.leaving = true;
        let paths = self.appearance.paths.clone();
        let name = title(&source);
        let work = cx
            .background_executor()
            .spawn(async move { remove_wallpaper(&paths, &source).map(|()| source) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers;
                page.leaving = false;
                page.removing.pop_front();
                match result {
                    Ok(source) => {
                        page.appearance.state.forget_wallpaper(&source);
                        page.read_library();
                        page.say(format!("Moved {name} to the Trash."), cx);
                    }
                    Err(error) => page.appearance.state.refuse(&error.message),
                }
                page.appearance.read_store(cx);
                page.go_on(cx);
            });
        })
        .detach();
    }

    #[cfg(test)]
    pub(crate) fn offers(&self) -> bool {
        self.create.offers()
    }

    #[cfg(test)]
    pub(crate) fn generating(&self) -> bool {
        self.create.running()
    }

    fn place(&self, cx: &App) -> Place {
        Place {
            scrolled: self.scroll.offset().y,
            filter: self.library.filter,
            query: self.library.query.clone(),
            words: self.create.prompt.read(cx).text().to_owned(),
        }
    }

    fn generate(&mut self, cx: &mut Context<Settings>) {
        if self
            .create
            .start(&self.appearance.paths, &self.appearance.state.colors().colors, cx)
        {
            self.move_on();
            self.asked_from = Some(self.place(cx));
            cx.notify();
        }
    }

    fn generated(&mut self, made: Result<Source, ActionError>, cx: &mut Context<Settings>) {
        let stopped = self.create.end(made.is_ok(), cx);
        match made {
            Ok(source) => {
                self.made = Some(Made { source, waits: false });
                self.appearance.read_store(cx);
            }
            Err(_) if stopped => {}
            Err(error) => self.create.failed(error, &self.appearance.paths, cx),
        }
        self.go_on(cx);
    }

    fn receive_made(&mut self, window: &Window, cx: &mut Context<Settings>) {
        let listed = |made: &&mut Made| !made.waits && self.appearance.state.listed(&made.source).is_some();
        let Some(made) = self.made.as_mut().filter(listed) else {
            return;
        };
        made.waits = true;
        let unmoved = self.asked_from.take() == Some(self.place(cx));
        if unmoved && self.create.holds_focus(window, cx) {
            self.show_made(cx);
            self.say("Your wallpaper is ready. Choose it to use it.", cx);
        }
    }

    fn show_made(&mut self, cx: &mut Context<Settings>) {
        if let Some(made) = self.made.take() {
            self.bring_up(Filter::Generated, Some(Choice::Picture(made.source)), cx);
            cx.notify();
        }
    }

    fn open_lever_settings(&mut self, cx: &mut Context<Settings>) {
        let start = self.start_app.clone();
        let open = cx.background_executor().spawn(async move {
            start(&AppsStartArgs {
                id: "com.crowbaros.LeverSettings.desktop".into(),
                files: Vec::new(),
                link: Some(LeverSettingsPage::Capabilities.uri().into()),
                start_for: None,
            })
        });
        cx.spawn(async move |this, cx| {
            if open.await.is_err() {
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.pages.wallpapers.appearance.state;
                    state.refuse("Lever Settings did not open. Try again, or open it from the launcher.");
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn release_dim(&mut self, cx: &mut Context<Settings>) {
        self.controls.dimming = None;
        self.appearance.state.release();
        self.appearance.send(cx);
    }

    fn set_fit(&mut self, fit: Fit, cx: &mut Context<Settings>) {
        let edits = SetupEdits {
            fit: Some(fit),
            ..SetupEdits::default()
        };
        self.adjust(edits, cx);
    }

    fn top_bar(&self, tools: &Tools<'_, '_>) -> Div {
        self.appearance.top_bar(self.tabs.list(tools), tools)
    }

    fn waiting_picture(&self) -> bool {
        self.made.as_ref().is_some_and(|made| made.waits)
    }

    fn removal_question(&self, source: &Source, p: Palette, window: &Window, cx: &Context<Settings>) -> Stateful<Div> {
        let question = format!("Move {} to the Trash?", title(source));
        let button = |id: &'static str, focus, label: &'static str, primary, remove| {
            page_action_button(
                PageAction {
                    id: id.into(),
                    focus,
                    label: label.into(),
                    p,
                    primary,
                    enabled: true,
                },
                window,
                cx,
                move |this, window, cx| this.pages.wallpapers.answer(remove, window, cx),
            )
        };
        let bar = confirm_bar(
            question.clone(),
            p,
            button("keep-picture", &self.keep_picture, "Cancel", false, false),
            button("remove-picture", &self.remove_picture, "Move to Trash", true, true),
        );
        bar.id("confirm-removal").role(Role::AlertDialog).aria_label(question)
    }

    fn cursor(&self) -> usize {
        let at = |choice: &Choice| self.position(choice);
        let chosen = || self.appearance.state.wallpaper_on(self.target()).as_ref().and_then(at);
        self.gallery.cursor.as_ref().and_then(at).or_else(chosen).unwrap_or(0)
    }

    fn focus_card(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(&item) = self.library.results().get(index) else {
            return;
        };
        if let Some(choice) = self.choice(item) {
            let focus = self.gallery.cards.handle(choice.clone(), cx);
            self.gallery.cursor = Some(choice);
            window.focus(&focus, cx);
            cx.notify();
        }
    }

    fn leave_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let input = self.gallery.search.clone();
        if input.read(cx).is_empty() && !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        input.update(cx, TextInput::clear);
        self.library.query.clear();
        self.read_library();
        self.focus_card(self.cursor(), window, cx);
        true
    }

    fn accept_search(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        if self.library.query.is_empty() {
            self.focus_card(self.cursor(), window, cx);
        } else {
            self.choose(0, window, cx);
        }
    }

    fn show_filter(&mut self, filter: Filter, cx: &mut Context<Settings>) {
        self.library.filter = filter;
        self.read_library();
        self.gallery.cursor = None;
        self.gallery.reveal = None;
        cx.notify();
    }

    fn choose_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Settings>) {
        window.focus(self.gallery.filter_focus(filter), cx);
        self.show_filter(filter, cx);
    }

    fn page_height(&self, window: &Window) -> f32 {
        let height = f32::from(self.scroll.bounds().size.height);
        height.max(f32::from(window.viewport_size().height) * 0.5)
    }

    fn prepare_gallery(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Settings>) {
        self.gallery.search.update(cx, |input, _| input.set_palette(p));
        if self.library.theme() != self.appearance.state.theme_id() {
            self.read_library();
        }
        self.receive_made(window, cx);
        if let Some(index) = self.revealed() {
            self.gallery.reveal = None;
            self.focus_card(index, window, cx);
        }
        let beyond = if Layout::fit(window) == Layout::Sidebar {
            FRAME
        } else {
            0.
        };
        let width = content_width(window, p.text_size()) + beyond;
        let grid = Grid::fit(width, None, gallery::LABEL, p.text_size(), self.library.results().len());
        let top = -f32::from(self.scroll.offset().y) - self.gallery.top.get();
        self.gallery.grid = grid;
        self.gallery.shown = grid.between(top, top + self.page_height(window), 1);
        let drawn = self.drawn();
        let kept: Vec<_> = drawn
            .iter()
            .filter_map(|&index| self.choice(self.library.results()[index]))
            .collect();
        for choice in &kept {
            self.gallery.cards.handle(choice.clone(), cx);
            self.gallery.removals.handle(choice.clone(), cx);
        }
        self.gallery.held = match self.gallery.holder(window) {
            Some(choice) => self.position(&choice).or(self.gallery.held),
            None => None,
        };
        self.gallery.cards.retain(|choice| kept.contains(choice));
        self.gallery.removals.retain(|choice| kept.contains(choice));
        let size = gallery::size_for(&grid, window);
        let ahead = self.gallery.shown.end..(self.gallery.shown.end + 2 * grid.columns).min(grid.count);
        let listed = self.appearance.state.wallpapers().unwrap_or_default();
        let wanted = drawn.into_iter().chain(ahead).filter_map(|index| {
            let Item::Picture(file) = self.library.results()[index] else {
                return None;
            };
            Some((listed.get(file)?.picture.clone(), size))
        });
        let sample = header::picture_width(self, window, p.text_size());
        self.appearance.show_pictures(sample, wanted.collect(), window, cx);
    }

    fn near_card(&mut self, cx: &mut Context<Settings>) -> FocusHandle {
        let last = self.library.results().len().checked_sub(1);
        let index = last.map(|last| self.gallery.held.take().unwrap_or_else(|| self.cursor()).min(last));
        let choice = index.and_then(|index| self.choice(self.library.results()[index]));
        let Some(choice) = choice else {
            return self.gallery.filter_focus(self.library.filter).clone();
        };
        self.gallery.cursor = Some(choice.clone());
        self.gallery.cards.handle(choice, cx)
    }

    fn set_layout(&mut self, layout: LockScreenLayout, cx: &mut Context<Settings>) {
        self.release_dim(cx);
        self.move_on();
        self.appearance
            .state
            .edit(|preferences| preferences.lock_layout = layout);
        self.appearance.send(cx);
    }

    fn follow_desktop(&mut self, follows: bool, cx: &mut Context<Settings>) {
        self.release_dim(cx);
        self.move_on();
        self.appearance.state.follow_desktop(follows);
        self.appearance.send(cx);
    }

    fn lock_now(&mut self, cx: &mut Context<Settings>) {
        self.release_dim(cx);
        self.move_on();
        let Some(asked) = self.lock_screen.ask_to_lock(cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                let page = &mut this.pages.wallpapers;
                if let Some(refusal) = page.lock_screen.answered(answer) {
                    page.appearance.state.refuse(refusal);
                }
                page.go_on(cx);
            });
        })
        .detach();
    }

    fn control_beside_lost(&self, window: &Window) -> Option<FocusHandle> {
        let undo = self.appearance.undo_focus().is_focused(window);
        let lost = undo || self.controls.is_focused(window) || self.lock_screen.is_focused(window);
        lost.then(|| match self.target() {
            _ if self.controls.stacked => self.controls.adjust.clone(),
            WallpaperTarget::Desktop => self.controls.dim.clone(),
            WallpaperTarget::Lock => self.lock_screen.follows.clone(),
        })
    }

    fn drawn(&self) -> Vec<usize> {
        let mut drawn: Vec<_> = self.gallery.shown.clone().collect();
        let cursor = self.cursor();
        if cursor < self.gallery.grid.count && !drawn.contains(&cursor) {
            drawn.push(cursor);
        }
        drawn
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Settings>) {
        let Some(item) = self.library.results().get(index).copied() else {
            return;
        };
        let Some(choice) = self.choice(item) else {
            return;
        };
        self.focus_card(index, window, cx);
        if matches!(&choice, Choice::Picture(source) if self.removing.contains(source)) {
            return;
        }
        self.release_dim(cx);
        self.move_on();
        let choice = self.in_theme_on_show(item).unwrap_or(choice);
        let target = self.target();
        let state = &mut self.appearance.state;
        let on_show = state.in_use(target).filter(|shown| {
            let listed = state.wallpapers().unwrap_or_default();
            self.library.position(shown, listed) == Some(index)
        });
        if state.choose_wallpaper_on(target, &on_show.unwrap_or(choice)) {
            self.appearance.send(cx);
        }
    }
}

impl SettingsPage for WallpapersPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.create.check(&self.appearance.paths, cx);
        self.entered = true;
        self.appearance.list_wallpapers(cx);
        self.lock_screen.show(self.target() == WallpaperTarget::Lock, cx);
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.release_dim(cx);
        self.lock_screen.show(false, cx);
        self.removal = None;
        self.gallery.reveal = None;
        self.gallery.aim.set(false);
        if self.adding.is_none() {
            self.status.clear();
        }
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, _: &FocusHandle, cx: &mut Context<Settings>) {
        self.appearance.state.drawn();
        let tools = Tools { palette: p, window, cx };
        self.controls.stacked = header::stacks(self.target(), &tools);
        self.controls.open |= self.lock_screen.follows.is_focused(window);
        self.controls.open_around_focus(window);
        self.create.prompt.update(cx, |prompt, _| {
            prompt.set_palette(p);
        });
        self.prepare_gallery(p, window, cx);
        if self.target() == WallpaperTarget::Lock {
            self.draw_lock_screen(p, p.text_size(), window, cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        self.create.check(&self.appearance.paths, cx);
        self.appearance.refresh(cx)
    }

    fn undo(&mut self, cx: &mut Context<Settings>) -> bool {
        let undone = self.appearance.undo(cx);
        if undone {
            self.controls.dimming = None;
            self.gallery.reveal = None;
        }
        undone
    }

    fn has_footer(&self) -> bool {
        false
    }

    fn can_refresh(&self) -> bool {
        self.appearance.can_refresh()
    }

    fn footer_status(&self) -> String {
        String::new()
    }

    fn footer(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Option<Stateful<Div>> {
        if let Some(source) = &self.removal {
            return Some(self.removal_question(source, p, window, cx));
        }
        let compact = Layout::fit(window) != Layout::Sidebar;
        let waits = self.waiting_picture();
        if !waits && self.status.is_empty() {
            return None;
        }
        let status = if waits {
            "Your wallpaper is ready."
        } else {
            self.status.as_str()
        };
        let show = |this: &mut Settings, _: &mut Window, cx: &mut Context<Settings>| {
            this.pages.wallpapers.show_made(cx);
        };
        let footer = status_footer(status.to_owned(), p).id("settings-footer");
        let footer = footer.role(Role::Status).aria_label(status.to_owned());
        Some(footer.when(waits, |footer| {
            let tools = Tools { palette: p, window, cx };
            let button = tools.link("show-made", &self.show_made, "Show it", true, show);
            footer.child(if compact { layout::small(p, button) } else { button })
        }))
    }

    fn error(&self) -> Option<String> {
        self.appearance.error()
    }

    fn scroll(&self) -> Option<&ScrollHandle> {
        Some(&self.scroll)
    }

    fn top_row(&self, palette: Palette, window: &Window, cx: &Context<Settings>) -> Option<Div> {
        let tools = Tools { palette, window, cx };
        tabs::stays_in_view(window).then(|| self.top_bar(&tools))
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        let recovery = self.appearance.recovery_focus().cloned();
        let near = recovery
            .or_else(|| self.create.beside_lost(window, cx))
            .or_else(|| self.control_beside_lost(window))
            .or_else(|| self.gallery.beside_lost(window, cx));
        let near = near.unwrap_or_else(|| self.near_card(cx));
        window.focus(&near, cx);
        window.defer(cx, |window, _| window.refresh());
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.removal.is_some() {
            self.answer(false, window, cx);
            return true;
        }
        if self.create.running() {
            self.create.cancel(cx);
            return true;
        }
        self.leave_search(window, cx)
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let tools = Tools { palette: p, window, cx };
        let page = div()
            .flex()
            .flex_col()
            .gap(px(if Layout::fit(window) == Layout::Sidebar {
                24.
            } else {
                16.
            }))
            .when(!tabs::stays_in_view(window), |page| page.child(self.top_bar(&tools)));
        if let Some(recovery) = self.appearance.recovery(&tools) {
            return page.child(recovery);
        }
        page.on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
            this.pages.wallpapers.add(files.paths().to_vec(), cx);
        }))
        .drag_over::<ExternalPaths>(move |page, _, _, _| page.bg(rgba(p.selection_bg())))
        .child(match self.target() {
            WallpaperTarget::Desktop => header::header(self, &tools),
            WallpaperTarget::Lock => lock::header(self, &tools),
        })
        .when(!header::creates_beside(&tools), |page| {
            let shape = if self.controls.stacked {
                create::Shape::Folded
            } else {
                create::Shape::Row
            };
            page.child(self.create.render(shape, &tools))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(gallery::toolbar(self, &tools))
                .child(gallery::gallery(self, &tools)),
        )
    }
}
