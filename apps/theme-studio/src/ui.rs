// SPDX-License-Identifier: MIT
mod controls;
mod editor;
mod export;
mod fetch;
mod gallery;
mod generation;
mod grid;
mod import;
mod layout;
mod library;
mod menu;
mod picker;
mod preview;
mod session;
mod sidebar;
#[cfg(test)]
mod tests;
mod topbar;
mod versions;
mod work;

use crate::Open;
use crowbar_actions::appearance::{
    AppearancePaths, LiveEdit, LivePreview,
    library::{ColorChange, OnDesktop, PICTURE_LIMIT, WorkingTheme},
};
use crowbar_theme::{
    Appearance,
    color::Rgb,
    editing::{ColorFormat, Role as Ink, Vision},
    extract::Study,
    store::{SavedAppearance, theme_after},
    style::StyleSettings,
    typography::TextSize,
};
use crowbar_ui::{ColorPick, FocusPool, Icon, UiPalette, WindowControlFocus, scroll};
use gpui::{actions, prelude::*, *};
use gpui_component::{
    Root,
    input::{InputEvent, InputState},
};
use layout::Layout;
use library::{Library, RowId};
use menu::{Item, Menu};
use picker::Picker;
use preview::{Preview, Scene};
use session::{Burst, Session};
use std::path::PathBuf;
use work::{Deleted, Job, Listing, Outcome, Proceed, Question, Saved};

const CRAMPED: (f32, f32) = (340., 240.);

actions!(
    studio,
    [
        Quit,
        Tab,
        BackTab,
        Escape,
        FullScreen,
        NewFromImage,
        NewBlank,
        ImportTheme,
        AddImage,
        PickWallpaper,
        GenerateWallpaper,
        ThemeVersions,
        EditColors,
        Undo,
        Redo,
        SaveTheme,
        ExportTheme,
        ApplyTheme,
        ToggleTone,
        Reload,
        DuplicateTheme,
        ToggleLibrary,
        FindTheme,
        First,
        Second,
        Third,
        Fourth
    ]
);

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Close,
    Keep,
    Confirm,
    Dismiss,
    FullScreen,
    Library,
    Find,
    Filter(Option<Appearance>),
    Hidden(bool),
    Choose(RowId),
    Menu(Key),
    Blank,
    FromImage,
    Import,
    ImportStep(import::Command),
    Generate { joins: bool },
    Generation(generation::Command),
    Gallery,
    PickFrom(usize),
    AddImage,
    ShowPicture(usize),
    PictureColors,
    RemovePicture,
    FetchLeft,
    StopLeft,
    Tone(Appearance),
    Mood(Study),
    Accent(Rgb),
    Report,
    Color(Option<Ink>),
    ClosePicker,
    Format(ColorFormat),
    Shade(usize),
    Follow,
    Sample,
    TakeSample,
    Latest,
    Undo,
    Redo,
    Revert,
    Save,
    Apply,
    Duplicate,
    Counterpart,
    Export(export::Command),
    Version(versions::Command),
    Reset,
    Delete,
    Pane(bool),
    Scene(Scene),
    Vision(Vision),
    Desktop,
    Repair,
    Back,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Name,
    Library,
    Filter(Option<Appearance>),
    Hidden,
    Row(RowId),
    New,
    Import,
    Undo,
    Redo,
    Revert,
    Save,
    Apply,
    More,
    Reset,
    Delete,
    EditCopy,
    Latest,
    Dismiss,
    Keep,
    Confirm,
    FullScreen,
    Report,
    Add,
    Picture(usize),
    PictureColors,
    RemovePicture,
    FetchLeft,
    StopLeft,
    Tone(Appearance),
    Mood(Study),
    Accent(usize),
    CustomAccent,
    Color(Ink),
    ClosePicker,
    Format(ColorFormat),
    Shade(usize),
    Follow,
    Sample,
    TakeSample,
    Pane(bool),
    Scene(Scene),
    Vision,
    Options,
    Desktop,
    Repair,
    Back,
    Wallpaper(usize),
    ImportFile,
    ImportStep(import::Command),
    Export(export::Command),
    Version(versions::Command),
    Generation(generation::Command),
}

enum Page {
    Import(Box<import::Workspace>),
    Export(export::Workspace),
    Generation(Box<generation::Workspace>),
    Versions(Box<versions::Workspace>),
    Gallery(Box<gallery::Workspace>),
}

struct Studio {
    paths: AppearancePaths,
    palette: UiPalette,
    chosen: UiPalette,
    style: StyleSettings,
    reduced_motion: bool,
    active: Option<String>,
    tone: Appearance,
    applied: Option<OnDesktop>,
    saved: Option<SavedAppearance>,
    library: Library,
    session: Option<Session>,
    kept: Vec<Session>,
    made: u32,
    turn: u64,
    opening: Option<u64>,
    followed: Option<(String, String)>,
    broken: Option<String>,
    page: Option<Page>,
    import: Option<Box<import::Workspace>>,
    question: Option<Question>,
    menu: Option<Menu>,
    picker: Picker,
    preview: Preview,
    desktop: LivePreview,
    name: Entity<InputState>,
    find: Entity<InputState>,
    message: String,
    error: bool,
    busy: bool,
    locked: bool,
    saving: bool,
    plain_start: bool,
    wants_sidebar: bool,
    drawer: bool,
    shows_preview: bool,
    shows_report: bool,
    layout: Layout,
    scrolling: bool,
    editor_scroll: ScrollHandle,
    strip_scroll: ScrollHandle,
    page_scroll: ScrollHandle,
    focus: FocusHandle,
    library_focus: FocusHandle,
    window_controls: WindowControlFocus,
    controls: FocusPool<Key>,
    _watches: [Subscription; 4],
}

