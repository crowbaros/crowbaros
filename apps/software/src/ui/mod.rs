// SPDX-License-Identifier: MIT
//! The window: which page it is on, what it has read, and what each act does.
//! A page is a function over a [`View`](view::View) that answers with an
//! [`Act`], and knows nothing of the window.

mod discover;
mod frame;
#[cfg(feature = "gallery")]
pub(crate) mod gallery;
mod installed;
mod item_page;
mod layout;
mod logo;
mod parts;
mod remove;
mod results;
mod system;
mod tabs;
#[cfg(test)]
mod tests;
pub(crate) mod updates;
mod view;

use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};
use crowbar_ui::crowbar_theme::accessibility::ContrastMode;
use crowbar_ui::{UiPalette, WindowControlFocus, titlebar, watch_component_theme, window_controls};
use crowbaros_software::calls::{Machine, Watching};
use crowbaros_software::model::act::{Act, Fold, Listed, Route};
use crowbaros_software::model::installed::apps as installed_apps;
use crowbaros_software::model::item::{ItemId, State};
use crowbaros_software::model::job::How;
use crowbaros_software::model::links::{LEADS_NOWHERE, Opening, opening};
use crowbaros_software::model::page::busy;
use crowbaros_software::model::request;
use crowbaros_software::model::search::{LOOKING, PACKAGES_AT_ONCE};
use crowbaros_software::model::shelf::{Loaded, Part, Reading, Shelf};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, KeyBinding, KeyDownEvent, Pixels, Point, Role, ScrollHandle,
    Subscription, Window, actions, div, prelude::*, relative, rgb,
};
use gpui_component::input::{InputEvent, InputState};
use layout::Layout;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use updates::{Updates, UpdatesEvent};
use view::{MAIN, Opened, Pen, View};

actions!(
    software,
    [
        Find,
        Quit,
        Tab,
        BackTab,
        Clear,
        GoBack,
        ToDiscover,
        ToInstalled,
        ToUpdates,
        ToSystem
    ]
);

const KEYS: &str = "Software";

pub(crate) struct Software {
    machine: Arc<dyn Machine>,
    shelf: Shelf,
    route: Route,
    back: Vec<Left>,
    opened: Opened,
    notice: Option<String>,
    visit: u64,
    reads: HashMap<Part, u64>,
    pen: Pen,
    search: Entity<InputState>,
    updates: Entity<Updates>,
    scroll: ScrollHandle,
    tabs: ScrollHandle,
    seen: Option<FocusHandle>,
    hands_over_to: Option<After>,
    root: FocusHandle,
    window_controls: WindowControlFocus,
    _watching: Watching,
    _subscriptions: [Subscription; 3],
}

enum After {
    Removal(String),
    Install(String),
}

struct Left {
    route: Route,
    query: String,
    offset: Point<Pixels>,
    focus: Option<FocusHandle>,
}

pub(crate) fn bind_keys(cx: &mut App) {
    let in_software = Some(KEYS);
    cx.bind_keys([
        KeyBinding::new("ctrl-l", Find, in_software),
        KeyBinding::new("ctrl-q", Quit, in_software),
        KeyBinding::new("tab", Tab, in_software),
        KeyBinding::new("shift-tab", BackTab, in_software),
        KeyBinding::new("escape", Clear, in_software),
        KeyBinding::new("alt-left", GoBack, in_software),
        KeyBinding::new("ctrl-1", ToDiscover, in_software),
        KeyBinding::new("ctrl-2", ToInstalled, in_software),
        KeyBinding::new("ctrl-3", ToUpdates, in_software),
        KeyBinding::new("ctrl-4", ToSystem, in_software),
    ]);
}

