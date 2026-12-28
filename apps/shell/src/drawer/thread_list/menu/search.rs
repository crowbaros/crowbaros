use super::*;
pub(super) use crate::agent::types::next_history_request as next_request;
use crate::agent::types::{AgentCommand, HistoryDelivery, ThreadSummary};
use crate::drawer::focus::{DecisionButton, ListedWork, StopTarget};
use crowbar_protocol::lever::{
    HistoryCursor, HistoryLink, HistoryPage, HistoryPassage, HistoryPosition, HistoryQuery, ProjectSummary,
};
use crowbar_ui::{TextInput, TextInputEvent};
use std::sync::Arc;

mod panel;

const NAMES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Command(MenuEntry),
    Project(String),
    Work(HistoryLink),
    Names(usize),
    Messages(Option<HistoryCursor>),
}

impl Target {
    fn enabled(&self) -> bool {
        !matches!(self, Self::Command(entry) if !entry.enabled)
    }

    fn is_passage(&self) -> bool {
        matches!(self, Self::Work(HistoryLink { point: Some(_), .. }))
    }
}

pub(in crate::drawer) struct SearchHit {
    pub(in crate::drawer) point: ForkPoint,
    pub(in crate::drawer) position: HistoryPosition,
    excerpt: String,
    excerpt_at: usize,
}

impl SearchHit {
    fn new(link: &HistoryLink, passage: Option<HistoryPassage>) -> Option<Self> {
        let position = link.position.as_ref()?;
        let passage = passage?;
        let mut at = usize::try_from(position.offset.checked_sub(passage.offset)?).ok()?;
        if position.text.is_empty() || !passage.text.get(at..)?.starts_with(&position.text) {
            return None;
        }
        let mut excerpt = passage.text;
        if passage.bytes.saturating_sub(passage.offset) > excerpt.len() as u64 {
            excerpt.push('…');
        }
        if passage.offset > 0 {
            excerpt.insert(0, '…');
            at += '…'.len_utf8();
        }
        Some(Self {
            point: link.point?,
            position: position.clone(),
            excerpt,
            excerpt_at: at,
        })
    }

    pub(in crate::drawer) fn excerpt(&self) -> &str {
        &self.excerpt
    }

    pub(in crate::drawer) fn excerpt_before_match(&self) -> &str {
        &self.excerpt[..self.excerpt_at]
    }
}

struct Visit {
    active: bool,
    menu: ThreadMenu,
    link: HistoryLink,
    draft: String,
    selection: (usize, usize),
    hit: Option<SearchHit>,
}

impl Visit {
    fn is_current(&self, state: &agent::AgentState) -> bool {
        self.active
            && match state.thread() {
                Some(thread) => thread == self.link.thread,
                None => state.list_view(),
            }
    }
}

pub(in crate::drawer::thread_list) struct ReturnFocus {
    thread: Option<String>,
    previous: SearchFocus,
    retried_details: bool,
}

#[derive(Clone)]
enum SearchFocus {
    Control(FocusHandle),
    ListStop(Option<String>, ListedWork),
    Stop(StopTarget),
    Answer(Arc<agent::PendingAskSnapshot>),
    Heading(Arc<agent::PendingAskSnapshot>),
    Review(Arc<agent::PendingAskSnapshot>),
    Details(Arc<agent::PendingAskSnapshot>),
    Private(Arc<agent::PendingAskSnapshot>, usize),
    Button(Arc<agent::PendingAskSnapshot>, DecisionButton),
}