impl Studio {
    fn new(paths: AppearancePaths, initial: Option<Open>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        w.set_window_title("Theme Studio");
        let (active, palette) = crowbar_ui::watch_component_theme(cx, |s: &mut Self, active, palette, cx| {
            s.style = active.visuals;
            s.chosen = palette;
            s.reload(cx);
            cx.notify();
        });
        let field = |hint: &'static str, w: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(hint)
                    .validate(|text, _| text.len() <= 80)
            })
        };
        let name = field("Name this theme", w, cx);
        let find = field("Search themes", w, cx);
        let watches = [
            cx.subscribe_in(&name, w, |s, field, event, w, cx| match event {
                InputEvent::Change => {
                    let text = field.read(cx).value().to_string();
                    let changed = |session: &mut Session| {
                        session.theme.name != text
                            && session.edit(Some(Burst::Name), |theme| theme.name.clone_from(&text))
                    };
                    if s.session.as_mut().is_some_and(changed) {
                        s.quiet();
                        s.show_title(w);
                        cx.notify();
                    }
                }
                InputEvent::Blur => {
                    if let Some(session) = &mut s.session {
                        session.end_burst();
                    }
                }
                _ => (),
            }),
            cx.subscribe_in(&find, w, |s, field, event, w, cx| match event {
                InputEvent::Change => {
                    s.library.query = field.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(row) = sidebar::rows(s).first() {
                        s.execute(Action::Choose(row.id.clone()), w, cx);
                    }
                }
                _ => (),
            }),
            cx.observe_window_activation(w, |s, w, cx| {
                if w.is_window_active() {
                    s.reload(cx);
                }
            }),
            cx.on_focus_lost(w, |s, w, cx| {
                s.focus.focus(w, cx);
                cx.notify();
            }),
        ];
        let (tx, rx) = async_channel::bounded(1);
        let desktop = LivePreview::new(move || {
            let _ = tx.try_send(());
        });
        cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let weak = cx.weak_entity();
        w.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |s, cx| s.can_close(w, cx)).unwrap_or(true)
        });
        let size = w.viewport_size();
        let mut s = Self {
            applied: None,
            saved: None,
            library: Library::default(),
            session: None,
            kept: Vec::new(),
            made: 0,
            turn: 0,
            opening: None,
            followed: None,
            broken: None,
            page: None,
            import: None,
            question: None,
            menu: None,
            picker: Picker::new(w, cx),
            preview: Preview::default(),
            desktop,
            name,
            find,
            message: String::new(),
            error: false,
            busy: false,
            locked: false,
            saving: false,
            plain_start: initial.is_none(),
            wants_sidebar: true,
            drawer: false,
            shows_preview: false,
            shows_report: false,
            layout: Layout::new(size.width.into(), size.height.into(), palette.text_size(), true),
            scrolling: false,
            editor_scroll: ScrollHandle::new(),
            strip_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            library_focus: cx.focus_handle(),
            window_controls: WindowControlFocus::new(cx),
            controls: FocusPool::new(),
            style: active.visuals,
            reduced_motion: true,
            active: None,
            tone: Appearance::Dark,
            chosen: palette,
            palette,
            paths,
            _watches: watches,
        };
        s.focus.focus(w, cx);
        match initial {
            Some(Open::Picture(path)) => {
                s.reload(cx);
                s.run(Job::FromPicture(path), w, cx);
            }
            Some(Open::Theme(id)) => s.open(Some(id), w, cx),
            None => s.open(None, w, cx),
        }
        s
    }

    fn theme(&self) -> Option<&WorkingTheme> {
        self.session.as_ref().map(|session| &session.theme)
    }

    fn dirty(&self) -> bool {
        self.session.as_ref().is_some_and(Session::dirty)
    }

    fn pinned(&self) -> bool {
        self.saved.as_ref().is_some_and(SavedAppearance::wallpaper_pinned)
    }

    fn left_alone(&self) -> Option<&SavedAppearance> {
        let desktop = self.saved.as_ref()?;
        let session = self.session.as_ref().filter(|session| !session.loading)?;
        session.theme.leaves_wallpaper(desktop).then_some(desktop)
    }

    fn superseded(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| !session.loading && self.library.superseded(&session.theme))
    }

    fn is_applied(&self) -> bool {
        let shown = self.applied.as_ref().zip(self.session.as_ref());
        shown.is_some_and(|(desktop, session)| session.is_applied(desktop))
    }

    fn desktop_waits(&self, id: &str) -> bool {
        let held = self.session.iter().chain(&self.kept);
        let mut held =
            held.filter(|session| session.theme.id() == Some(id) && !self.library.superseded(&session.theme));
        let applied = match (&self.applied, held.next(), self.library.entry(id)) {
            (Some(desktop), Some(session), _) => session.is_applied(desktop),
            (Some(desktop), None, Some(entry)) => desktop.has(&entry.theme.version()),
            _ => false,
        };
        self.active.as_deref() == Some(id) && !applied
    }

    fn ready(&self) -> bool {
        !self.busy && self.question.is_none() && self.session.as_ref().is_some_and(|session| !session.loading)
    }

    fn takes_edits(&self) -> bool {
        !self.locked && self.question.is_none() && self.session.as_ref().is_some_and(|session| !session.loading)
    }

    fn rest(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.busy = false;
        cx.defer_in(w, editor::join_downloads);
    }

    fn quiet(&mut self) {
        if !self.busy {
            self.message.clear();
            self.error = false;
        }
    }

    fn say(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.error = false;
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.error = true;
    }

    fn focused(&self, key: &Key, w: &Window) -> bool {
        self.controls.get(key).is_some_and(|handle| handle.is_focused(w))
    }

    fn focus_on(&mut self, key: Key, w: &mut Window, cx: &mut Context<Self>) {
        self.scrolling = false;
        if key == Key::Name {
            self.name.read(cx).focus_handle(cx).focus(w, cx);
        } else {
            self.controls.handle(key, cx).focus(w, cx);
        }
    }

    fn clear_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.library.query.clear();
        self.find.update(cx, |field, cx| field.set_value("", w, cx));
    }

    fn select_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.shows_preview = false;
        self.name.update(cx, |field, cx| {
            field.focus(w, cx);
            field.select_all(w, cx);
        });
    }

    fn show_title(&self, w: &mut Window) {
        let title = self.session.as_ref().map(Session::title);
        w.set_window_title(&title.map_or_else(|| "Theme Studio".to_owned(), |name| format!("{name} — Theme Studio")));
    }

    fn follow_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.quiet();
        if let Some(session) = &self.session {
            let name = session.theme.name.clone();
            if self.name.read(cx).value().as_str() != name {
                self.name.update(cx, |field, cx| field.set_value(name, w, cx));
            }
            self.picker.follow(&session.theme, w, cx);
        }
        self.show_title(w);
        cx.notify();
    }

    fn edit(
        &mut self,
        burst: Option<Burst>,
        change: impl FnOnce(&mut WorkingTheme),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.takes_edits()
            && let Some(session) = &mut self.session
            && session.edit(burst, change)
        {
            self.follow_edit(w, cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let task = cx.background_executor().spawn(async move { Listing::read(&paths) });
        cx.spawn(async move |this, cx| {
            let listing = task.await;
            let _ = this.update(cx, |s, cx| s.list(listing, cx));
        })
        .detach();
    }

    fn list(&mut self, listing: Listing, cx: &mut Context<Self>) {
        self.library.refresh(listing.themes);
        self.applied = listing.applied;
        self.saved = listing.saved;
        self.reduced_motion = self
            .saved
            .as_ref()
            .is_none_or(|saved| saved.preferences().reduced_motion);
        if let Some(desktop) = self.saved.as_ref().filter(|_| !self.saving) {
            let held = self.session.iter_mut().chain(&mut self.kept);
            held.for_each(|session| session.follow_wallpaper(desktop));
        }
        if let Some(session) = &self.session {
            self.picker.follow_picture(&session.theme);
        }
        self.active = listing.desktop;
        self.tone = listing.tone;
        let gone = |id: &String| self.library.entry(id).is_none();
        if self.broken.as_ref().is_some_and(gone) {
            self.broken = None;
        }
        let rows = sidebar::rows(self);
        self.controls
            .retain(|key| !matches!(key, Key::Row(id) if !rows.iter().any(|row| row.id == *id)));
        cx.notify();
    }

    fn opening(&self) -> bool {
        self.opening == Some(self.turn)
    }

    fn follow_library(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.superseded() {
            self.followed = None;
            return;
        }
        if self.opening() || self.busy || self.session.as_ref().is_some_and(Session::holds_steps) {
            return;
        }
        let Some((id, name)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session.theme.id()?.to_owned(), session.title())))
        else {
            return;
        };
        match self.library.entry(&id).map(|entry| entry.theme.version()) {
            Some(version) => {
                let listed = Some((id.clone(), version));
                if self.followed != listed {
                    self.followed = listed;
                    self.load(Some(id), w, cx);
                }
            }
            None if self.page.is_none() && self.question.is_none() => {
                self.open_instead(&id, format!("“{name}” was deleted somewhere else."), w, cx);
            }
            None => (),
        }
    }

    fn open_instead(&mut self, lost: &str, reason: String, w: &mut Window, cx: &mut Context<Self>) {
        let listed = self.library.themes().iter().map(|entry| entry.theme.id.as_str());
        let next = self
            .active
            .as_deref()
            .into_iter()
            .chain(listed)
            .filter(|id| *id != lost)
            .find_map(|id| self.library.entry(id))
            .map(|entry| (entry.theme.id.clone(), entry.theme.name.clone()));
        let Some((id, name)) = next else {
            self.leave_session(w);
            self.fail(reason);
            return;
        };
        self.open(Some(id), w, cx);
        self.fail(format!("{reason} Showing {name} instead."));
    }

    fn leave_session(&mut self, w: &mut Window) {
        self.preview.forget(w);
        self.broken = None;
        self.shows_report = false;
        self.picker.close();
        self.editor_scroll.set_offset(Point::default());
        self.strip_scroll.set_offset(Point::default());
        if let Some(session) = self.session.take() {
            if session.holds_steps() || session.theme.chose_wallpaper() || session.download.is_some() {
                self.kept.push(session);
            } else {
                session.release(w);
            }
        }
        self.controls
            .retain(|key| !matches!(key, Key::Picture(_) | Key::Accent(_)));
    }

    fn number(&mut self) -> u32 {
        self.made += 1;
        self.made
    }

    fn yield_id(&mut self, id: Option<&str>, w: &mut Window) {
        let Some(at) = id.and_then(|id| self.kept.iter().position(|session| session.theme.id() == Some(id))) else {
            return;
        };
        let mut session = self.kept.remove(at);
        if session.holds_steps() {
            session.become_copy(self.number());
            self.follow_as_new(&mut session);
            self.kept.push(session);
        } else {
            session.release(w);
        }
    }

    fn follow_as_new(&self, session: &mut Session) {
        if let Some(desktop) = self.saved.as_ref().filter(|_| session.is_new()) {
            session.follow_wallpaper(desktop);
        }
    }

    fn enter(&mut self, mut session: Session, w: &mut Window, cx: &mut Context<Self>) {
        self.leave_session(w);
        self.yield_id(session.theme.id(), w);
        self.follow_as_new(&mut session);
        if session.is_new() && session.number == 0 {
            session.number = self.number();
        }
        self.library.cursor = Some(RowId::of(&session));
        self.library.reveal = true;
        self.shows_report = false;
        if let Some(index) = session.theme.selected() {
            self.strip_scroll.scroll_to_item(index);
        }
        self.session = Some(session);
        self.follow_edit(w, cx);
    }

    fn enter_new(&mut self, session: Session, w: &mut Window, cx: &mut Context<Self>) {
        self.show_library(w, cx);
        self.enter(session, w, cx);
        self.select_name(w, cx);
    }

    fn show_library(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        self.put_page_away(w);
        self.drawer = false;
        self.library.shows_hidden = false;
        self.library.tone = None;
        self.library.reveal = true;
        self.clear_search(w, cx);
    }

    fn edit_a_copy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let number = self.number();
        let Some(mut session) = self.session.take() else { return };
        session.become_copy(number);
        self.follow_as_new(&mut session);
        self.library.cursor = Some(RowId::of(&session));
        self.session = Some(session);
        self.show_library(w, cx);
        self.follow_edit(w, cx);
        self.select_name(w, cx);
    }

    fn open(&mut self, id: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        self.quiet();
        let id = id.or_else(|| self.active.clone());
        if let Some(session) = &self.session
            && session.theme.id().is_some()
            && session.theme.id() == id.as_deref()
            && session.holds_steps()
        {
            self.library.cursor = Some(RowId::of(session));
            self.library.reveal = true;
            return;
        }
        let kept = id
            .as_ref()
            .and_then(|id| self.kept.iter().position(|session| session.theme.id() == Some(id)));
        if let Some(at) = kept {
            let session = self.kept.remove(at);
            self.enter(session, w, cx);
            return;
        }
        if let Some(entry) = id.as_ref().and_then(|id| self.library.entry(id)) {
            let colors = WorkingTheme::colors_of(&entry.theme);
            self.enter(Session::colors_only(colors), w, cx);
        } else {
            self.leave_session(w);
        }
        self.load(id, w, cx);
    }

    fn load(&mut self, id: Option<String>, w: &mut Window, cx: &mut Context<Self>) {
        self.opening = Some(self.turn);
        let turn = self.turn;
        let paths = self.paths.clone();
        let first = !self.library.read();
        let known = self.saved.as_ref().map(SavedAppearance::revision);
        let listed = id
            .as_ref()
            .and_then(|id| self.library.entry(id))
            .map(|entry| entry.theme.version());
        let task = cx.background_executor().spawn(async move {
            let listing = first.then(|| Listing::read(&paths));
            let id = id
                .or_else(|| listing.as_ref()?.desktop.clone())
                .unwrap_or_else(|| "nullkeel-dark".to_owned());
            let opened = work::open(&paths, &id);
            let found = opened.as_ref().ok().and_then(|session| session.theme.version());
            let desktop = paths.theme_store().display_appearance().ok();
            let moved = desktop.map(|desktop| desktop.revision()) != known;
            let listing = listing.or_else(|| (moved || found != listed).then(|| Listing::read(&paths)));
            (listing, opened, id)
        });
        cx.spawn_in(w, async move |this, cx| {
            let (listing, opened, id) = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                if let Some(listing) = listing {
                    s.list(listing, cx);
                }
                if s.turn != turn {
                    return;
                }
                s.opening = None;
                let plain = std::mem::take(&mut s.plain_start);
                let waits = |session: &Session| !session.loading && (s.busy || session.holds_steps());
                match opened {
                    _ if s.session.as_ref().is_some_and(waits) => s.followed = None,
                    Ok(mut session) => {
                        if let Some(earlier) = &mut s.session {
                            session.keep_wallpaper(earlier);
                            session.keep_download(earlier);
                        }
                        let offset = s.editor_scroll.offset();
                        let target = s.picker.open;
                        let said = (std::mem::take(&mut s.message), s.error);
                        s.enter(session, w, cx);
                        s.editor_scroll.set_offset(offset);
                        s.picker.open = target;
                        s.follow_edit(w, cx);
                        (s.message, s.error) = said;
                    }
                    Err(_) if s.library.entry(&id).is_none() => {
                        let reason = match s.library.hidden_name(&id) {
                            Some(name) => format!("“{name}” is in Hidden themes, where you can restore it."),
                            None => format!("The theme “{id}” is no longer here."),
                        };
                        s.open_instead(&id, reason, w, cx);
                    }
                    Err(error) if plain => s.open_instead(&id, error.message, w, cx),
                    Err(error) => {
                        s.leave_session(w);
                        s.library.cursor = Some(RowId::Theme(id.clone()));
                        s.broken = Some(id);
                        s.fail(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(
        &mut self,
        prompt: &'static str,
        back: Key,
        chosen: impl FnOnce(PathBuf) -> Job + 'static,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        let answer = crowbar_ui::choose_file(prompt, cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = answer.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.rest(w, cx);
                s.focus_on(back, w, cx);
                match result {
                    Ok(Some(path)) => s.run(chosen(path), w, cx),
                    Ok(None) => (),
                    Err(reason) => s.fail(reason),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run(&mut self, job: Job, w: &mut Window, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        let current = self.theme().cloned();
        self.locked = matches!(job, Job::AddPictures(_) | Job::PictureColors);
        self.saving = matches!(job, Job::Save { .. });
        self.busy = true;
        self.say(job.status());
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = job.perform(&paths, current);
            (result, Listing::read(&paths))
        });
        cx.spawn_in(w, async move |this, cx| {
            let (result, listing) = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.rest(w, cx);
                s.locked = false;
                let saving = std::mem::take(&mut s.saving);
                s.message.clear();
                let result = match result {
                    Ok(outcome) => s.finish(outcome, listing, w, cx),
                    Err(error) => {
                        s.list(listing, cx);
                        Err(error)
                    }
                };
                gallery::answered(s, result.is_ok());
                if let Err(error) = result {
                    let misnamed = error.kind == crowbar_actions::ErrorKind::InvalidInput;
                    if s.session.is_none() && s.broken.is_none() && s.page.is_none() {
                        s.open_instead("", error.message, w, cx);
                    } else {
                        s.fail(error.message);
                    }
                    if let Some(Page::Versions(page)) = &mut s.page {
                        page.failed();
                        s.page_scroll = ScrollHandle::new();
                        s.focus_on(Key::Back, w, cx);
                    } else if saving && misnamed {
                        s.select_name(w, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(
        &mut self,
        outcome: Outcome,
        listing: Listing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crowbar_actions::ActionError> {
        if let Outcome::Saved(saved) = outcome {
            return self.saved(*saved, listing, w, cx);
        }
        if let Outcome::Changed(theme, message) = outcome {
            let shown = self.session.as_mut().map(|session| session.show(*theme)).transpose();
            self.list(listing, cx);
            shown?;
            if let Some(index) = self.theme().and_then(WorkingTheme::selected) {
                self.strip_scroll.scroll_to_item(index);
            }
            self.follow_edit(w, cx);
            self.say(message);
            return Ok(());
        }
        if let Outcome::Reset(id, _) | Outcome::Deleted(Deleted { id, .. }) = &outcome {
            self.kept.retain(|session| session.theme.id() != Some(id));
            if self.theme().and_then(WorkingTheme::id) == Some(id)
                && let Some(session) = self.session.take()
            {
                session.release(w);
            }
        }
        let next = match &outcome {
            Outcome::Deleted(done) if !done.moved => self.library.after(&done.id),
            _ => None,
        };
        self.list(listing, cx);
        match outcome {
            Outcome::Ask(question) => self.ask(question, w, cx),
            Outcome::Artwork(offer, joins) => generation::show(self, offer, joins, w, cx),
            Outcome::Versions(result) => {
                let (args, report) = *result;
                versions::show(self, args, report, w, cx);
            }
            Outcome::Made(session) => {
                self.enter_new(*session, w, cx);
            }
            Outcome::Reset(id, message) => {
                self.open(Some(id), w, cx);
                self.focus_on(Key::More, w, cx);
                self.say(message);
            }
            Outcome::Deleted(done) => {
                self.show_title(w);
                let listed = |id: &String| self.library.entry(id).is_some();
                match next.into_iter().chain(self.active.clone()).find(listed) {
                    Some(id) => {
                        self.open(Some(id), w, cx);
                        self.focus_on(Key::More, w, cx);
                    }
                    None => self.focus.focus(w, cx),
                }
                self.say(done.message);
                self.error = done.warned;
            }
            Outcome::Listed(id, message) => {
                self.put_page_away(w);
                self.library.shows_hidden = false;
                self.open(Some(id), w, cx);
                self.say(message);
            }
            Outcome::Saved(_) | Outcome::Changed(..) => (),
        }
        Ok(())
    }

    fn saved(
        &mut self,
        saved: Saved,
        listing: Listing,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), crowbar_actions::ActionError> {
        let Saved {
            theme,
            revision,
            applied,
        } = saved;
        self.yield_id(theme.id(), w);
        let Some(session) = &mut self.session else {
            self.list(listing, cx);
            return Ok(());
        };
        session.finish_save(theme, revision)?;
        self.library.cursor = Some(RowId::of(session));
        self.library.reveal = true;
        let name = session.title();
        let id = session.theme.id().map(str::to_owned);
        let selected = session.theme.selected();
        self.strip_scroll.scroll_to_item(selected.unwrap_or(0));
        let strip = (0..PICTURE_LIMIT).any(|index| self.focused(&Key::Picture(index), w));
        if let Some(index) = selected.filter(|_| strip) {
            self.focus_on(Key::Picture(index), w, cx);
        }
        self.list(listing, cx);
        self.follow_edit(w, cx);
        match applied {
            None if id.is_some_and(|id| self.desktop_waits(&id)) => {
                self.say("Saved. Apply to update the desktop.");
            }
            None => self.say("Saved."),
            Some(Ok(desktop)) => {
                self.preview.on_desktop = false;
                if desktop.applications.warning().is_some() {
                    self.fail(crowbaros_theme_studio::changed(
                        format!("Applied “{name}”"),
                        desktop.applications,
                    ));
                } else if desktop.appearance.wallpaper_pinned {
                    self.say("Applied. Your pinned wallpaper stays.");
                }
            }
            Some(Err(error)) => {
                self.fail(format!("Saved, but the desktop did not change. {}", error.message));
            }
        }
        Ok(())
    }

    fn save(&mut self, apply: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        if self.superseded() {
            self.focus_on(Key::EditCopy, w, cx);
        } else if let Some(problem) = self.library.name_problem(&session.theme) {
            self.fail(problem);
            self.select_name(w, cx);
        } else {
            let revision = session.revision();
            self.run(Job::Save { revision, apply }, w, cx);
        }
    }

    fn ask(&mut self, question: Question, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.question = Some(question);
        self.page_scroll = ScrollHandle::new();
        self.focus_on(Key::Keep, w, cx);
        cx.notify();
    }

    fn answer(&mut self, confirm: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = self.question.take() else { return };
        self.focus_on(question.back, w, cx);
        match question.proceed {
            _ if !confirm => (),
            Proceed::Run(job) => self.run(job, w, cx),
            Proceed::Close => w.remove_window(),
            Proceed::Latest => self.open_latest(w, cx),
            Proceed::Discard => {
                self.drop_session(w);
                self.open(None, w, cx);
            }
        }
        cx.notify();
    }

    fn ask_about_theme(&mut self, reset: bool, w: &mut Window, cx: &mut Context<Self>) {
        let opened = self
            .theme()
            .and_then(|theme| Some((theme.id()?.to_owned(), theme.version()?)));
        let broken = || {
            let entry = self.library.entry(self.broken.as_ref()?)?;
            Some((entry.theme.id.clone(), entry.theme.version()))
        };
        let Some((id, version)) = opened.or_else(broken) else {
            return;
        };
        let Some(entry) = self.library.entry(&id) else { return };
        let active = self.active.as_ref() == Some(&id);
        let question = if !reset {
            let next = active.then(|| theme_after(self.library.themes(), &id, self.tone).name);
            Question::delete(entry, version, self.dirty(), next.as_deref())
        } else if entry.modified {
            Question::reset(entry, version, active)
        } else {
            return;
        };
        self.ask(question, w, cx);
    }

    fn drop_session(&mut self, w: &mut Window) {
        if let Some(session) = self.session.take() {
            session.release(w);
        }
        self.leave_session(w);
    }

    fn open_latest(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let id = self.theme().and_then(WorkingTheme::id).map(str::to_owned);
        self.drop_session(w);
        self.open(id.filter(|id| self.library.entry(id).is_some()), w, cx);
    }

    fn unsaved(&self) -> Vec<String> {
        self.session
            .iter()
            .chain(&self.kept)
            .filter(|session| session.holds_work())
            .map(Session::title)
            .collect()
    }

    fn can_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return false;
        }
        self.cancel_drag(w, cx);
        if let Some(Page::Generation(page)) = &mut self.page
            && page.close_after_cleanup()
        {
            cx.notify();
            return false;
        }
        let names = self.unsaved();
        if names.is_empty() {
            return true;
        }
        if self.page.is_some() {
            self.leave_page(w, cx);
        }
        self.ask(Question::close(&names), w, cx);
        false
    }

    fn leave_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let back = match &self.page {
            None => return,
            Some(Page::Import(_)) if self.layout.roomy() => Key::Import,
            Some(Page::Import(_)) => Key::New,
            Some(Page::Export(_) | Page::Versions(_)) => Key::More,
            Some(Page::Generation(page)) if page.joins => Key::Add,
            Some(Page::Generation(_)) => Key::New,
            Some(Page::Gallery(_)) => Key::Add,
        };
        if matches!(self.page, Some(Page::Import(_))) {
            self.quiet();
        }
        self.put_page_away(w);
        self.shows_preview &= back != Key::Add;
        self.focus_on(back, w, cx);
        cx.notify();
    }

    fn put_page_away(&mut self, w: &mut Window) {
        match self.page.take() {
            Some(Page::Import(page)) => self.import = Some(page.put_away(w)),
            Some(Page::Gallery(page)) => page.release(w),
            _ => (),
        }
    }

    fn enter_page(&mut self, page: Page) {
        self.menu = None;
        self.drawer = false;
        self.picker.sampler = None;
        self.scrolling = false;
        self.page_scroll = ScrollHandle::new();
        self.page = Some(page);
        self.quiet();
    }

    fn cancel_drag(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let dragging = self.picker.wheel.cancel_drag();
        if dragging {
            self.pick_color(&ColorPick::Cancel, w, cx);
        }
        dragging
    }

    fn pick_color(&mut self, event: &ColorPick, w: &mut Window, cx: &mut Context<Self>) {
        self.scrolling = false;
        let Some(target) = self.picker.open else { return };
        let Some(session) = &mut self.session else { return };
        let (value, burst) = match *event {
            ColorPick::Preview(rgb) => (rgb, Burst::Drag),
            ColorPick::Commit { rgb, repeated } => (rgb, session.held(target, repeated)),
            ColorPick::Cancel => {
                session.cancel_drag();
                self.follow_edit(w, cx);
                return;
            }
        };
        self.edit(Some(burst), |theme| picker::paint(theme, target, value), w, cx);
        if matches!(event, ColorPick::Commit { .. })
            && burst == Burst::Drag
            && let Some(session) = &mut self.session
        {
            session.end_burst();
        }
    }

    fn typed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((target, value)) = self.picker.typed(cx) else {
            cx.notify();
            return;
        };
        self.picker.typing = true;
        self.edit(
            Some(Burst::Typed(target)),
            |theme| picker::paint(theme, target, value),
            w,
            cx,
        );
        self.picker.typing = false;
        cx.notify();
    }

    fn live_edit(&self) -> Option<LiveEdit> {
        let session = self.session.as_ref().filter(|session| !session.loading)?;
        self.preview.on_desktop.then(|| LiveEdit::design(&session.theme))
    }

    fn follow_desktop(&mut self) {
        let edit = self.live_edit();
        if !self.picker.wheel.dragging() {
            self.desktop.update(&self.paths, edit);
        }
        let waits = self.opening() || self.session.as_ref().is_some_and(|session| session.loading);
        let answer = if self.desktop.asked() || waits {
            self.desktop.answer()
        } else {
            Some(false)
        };
        if let Some(message) = answer.and_then(|shown| self.preview.settle(shown)) {
            self.desktop.cancel();
            if !self.error {
                self.say(message);
            }
        }
    }

    fn drop_files(&mut self, files: &ExternalPaths, w: &mut Window, cx: &mut Context<Self>) {
        if self.page.is_some() || self.question.is_some() || self.busy {
            return;
        }
        let paths = files.paths().to_vec();
        if self.ready() {
            self.run(Job::AddPictures(paths), w, cx);
        } else if let Some(first) = paths.into_iter().next() {
            self.run(Job::FromPicture(first), w, cx);
        }
    }
}

fn menu_items(s: &Studio, opener: &Key) -> Vec<Item> {
    let room = s.theme().is_some_and(|theme| theme.pictures().len() < PICTURE_LIMIT);
    match opener {
        Key::New => vec![
            Item::new(Icon::Image, "From image…", "Ctrl+O", Action::FromImage),
            Item::new(
                Icon::Pictures,
                "Generate with Agent…",
                "",
                Action::Generate { joins: false },
            ),
            Item::new(Icon::Downloads, "Import…", "Ctrl+P", Action::Import),
            Item::new(Icon::Plus, "Blank", "Ctrl+N", Action::Blank).apart(),
        ],
        Key::Add => vec![
            Item::new(Icon::Image, "Choose image…", "Ctrl+Shift+O", Action::AddImage).enabled(room),
            Item::new(Icon::Pictures, "From your wallpapers…", "Ctrl+Shift+W", Action::Gallery).enabled(room),
            Item::new(
                Icon::Palette,
                "Generate with Agent…",
                "Ctrl+Shift+I",
                Action::Generate { joins: true },
            )
            .enabled(room),
        ],
        Key::Vision => preview::visions(s).collect(),
        Key::Options => {
            let desktop = Item::new(Icon::Display, "Preview on desktop", "", Action::Desktop);
            let mut items = vec![desktop.chosen(s.preview.on_desktop)];
            items.extend(preview::visions(s));
            items[1].apart = true;
            items
        }
        _ => {
            let Some(session) = &s.session else {
                let Some(entry) = s.broken.as_ref().and_then(|id| s.library.entry(id)) else {
                    return Vec::new();
                };
                let reset = Item::new(Icon::Undo, "Reset to original…", "", Action::Reset);
                let delete = Item::new(Icon::Trash, "Delete…", "", Action::Delete);
                return entry.modified.then_some(reset).into_iter().chain([delete]).collect();
            };
            let entry = session.theme.id().and_then(|id| s.library.entry(id));
            let counterpart = match session.theme.appearance() {
                Appearance::Dark => "Create light counterpart",
                Appearance::Light => "Create dark counterpart",
            };
            let mut items = Vec::new();
            if s.layout.narrower_than(640.) {
                let steps = [
                    (Icon::Check, "Save", "Ctrl+S", Action::Save, session.dirty()),
                    (Icon::Undo, "Undo", "Ctrl+Z", Action::Undo, session.can_step(true)),
                    (
                        Icon::Redo,
                        "Redo",
                        "Ctrl+Shift+Z",
                        Action::Redo,
                        session.can_step(false),
                    ),
                    (
                        Icon::Refresh,
                        if session.is_new() { "Discard" } else { "Revert" },
                        "",
                        Action::Revert,
                        session.dirty(),
                    ),
                ];
                items.extend(
                    steps
                        .into_iter()
                        .map(|(icon, label, keys, action, on)| Item::new(icon, label, keys, action).enabled(on)),
                );
            }
            items.extend([
                Item::new(Icon::Copy, "Duplicate", "Ctrl+D", Action::Duplicate),
                Item::new(Icon::Brightness, counterpart, "", Action::Counterpart),
                Item::new(
                    Icon::Package,
                    "Export…",
                    "Ctrl+Shift+E",
                    Action::Export(export::Command::Open),
                )
                .enabled(entry.is_some() && !session.dirty()),
            ]);
            let store = s.paths.theme_store();
            if entry.is_some_and(|entry| store.release_id(&entry.theme).is_some()) {
                items.push(Item::new(
                    Icon::Clock,
                    "Versions…",
                    "Ctrl+U",
                    Action::Version(versions::Command::Open),
                ));
            }
            if entry.is_some_and(|entry| entry.modified) {
                items.push(Item::new(Icon::Undo, "Reset to original…", "", Action::Reset).apart());
            }
            if let Some(entry) = entry {
                let item = Item::new(Icon::Trash, "Delete…", "", Action::Delete);
                items.push(if entry.modified { item } else { item.apart() });
            }
            items
        }
    }
}

impl Studio {
    fn execute(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        self.cancel_drag(w, cx);
        cx.notify();
        if self.busy {
            return;
        }
        match action {
            Action::Close => {
                if self.can_close(w, cx) {
                    w.remove_window();
                }
                return;
            }
            Action::Keep => return self.answer(false, w, cx),
            Action::Confirm => return self.answer(true, w, cx),
            Action::FullScreen => return w.toggle_fullscreen(),
            Action::Dismiss => {
                self.quiet();
                if self.focused(&Key::Dismiss, w) {
                    self.focus.focus(w, cx);
                }
                return;
            }
            _ if self.question.is_some() || self.layout.one_row() => return,
            _ => (),
        }
        if self.page.is_some() {
            self.on_page(action, w, cx);
            return;
        }
        if let Some(session) = &mut self.session {
            session.end_burst();
        }
        if self.on_library(&action, w, cx) {
            return;
        }
        if self.broken.is_some() && matches!(action, Action::Reset | Action::Delete) {
            self.ask_about_theme(action == Action::Reset, w, cx);
            return;
        }
        if self.ready() {
            self.on_theme(action, w, cx);
        }
    }

    fn on_page(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        match (action, &self.page) {
            (Action::ImportStep(command), Some(Page::Import(_))) => import::command(self, command, w, cx),
            (Action::Find, Some(Page::Import(_))) => import::find(self, w, cx),
            (Action::Export(command), Some(Page::Export(_))) => export::command(self, command, w, cx),
            (Action::Generation(command), Some(Page::Generation(_))) => generation::command(self, command, w, cx),
            (Action::Version(command), Some(Page::Versions(_))) => versions::command(self, command, w, cx),
            (Action::PickFrom(index), Some(Page::Gallery(_))) => gallery::choose(self, index, w, cx),
            (Action::Back, Some(Page::Export(_))) => export::command(self, export::Command::Back, w, cx),
            (Action::Back, Some(Page::Generation(_))) => generation::command(self, generation::Command::Cancel, w, cx),
            (Action::Back, Some(Page::Versions(_))) => versions::command(self, versions::Command::Back, w, cx),
            (Action::Back, Some(Page::Gallery(_) | Page::Import(_))) => self.leave_page(w, cx),
            _ => (),
        }
    }

    fn on_library(&mut self, action: &Action, w: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::Library => {
                if self.layout.can_dock {
                    self.wants_sidebar = !self.wants_sidebar;
                } else {
                    self.drawer = !self.drawer;
                }
                if self.drawer || self.layout.can_dock && self.wants_sidebar {
                    sidebar::focus_row(self, w, cx);
                } else if !self.focused(&Key::Library, w) {
                    self.focus.focus(w, cx);
                }
            }
            Action::Find => {
                if self.layout.can_dock {
                    self.wants_sidebar = true;
                } else {
                    self.drawer = true;
                }
                self.find.update(cx, |field, cx| {
                    field.focus(w, cx);
                    field.select_all(w, cx);
                });
            }
            Action::Filter(tone) => self.library.tone = *tone,
            Action::Hidden(show) => {
                self.library.shows_hidden = *show;
                self.library.scroll.set_offset(Point::default());
                self.library.cursor = None;
                sidebar::focus_row(self, w, cx);
            }
            Action::Choose(id) => self.choose(id.clone(), w, cx),
            Action::Menu(key) => {
                let name = match key {
                    Key::New => "New theme",
                    Key::Add => "Add a wallpaper",
                    Key::Vision => "Color vision",
                    Key::Options => "Preview options",
                    _ => "Theme actions",
                };
                Menu::open(self, key.clone(), name, w, cx);
            }
            Action::Blank => self.enter_new(Session::blank(), w, cx),
            Action::FromImage => self.pick("Choose", Key::New, Job::FromPicture, w, cx),
            Action::Import => import::open(self, w, cx),
            Action::Generate { joins } if !joins || self.has_room() => {
                self.run(Job::CheckArtwork { joins: *joins }, w, cx);
            }
            Action::Desktop => {
                self.preview.on_desktop = !self.preview.on_desktop && self.ready();
                self.quiet();
            }
            Action::Scene(scene) => self.preview.scene = *scene,
            Action::Vision(vision) => self.preview.vision = *vision,
            Action::Pane(preview) => {
                self.shows_preview = *preview;
                self.picker.sampler = None;
            }
            _ => return false,
        }
        true
    }

    fn has_room(&self) -> bool {
        self.ready() && self.theme().is_some_and(|theme| theme.pictures().len() < PICTURE_LIMIT)
    }

    fn choose(&mut self, id: RowId, w: &mut Window, cx: &mut Context<Self>) {
        self.drawer = false;
        self.library.cursor = Some(id.clone());
        match &id {
            RowId::Theme(theme) if self.library.shows_hidden => {
                self.run(Job::Restore(theme.clone()), w, cx);
            }
            _ if self.session.as_ref().is_some_and(|session| RowId::of(session) == id) => (),
            RowId::Theme(theme) => self.open(Some(theme.clone()), w, cx),
            RowId::New(_) => {
                self.turn += 1;
                if let Some(at) = self.kept.iter().position(|session| RowId::of(session) == id) {
                    let session = self.kept.remove(at);
                    self.enter(session, w, cx);
                }
            }
        }
        if self.layout.docked {
            self.focus_on(Key::Row(id), w, cx);
        } else {
            self.focus.focus(w, cx);
        }
    }

    fn on_theme(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Gallery if self.has_room() => gallery::open(self, w, cx),
            Action::AddImage if self.has_room() => {
                self.pick("Add", Key::Add, |path| Job::AddPictures(vec![path]), w, cx);
            }
            Action::ShowPicture(index) => {
                self.strip_scroll.scroll_to_item(index);
                self.edit(None, |theme| theme.select(index).unwrap_or_default(), w, cx);
            }
            Action::PictureColors if self.theme().is_some_and(|theme| theme.selected().is_some()) => {
                self.run(Job::PictureColors, w, cx);
            }
            Action::RemovePicture => self.remove_picture(w, cx),
            Action::FetchLeft => editor::fetch_left(self, w, cx),
            Action::StopLeft => editor::stop_left(self, w, cx),
            Action::Tone(tone) => self.edit(None, |theme| theme.set_tone(tone), w, cx),
            Action::Mood(study) => self.edit(None, |theme| theme.restudy(study), w, cx),
            Action::Accent(accent) => self.edit(None, |theme| theme.choose_accent(accent), w, cx),
            Action::Report => self.shows_report = !self.shows_report,
            Action::Undo | Action::Redo => {
                let back = action == Action::Undo;
                if self.session.as_mut().is_some_and(|session| session.step_back(back)) {
                    self.follow_edit(w, cx);
                }
            }
            Action::Revert => self.revert(w, cx),
            Action::Save if self.dirty() => self.save(false, w, cx),
            Action::Apply if !self.is_applied() => self.save(true, w, cx),
            Action::Duplicate if self.superseded() => self.edit_a_copy(w, cx),
            Action::Duplicate => {
                if let Some(copy) = self.copied(WorkingTheme::duplicate) {
                    self.enter_new(copy, w, cx);
                }
            }
            Action::Latest if self.superseded() => {
                let Some(session) = &self.session else { return };
                let listed = session.theme.id().is_some_and(|id| self.library.entry(id).is_some());
                self.ask(Question::latest(&session.title(), listed), w, cx);
            }
            Action::Counterpart => {
                if let Some(copy) = self.copied(WorkingTheme::counterpart) {
                    self.enter_new(copy, w, cx);
                }
            }
            Action::Export(export::Command::Open) => export::open(self, w, cx),
            Action::Version(versions::Command::Open) => versions::open(self, w, cx),
            Action::Reset => self.ask_about_theme(true, w, cx),
            Action::Delete => self.ask_about_theme(false, w, cx),
            Action::Repair => self.repair(w, cx),
            _ => picker::execute(self, action, w, cx),
        }
    }

    fn copied(&mut self, copy: impl FnOnce(&WorkingTheme) -> WorkingTheme) -> Option<Session> {
        match Session::prepare(copy(self.theme()?)) {
            Ok(session) => Some(session),
            Err(error) => {
                self.fail(error.message);
                None
            }
        }
    }

    fn revert(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else { return };
        if session.is_new() {
            let title = session.title();
            self.ask(Question::discard(&title), w, cx);
        } else if session.dirty() {
            session.revert();
            self.follow_edit(w, cx);
            self.say("Reverted. Undo brings your edits back.");
        }
    }

    fn remove_picture(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else { return };
        let Some(index) = session.theme.selected() else { return };
        if session.remove_picture(index, self.saved.as_ref()) {
            let selected = session.theme.selected();
            let next = selected.map_or(Key::Add, Key::Picture);
            self.strip_scroll.scroll_to_item(selected.unwrap_or(0));
            self.follow_edit(w, cx);
            self.focus_on(next, w, cx);
        }
    }

    fn repair(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.edit(
            None,
            |theme| theme.change_color(ColorChange::Correct {}).unwrap_or_default(),
            w,
            cx,
        );
        self.say("Contrast repaired. Undo brings the old colors back.");
        self.focus.focus(w, cx);
    }

    fn number_key(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let action = if self.picker.open.is_some() {
            Action::Format(ColorFormat::ALL[index])
        } else {
            Action::Mood(Study::ALL[index])
        };
        self.execute(action, w, cx);
    }

    fn escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_drag(w, cx) {
            return;
        }
        if self.menu.is_some() {
            Menu::close(self, w, cx);
        } else if self.question.is_some() {
            self.execute(Action::Keep, w, cx);
        } else if matches!(&self.page, Some(Page::Import(page)) if page.is_fetching()) {
            self.execute(Action::ImportStep(import::Command::Stop), w, cx);
        } else if import::clear_search(self, w, cx) {
            self.quiet();
        } else if self.page.is_some() {
            self.execute(Action::Back, w, cx);
        } else if self.find.read(cx).focus_handle(cx).is_focused(w) && !self.library.query.is_empty() {
            self.clear_search(w, cx);
        } else if self.library.shows_hidden && self.library_focus.contains_focused(w, cx) {
            self.execute(Action::Hidden(false), w, cx);
        } else if self.drawer {
            self.drawer = false;
            self.focus_on(Key::Library, w, cx);
        } else if self.picker.open.is_some() {
            self.execute(Action::ClosePicker, w, cx);
        } else if self.error {
            self.execute(Action::Dismiss, w, cx);
        } else if self.name.read(cx).focus_handle(cx).is_focused(w) {
            self.focus.focus(w, cx);
        }
        cx.notify();
    }

    fn tab(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.scrolling = false;
        if self.menu.is_some() {
            Menu::close(self, w, cx);
        } else if self.question.is_some() {
            let next = if self.focused(&Key::Keep, w) {
                Key::Confirm
            } else {
                Key::Keep
            };
            self.focus_on(next, w, cx);
        } else if back {
            w.focus_prev(cx);
        } else {
            w.focus_next(cx);
        }
        cx.notify();
    }

    fn undo_key(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let writing = [&self.name, &self.find]
            .into_iter()
            .any(|field| field.read(cx).focus_handle(cx).is_focused(w));
        if !writing && self.page.is_none() {
            cx.stop_propagation();
            self.execute(action, w, cx);
        }
    }

    fn scroll_key(&mut self, event: &KeyDownEvent, w: &Window, cx: &mut Context<Self>) {
        self.scrolling = false;
        self.picker.reveal = false;
        let scrolled = if self.question.is_some() {
            scroll::page(&self.page_scroll, event)
        } else {
            match &self.page {
                Some(Page::Gallery(_)) => false,
                Some(Page::Import(page)) if page.has_grid() => false,
                Some(Page::Versions(_)) => scroll::read(&self.page_scroll, event),
                Some(_) if self.writing(w, cx) => scroll::page(&self.page_scroll, event),
                Some(_) => scroll::read(&self.page_scroll, event),
                None => scroll::page(&self.editor_scroll, event),
            }
        };
        if scrolled {
            self.scrolling = true;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn writing(&self, w: &Window, cx: &App) -> bool {
        let field = match &self.page {
            Some(Page::Import(page)) => return page.writing(w, cx),
            Some(Page::Export(page)) => &page.author,
            Some(Page::Generation(page)) => &page.prompt,
            _ => return false,
        };
        field.read(cx).focus_handle(cx).is_focused(w)
    }

    fn question_card(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let question = self.question.as_ref()?;
        let p = self.palette;
        let low = self.layout.low();
        let (title, detail) = (question.title.clone(), question.detail.clone());
        let look = if question.harmless {
            controls::Look::Primary
        } else {
            controls::Look::Danger
        };
        let keep = controls::Control::text(Key::Keep, question.keep, Action::Keep);
        let confirm = controls::Control::text(Key::Confirm, question.confirm, Action::Confirm).look(look);
        let card = div()
            .id("question")
            .role(Role::AlertDialog)
            .aria_label(title.clone())
            .w(px(self.layout.width - if low { 8. } else { 24. }).min(p.grow(440.)))
            .max_h(px((self.layout.height - if low { 4. } else { 16. }).max(1.)))
            .p(px(if low { 8. } else { 20. }))
            .rounded(px(12.))
            .bg(rgb(p.surface_elevated))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(if low { 4. } else { 8. }))
            .child(
                div()
                    .id("question-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.page_scroll)
                    .child(
                        div()
                            .pb(px(if low { 4. } else { 8. }))
                            .text_size(p.interface.px(if low { 14. } else { 16. }))
                            .line_height(p.interface.line(if low { 18. } else { 22. }))
                            .font_weight(p.interface.emphasis())
                            .child(title),
                    )
                    .child(controls::status("question-detail", p, detail).text_color(rgb(p.muted))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(if low { 4. } else { 8. }))
                    .mt(px(if low { 0. } else { 8. }))
                    .child(keep.draw(&mut self.controls, p, w, cx))
                    .child(confirm.draw(&mut self.controls, p, w, cx)),
            );
        Some(
            div()
                .id("question-scrim")
                .absolute()
                .inset_0()
                .occlude()
                .bg(rgba((p.canvas << 8) | 0xb8))
                .flex()
                .justify_center()
                .when(low, Styled::items_center)
                .when(!low, |d| d.items_start().pt(relative(0.16)))
                .child(card),
        )
    }

    fn one_row(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let label = if w.is_fullscreen() {
            "Exit full screen"
        } else {
            "Full screen"
        };
        let button = controls::Control::text(Key::FullScreen, label, Action::FullScreen)
            .look(controls::Look::Primary)
            .shortcut("F11");
        div()
            .size_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .child(div().flex_1().min_w_0().truncate().child("Theme Studio"))
            .child(button.draw(&mut self.controls, p, w, cx))
    }

    fn page_body(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let content = match &self.page {
            None => return None,
            Some(Page::Gallery(_)) => return Some(gallery::body(self, w, cx).into_any_element()),
            Some(Page::Import(_)) => return Some(import::body(self, w, cx).into_any_element()),
            Some(Page::Export(_)) => export::body(self, w, cx),
            Some(Page::Generation(_)) => generation::body(self, w, cx),
            Some(Page::Versions(_)) => versions::body(self, w, cx),
        };
        let side = self.layout.side();
        let gap = px(if self.layout.low() { 8. } else { 24. });
        let column = div()
            .w_full()
            .max_w(self.palette.grow(600.))
            .px(px(side))
            .py(gap)
            .child(content);
        let view = scroll::follow(
            div().child(div().w_full().flex().justify_center().child(column)),
            &self.page_scroll,
            !self.scrolling,
            Some(&self.focus),
        );
        let view = view
            .id("page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.page_scroll)
            .on_scroll(cx.listener(|s, _, _, _| s.scrolling = true));
        Some(view.into_any_element())
    }

    fn nothing_open(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let broken = self.broken.as_ref().and_then(|id| self.library.entry(id));
        let edited = broken.is_some_and(|entry| entry.modified);
        let (title, detail) = if let Some(entry) = broken {
            let way = if edited {
                "Repair its files, or let go of your edits here."
            } else {
                "Repair its files, or delete it here."
            };
            (format!("“{}” cannot be opened", entry.theme.name), way)
        } else if self.library.read() && !self.opening() {
            (
                "No theme is open".to_owned(),
                "Choose one in the library, or make a new one.",
            )
        } else {
            return div().flex_1();
        };
        let ways = [
            (Key::Reset, "Reset to original…", Action::Reset, edited),
            (Key::Delete, "Delete…", Action::Delete, broken.is_some()),
        ];
        let mut row = div().flex().flex_wrap().justify_center().gap(px(8.)).pt(px(12.));
        for (key, label, action, _) in ways.into_iter().filter(|way| way.3) {
            let way = controls::Control::text(key, label, action).look(controls::Look::Tinted);
            row = row.child(way.draw(&mut self.controls, p, w, cx));
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .p(px(16.))
            .text_center()
            .child(controls::heading(p, title))
            .child(controls::quiet(p, detail))
            .child(row)
    }

    fn workspace(&mut self, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = self.layout;
        if self.session.is_none() {
            return self.nothing_open(w, cx);
        }
        let panes = !layout.beside;
        let picks = self.picker.sampler.is_some();
        let edits = layout.beside || !self.shows_preview && !picks;
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .when(panes, |d| d.child(topbar::panes(self, w, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(edits, |d| d.child(editor::view(self, w, cx)))
                    .when(layout.beside || !edits, |d| d.child(preview::view(self, w, cx))),
            )
    }
}

impl Render for Studio {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = w.viewport_size();
        self.palette = if size.width < px(CRAMPED.0) || size.height < px(CRAMPED.1) {
            self.chosen.cramped(TextSize::DEFAULT)
        } else {
            self.chosen
        };
        let p = self.palette;
        self.layout = Layout::new(size.width.into(), size.height.into(), p.text_size(), self.wants_sidebar);
        if self.layout.docked {
            self.drawer = false;
        }
        self.follow_library(w, cx);
        self.follow_desktop();
        if self.superseded() && (self.focused(&Key::Save, w) || self.focused(&Key::Apply, w)) {
            self.focus_on(Key::EditCopy, w, cx);
        }
        let one_row = self.layout.one_row();
        if one_row {
            self.cancel_drag(w, cx);
        }
        let page = if one_row { None } else { self.page_body(w, cx) };
        let context = if self.picker.open.is_some() {
            "ThemeStudio ThemeStudioPicker"
        } else {
            "ThemeStudio"
        };
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .key_context(context)
            .track_focus(&self.focus)
            .map(|d| bind(d, cx))
            .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(rgb(p.surface)))
            .on_drop(cx.listener(Self::drop_files))
            .when(one_row, |d| d.child(self.one_row(w, cx)))
            .when(!one_row, |d| {
                d.child(topbar::bar(self, w, cx))
                    .children(topbar::notice(self, w, cx))
                    .child(match page {
                        Some(page) => page,
                        None => div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .relative()
                            .when(self.layout.docked, |d| d.child(sidebar::view(self, w, cx)))
                            .child(self.workspace(w, cx))
                            .when(self.drawer, |d| d.child(sidebar::drawer(self, w, cx)))
                            .into_any_element(),
                    })
            })
            .children(Menu::settle(self, cx))
            .children(self.question_card(w, cx).filter(|_| !one_row))
    }
}

fn bind(root: Div, cx: &mut Context<Studio>) -> Div {
    macro_rules! keys {
        ($root:expr, $($key:ident => $action:expr),+ $(,)?) => {
            $root$(.on_action(cx.listener(|s, _: &$key, w, cx| s.execute($action, w, cx))))+
        };
    }
    let root = keys!(
        root,
        Quit => Action::Close,
        FullScreen => Action::FullScreen,
        NewFromImage => Action::FromImage,
        NewBlank => Action::Blank,
        ImportTheme => Action::Import,
        AddImage => Action::AddImage,
        PickWallpaper => Action::Gallery,
        GenerateWallpaper => Action::Generate { joins: true },
        ThemeVersions => Action::Version(versions::Command::Open),
        SaveTheme => Action::Save,
        ExportTheme => Action::Export(export::Command::Open),
        ApplyTheme => Action::Apply,
        DuplicateTheme => Action::Duplicate,
        ToggleLibrary => Action::Library,
        FindTheme => Action::Find,
    );
    root.on_action(cx.listener(|s, _: &Undo, w, cx| s.undo_key(Action::Undo, w, cx)))
        .on_action(cx.listener(|s, _: &Redo, w, cx| s.undo_key(Action::Redo, w, cx)))
        .capture_action(cx.listener(|s, _: &gpui_component::input::Undo, w, cx| s.undo_key(Action::Undo, w, cx)))
        .capture_action(cx.listener(|s, _: &gpui_component::input::Redo, w, cx| s.undo_key(Action::Redo, w, cx)))
        .on_action(cx.listener(|s, _: &EditColors, w, cx| picker::focus(s, w, cx)))
        .on_action(cx.listener(|s, _: &First, w, cx| s.number_key(0, w, cx)))
        .on_action(cx.listener(|s, _: &Second, w, cx| s.number_key(1, w, cx)))
        .on_action(cx.listener(|s, _: &Third, w, cx| s.number_key(2, w, cx)))
        .on_action(cx.listener(|s, _: &Fourth, w, cx| s.number_key(3, w, cx)))
        .on_action(cx.listener(|s, _: &Reload, _, cx| s.reload(cx)))
        .on_action(cx.listener(|s, _: &ToggleTone, w, cx| {
            if let Some(tone) = s.theme().map(|theme| theme.appearance().opposite()) {
                s.execute(Action::Tone(tone), w, cx);
            }
        }))
        .on_action(cx.listener(|s, _: &Escape, w, cx| s.escape(w, cx)))
        .on_action(cx.listener(|s, _: &Tab, w, cx| s.tab(false, w, cx)))
        .on_action(cx.listener(|s, _: &BackTab, w, cx| s.tab(true, w, cx)))
        .capture_any_mouse_down(cx.listener(|s, _, _, _| s.picker.reveal = false))
        .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, cx| s.scroll_key(event, w, cx)))
}

pub(crate) fn run(initial: Option<Open>) -> std::process::ExitCode {
    let paths = match AppearancePaths::for_user() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(213.), px(133.))),
                    app_id: Some("com.crowbaros.ThemeStudio".into()),
                    ..Default::default()
                },
                move |w, cx| {
                    let studio = cx.new(|cx| Studio::new(paths, initial, w, cx));
                    cx.new(|cx| Root::new(studio, w, cx))
                },
            )
            .expect("open Theme Studio window");
        }));
    std::process::ExitCode::SUCCESS
}

