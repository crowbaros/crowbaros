// SPDX-License-Identifier: MIT
//! The window: which page it is on, what it has read, and what each act does.
//! A page is a function over a [`View`](view::View) that answers with an
//! [`Act`], and knows nothing of the window.

mod agent;
mod discover;
mod field;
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
mod stand;
mod step;
mod system;
mod tabs;
#[cfg(test)]
mod tests;
pub(crate) mod updates;
mod view;
mod website;

use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome};
use crowbar_ui::crowbar_theme::accessibility::ContrastMode;
use crowbar_ui::{UiPalette, WindowControlFocus, titlebar, watch_component_theme, window_controls};
use crowbaros_software::calls::{Machine, Said, Watching};
use crowbaros_software::model::act::{Act, Fold, FormAct, Listed, Route, Tab as DiscoverTab};
use crowbaros_software::model::agent::{Asked, Went};
use crowbaros_software::model::elsewhere::is_over;
use crowbaros_software::model::installed::apps as installed_apps;
use crowbaros_software::model::item::{AppItem, ItemId};
use crowbaros_software::model::job::{How, JobView};
use crowbaros_software::model::links::{LEADS_NOWHERE, Opening, opening};
use crowbaros_software::model::page::{Details, busy, in_the_trash};
use crowbaros_software::model::request;
use crowbaros_software::model::search::PACKAGES_AT_ONCE;
use crowbaros_software::model::shelf::{Loaded, Part, Reading, Shelf};
use crowbaros_software::model::step::Question;
use crowbaros_software::model::website::{ADD_A_WEBSITE, app_of, is_added, under_way};
use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, KeyBinding, KeyDownEvent, MouseDownEvent, Pixels, Point, Role,
    ScrollHandle, Subscription, Task, Window, actions, div, prelude::*, relative, rgb,
};
use gpui_component::input::{InputEvent, InputState};
use layout::Layout;
use stand::Stand;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use step::{Answer, Ask, HowFar};
use updates::{Updates, UpdatesEvent};
use view::{MAIN, Opened, Pen, TITLE, View};
use website::{SiteForm, Submitted};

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
const LOOK_EVERY: Duration = Duration::from_secs(2);

pub(crate) struct Software {
    machine: Arc<dyn Machine>,
    shelf: Shelf,
    route: Route,
    back: Vec<Left>,
    opened: Opened,
    notice: Option<Notice>,
    said_of: Option<HowFar>,
    begins: Option<Begins>,
    turn: u64,
    pressed: (u64, u64),
    visit: u64,
    looks: Option<Task<()>>,
    reads: HashMap<Part, u64>,
    pen: Pen,
    search: Entity<InputState>,
    updates: Entity<Updates>,
    site: Entity<SiteForm>,
    arrives: Option<JobView>,
    scroll: ScrollHandle,
    tabs: ScrollHandle,
    seen: Option<FocusHandle>,
    hands_over: Option<HandOver>,
    held: RefCell<Option<(usize, String)>>,
    are_strips_in_the_page: bool,
    layout: Layout,
    tabs_fit: Option<(Layout, Pixels, Pixels)>,
    root: FocusHandle,
    window_controls: WindowControlFocus,
    _watching: Watching,
    _subscriptions: [Subscription; 7],
}