impl SearchFocus {
    fn capture(view: &AgentSurface, row: Option<&str>, w: &Window, cx: &App) -> Self {
        let owner = row.and_then(|id| id.strip_prefix("stop-thread:"));
        if owner.is_some()
            || view
                .navigation()
                .stop_all_focus
                .as_ref()
                .is_some_and(|h| h.is_focused(w))
        {
            let work = ListedWork::current(view.model.read(cx).agent.state().threads(), owner);
            return Self::ListStop(owner.map(str::to_owned), work);
        }
        if let Some(target) = view.stop_focus().focused(w) {
            return Self::Stop(target);
        }
        if let Some(focus) = view.decision_focus() {
            if matches!(focus.shown.kind, agent::PendingAskKind::Question(_)) && view.composer_focus(cx).is_focused(w) {
                return Self::Answer(focus.shown.clone());
            }
            if focus.heading.is_focused(w) {
                return Self::Heading(focus.shown.clone());
            }
            if focus.review.is_focused(w) {
                return Self::Review(focus.shown.clone());
            }
            if focus.details.is_focused(w) {
                return Self::Details(focus.shown.clone());
            }
            if let Some(key) = focus.focused_button(w) {
                return Self::Button(focus.shown.clone(), key);
            }
            if let Some(index) = focus.secret.as_ref().and_then(|form| form.focused(w, cx)) {
                return Self::Private(focus.shown.clone(), index);
            }
        }
        Self::Control(w.focused(cx).unwrap_or_else(|| view.focus.clone()))
    }

    fn resolve(&self, view: &AgentSurface, w: &Window, cx: &App) -> Option<FocusHandle> {
        let state = view.model.read(cx).agent.state();
        let waiting = view
            .decision_focus()
            .filter(|focus| state.configured() && state.connected() && state.request_waits(&focus.shown.link));
        let current = |saved: &agent::PendingAskSnapshot| waiting.filter(|focus| focus.shown.same_request(saved));
        let (ask, target) = match self {
            Self::Control(handle) => return Some(handle.clone()),
            Self::ListStop(owner, work) => {
                if !state.connected() || ListedWork::current(state.threads(), owner.as_deref()) != *work {
                    return None;
                }
                let nav = view.navigation();
                return match owner {
                    Some(id) => nav
                        .rows
                        .iter()
                        .find(|row| row.id.strip_prefix("stop-thread:") == Some(id))
                        .map(|row| row.focus.clone()),
                    None => nav.stop_all_focus.clone(),
                };
            }
            Self::Stop(target) => return view.stop_focus().resolve(target),
            Self::Answer(ask) => {
                return waiting
                    .filter(|focus| focus.same_panel(ask))
                    .map(|_| view.composer_focus(cx));
            }
            Self::Private(ask, index) => {
                return Some(current(ask)?.secret.as_ref()?.inputs.get(*index)?.focus_handle(cx));
            }
            Self::Heading(ask) => (ask, current(ask).map(|focus| focus.heading.clone())),
            Self::Review(ask) => (ask, current(ask).map(|focus| focus.review.clone())),
            Self::Details(ask) => (ask, current(ask).map(|focus| focus.details.clone())),
            Self::Button(ask, key) => (ask, current(ask).map(|focus| focus.button(*key, cx))),
        };
        target.filter(|handle| handle.is_rendered(w)).or_else(|| {
            waiting
                .filter(|focus| focus.shown.link.thread == ask.link.thread)
                .filter(|focus| !matches!(focus.shown.kind, agent::PendingAskKind::QuestionPrompt { .. }))
                .map(|focus| focus.heading.clone())
        })
    }
}

pub(in crate::drawer::thread_list) struct Search {
    field: Entity<TextInput>,
    _changes: Subscription,
    previous: SearchFocus,
    row: Option<String>,
    from_list: bool,
    project: Option<String>,
    scoped: bool,
    names: usize,
    page: HistoryPage,
    cursors: Vec<Option<HistoryCursor>>,
    pub(super) pending: Option<u64>,
    opening: Option<(u64, HistoryLink)>,
    selected: Option<Target>,
    unavailable: bool,
    needs_scan: bool,
    busy: bool,
    stale: bool,
    scroll: ScrollHandle,
    visit: Option<Visit>,
    pub(super) suspended: Option<Box<Search>>,
}