fn init(cx: &mut App) {
    crowbar_ui::bootstrap_component_app(cx);
    let studio = Some("ThemeStudio");
    cx.bind_keys([
        KeyBinding::new("f11", FullScreen, studio),
        KeyBinding::new("ctrl-q", Quit, studio),
        KeyBinding::new("ctrl-o", NewFromImage, studio),
        KeyBinding::new("ctrl-n", NewBlank, studio),
        KeyBinding::new("ctrl-p", ImportTheme, studio),
        KeyBinding::new("ctrl-i", ImportTheme, studio),
        KeyBinding::new("ctrl-u", ThemeVersions, studio),
        KeyBinding::new("ctrl-shift-o", AddImage, studio),
        KeyBinding::new("ctrl-shift-w", PickWallpaper, studio),
        KeyBinding::new("ctrl-shift-i", GenerateWallpaper, studio),
        KeyBinding::new("ctrl-shift-i", GenerateWallpaper, Some("ThemeStudio > Input")),
        KeyBinding::new("ctrl-b", ToggleLibrary, studio),
        KeyBinding::new("ctrl-f", FindTheme, studio),
        KeyBinding::new("ctrl-d", DuplicateTheme, studio),
        KeyBinding::new("ctrl-shift-a", ApplyTheme, studio),
        KeyBinding::new("ctrl-s", SaveTheme, studio),
        KeyBinding::new("ctrl-shift-e", ExportTheme, studio),
        KeyBinding::new("ctrl-1", First, studio),
        KeyBinding::new("ctrl-2", Second, studio),
        KeyBinding::new("ctrl-3", Third, studio),
        KeyBinding::new("ctrl-4", Fourth, studio),
        KeyBinding::new("ctrl-e", EditColors, studio),
        KeyBinding::new("ctrl-z", Undo, studio),
        KeyBinding::new("ctrl-shift-z", Redo, studio),
        KeyBinding::new("ctrl-y", Redo, studio),
        KeyBinding::new("ctrl-l", ToggleTone, studio),
        KeyBinding::new("ctrl-r", Reload, studio),
        KeyBinding::new("escape", Escape, studio),
        KeyBinding::new("tab", Tab, studio),
        KeyBinding::new("shift-tab", BackTab, studio),
    ]);
}