pub(super) enum Notice {
    Problem(String),
    CanTryAgain(String, Act),
    Done(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Begins {
    Asked,
    Answered,
}

struct HandOver {
    from: Option<FocusHandle>,
    to: After,
    job: Option<String>,
}

enum After {
    Cancel,
    Main,
    Removal(ItemId),
    Install(ItemId),
    Discard,
}

struct Left {
    route: Route,
    query: String,
    offset: Point<Pixels>,
    focus: Option<FocusHandle>,
    held: Option<(usize, String)>,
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
        let (theme, palette) = watch_component_theme(cx, |this: &mut Self, theme, palette, cx| {
            this.pen.p = palette;
            this.pen.agent = theme.colors.agent();
            cx.notify();
        });
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(frame::SEARCH));
        let site = cx.new(|cx| SiteForm::new(machine.clone(), w, cx));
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
                        this.read(part, w, cx);
                    }
                }
            }),
            cx.observe(&updates, |this, updates, cx| {
                this.shelf.goes_back = updates.read(cx).goes_back();
                cx.notify();
            }),
            cx.observe(&site, |_, _, cx| cx.notify()),
            cx.subscribe_in(&site, w, |this, site, _: &Submitted, w, cx| {
                let add = site.read(cx).add(&this.shelf);
                if add.blocked.is_none() {
                    this.act(add.act, w, cx);
                }
            }),
            cx.on_focus_lost(w, |this, w, cx| {
                let next = match this.hand_over() {
                    Some(id) => this.pen.focus(&id, cx),
                    None => this.resting_place(cx),
                };
                w.defer(cx, move |w, cx| w.focus(&next, cx));
            }),
            cx.observe_window_activation(w, |this, w, cx| {
                if w.is_window_active() && this.waits_for_it_to_close() {
                    this.look_what_is_in_use(cx);
                }
                if w.is_window_active() {
                    this.updates.update(cx, Updates::read_snapshots);
                    this.look_again(w, cx);
                }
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
                is_read: false,
                query: String::new(),
                shown: PACKAGES_AT_ONCE,
                is_trash_ticked: false,
                is_recipe_open: false,
                are_details_open: false,
                are_pages_open: false,
                asked: HashMap::new(),
            },
            notice: None,
            said_of: None,
            begins: None,
            turn: 0,
            pressed: (0, 0),
            visit: 0,
            looks: None,
            reads: HashMap::new(),
            pen: Pen::new(
                palette,
                theme.colors.agent(),
                Rc::new(move |act, w, cx| {
                    let _ = window.update(cx, |this, cx| this.act(act, w, cx));
                }),
            ),
            search,
            updates,
            site,
            arrives: None,
            scroll: ScrollHandle::new(),
            tabs: ScrollHandle::new(),
            seen: None,
            hands_over: None,
            held: RefCell::default(),
            are_strips_in_the_page: false,
            layout: Layout::Sidebar,
            tabs_fit: None,
            root: cx.focus_handle(),
            window_controls: WindowControlFocus::new(cx),
            _watching: Self::watch(&machine, w, cx),
            _subscriptions: subscriptions,
            machine,
        };
        let catalog = this.machine.read(Part::Catalog);
        this.take(catalog, w, cx);
        for part in Part::ALL.into_iter().filter(|part| *part != Part::Catalog) {
            this.read(part, w, cx);
        }
        this.updates.update(cx, Updates::read_snapshots);
        w.focus(&this.root, cx);
        this.open(opening, w, cx);
        this.back.clear();
        this
    }

    fn watch(machine: &Arc<dyn Machine>, w: &Window, cx: &mut Context<Self>) -> Watching {
        let (tell, told) = async_channel::unbounded();
        cx.spawn_in(w, async move |this, cx| {
            while let Ok(part) = told.recv().await {
                if this.update_in(cx, |this, w, cx| this.read(part, w, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        machine.watch(Arc::new(move |part| tell.try_send(part).is_ok()))
    }

    fn read(&mut self, part: Part, w: &Window, cx: &mut Context<Self>) {
        let turn = self.reads.entry(part).or_default();
        *turn += 1;
        let turn = *turn;
        let machine = self.machine.clone();
        cx.spawn_in(w, async move |this, cx| {
            let reading = cx.background_executor().spawn(async move { machine.read(part) }).await;
            let _ = this.update_in(cx, |this, w, cx| {
                if this.reads.get(&part) == Some(&turn) {
                    this.take(reading, w, cx);
                }
            });
        })
        .detach();
    }

    fn take(&mut self, reading: Reading, w: &mut Window, cx: &mut Context<Self>) {
        if let Reading::Packages(Loaded::Ready(packages)) = &reading
            && std::env::var_os("CROWBAR_PACKAGES_CHECK").is_some()
        {
            eprintln!("PACKAGES loaded={}", packages.rows.len());
        }
        let is_catalog = matches!(reading, Reading::Catalog { .. });
        let was_adding = under_way(&self.shelf).cloned();
        let is_of_what_began = matches!(reading, Reading::Job { .. }) && self.begins == Some(Begins::Answered);
        if let Reading::Job { app, .. } = &reading
            && self.begins != Some(Begins::Asked)
        {
            self.begins = None;
            self.shelf.asked.take_if(|_| app.is_some());
        }
        let mut turned_behind = false;
        if let Reading::Updates(ready) = &reading {
            let ready = ready.clone();
            turned_behind = ready.is_behind() && !self.shelf.updates.is_behind();
            self.updates.update(cx, |updates, cx| updates.found(ready, cx));
        }
        let was = self.stand();
        let were_there: HashSet<String> = self.shelf.apps().filter_map(|app| app.opens.clone()).collect();
        let was_at_work = self.is_at_work();
        let ended = |shelf: &Shelf| {
            let job = shelf.job.as_ref().filter(|job| job.ended.is_some())?;
            Some(job.job.clone())
        };
        let had_ended = ended(&self.shelf);
        let mut again = self.shelf.take(reading);
        let has_ended = ended(&self.shelf);
        let ended_unseen = again.is_empty() && is_of_what_began && has_ended.is_some() && has_ended != had_ended;
        if ended_unseen {
            again.extend(Part::AFTER_A_JOB);
        }
        self.route = self.stand_in(self.route.clone());
        let now = self.stand();
        if self.route != was.route {
            self.turn += 1;
            self.opened.details = Loaded::Loading;
        }
        let is_to_be_asked = |id: &ItemId| self.shelf.is_to_be_asked(id);
        if let Some(id) = step::left_by_the_job(&self.route, &self.shelf).filter(is_to_be_asked) {
            self.ask(&id, Ask::WhetherItIsDone, w, cx);
        }
        if (was_at_work || ended_unseen)
            && !again.is_empty()
            && let Loaded::Ready(details) = &mut self.opened.details
        {
            details.forget_what_was_left();
        }
        let is_after_a_job = !again.is_empty();
        let may_have_another = |app: &&AppItem| {
            let entry = app.opens.as_ref();
            entry.is_some_and(|entry| is_after_a_job || !were_there.contains(entry))
        };
        for picture in self
            .shelf
            .apps()
            .filter(may_have_another)
            .flat_map(|app| app.icon.picture.iter().chain(&app.icon.or_else))
        {
            logo::forget(picture, cx);
        }
        if now.has_another_recipe_since(&was) {
            self.opened.details = Loaded::Loading;
        }
        let has_come = was.item.is_none() && now.item.is_some();
        if has_come && matches!(self.route, Route::Remove(_)) && self.is_at_rest(w, cx) {
            w.focus(&self.pen.focus(remove::CANCEL, cx), cx);
        }
        let is_back_online = self.shelf.online && !was.is_online;
        if is_back_online && matches!(self.shelf.full_index(), Loaded::Failed(_)) {
            again.push(Part::Void);
        }
        let job = self.shelf.job.as_ref();
        let failed = job.filter(|job| job.ended.as_ref().is_some_and(|ended| ended.how != How::Done));
        let begun = self.hands_over.as_ref().and_then(|hand_over| hand_over.job.as_ref());
        let goes_to_main = matches!(&self.hands_over, Some(HandOver { to: After::Main, .. }));
        if !goes_to_main && failed.is_some_and(|job| begun == Some(&job.job)) {
            self.hands_over = None;
        }
        if self.can_cancel_what_was_asked() && self.resting_place(cx).is_focused(w) {
            self.hands_over
                .take_if(|hand_over| matches!(hand_over.to, After::Cancel));
            w.focus(&self.pen.focus(MAIN, cx), cx);
        }
        if is_catalog {
            let catalog = self.shelf.catalog.clone();
            self.updates.update(cx, |updates, cx| updates.know(catalog, cx));
        }
        let waits_for = busy(&self.shelf).filter(|_| self.shelf.updating.is_none());
        let (online, is_shown) = (self.shelf.online, self.route == Route::Updates);
        self.updates.update(cx, |updates, cx| {
            updates.wait_for(waits_for, online, cx);
            if (is_back_online || turned_behind) && is_shown {
                updates.look_when_old(cx);
            }
        });
        if let Some(why) = now.why_the_question_is_left(&was, &self.shelf) {
            self.go_back(w, cx);
            self.say(Notice::Problem(why), cx);
        } else if was.item.is_some() && self.is_gone(&self.route) {
            let notice = self.notice.take();
            self.go_back(w, cx);
            self.notice = notice;
        } else if ended_unseen || now.is_out_of_date_since(&was) {
            self.read_details(w, cx);
        }
        if !again.is_empty() {
            self.updates.update(cx, Updates::read_snapshots);
        }
        for part in again {
            self.read(part, w, cx);
        }
        if let Some(job) = was_adding.filter(|job| is_added(&job.item, &self.shelf)) {
            self.arrives = Some(JobView { can_stop: false, ..job });
            self.read(Part::Catalog, w, cx);
        }
        self.show_what_arrived(is_catalog, w, cx);
        cx.notify();
    }

    fn show_what_arrived(&mut self, is_catalog: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = &self.arrives else {
            return;
        };
        if let Some(app) = app_of(&job.item, &self.shelf) {
            let page = Route::Item(app.id.clone());
            let is_done_with = self.site.read(cx).is_done_with(&job.item);
            self.arrives = None;
            if is_done_with {
                self.site.update(cx, |site, cx| site.empty(w, cx));
                if self.route == Route::Website {
                    self.show(page, String::new(), w, cx);
                }
            }
        } else if is_catalog {
            self.arrives = None;
        }
    }

    fn adding(&self) -> Option<&JobView> {
        under_way(&self.shelf).or(self.arrives.as_ref())
    }

    fn is_gone(&self, route: &Route) -> bool {
        matches!(route, Route::Item(id) | Route::Remove(id) if self.shelf.is_gone(id))
    }

    fn stand_in(&self, route: Route) -> Route {
        match route {
            Route::Item(id) => Route::Item(self.shelf.stand_in(&id)),
            Route::Remove(id) => Route::Remove(self.shelf.stand_in(&id)),
            route => route,
        }
    }

    fn is_at_work(&self) -> bool {
        let of_it = |job: &JobView| matches!(&self.route, Route::Item(id) | Route::Remove(id) if *id == job.item);
        self.shelf.under_way().is_some_and(of_it)
    }

    fn stand(&self) -> Stand {
        Stand::of(&self.route, &self.opened, &self.shelf)
    }

    fn read_details(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.visit += 1;
        self.opened.is_read = false;
        self.looks = None;
        let (Route::Item(id) | Route::Remove(id)) = &self.route else {
            return;
        };
        let (visit, id, machine) = (self.visit, id.clone(), self.machine.clone());
        let is_looked_up = self
            .shelf
            .item(&id)
            .is_some_and(|item| item.is_for_the_person_to_check() || item.can_be_installed() && !item.is_web());
        let is_its_page = matches!(self.route, Route::Item(_));
        cx.spawn_in(w, async move |this, cx| {
            for release in [false, true] {
                let (id, machine) = (id.clone(), machine.clone());
                let details = cx
                    .background_executor()
                    .spawn(async move { machine.show(&id, release) })
                    .await;
                let goes_on = this.update(cx, |this, cx| {
                    if this.visit != visit {
                        return None;
                    }
                    match details {
                        Ok(details) => this.know(details),
                        Err(why) if !release => this.opened.details = Loaded::Failed(why),
                        Err(why) => {
                            if let Loaded::Ready(Details::App(app)) = &mut this.opened.details {
                                app.latest_error = Some(why);
                            }
                        }
                    }
                    cx.notify();
                    Some(is_its_page && is_looked_up)
                });
                match goes_on {
                    Ok(Some(true)) => {}
                    Ok(Some(false)) => break,
                    Ok(None) | Err(_) => return,
                }
            }
            let _ = this.update_in(cx, |this, w, cx| {
                if this.visit != visit {
                    return;
                }
                this.opened.is_read = true;
                cx.notify();
                if this.waits_for_it_to_close() {
                    this.look_what_is_in_use(cx);
                }
                let Route::Item(id) = this.route.clone() else {
                    return;
                };
                if !this.ask(&id, Ask::WhetherItIsDone, w, cx) {
                    this.hand_over_to_the_main_action(w, cx);
                }
            });
        })
        .detach();
    }

    fn know(&mut self, details: Details) {
        if let Some(app) = details.of_an_app() {
            self.shelf.learn(app);
        }
        self.opened.details = Loaded::Ready(details);
    }

    fn look_again(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = step::left_by_the_job(&self.route, &self.shelf) {
            self.ask(&id, Ask::Again, w, cx);
        }
        let Route::Item(id) = &self.route else {
            return;
        };
        let app = self.opened.details.ready().and_then(Details::of_an_app);
        let has_a_setup = app.is_some_and(|app| app.installed && app.setup.is_some());
        if !self.ask(&id.clone(), Ask::Again, w, cx) && has_a_setup {
            self.read_details(w, cx);
        }
    }

    fn begin_the_step(&mut self, id: ItemId, w: &mut Window, cx: &mut Context<Self>) {
        self.go(Route::Item(id.clone()), w, cx);
        let Some(question) = self.shelf.begin(&id) else {
            return;
        };
        self.notice = None;
        self.hands_over = Some(HandOver {
            from: None,
            to: After::Main,
            job: None,
        });
        self.put(question, Ask::ToBegin, w, cx);
    }

    fn ask(&mut self, id: &ItemId, asked: Ask, w: &Window, cx: &mut Context<Self>) -> bool {
        if let Some(question) = self.shelf.ask(id) {
            self.put(question, asked, w, cx);
            cx.notify();
        }
        self.shelf.waits_for_an_answer(id)
    }

    fn put(&self, question: Question, asked: Ask, w: &Window, cx: &mut Context<Self>) {
        let (visit, machine) = (self.visit, self.machine.clone());
        let item = self.shelf.item(&question.app);
        let has_setup_left = item.and_then(|item| self.shelf.has_setup_left(&item));
        cx.spawn_in(w, async move |this, cx| {
            let ask = cx
                .background_executor()
                .spawn(async move { Answer::of(&*machine, question, asked, has_setup_left) });
            let answer = ask.await;
            let _ = this.update_in(cx, |this, w, cx| this.hear(answer, visit, w, cx));
        })
        .detach();
    }

    fn hear(&mut self, answer: Answer, visit: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(heard) = self.shelf.hear(&answer.question, answer.is_done()) else {
            return;
        };
        let app = answer.question.app.clone();
        let is_on_its_page = self.route == Route::Item(app.clone());
        if is_on_its_page && self.visit != visit && answer.details.is_some() {
            self.read_details(w, cx);
        } else if let Some(details) = answer.details.clone() {
            if is_on_its_page {
                self.visit += 1;
                self.opened.is_read = true;
                self.know(details);
            } else if let Some(told) = details.of_an_app() {
                self.shelf.learn(told);
            }
        }
        if let Some(notice) = answer.said(heard.before).filter(|_| is_on_its_page) {
            self.say(notice, cx);
            self.said_of = Some(HowFar::of(&app, &self.opened, &self.shelf));
        }
        if let Some(job) = self.shelf.job.as_ref().filter(|job| is_over(job, &self.shelf)) {
            self.mark_seen(job.job.clone(), w, cx);
        }
        if !heard.again || !self.ask(&app, Ask::Again, w, cx) {
            self.hand_over_to_the_main_action(w, cx);
        }
        cx.notify();
    }

    fn hand_over_to_the_main_action(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Route::Item(id) = &self.route else {
            return;
        };
        let told = self.opened.details.ready().and_then(Details::of_an_app);
        let is_there = self.shelf.item(id).is_some_and(|item| item.is_installed());
        if told.is_some_and(|app| app.installed != is_there) {
            return;
        }
        let is_over = self.begins.is_none() && self.shelf.under_way().is_none();
        let goes_to_main = |hand_over: &mut HandOver| is_over && matches!(hand_over.to, After::Main);
        if self.hands_over.take_if(goes_to_main).is_some()
            && step::has_a_main_action(id, &self.opened, &self.shelf)
            && self.is_at_rest(w, cx)
        {
            w.focus(&self.pen.focus(MAIN, cx), cx);
        }
    }

    fn look_what_is_in_use(&mut self, cx: &mut Context<Self>) {
        let Route::Remove(ItemId::App(app)) = &self.route else {
            return;
        };
        let (app, machine) = (app.clone(), self.machine.clone());
        self.looks = Some(cx.spawn(async move |this, cx| {
            loop {
                let (app, machine) = (app.clone(), machine.clone());
                let look = cx.background_executor().spawn(async move { machine.in_use(&app) });
                let in_use = look.await;
                let goes_on = this.update(cx, |this, cx| {
                    if let (Some(in_use), Loaded::Ready(Details::App(app))) = (in_use, &mut this.opened.details) {
                        app.running = in_use.running;
                        app.trash_waits_for = in_use.trash_waits_for;
                        cx.notify();
                    }
                    this.waits_for_it_to_close()
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        }));
    }

    fn waits_for_it_to_close(&self) -> bool {
        let details = self.opened.details.ready().and_then(Details::of_an_app);
        matches!(self.route, Route::Remove(_))
            && self.opened.is_trash_ticked
            && details.is_some_and(|app| !app.trash_waits_for.is_empty())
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
                self.say(Notice::Problem(LEADS_NOWHERE.into()), cx);
            }
            Opening::RemoveOwnerOf(entry) => {
                let (machine, asked) = (self.machine.clone(), entry.clone());
                cx.spawn_in(w, async move |this, cx| {
                    let owner = cx
                        .background_executor()
                        .spawn(async move { machine.owner_of(&asked) })
                        .await;
                    let _ = this.update_in(cx, |this, w, cx| {
                        let is_new = this.back.is_empty() && this.route == Route::Discover(None);
                        let problem = match owner {
                            Ok(Some(id)) => {
                                this.go(Route::Remove(id), w, cx);
                                None
                            }
                            Ok(None) => Some(Notice::Problem(LEADS_NOWHERE.into())),
                            Err(why) => Some(Notice::CanTryAgain(why, Act::RemoveOwnerOf(entry))),
                        };
                        if let Some(problem) = problem {
                            this.go(Route::Installed, w, cx);
                            this.say(problem, cx);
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
        self.turn_to(route, w, cx);
        if w.last_input_was_keyboard() && self.route != Route::Search && self.root.is_focused(w) {
            w.focus(&self.resting_place(cx), cx);
        }
    }

    fn turn_to(&mut self, route: Route, w: &mut Window, cx: &mut Context<Self>) {
        let route = self.stand_in(route);
        self.close_pages(w, cx);
        if route == self.route {
            if route == Route::Updates {
                self.updates.update(cx, Updates::open);
            }
            return;
        }
        let turns_a_tab = matches!(
            (&self.route, &route),
            (Route::Discover(_), Route::Discover(_)) | (Route::System(_), Route::System(_))
        );
        if turns_a_tab {
            self.route = route;
            self.notice = None;
            self.held.take();
            self.scroll.set_offset(Point::default());
            self.show_the_open_tab();
            cx.notify();
            return;
        }
        let searched = matches!(self.route, Route::Search).then(|| self.opened.query.clone());
        let left = Left {
            route: self.route.clone(),
            query: searched.unwrap_or_default(),
            offset: self.scroll.offset(),
            focus: w.focused(cx).filter(|focus| *focus != self.root),
            held: self.held.take(),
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
        if matches!(self.route, Route::Remove(_)) && self.stand().item.is_some() {
            w.focus(&self.pen.focus(remove::CANCEL, cx), cx);
        } else if self.route == Route::Website {
            w.focus(&self.resting_place(cx), cx);
        } else if !w.last_input_was_keyboard() && self.route != Route::Search {
            w.focus(&self.root, cx);
        } else if matches!(self.route, Route::Item(_) | Route::Remove(_)) {
            w.focus(&self.resting_place(cx), cx);
        }
    }

    fn show(&mut self, route: Route, query: String, w: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        if self.route == Route::Updates {
            self.updates.update(cx, Updates::leave_the_result);
        }
        let route = self.stand_in(route);
        if self.route == Route::Website {
            self.site.update(cx, |site, _| site.leave());
        }
        self.leave_the_job(&route, w, cx);
        self.route = route;
        self.notice = None;
        self.hands_over = None;
        self.held.take();
        self.opened.query.clone_from(&query);
        self.opened.shown = PACKAGES_AT_ONCE;
        self.opened.details = Loaded::Loading;
        self.opened.is_trash_ticked = false;
        self.opened.is_recipe_open = false;
        self.opened.are_details_open = false;
        self.opened
            .asked
            .retain(|_, asked| asked.is_asking || asked.went == Some(Went::Sent));
        self.scroll.set_offset(Point::default());
        self.tabs.set_offset(Point::default());
        self.show_the_open_tab();
        if self.search.read(cx).value().as_str() != query {
            self.search.update(cx, |field, cx| field.set_value(query, w, cx));
        }
        if self.route == Route::Updates {
            self.updates.update(cx, Updates::open);
        }
        if self.route == Route::Website {
            self.site.update(cx, |site, cx| site.arrive(w, cx));
        }
        self.read_details(w, cx);
        cx.notify();
    }

    fn show_the_open_tab(&self) {
        if let Route::Discover(Some(open)) = &self.route
            && let Some(at) = DiscoverTab::all().position(|tab| tab == *open)
        {
            self.tabs.scroll_to_item(at + 1);
        }
    }

    fn leave_the_job(&self, to: &Route, w: &Window, cx: &mut Context<Self>) {
        let Some(job) = self.shelf.job.as_ref().filter(|job| job.ended.is_some()) else {
            return;
        };
        let shows_it = |route: &Route| match route {
            Route::Item(id) | Route::Remove(id) => *id == job.item,
            route => *route == Route::Website && Route::of(&job.item) == Route::Website,
        };
        if shows_it(&self.route) && !shows_it(to) && !self.is_gone(&self.route) {
            self.mark_seen(job.job.clone(), w, cx);
        }
    }

    fn mark_seen(&self, job: String, w: &Window, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        cx.spawn_in(w, async move |this, cx| {
            let _ = cx.background_executor().spawn(async move { machine.seen(&job) }).await;
            let _ = this.update_in(cx, |this, w, cx| this.read(Part::Job, w, cx));
        })
        .detach();
    }

    fn where_back_leads(&self) -> Route {
        let on_its_own = match self.route {
            Route::Remove(_) => Route::Installed,
            _ => Route::Discover(None),
        };
        let there = self.back.iter().rev().find(|left| !self.is_gone(&left.route));
        there.map_or(on_its_own, |left| left.route.clone())
    }

    fn back_words(&self) -> String {
        match self.where_back_leads() {
            Route::Search => "Search".into(),
            Route::Website => ADD_A_WEBSITE.into(),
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
        while self.back.last().is_some_and(|left| self.is_gone(&left.route)) {
            self.back.pop();
        }
        let left = self.back.pop();
        let query = left.as_ref().map_or_default(|left| left.query.clone());
        self.show(to, query, w, cx);
        self.scroll.set_offset(left.as_ref().map_or_default(|left| left.offset));
        let (focus, held) = left.map_or_default(|left| (left.focus, left.held));
        self.held.replace(held);
        let focus = match focus {
            Some(focus) => focus,
            None if w.last_input_was_keyboard() => self.resting_place(cx),
            None => self.root.clone(),
        };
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
        } else if self.route == Route::Website && self.site.update(cx, |site, cx| site.stop(w, cx)) {
            self.turn += 1;
        } else if matches!(self.route, Route::Remove(_) | Route::Search | Route::Website) {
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

    fn toggle_details(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let of_it = self.shelf.job.as_ref().map(|job| Route::of(&job.item));
        let Some(page) = of_it.filter(|page| *page != self.route) else {
            self.opened.are_details_open = !self.opened.are_details_open;
            return;
        };
        self.go(page, w, cx);
        self.opened.are_details_open = true;
        w.focus(&self.pen.focus(item_page::DETAILS, cx), cx);
    }

    fn close_pages(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.opened.are_pages_open {
            self.opened.are_pages_open = false;
            w.focus(&self.pen.focus(frame::BAR, cx), cx);
            cx.notify();
        }
    }

    fn can_cancel_what_was_asked(&self) -> bool {
        let Some(HandOver {
            to: After::Cancel | After::Main,
            job: Some(asked),
            ..
        }) = &self.hands_over
        else {
            return false;
        };
        let job = self.shelf.job.as_ref();
        job.is_some_and(|job| job.ended.is_none() && job.job == *asked)
    }

    fn hand_over(&mut self) -> Option<String> {
        let (seen, can_cancel) = (&self.seen, self.can_cancel_what_was_asked());
        let is_due = |hand_over: &mut HandOver| match hand_over.to {
            After::Cancel => can_cancel,
            After::Main => false,
            _ => hand_over.from == *seen,
        };
        let id = match self.hands_over.take_if(is_due)?.to {
            After::Cancel | After::Main => return Some(MAIN.into()),
            After::Discard => return Some(item_page::BACK.into()),
            After::Removal(next) => {
                return self.rows().contains(&next).then(|| format!("page-{}", next.key()));
            }
            After::Install(id) => id,
        };
        if self.shelf.is_gone(&id) {
            return None;
        }
        let opens = self.shelf.apps().any(|app| app.id == id && app.opens.is_some());
        let stop = if opens && !matches!(self.route, Route::System(_)) {
            "act"
        } else {
            "page"
        };
        let its_package = |app: AppItem| app.packages.into_iter().next().map(ItemId::Package);
        let row = match &self.route {
            Route::System(_) => self.shelf.item(&id).and_then(its_package).unwrap_or(id),
            _ => id,
        };
        Some(format!("{stop}-{}", row.key()))
    }

    fn resting_place(&self, cx: &mut Context<Self>) -> FocusHandle {
        let id = match &self.route {
            _ if self.opened.are_pages_open => frame::BAR,
            Route::Website if self.adding().is_some() => MAIN,
            Route::Website if self.seen == Some(self.pen.focus(website::LEAVE_OUT, cx)) => website::CHOOSE,
            Route::Website => return self.site.read(cx).begins_at(cx),
            Route::Updates => return self.updates.update(cx, Updates::resting_place),
            Route::Item(id) | Route::Remove(id) if self.shelf.item(id).is_none() && !self.shelf.is_gone(id) => {
                item_page::BACK
            }
            Route::Installed if installed::is_empty(&self.shelf) => installed::BROWSE,
            Route::Discover(_) | Route::Installed | Route::System(_) if self.layout == Layout::Compact => frame::BAR,
            _ => TITLE,
        };
        self.pen.focus(id, cx)
    }

    fn is_at_rest(&self, w: &Window, cx: &mut Context<Self>) -> bool {
        let places = [TITLE, item_page::BACK].map(|id| self.pen.focus(id, cx).is_focused(w));
        self.root.is_focused(w) || w.focused(cx).is_none() || places.contains(&true)
    }

    fn rows(&self) -> Vec<ItemId> {
        match &self.route {
            Route::Installed => {
                let apps = installed_apps(&self.shelf);
                apps.into_iter().map(|app| app.id.clone()).collect()
            }
            Route::System(Listed::Installed) => {
                let packages = self.shelf.packages.ready().into_iter().flatten();
                packages.map(|row| ItemId::Package(row.name.clone())).collect()
            }
            _ => Vec::new(),
        }
    }

    fn after_a_removal(&self, id: &ItemId) -> Option<ItemId> {
        let rows = self.rows();
        let at = rows.iter().position(|row| self.shelf.stand_in(row) == *id)?;
        rows.get(at + 1).or_else(|| rows.get(at.checked_sub(1)?)).cloned()
    }

    fn act(&mut self, act: Act, w: &mut Window, cx: &mut Context<Self>) {
        if act.changes_the_machine() {
            if self.begins.is_some() {
                return;
            }
            self.begins = Some(Begins::Asked);
        }
        if !matches!(
            act,
            Act::Go(_) | Act::Back | Act::TickTrash(_) | Act::Fold(_) | Act::ShowMore
        ) {
            self.turn += 1;
        }
        if let Some(request) = request::of(&act, &self.shelf) {
            let mut hands_over = None;
            if let Act::Remove { id, .. } = &act {
                self.shelf.asked = self.shelf.item(id).as_ref().map(JobView::of_a_removal);
                self.go_back(w, cx);
                hands_over = self.after_a_removal(id).map(After::Removal);
                match &self.route {
                    Route::Installed => w.focus(&self.pen.focus(&format!("act-{}", id.key()), cx), cx),
                    Route::Item(shown) if shown == id => {
                        hands_over = Some(After::Cancel);
                        w.focus(&self.resting_place(cx), cx);
                    }
                    _ => {}
                }
            }
            if let Act::Install { id, .. } = &act {
                if self.shelf.item(id).is_some_and(|item| item.is_installed()) {
                    self.go(Route::Item(id.clone()), w, cx);
                }
                let is_on_its_page = matches!(self.route, Route::Item(_));
                hands_over = Some(if is_on_its_page {
                    After::Main
                } else {
                    After::Install(id.clone())
                });
            }
            if let Act::AddWebsite { address, name, .. } = &act {
                self.shelf.asked = Some(JobView::of_a_website(address, name));
                self.site.update(cx, |site, cx| site.stop(w, cx));
                w.focus(&self.pen.focus(MAIN, cx), cx);
            }
            let from = w.focused(cx);
            self.hands_over = hands_over.map(|to| HandOver { from, to, job: None });
            let start = move |machine: &dyn Machine| machine.start(&request);
            self.ask_of_the_machine(w, cx, start, |this, job| {
                this.begins = Some(Begins::Answered);
                match job {
                    Ok(job) => {
                        if let Some(hand_over) = &mut this.hands_over {
                            hand_over.job = Some(job);
                        }
                        None
                    }
                    Err(why) => {
                        this.hands_over = None;
                        this.shelf.asked = None;
                        Some(Notice::Problem(why))
                    }
                }
            });
            return;
        }
        let refusal = |_: &mut Self, answer: Said<()>| answer.err().map(Notice::Problem);
        match act {
            Act::Go(route) => self.go(route, w, cx),
            Act::Back => self.go_back(w, cx),
            Act::Open(entry) => self.ask_of_the_machine(w, cx, move |machine| machine.open(&entry), refusal),
            Act::BeginStep(id) => self.begin_the_step(id, w, cx),
            Act::AskAgent(name) => self.ask_the_agent(name, w, cx),
            Act::OpenThread(thread) => {
                self.ask_of_the_machine(w, cx, move |machine| machine.open_thread(&thread), refusal);
            }
            Act::Discard(app) => {
                self.hands_over = Some(HandOver {
                    from: w.focused(cx),
                    to: After::Discard,
                    job: None,
                });
                let done = Notice::Done(in_the_trash(&app));
                let discard = move |machine: &dyn Machine| machine.discard(&app);
                self.ask_of_the_machine(w, cx, discard, |this, answer| {
                    this.begins = Some(Begins::Answered);
                    Some(answer.map_or_else(Notice::Problem, |()| done))
                });
            }
            Act::Cancel => {
                if let Some(job) = &self.shelf.job {
                    let job = job.job.clone();
                    self.ask_of_the_machine(w, cx, move |machine| machine.cancel(&job), refusal);
                }
            }
            Act::Seen => {
                if let Some(job) = &self.shelf.job {
                    let job = job.job.clone();
                    self.ask_of_the_machine(w, cx, move |machine| machine.seen(&job), refusal);
                }
            }
            Act::Fold(Fold::Pages) => self.toggle_pages(w, cx),
            Act::TickTrash(tick) => {
                self.opened.is_trash_ticked = tick;
                if tick {
                    self.look_what_is_in_use(cx);
                }
            }
            Act::Fold(Fold::Recipe) => self.opened.is_recipe_open = !self.opened.is_recipe_open,
            Act::Fold(Fold::Details) => self.toggle_details(w, cx),
            Act::Retry(part) => {
                self.shelf.try_again(part);
                self.read(part, w, cx);
            }
            Act::RemoveOwnerOf(entry) => {
                self.notice = None;
                self.open(Opening::RemoveOwnerOf(entry), w, cx);
            }
            Act::ShowMore => self.opened.shown += PACKAGES_AT_ONCE,
            Act::Form(act) => {
                let goes = matches!(act, FormAct::Begin(_)).then_some(Route::Website);
                let leaves = act == FormAct::Cancel;
                self.site.update(cx, |site, cx| site.does(act, w, cx));
                if let Some(route) = goes {
                    self.go(route, w, cx);
                } else if leaves {
                    self.go_back(w, cx);
                }
            }
            Act::Install { .. } | Act::Update(_) | Act::Remove { .. } | Act::AddWebsite { .. } => self.begins = None,
        }
        cx.notify();
    }

    fn ask_the_agent(&mut self, name: String, w: &Window, cx: &mut Context<Self>) {
        let asked = self.opened.asked.entry(name.clone()).or_default();
        if std::mem::replace(&mut asked.is_asking, true) {
            return;
        }
        let of_it = name.clone();
        let ask = move |machine: &dyn Machine| machine.ask_agent(&of_it);
        self.ask_of_the_machine(w, cx, ask, move |this, answer| {
            let is_shown = this.route == Route::Search && this.opened.query.trim() == name;
            let went = match answer {
                Ok(None) => Went::Sent,
                Ok(Some(why)) => Went::Waits(why),
                Err(why) => Went::Refused(why),
            };
            let unseen = match &went {
                Went::Refused(why) if !is_shown => Some(Notice::Problem(why.clone())),
                _ => None,
            };
            let asked = Asked {
                is_asking: false,
                went: Some(went),
            };
            this.opened.asked.insert(name, asked);
            unseen
        });
    }

    fn ask_of_the_machine<T: Send + 'static>(
        &mut self,
        w: &Window,
        cx: &mut Context<Self>,
        ask: impl FnOnce(&dyn Machine) -> Said<T> + Send + 'static,
        then: impl FnOnce(&mut Self, Said<T>) -> Option<Notice> + 'static,
    ) {
        self.notice = None;
        let machine = self.machine.clone();
        cx.spawn_in(w, async move |this, cx| {
            let answer = cx.background_executor().spawn(async move { ask(&*machine) }).await;
            let _ = this.update_in(cx, |this, w, cx| {
                match then(this, answer) {
                    Some(notice) => this.say(notice, cx),
                    None => this.notice = None,
                }
                for part in [Part::Job, Part::Catalog] {
                    this.read(part, w, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn say(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        self.said_of = None;
        cx.notify();
        if self.are_strips_in_the_page {
            self.scroll_shown(cx).set_offset(Point::default());
        }
    }

    fn scroll_shown(&self, cx: &App) -> ScrollHandle {
        if self.route == Route::Updates {
            self.updates.read(cx).scroll_handle()
        } else {
            self.scroll.clone()
        }
    }

    fn presses(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = (self.turn, self.updates.read(cx).turn());
        if event.click_count <= 1 {
            self.pressed = now;
        } else if self.pressed != now {
            cx.stop_propagation();
        }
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
            held: &self.held,
        }
    }

    fn page(&self, view: &View<'_>, w: &mut Window, cx: &mut Context<Self>) -> Div {
        match &self.route {
            Route::Discover(tab) => discover::body(view, *tab, w, cx),
            Route::Website => self.site.update(cx, |site, cx| match self.adding() {
                Some(job) => site.adding(view, job, w, cx),
                None => site.page(view, w, cx),
            }),
            Route::Search => results::body(view, w, cx),
            Route::Installed => installed::body(view, w, cx),
            Route::System(listed) => system::body(view, *listed, w, cx),
            Route::Updates => div(),
            Route::Item(id) | Route::Remove(id) => match self.shelf.item(id) {
                Some(item) if matches!(self.route, Route::Item(_)) => item_page::body(view, &item, w, cx),
                Some(item) => remove::body(view, &item, w, cx),
                None if self.shelf.is_gone(id) => item_page::absent(view, id.name(), w, cx),
                None => item_page::unread(view, w, cx),
            },
        }
    }

    fn title(&self, cx: &App) -> String {
        match &self.route {
            Route::Updates => self.updates.read(cx).title().into(),
            Route::Item(id) | Route::Remove(id) => self
                .shelf
                .item(id)
                .map_or_else(|| id.name().to_owned(), |item| item.name),
            Route::Search => "Search".into(),
            Route::Website => ADD_A_WEBSITE.into(),
            route => frame::PAGES[frame::page_of(route)].0.into(),
        }
    }

    fn scroll_with(&self, event: &KeyDownEvent, w: &mut Window, cx: &mut App) {
        let scroll = self.scroll_shown(cx);
        let is_reading = self.root.is_focused(w) || self.pen.focus(TITLE, cx).is_focused(w);
        let has_moved = if is_reading {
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
        self.layout = layout;
        let tabs_fit = Some((layout, w.viewport_size().width, p.interface.px(crowbar_ui::TEXT_BODY)));
        if self.tabs_fit != tabs_fit {
            self.tabs_fit = tabs_fit;
            self.show_the_open_tab();
        }
        if layout == Layout::Sidebar {
            self.opened.are_pages_open = false;
        }
        let is_over = |said_of: &mut HowFar| said_of.is_over(&self.opened, &self.shelf);
        if self.said_of.take_if(is_over).is_some() {
            self.notice = None;
        }
        let is_revealing = parts::reveals(&mut self.seen, w, cx);
        let back = self.back_words();
        let shown = self.page_shown();
        let is_compact = layout == Layout::Compact;
        self.are_strips_in_the_page = Layout::is_short(p, w);
        let view = self.view(layout, &back);
        let strips = frame::strips(&view, &self.route, self.notice.as_ref(), w, cx);
        let (above, fixed) = if self.are_strips_in_the_page {
            (strips, Vec::new())
        } else {
            (Vec::new(), strips)
        };
        let page = if self.route == Route::Updates {
            self.updates
                .update(cx, |updates, cx| updates.page(above, &self.shelf, w, cx))
        } else {
            let content = self.page(&view, w, cx);
            parts::scrolled("page", &self.scroll, above, content, is_revealing, layout, p)
        };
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
            .children(fixed)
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
                .child(frame::bar(&view, &self.route, shown, w, cx))
                .child(frame::pages(&view, shown, w, cx).flex_1().min_h_0()),
            Layout::Compact => div()
                .flex()
                .flex_col()
                .child(frame::bar(&view, &self.route, shown, w, cx))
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
            .capture_any_mouse_down(cx.listener(Self::presses))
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