fn project_folder<'a>(project: &'a ProjectSummary, text: &str) -> Option<&'a str> {
    std::iter::once(&project.primary)
        .chain(&project.folders)
        .find(|path| style::thread_matches(&project.name, path, text))
        .map(String::as_str)
}

impl Search {
    fn disconnect(&mut self) {
        self.needs_scan = true;
        self.pending = None;
        self.opening = None;
        self.page = HistoryPage::default();
        if let Some(search) = &mut self.suspended {
            search.disconnect();
        }
    }

    fn open_source(&mut self, link: HistoryLink) -> AgentCommand {
        let request = next_request();
        self.opening = Some((request, link.clone()));
        AgentCommand::OpenHistory { request, link }
    }

    fn scope(&self) -> Option<&str> {
        self.project.as_deref().filter(|_| self.scoped)
    }

    fn missing_project(&self) -> bool {
        self.scoped && self.project.is_none()
    }

    fn retry_on_enter(&self) -> bool {
        self.unavailable && !self.missing_project() && self.selected.as_ref().is_none_or(Target::is_passage)
    }

    fn accepts(&self, link: &HistoryLink, state: &agent::AgentState) -> bool {
        state.connected()
            && !self.missing_project()
            && self.scope().is_none_or(|id| link.project.as_deref() == Some(id))
            && state.threads().iter().any(|row| link.matches(row))
    }

    fn next_scan(&self, state: &agent::AgentState) -> Option<HistoryCursor> {
        let next = self.page.next?;
        if let Some(Some(current)) = self.cursors.last()
            && (current.record < next.record || (current.record == next.record && current.part >= next.part))
        {
            return None;
        }
        if self.page.matches.is_empty() {
            return Some(next);
        }
        let Target::Work(link) = self.selected.as_ref()? else {
            return None;
        };
        (link.point.is_some() && self.accepts(link, state) && !self.page.matches.iter().any(|hit| hit.link == *link))
            .then_some(next)
    }

    fn names<'a>(&'a self, agent: &'a agent::AgentController, query: &'a str) -> impl Iterator<Item = Target> + 'a {
        let scope = self.scope();
        let projects = agent
            .project()
            .saved
            .iter()
            .filter(move |p| scope.is_none_or(|id| p.id == id) && project_folder(p, query).is_some())
            .map(|p| Target::Project(p.id.clone()));
        let threads = agent
            .state()
            .threads()
            .iter()
            .filter(move |row| {
                !row.archived
                    && scope.is_none_or(|id| row.project.as_deref() == Some(id))
                    && style::thread_matches(&row.title, &row.cwd, query)
            })
            .map(|row| {
                Target::Work(HistoryLink {
                    thread: row.thread.clone(),
                    project: row.project.clone(),
                    position: None,
                    point: None,
                })
            });
        projects.chain(threads)
    }

    fn scan(&mut self, text: String) -> AgentCommand {
        let request = next_request();
        self.pending = Some(request);
        self.unavailable = false;
        self.needs_scan = false;
        self.page = HistoryPage::default();
        AgentCommand::SearchHistory(HistoryQuery {
            request,
            text,
            project: self.scope().map(str::to_owned),
            cursor: self.cursors.last().copied().flatten(),
        })
    }

    fn targets(&self, menu: &ThreadMenu, agent: &agent::AgentController) -> Vec<Target> {
        if self.missing_project() {
            return Vec::new();
        }
        let state = agent.state();
        let query = menu.query.as_deref().unwrap_or_default().trim();
        let mut targets = if let Some(row) = state.threads().iter().find(|row| row.thread == menu.id) {
            menu.groups(row, agent, state.connected() && !agent.forking())
                .into_iter()
                .flatten()
                .map(Target::Command)
                .collect()
        } else if "new thread".contains(&query.to_lowercase()) {
            vec![Target::Command(MenuEntry {
                item: MenuItem::New,
                label: "New thread",
                enabled: state.connected(),
                danger: false,
            })]
        } else {
            Vec::new()
        };
        if query.is_empty() {
            return targets;
        }
        if self.names > 0 {
            targets.push(Target::Names(self.names - 1));
        }
        let mut names = self.names(agent, query).skip(self.names * NAMES);
        targets.extend(names.by_ref().take(NAMES));
        if names.next().is_some() {
            targets.push(Target::Names(self.names + 1));
        }
        if self.cursors.len() > 1 {
            targets.push(Target::Messages(self.cursors[self.cursors.len() - 2]));
        }
        targets.extend(self.page.matches.iter().map(|hit| Target::Work(hit.link.clone())));
        if let Some(next) = self.page.next.filter(|_| !self.page.matches.is_empty()) {
            targets.push(Target::Messages(Some(next)));
        }
        targets
    }

    fn reset(&mut self) {
        self.names = 0;
        self.cursors.clear();
        self.cursors.push(None);
        self.scroll.set_offset(Point::default());
        self.stale = false;
        self.busy = false;
        self.unavailable = false;
        self.selected = None;
        self.opening = None;
    }

    fn select(&mut self, targets: &[Target], index: Option<usize>) {
        self.selected = index.and_then(|i| targets.get(i).cloned());
        if let Some(i) = index {
            self.scroll.scroll_to_item(i);
        }
    }
}