impl Software {
    pub(crate) fn new(
        machine: Arc<dyn Machine>,
        updates: Entity<Updates>,
        opening: Opening,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        w.set_window_title("Software");
        let (_, palette) = watch_component_theme(cx, |this: &mut Self, _, palette, cx| {
            this.pen.p = palette;
            cx.notify();
        });
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(frame::SEARCH));
        let window = cx.weak_entity();
        let subscriptions = [
            cx.subscribe_in(&search, w, |this, field, event, w, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = field.read(cx).value().to_string();
                    this.search_for(query, w, cx);
                }
            }),
            cx.subscribe_in(&updates, w, |this, _, event, w, cx| match event {
                UpdatesEvent::UpdateApp(name) => this.act(Act::Update(ItemId::App(name.clone())), w, cx),
                UpdatesEvent::ShowApp(name) => this.go(Route::Item(ItemId::App(name.clone())), w, cx),
                UpdatesEvent::SoftwareChanged => {
                    for part in [
                        Part::Catalog,
                        Part::Installed,
                        Part::Packages,
                        Part::Updates,
                        Part::Void,
                    ] {
                        this.read(part, cx);
                    }
                }
            }),
            cx.on_focus_lost(w, |this, w, cx| {
                let next = this.hand_over().map(|id| this.pen.focus(&id, cx));
                let next = next.unwrap_or_else(|| this.root.clone());
                w.defer(cx, move |w, cx| w.focus(&next, cx));
            }),
        ];
        cx.on_release(|this, cx| {
            if this.route == Route::Updates {
                this.updates.read(cx).window_closed();
            }
        })
        .detach();
        let mut this = Self {
            shelf: Shelf::default(),
            route: Route::Discover(None),
            back: Vec::new(),
            opened: Opened {
                details: Loaded::Loading,
                query: String::new(),
                shown: PACKAGES_AT_ONCE,
                is_trash_ticked: false,
                is_recipe_open: false,
                are_pages_open: false,
            },
            notice: None,
            visit: 0,
            reads: HashMap::new(),
            pen: Pen::new(
                palette,
                Rc::new(move |act, w, cx| {
                    let _ = window.update(cx, |this, cx| this.act(act, w, cx));
                }),
            ),
            search,
            updates,
            scroll: ScrollHandle::new(),
            tabs: ScrollHandle::new(),
            seen: None,
            hands_over_to: None,
            root: cx.focus_handle(),
            window_controls: WindowControlFocus::new(cx),
            _watching: Self::watch(&machine, cx),
            _subscriptions: subscriptions,
            machine,
        };
        let catalog = this.machine.read(Part::Catalog);
        this.take(catalog, cx);
        for part in Part::ALL.into_iter().filter(|part| *part != Part::Catalog) {
            this.read(part, cx);
        }
        w.focus(&this.root, cx);
        this.open(opening, w, cx);
        this.back.clear();
        this
    }

    fn watch(machine: &Arc<dyn Machine>, cx: &mut Context<Self>) -> Watching {
        let (tell, told) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(part) = told.recv().await {
                if this.update(cx, |this, cx| this.read(part, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        machine.watch(Arc::new(move |part| tell.try_send(part).is_ok()))
    }

    fn read(&mut self, part: Part, cx: &mut Context<Self>) {
        let turn = self.reads.entry(part).or_default();
        *turn += 1;
        let turn = *turn;
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let reading = cx.background_executor().spawn(async move { machine.read(part) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.reads.get(&part) == Some(&turn) {
                    this.take(reading, cx);
                }
            });
        })
        .detach();
    }

    fn take(&mut self, reading: Reading, cx: &mut Context<Self>) {
        if let Reading::Packages(Loaded::Ready(packages)) = &reading
            && std::env::var_os("CROWBAR_PACKAGES_CHECK").is_some()
        {
            eprintln!("PACKAGES loaded={}", packages.rows.len());
        }
        let is_catalog = matches!(reading, Reading::Catalog { .. });
        let (was_shown, was_online) = (self.item_shown(), self.shelf.online);
        let mut again = self.shelf.take(reading);
        let has_changed = was_shown.is_some() && was_shown != self.item_shown();
        let is_back_online = self.shelf.online && !was_online;
        if is_back_online && matches!(self.shelf.void, Loaded::Failed(_)) {
            again.push(Part::Void);
        }
        let ended = self.shelf.job.as_ref().and_then(|job| job.ended.as_ref());
        if ended.is_some_and(|ended| ended.how != How::Done) {
            self.hands_over_to = None;
        }
        if is_catalog {
            let catalog = self.shelf.catalog.clone();
            self.updates.update(cx, |updates, cx| updates.know(catalog, cx));
        }
        let waits_for = busy(&self.shelf).filter(|_| !self.shelf.updating);
        self.updates.update(cx, |updates, cx| updates.wait_for(waits_for, cx));
        if !again.is_empty() || has_changed || is_back_online {
            self.read_details(cx);
        }
        for part in again {
            self.read(part, cx);
        }
        cx.notify();
    }

    fn item_shown(&self) -> Option<(State, Option<String>)> {
        let (Route::Item(id) | Route::Remove(id)) = &self.route else {
            return None;
        };
        self.shelf.item(id).map(|item| (item.state, item.revision))
    }

    fn read_details(&mut self, cx: &mut Context<Self>) {
        self.visit += 1;
        let (Route::Item(id) | Route::Remove(id)) = &self.route else {
            return;
        };
        let (visit, id, machine) = (self.visit, id.clone(), self.machine.clone());
        cx.spawn(async move |this, cx| {
            for release in [false, true] {
                let (id, machine) = (id.clone(), machine.clone());
                let details = cx
                    .background_executor()
                    .spawn(async move { machine.show(&id, release) })
                    .await;
                let goes_on = this.update(cx, |this, cx| {
                    if this.visit != visit {
                        return false;
                    }
                    if !release || details.is_ok() {
                        this.opened.details = details.into();
                    }
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    pub(crate) fn navigate(&mut self, request: ControlRequest, w: &mut Window, cx: &mut Context<Self>) -> ControlReply {
        let ControlRequest::Navigate { target } = request;
        if let Some(link) = target {
            self.open(opening(Some(&link)), w, cx);
        }
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    }

    pub(crate) fn open(&mut self, opening: Opening, w: &mut Window, cx: &mut Context<Self>) {
        match opening {
            Opening::WhereNeeded => {
                let news = self.updates.read(cx).news(cx);
                cx.spawn_in(w, async move |this, cx| {
                    if news.await {
                        let _ = this.update_in(cx, |this, w, cx| {
                            if this.route == Route::Discover(None) {
                                this.go(Route::Updates, w, cx);
                            }
                        });
                    }
                })
                .detach();
            }
            Opening::At(route) => self.go(route, w, cx),
            Opening::Nowhere => {
                self.go(Route::Discover(None), w, cx);
                self.notice = Some(LEADS_NOWHERE.into());
            }
            Opening::RemoveOwnerOf(entry) => {
                let machine = self.machine.clone();
                cx.spawn_in(w, async move |this, cx| {
                    let owner = cx
                        .background_executor()
                        .spawn(async move { machine.owner_of(&entry) })
                        .await;
                    let _ = this.update_in(cx, |this, w, cx| {
                        let is_new = this.back.is_empty() && this.route == Route::Discover(None);
                        if let Ok(Some(id)) = owner {
                            this.go(Route::Remove(id), w, cx);
                        } else {
                            this.go(Route::Installed, w, cx);
                            this.notice = Some(LEADS_NOWHERE.into());
                        }
                        if is_new {
                            this.back.clear();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn go(&mut self, route: Route, w: &mut Window, cx: &mut Context<Self>) {
        self.close_pages(w, cx);
        if route == self.route {
            return;
        }
        let turns_a_tab = matches!(
            (&self.route, &route),
            (Route::Discover(_), Route::Discover(_)) | (Route::System(_), Route::System(_))
        );
        if turns_a_tab {
            self.route = route;
            self.notice = None;
            self.scroll.set_offset(Point::default());
            cx.notify();
            return;
        }
        let searched = matches!(self.route, Route::Search).then(|| self.opened.query.clone());
        let left = Left {
            route: self.route.clone(),
            query: searched.unwrap_or_default(),
            offset: self.scroll.offset(),
            focus: w.focused(cx),
        };
        let query = if route == Route::Search {
            self.opened.query.clone()
        } else {
            String::new()
        };
        self.show(route, query, w, cx);
        if !matches!(left.route, Route::Remove(_)) {
            self.back.push(left);
        }
        if matches!(self.route, Route::Item(_)) || (!w.last_input_was_keyboard() && self.route != Route::Search) {
            w.focus(&self.root, cx);
        }
        if matches!(self.route, Route::Remove(_)) {
            w.focus(&self.pen.focus(remove::CANCEL, cx), cx);
        }
    }

    fn show(&mut self, route: Route, query: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.route == Route::Updates {
            self.updates.update(cx, Updates::leave_the_result);
        }
        self.leave_the_job(&route, cx);
        self.route = route;
        self.notice = None;
        self.hands_over_to = None;
        self.opened.query.clone_from(&query);
        self.opened.shown = PACKAGES_AT_ONCE;
        self.opened.details = Loaded::Loading;
        self.opened.is_trash_ticked = false;
        self.opened.is_recipe_open = false;
        self.scroll.set_offset(Point::default());
        self.tabs.set_offset(Point::default());
        if self.search.read(cx).value().as_str() != query {
            self.search.update(cx, |field, cx| field.set_value(query, w, cx));
        }
        if self.route == Route::Updates {
            self.updates.update(cx, Updates::open);
        }
        self.read_details(cx);
        cx.notify();
    }

    fn leave_the_job(&self, to: &Route, cx: &mut Context<Self>) {
        let (Route::Item(shown) | Route::Remove(shown)) = &self.route else {
            return;
        };
        let stays = matches!(to, Route::Item(next) | Route::Remove(next) if next == shown);
        if let Some(job) = &self.shelf.job
            && job.item == *shown
            && job.ended.is_some()
            && !stays
        {
            self.mark_seen(job.job.clone(), cx);
        }
    }

    fn mark_seen(&self, job: String, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let _ = cx.background_executor().spawn(async move { machine.seen(&job) }).await;
            let _ = this.update(cx, |this, cx| this.read(Part::Job, cx));
        })
        .detach();
    }

    fn where_back_leads(&self) -> Route {
        let on_its_own = match self.route {
            Route::Remove(_) => Route::Installed,
            _ => Route::Discover(None),
        };
        self.back.last().map_or(on_its_own, |left| left.route.clone())
    }

    fn back_words(&self) -> String {
        match self.where_back_leads() {
            Route::Search => "Search".into(),
            Route::Item(id) | Route::Remove(id) => self
                .shelf
                .item(&id)
                .map_or_else(|| id.name().to_owned(), |item| item.name),
            route => frame::PAGES[frame::page_of(&route)].0.into(),
        }
    }

    fn page_shown(&self) -> usize {
        let is_an_item = |route: &Route| matches!(route, Route::Item(_) | Route::Remove(_));
        if !is_an_item(&self.route) {
            return frame::page_of(&self.route);
        }
        let from = self.back.iter().rev().map(|left| &left.route);
        frame::page_of(from.into_iter().find(|route| !is_an_item(route)).unwrap_or(&self.route))
    }

    fn go_back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let to = self.where_back_leads();
        if to == self.route {
            return;
        }
        let left = self.back.pop();
        let query = left.as_ref().map_or_default(|left| left.query.clone());
        self.show(to, query, w, cx);
        self.scroll.set_offset(left.as_ref().map_or_default(|left| left.offset));
        let focus = left.and_then(|left| left.focus).unwrap_or_else(|| self.root.clone());
        w.focus(&focus, cx);
    }

    fn search_for(&mut self, query: String, w: &mut Window, cx: &mut Context<Self>) {
        if query == self.opened.query {
            return;
        }
        let is_empty = query.trim().is_empty();
        self.opened.query = query;
        match (&self.route, is_empty) {
            (Route::Search, true) => {
                self.go_back(w, cx);
                self.search.read(cx).focus_handle(cx).focus(w, cx);
            }
            (Route::Search, false) => {
                self.opened.shown = PACKAGES_AT_ONCE;
                self.scroll.set_offset(Point::default());
            }
            (_, true) => {}
            (_, false) => self.go(Route::Search, w, cx),
        }
        cx.notify();
    }

    fn clear(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.opened.are_pages_open {
            self.toggle_pages(w, cx);
        } else if matches!(self.route, Route::Remove(_) | Route::Search) {
            self.go_back(w, cx);
        } else {
            self.search.update(cx, |field, cx| field.set_value("", w, cx));
            self.opened.query.clear();
        }
    }

    fn toggle_pages(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.opened.are_pages_open = !self.opened.are_pages_open;
        let id = if self.opened.are_pages_open {
            frame::tab_id(self.page_shown())
        } else {
            frame::BAR.to_owned()
        };
        w.focus(&self.pen.focus(&id, cx), cx);
        cx.notify();
    }

    fn close_pages(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.opened.are_pages_open {
            self.opened.are_pages_open = false;
            w.focus(&self.pen.focus(frame::BAR, cx), cx);
            cx.notify();
        }
    }

    fn hand_over(&mut self) -> Option<String> {
        let name = match self.hands_over_to.take()? {
            After::Removal(row) => return Some(row),
            After::Install(name) => name,
        };
        let is_an_app = self.shelf.added.iter().any(|app| app.id.name() == name);
        Some(if is_an_app && self.route == Route::Search {
            format!("act-{name}")
        } else {
            format!("page-package-{name}")
        })
    }

    fn after_a_removal(&self, id: &ItemId) -> Option<String> {
        let (kind, names): (&str, Vec<&str>) = match &self.route {
            Route::Installed => {
                let apps = installed_apps(&self.shelf);
                ("page", apps.into_iter().map(|app| app.id.name()).collect())
            }
            Route::System(Listed::Installed) => {
                let packages = self.shelf.packages.ready()?;
                ("page-package", packages.iter().map(|row| row.name.as_str()).collect())
            }
            _ => return None,
        };
        let at = names.iter().position(|name| *name == id.name())?;
        let next = names.get(at + 1).or_else(|| names.get(at.checked_sub(1)?))?;
        Some(format!("{kind}-{next}"))
    }

    fn act(&mut self, act: Act, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = request::of(&act, &self.shelf) {
            if let Act::Remove { id, .. } = &act {
                self.go_back(w, cx);
                self.hands_over_to = self.after_a_removal(id).map(After::Removal);
                match &self.route {
                    Route::Installed => w.focus(&self.pen.focus(&format!("act-{}", id.name()), cx), cx),
                    Route::Item(shown) if shown == id => w.focus(&self.pen.focus(MAIN, cx), cx),
                    _ => {}
                }
            }
            if let Act::Install(ItemId::Package(name)) = &act
                && !matches!(self.route, Route::Item(_))
            {
                self.hands_over_to = Some(After::Install(name.clone()));
            }
            self.ask_of_the_machine(cx, move |machine| machine.start(&request));
            return;
        }
        match act {
            Act::Go(route) => self.go(route, w, cx),
            Act::Back => self.go_back(w, cx),
            Act::Open(entry) => self.ask_of_the_machine(cx, move |machine| machine.open(&entry)),
            Act::Discard(app) => self.ask_of_the_machine(cx, move |machine| machine.discard(&app)),
            Act::Cancel => {
                if let Some(job) = &self.shelf.job {
                    let job = job.job.clone();
                    self.ask_of_the_machine(cx, move |machine| machine.cancel(&job));
                }
            }
            Act::Seen => {
                if let Some(job) = &self.shelf.job {
                    let job = job.job.clone();
                    self.ask_of_the_machine(cx, move |machine| machine.seen(&job));
                }
            }
            Act::Fold(Fold::Pages) => self.toggle_pages(w, cx),
            Act::TickTrash(tick) => self.opened.is_trash_ticked = tick,
            Act::Fold(Fold::Recipe) => self.opened.is_recipe_open = !self.opened.is_recipe_open,
            Act::Retry(part) => self.read(part, cx),
            Act::ShowMore => self.opened.shown += PACKAGES_AT_ONCE,
            Act::Install(_) | Act::Update(_) | Act::Remove { .. } => {}
        }
        cx.notify();
    }

    fn ask_of_the_machine(
        &mut self,
        cx: &mut Context<Self>,
        ask: impl FnOnce(&dyn Machine) -> Result<(), String> + Send + 'static,
    ) {
        self.notice = None;
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx.background_executor().spawn(async move { ask(&*machine) }).await;
            let _ = this.update(cx, |this, cx| {
                this.notice = answer.err();
                for part in [Part::Job, Part::Catalog] {
                    this.read(part, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn view<'a>(&'a self, layout: Layout, back: &'a str) -> View<'a> {
        View {
            pen: &self.pen,
            shelf: &self.shelf,
            opened: &self.opened,
            layout,
            back,
            scroll: &self.scroll,
            tabs: &self.tabs,
        }
    }

    fn page(&self, view: &View<'_>, w: &mut Window, cx: &mut Context<Self>) -> Div {
        match &self.route {
            Route::Discover(group) => discover::body(view, *group, w, cx),
            Route::Search => results::body(view, w, cx),
            Route::Installed => installed::body(view, w, cx),
            Route::System(listed) => system::body(view, *listed, w, cx),
            Route::Updates => div(),
            Route::Item(id) | Route::Remove(id) => match self.shelf.item(id) {
                Some(item) if matches!(self.route, Route::Item(_)) => item_page::body(view, &item, w, cx),
                Some(item) => remove::body(view, &item, w, cx),
                None if matches!(id, ItemId::Package(_)) && self.is_still_reading() => {
                    parts::page().child(parts::muted("page-line", Role::Status, LOOKING, self.pen.p))
                }
                None => parts::page().child(parts::heading(
                    "page-title",
                    format!("{} isn't here", id.name()),
                    self.pen.p,
                )),
            },
        }
    }

    const fn is_still_reading(&self) -> bool {
        matches!(self.shelf.packages, Loaded::Loading) || matches!(self.shelf.void, Loaded::Loading)
    }

    fn title(&self, cx: &App) -> String {
        match &self.route {
            Route::Updates => self.updates.read(cx).title().into(),
            Route::Item(id) | Route::Remove(id) => self
                .shelf
                .item(id)
                .map_or_else(|| id.name().to_owned(), |item| item.name),
            Route::Search => "Search".into(),
            route => frame::PAGES[frame::page_of(route)].0.into(),
        }
    }

    fn scroll_with(&self, event: &KeyDownEvent, w: &mut Window, cx: &mut App) {
        let scroll = if self.route == Route::Updates {
            self.updates.read(cx).scroll_handle()
        } else {
            self.scroll.clone()
        };
        let has_moved = if self.root.is_focused(w) {
            crowbar_ui::scroll::read(&scroll, event)
        } else {
            crowbar_ui::scroll::page(&scroll, event)
        };
        if has_moved {
            cx.stop_propagation();
            w.refresh();
        }
    }
}

impl Render for Software {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p: UiPalette = self.pen.p;
        let layout = Layout::fit(p, w);
        if layout == Layout::Sidebar {
            self.opened.are_pages_open = false;
        }
        let is_revealing = parts::reveals(&mut self.seen, w, cx);
        let back = self.back_words();
        let shown = self.page_shown();
        let is_compact = layout == Layout::Compact;
        let page = if self.route == Route::Updates {
            self.updates.clone().into_any_element()
        } else {
            let content = self.page(&self.view(layout, &back), w, cx);
            parts::scrolled("page", &self.scroll, content, is_revealing, layout, p)
        };
        let view = self.view(layout, &back);
        let main = div()
            .id("main")
            .role(Role::Main)
            .aria_label(self.title(cx))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(frame::field(&self.search, layout, p, w, cx))
            .children(frame::strips(&view, &self.route, self.notice.as_deref(), w, cx))
            .child(page);
        let content = match layout {
            Layout::Sidebar => {
                let pages = frame::pages(&view, shown, w, cx)
                    .flex_none()
                    .w(p.grow(crowbar_ui::SIDEBAR_WIDTH))
                    .when(p.contrast == ContrastMode::High, |pages| {
                        pages.border_r_1().border_color(rgb(p.line))
                    });
                div().flex().child(pages).child(main)
            }
            Layout::Compact if self.opened.are_pages_open => div()
                .flex()
                .flex_col()
                .child(frame::bar(&view, shown, w, cx))
                .child(frame::pages(&view, shown, w, cx).flex_1().min_h_0()),
            Layout::Compact => div()
                .flex()
                .flex_col()
                .child(frame::bar(&view, shown, w, cx))
                .child(main),
        };
        let go = |route: Route| cx.listener(move |this: &mut Self, (): &(), w, cx| this.go(route.clone(), w, cx));
        let [discover, installed, updates, system] = [
            Route::Discover(None),
            Route::Installed,
            Route::Updates,
            Route::System(Listed::Installed),
        ]
        .map(go);
        div()
            .size_full()
            .flex()
            .flex_col()
            .key_context(KEYS)
            .track_focus(&self.root)
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(crowbar_ui::TEXT_BODY))
            .line_height(relative(1.5))
            .on_action(cx.listener(|this, _: &Find, w, cx| {
                this.close_pages(w, cx);
                this.search.read(cx).focus_handle(cx).focus(w, cx);
            }))
            .on_action(cx.listener(|this, _: &Clear, w, cx| this.clear(w, cx)))
            .on_action(cx.listener(|this, _: &GoBack, w, cx| this.go_back(w, cx)))
            .on_action(move |_: &ToDiscover, w, cx| discover(&(), w, cx))
            .on_action(move |_: &ToInstalled, w, cx| installed(&(), w, cx))
            .on_action(move |_: &ToUpdates, w, cx| updates(&(), w, cx))
            .on_action(move |_: &ToSystem, w, cx| system(&(), w, cx))
            .on_action(|_: &Quit, w, _| w.remove_window())
            .on_action(|_: &Tab, w, cx| w.focus_next(cx))
            .on_action(|_: &BackTab, w, cx| w.focus_prev(cx))
            .on_key_down(cx.listener(|this, event, w, cx| this.scroll_with(event, w, cx)))
            .child(titlebar(
                "Software",
                window_controls(p, w, |w, _| w.remove_window()).focus(&self.window_controls),
                p,
            ))
            .child(content.flex_1().min_h_0().when(is_compact, gpui::Styled::w_full))
    }
}