impl AgentSurface {
    pub(in crate::drawer) fn open_commands(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let agent = &self.model.read(cx).agent;
        let state = agent.state();
        if agent.project_form_open()
            || !state.may_leave()
            || agent.folder_picker_open()
            || agent.confirm_delete()
            || agent.confirm_promotion()
            || self.has_quote_popover()
        {
            return;
        }
        let nav = self.navigation();
        let focused = nav.focused(w).map(|i| &nav.rows[i]);
        let row = focused.map(|r| r.id.clone());
        let thread = row.as_deref().and_then(|id| id.strip_prefix("thread:"));
        let from_row = thread.is_some();
        let thread = thread
            .or_else(|| state.thread().filter(|_| !state.list_view()))
            .unwrap_or_default()
            .to_owned();
        let scoped = agent.focused_project().is_some();
        let project = agent
            .focused_project()
            .or_else(|| focused.and_then(|r| r.project.as_deref()))
            .or_else(|| agent.selected_project())
            .filter(|id| agent.project().get(id).is_some())
            .map(str::to_owned);
        let previous = SearchFocus::capture(self, row.as_deref(), w, cx);
        let from_list = state.list_view();
        if from_list {
            self.remember_list(Some(w), cx);
        } else {
            self.remember_place(Some(w), cx);
        }
        let palette = self.palette(cx).to_ui_palette();
        let field = cx.new(|cx| {
            let input =
                TextInput::new("Find work or a command", HistoryQuery::MAX_BYTES, cx).with_submit_cancel_keys(false);
            crate::drawer::SEARCH_FIELD.fit(input, palette)
        });
        let changes = cx.subscribe(&field, |this, field, event, cx| {
            if *event == TextInputEvent::Changed && this.navigation().search_open() {
                let text = field.read(cx).text().to_owned();
                if let Some(menu) = &mut this.navigation_mut().thread_menu {
                    menu.query = Some(text);
                }
                this.start_search(true, cx);
            }
        });
        self.open_thread_menu(thread, Point::default(), w, cx);
        if let Some(menu) = &mut self.navigation_mut().thread_menu {
            menu.query = Some(String::new());
            menu.from_row = from_row;
        }
        w.focus(&field.focus_handle(cx), cx);
        let suspended = self
            .navigation_mut()
            .search
            .take()
            .filter(|s| s.visit.is_some())
            .map(|mut search| {
                search.opening = None;
                search.needs_scan |= search.pending.take().is_some();
                Box::new(search)
            });
        self.navigation_mut().search = Some(Search {
            field,
            _changes: changes,
            previous,
            row,
            from_list,
            project,
            scoped,
            names: 0,
            page: HistoryPage::default(),
            cursors: vec![None],
            pending: None,
            opening: None,
            selected: None,
            stale: false,
            unavailable: false,
            needs_scan: false,
            busy: false,
            suspended,
            scroll: ScrollHandle::new(),
            visit: None,
        });
        let agent = &self.model.read(cx).agent;
        self.navigation_mut().select_first(agent);
    }

    pub(in crate::drawer) fn dismiss_search(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(search) = &self.navigation().search {
            if let Some(row) = &search.row
                && !matches!(search.previous, SearchFocus::ListStop(..))
            {
                self.restore_row(row, w, cx);
            } else if !search.from_list && self.model.read(cx).agent.state().list_view() {
                self.navigation_mut().focus_first = true;
            } else if let SearchFocus::Control(handle) = &search.previous
                && handle.is_rendered(w)
            {
                w.focus(handle, cx);
            } else {
                let thread = self.model.read(cx).agent.state().thread().map(str::to_owned);
                self.navigation_mut().return_focus = Some(ReturnFocus {
                    thread,
                    previous: search.previous.clone(),
                    retried_details: false,
                });
                self.focus_after_interruption(w, cx);
            }
        }
        self.close_thread_menu(cx);
    }

    pub(in crate::drawer) fn restore_search_focus_after_draw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut restore) = self.navigation_mut().return_focus.take() else {
            return;
        };
        cx.defer_in(window, move |view, w, cx| {
            let agent = &view.model.read(cx).agent;
            if !view.focus.is_focused(w)
                || view.thread_menu_open()
                || !agent.drawer_up()
                || agent.state().thread() != restore.thread.as_deref()
            {
                return;
            }
            if !restore.retried_details
                && let SearchFocus::Details(ask) = &restore.previous
                && view
                    .decision_focus()
                    .is_some_and(|focus| focus.shown.same_request(ask) && !focus.details.is_rendered(w))
            {
                restore.retried_details = true;
                view.navigation_mut().return_focus = Some(restore);
                cx.notify();
                return;
            }
            if let Some(handle) = restore.previous.resolve(view, w, cx).filter(|h| h.is_rendered(w)) {
                w.focus(&handle, cx);
            }
        });
    }

    fn start_search(&mut self, reset: bool, cx: &mut Context<Self>) {
        let connected = self.model.read(cx).agent.state().connected();
        let Some(search) = &mut self.navigation_mut().search else {
            return;
        };
        if reset {
            search.reset();
        }
        let text = search.field.read(cx).text().trim().to_owned();
        let scan = !text.is_empty() && connected && !search.missing_project();
        search.page = HistoryPage::default();
        search.needs_scan = !connected;
        let cancel = search.pending.take().is_some();
        if scan {
            let command = search.scan(text);
            self.send_search(command, cx);
        } else if cancel {
            self.cancel_scan(cx);
        }
        if reset {
            let agent = &self.model.read(cx).agent;
            self.navigation_mut().select_first(agent);
        }
        cx.notify();
    }

    pub(in crate::drawer) fn switch_search_scope(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = &mut self.navigation_mut().search else {
            return;
        };
        if search.project.is_some() || search.scoped {
            search.scoped = !search.scoped;
            w.focus(&search.field.focus_handle(cx), cx);
            self.start_search(true, cx);
        }
    }

    pub(in crate::drawer::thread_list) fn search_key(
        &mut self,
        key: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(search) = &self.navigation().search else {
            return false;
        };
        if search.field.read(cx).is_composing() {
            return false;
        }
        match key {
            "escape" => self.dismiss_search(w, cx),
            "enter" if search.retry_on_enter() && self.model.read(cx).agent.state().connected() => {
                self.start_search(false, cx);
            }
            "enter" => {
                if let Some(target) = search.selected.clone() {
                    self.take_search_target(target, w, cx);
                }
            }
            "up" | "down" => {
                let targets = self.navigation().search_targets(&self.model.read(cx).agent);
                let current = search
                    .selected
                    .as_ref()
                    .and_then(|key| targets.iter().position(|t| t == key));
                let next = if key == "up" {
                    (0..current.unwrap_or(targets.len()))
                        .rev()
                        .find(|&i| targets[i].enabled())
                } else {
                    (current.map_or(0, |i| i + 1)..targets.len()).find(|&i| targets[i].enabled())
                };
                if let Some(i) = next {
                    self.navigation_mut().select_index(&targets, Some(i));
                    if let Some(search) = &mut self.navigation_mut().search {
                        search.opening = None;
                        search.stale = false;
                        search.busy = false;
                    }
                    cx.notify();
                }
            }
            _ => return false,
        }
        true
    }

    fn take_search_target(&mut self, target: Target, w: &mut Window, cx: &mut Context<Self>) {
        let targets = self.navigation().search_targets(&self.model.read(cx).agent);
        let Some(index) = targets.iter().position(|t| t == &target && t.enabled()) else {
            return;
        };
        self.navigation_mut().select_index(&targets, Some(index));
        let agent = &self.model.read(cx).agent;
        let Some(search) = &mut self.navigation_mut().search else {
            return;
        };
        search.stale = false;
        search.opening = None;
        match target {
            Target::Command(entry) => self.take_menu_item(entry.item, w, cx),
            Target::Project(id) => {
                self.dismiss_search(w, cx);
                self.action(ThreadAction::FocusProject(Some(id)), w, cx);
            }
            Target::Work(link) => {
                if !search.accepts(&link, agent.state()) {
                    search.stale = true;
                    cx.notify();
                    return;
                }
                if !agent.can_open_from_launcher() {
                    search.busy = true;
                    cx.notify();
                    return;
                }
                let command = search.open_source(link);
                self.send_search(command, cx);
                cx.notify();
            }
            Target::Names(page) => {
                search.names = page;
                let targets = self.navigation().search_targets(&self.model.read(cx).agent);
                self.navigation_mut().select_index(
                    &targets,
                    targets
                        .iter()
                        .position(|t| matches!(t, Target::Project(_) | Target::Work(_))),
                );
                cx.notify();
            }
            Target::Messages(cursor) => {
                if cursor.is_some() && cursor == search.page.next {
                    search.cursors.push(cursor);
                } else {
                    search.cursors.pop();
                }
                self.navigation_mut().select_index(&[], None);
                self.start_search(false, cx);
            }
        }
    }
}

impl Navigation {
    pub(in crate::drawer) fn search_open(&self) -> bool {
        self.thread_menu.as_ref().is_some_and(|menu| menu.query.is_some())
    }

    pub(super) fn command_available(&self, item: MenuItem, agent: &agent::AgentController) -> bool {
        self.search_targets(agent)
            .iter()
            .any(|target| matches!(target, Target::Command(entry) if entry.item == item && entry.enabled))
    }

    pub(in crate::drawer) fn set_search_palette(&self, palette: crowbar_ui::UiPalette, cx: &mut App) {
        if let Some(search) = &self.search {
            search.field.update(cx, |field, _| field.set_palette(palette));
        }
    }

    fn search_targets(&self, agent: &agent::AgentController) -> Vec<Target> {
        match (&self.search, &self.thread_menu) {
            (Some(search), Some(menu)) => search.targets(menu, agent),
            _ => Vec::new(),
        }
    }

    fn select_index(&mut self, targets: &[Target], index: Option<usize>) {
        if let Some(menu) = &mut self.thread_menu {
            menu.row = index;
        }
        if let Some(search) = &mut self.search {
            search.select(targets, index);
        }
    }

    fn select_first(&mut self, agent: &agent::AgentController) {
        let targets = self.search_targets(agent);
        self.select_index(&targets, targets.iter().position(Target::enabled));
    }

    pub(in crate::drawer) fn check_search(&mut self, agent: &agent::AgentController) {
        let state = agent.state();
        let open = self.search_open();
        let Some(search) = &mut self.search else { return };
        if !open {
            let active = agent.visiting_history();
            if search.visit.is_none() || (!active && !agent.history_behind_goals()) {
                self.search = None;
                return;
            }
            if let Some(visit) = &mut search.visit {
                visit.active = active;
            }
        }
        if search
            .project
            .as_deref()
            .is_some_and(|id| agent.project().get(id).is_none())
        {
            search.project = None;
            if search.scoped {
                search.page = HistoryPage::default();
                search.pending = None;
                if open {
                    search.opening = None;
                }
                search.stale = true;
            }
        }
        if agent.can_open_from_launcher() {
            search.busy = false;
        }
        if !state.connected() {
            search.disconnect();
        } else {
            search
                .page
                .matches
                .retain(|hit| state.threads().iter().any(|row| hit.link.matches(row)));
        }
        if !open {
            return;
        }
        let Some(menu) = &mut self.thread_menu else { return };
        let Some(key) = &search.selected else { return };
        let mut index = search.targets(menu, agent).iter().position(|t| t == key);
        if index.is_none()
            && !search.missing_project()
            && matches!(key, Target::Project(_) | Target::Work(HistoryLink { point: None, .. }))
        {
            let query = menu.query.as_deref().unwrap_or_default().trim();
            let position = search.names(agent, query).position(|name| name == *key);
            if let Some(position) = position {
                search.names = position / NAMES;
                index = search.targets(menu, agent).iter().position(|t| t == key);
            }
        }
        let waiting = key.is_passage()
            && (search.unavailable
                || search.needs_scan
                || search.pending.is_some()
                || search.next_scan(state).is_some());
        if index.is_none() && !waiting {
            search.selected = None;
            search.stale = true;
            search.opening = None;
        }
        if menu.row != index
            && let Some(i) = index
        {
            search.scroll.scroll_to_item(i);
        }
        menu.row = index;
    }

    pub(in crate::drawer) fn continue_search(&mut self, agent: &agent::AgentController) -> Option<AgentEffect> {
        let text = self.thread_menu.as_ref()?.query.as_deref()?.trim();
        let search = self.search.as_mut()?;
        if !agent.state().connected() || search.pending.is_some() || search.missing_project() {
            return None;
        }
        if search.needs_scan {
            search.needs_scan = false;
            if text.is_empty() {
                return None;
            }
        } else {
            let next = search.next_scan(agent.state())?;
            if search.page.matches.is_empty() {
                *search.cursors.last_mut()? = Some(next);
            } else {
                search.cursors.push(Some(next));
            }
        }
        Some(AgentEffect::SendLeverCommand(search.scan(text.to_owned())))
    }

    pub(in crate::drawer) fn receive_history(
        &mut self,
        delivery: HistoryDelivery,
        agent: &agent::AgentController,
        input: &crate::composer::Composer,
    ) -> Option<AgentIntent> {
        if matches!(delivery, HistoryDelivery::Disconnected) {
            self.search.as_mut()?.disconnect();
            return None;
        }
        self.check_search(agent);
        let open = self.search_open();
        let state = agent.state();
        let search = self.search.as_mut()?;
        match delivery {
            HistoryDelivery::Results { request, page } if search.pending == Some(request) => {
                search.pending = None;
                search.unavailable = page.is_none() || !state.connected();
                let mut page = page.unwrap_or_default();
                page.matches
                    .retain(|hit| search.accepts(&hit.link, state) && hit.link.point.is_some());
                search.page = page;
                if open
                    && !search.unavailable
                    && search.selected.is_none()
                    && !search.stale
                    && (!search.page.matches.is_empty() || search.page.next.is_none())
                {
                    let later = search.cursors.len() > 1;
                    let targets = self.search_targets(agent);
                    let first = later
                        .then(|| {
                            targets
                                .iter()
                                .position(|t| matches!(t, Target::Work(link) if link.point.is_some()))
                        })
                        .flatten();
                    self.select_index(&targets, first.or_else(|| targets.iter().position(Target::enabled)));
                }
            }
            HistoryDelivery::Source {
                request,
                source,
                passage,
            } if search.opening.as_ref().is_some_and(|(id, _)| *id == request) => {
                let (_, link) = search.opening.take()?;
                if !open {
                    let visit = search.visit.as_ref()?;
                    if !visit.is_current(state)
                        || !agent.visiting_history()
                        || !agent.drawer_up()
                        || !agent.can_open_from_launcher()
                    {
                        return None;
                    }
                    let Some(current) = agent.history_return().filter(|target| target.thread == link.thread) else {
                        return Some(AgentIntent::ReturnHistory(None));
                    };
                    if current != link {
                        return Some(AgentIntent::Action(ThreadAction::BackFromVisit));
                    }
                    return Some(AgentIntent::ReturnHistory(
                        source.filter(|source| source.thread == link.thread),
                    ));
                }
                let hit = SearchHit::new(&link, passage);
                let Some(source) = source.filter(|source| {
                    source.thread == link.thread
                        && search.accepts(&link, state)
                        && agent.drawer_up()
                        && (link.position.is_none() || hit.is_some())
                }) else {
                    search.page.matches.retain(|hit| hit.link != link);
                    search.selected = None;
                    search.stale = true;
                    return None;
                };
                if !agent.can_open_from_launcher() {
                    search.busy = true;
                    return None;
                }
                let menu = self.thread_menu.take()?;
                if !agent.visiting_goal() {
                    search.suspended = None;
                }
                search.visit = Some(Visit {
                    active: true,
                    hit,
                    menu,
                    link: link.clone(),
                    draft: input.text(),
                    selection: input.selection(),
                });
                return Some(AgentIntent::VisitHistory { link, source });
            }
            _ => {}
        }
        None
    }

    pub(in crate::drawer) fn search_hit(&self, state: &agent::AgentState) -> Option<&SearchHit> {
        let search = self.search.as_ref()?;
        let visit = search
            .visit
            .as_ref()
            .or_else(|| search.suspended.as_ref()?.visit.as_ref())?;
        visit
            .hit
            .as_ref()
            .filter(|_| visit.active && state.thread() == Some(&visit.link.thread))
    }

    pub(in crate::drawer) fn history_to_load(&self, state: &agent::AgentState) -> Option<&HistoryLink> {
        let visit = self.search.as_ref()?.visit.as_ref()?;
        (visit.active && state.needs_history(&visit.link)).then_some(&visit.link)
    }

    pub(in crate::drawer) fn visiting_search(&self, state: &agent::AgentState) -> bool {
        self.search
            .as_ref()
            .and_then(|s| s.visit.as_ref())
            .is_some_and(|visit| visit.is_current(state))
    }

    pub(in crate::drawer) fn request_return(&mut self, link: HistoryLink) -> Option<AgentEffect> {
        Some(AgentEffect::SendLeverCommand(self.search.as_mut()?.open_source(link)))
    }

    pub(in crate::drawer) fn cancel_return(&mut self) {
        if let Some(search) = &mut self.search {
            search.opening = None;
        }
    }

    pub(in crate::drawer) fn return_to_search(
        &mut self,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<(String, (usize, usize))> {
        let search = self.search.as_mut()?;
        let visit = search.visit.take()?;
        if matches!(search.previous, SearchFocus::ListStop(..)) {
            self.restore_focus = None;
        }
        search.opening = None;
        w.focus(&search.field.focus_handle(cx), cx);
        self.thread_menu = Some(visit.menu);
        Some((visit.draft, visit.selection))
    }
}
