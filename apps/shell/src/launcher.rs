// SPDX-License-Identifier: MIT

mod actions;
mod handoff;
mod home;
mod items;
mod scripts;
mod search;
mod settings;
mod themes;
pub(crate) use scripts::refresh_scripts;
mod view;

use crate::appearance::{
    browse::{Browser, Choice as ThemeChoice},
    preview::{Operation, Start, ThemeView},
};
use crate::launcher_client::SearchLaunch;
use crate::launcher_client::usage::{self, Choice, History};
use crate::{agent::ThreadAction, drawer};
use actions::Sheet;
use crowbar_actions::{power::PowerAct, software::links::SoftwareLink};
use items::{Command, ItemKind, LauncherItem, entries};
use search::{Hit, Query};
use themes::{Command as ThemeCommand, Primary as ThemePrimary};

use crowbar_theme::typography::TextSize;
use crowbar_ui::{TextInput, TextInputStyle};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::{
    catalog::{self, AppEntry},
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    theme::Palette,
    ui::{LAUNCHER_LAYER, layer},
};

const PAGE_SIZE: usize = 8;
const ROW_HEIGHT: f32 = 44.;
const ROW_GAP: f32 = 2.;
const CHECKING_DEVICES: &str = "Checking devices. Try again in a moment.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Search,
    Applications,
}

impl Mode {
    fn log_name(self) -> &'static str {
        match self {
            Self::Search => "launcher",
            Self::Applications => "applications",
        }
    }

    fn field_label(self) -> &'static str {
        match self {
            Self::Search => "Search apps, commands and projects",
            Self::Applications => "Search applications",
        }
    }
}

#[derive(Eq, PartialEq)]
enum SelectionChange {
    ThreadUpdated(usize),
    Lost { id: String, reason: &'static str },
}

pub(crate) struct Launcher {
    model: Entity<Model>,
    input: Entity<TextInput>,
    mode: Mode,
    themes: themes::Themes,
    items: Vec<LauncherItem>,
    matches: Vec<Hit>,
    selection_change: Option<SelectionChange>,
    ask_sends: bool,
    layout: view::Layout,
    query: String,
    selected: usize,
    navigated: bool,
    scroll_rows: f32,
    results_revision: u64,
    pub(crate) error: Option<String>,
    pub(crate) busy: bool,
    menu: Option<Sheet>,
    confirming: Option<PowerAct>,
    session: u64,
    handoff: Option<handoff::Handoff>,
    devices_failed: bool,
    device_read: Option<Task<()>>,
    _activation: Subscription,
    menu_focus: FocusHandle,
    _subscription: Subscription,
}

impl Popover for Launcher {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_session(cx);
        window.set_layer_mapped(false);
    }
}

impl Launcher {
    fn end_session(&mut self, cx: &mut Context<Self>) {
        self.handoff = None;
        self.themes.cancel(cx);
        self.themes.browser.end_session();
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.menu = None;
        self.device_read = None;
        self.confirming = None;
        self.session += 1;
        self.busy = false;
        self.error = None;
    }

    fn close_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.take().is_none() {
            return false;
        }
        self.results_revision += 1;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
        true
    }

    fn selected_theme(&self) -> Option<usize> {
        self.themes.index(self.selected_item()?)
    }

    fn enter_themes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.themes.parent = Some(std::mem::take(&mut self.query));
        self.show_list("Filter themes…", w, cx);
    }

    fn enter_applications(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        log::info!("SHELL applications open=true");
        self.query.clear();
        self.set_mode(Mode::Applications, w, cx);
        self.show_list(self.layout.placeholder(), w, cx);
    }

    fn set_mode(&mut self, mode: Mode, w: &Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.layout = view::Layout::fit(w.viewport_size(), 0, self.palette(w, cx), mode);
        self.input
            .update(cx, |input, _| input.set_aria_label(mode.field_label()));
    }

    fn palette(&self, w: &Window, cx: &App) -> Palette {
        let mut p = self.model.read(cx).palette();
        if self.mode == Mode::Applications && f32::from(w.viewport_size().height) < view::CRAMPED_BELOW {
            p.ui = p.ui.cramped(TextSize::DEFAULT);
        }
        p
    }

    fn show_list(&mut self, placeholder: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.clear(cx);
            input.set_placeholder(placeholder, cx);
        });
        self.rank(cx);
        self.selected = 0;
        self.navigated = false;
        self.scroll_rows = 0.;
        self.error = None;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn back_from_themes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.themes.parent.take() else { return };
        self.themes.cancel(cx);
        self.query = query;
        self.input.update(cx, |input, cx| {
            input.set_text(self.query.clone(), cx);
            input.set_placeholder(self.layout.placeholder(), cx);
        });
        self.rank(cx);
        self.selected = self
            .matches
            .iter()
            .position(|hit| matches!(self.items[hit.index].kind, ItemKind::Themes))
            .unwrap_or_default();
        self.scroll_rows = 0.;
        self.reveal();
        self.error = None;
        w.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn sync_themes(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if model.popover::<Self>().is_none() || self.themes.browser.busy {
            return;
        }
        if self.themes.browser.changed(model) {
            let apps = model.apps.clone();
            if self.selected_theme().is_some() {
                self.close_menu(w, cx);
            }
            self.themes.browser.refresh(cx);
            self.themes.requested = false;
            self.set_apps(apps, cx);
            self.themes.highlighted = self.themes.highlighted.and(self.selected_theme());
        }
        if !self.themes.requested
            && self
                .matches
                .iter()
                .skip(self.offset())
                .take(self.layout.rows)
                .any(|hit| self.themes.index(&self.items[hit.index]).is_some())
        {
            self.themes.requested = true;
            self.themes.browser.load_guide(w, cx);
        }
        self.themes.browser.sync_preview(cx);
        let selected = self.selected_theme().filter(|_| !self.input.read(cx).is_composing());
        if selected == self.themes.highlighted {
            return;
        }
        let chosen = self.navigated && (self.themes.parent.is_some() || self.menu.is_some());
        match selected.filter(|_| chosen) {
            Some(index) => {
                self.themes.highlighted = selected;
                self.preview_theme(index, w, cx);
            }
            None if self.themes.highlighted.is_some() => self.themes.cancel(cx),
            None => {}
        }
    }

    fn preview_theme(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        if model.trial_sequence.is_some() && !model.cancellable_preview {
            self.themes.cancel(cx);
            self.themes.browser.message = Some("Finish the other desktop preview, then try again.".into());
            self.themes.highlighted = Some(index);
            return;
        }
        self.themes.browser.preview(ThemeChoice::theme(index), w, cx);
    }

    fn theme_action(&mut self, command: ThemeCommand, w: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_theme() else { return };
        let operation = match command {
            ThemeCommand::Apply => return self.apply_theme(w, cx),
            ThemeCommand::Customize => Operation::ThemeStudio(Some(self.themes.browser.themes[index].id.clone())),
            ThemeCommand::Favorite(value) => {
                let Some(hint) = self.themes.browser.hint(index) else {
                    return;
                };
                Operation::Favorite(hint.id.clone(), value)
            }
        };
        self.themes.browser.operate(operation, w, cx);
    }

    fn apply_theme(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sync_themes(w, cx);
        let Some(index) = self.selected_theme() else { return };
        match self.themes.primary(index, cx) {
            ThemePrimary::Done => self.close(w, cx),
            ThemePrimary::Keep(live) => {
                let owner = live.owner.clone();
                self.themes.browser.operate(Operation::Keep(owner), w, cx);
            }
            ThemePrimary::Preview => {
                self.themes.highlighted = Some(index);
                let browser = &self.themes.browser;
                if browser.pending.is_none() && !browser.live.as_ref().is_some_and(|live| live.choice.index == index) {
                    self.preview_theme(index, w, cx);
                }
            }
        }
        cx.notify();
    }

    pub(crate) fn rapid_preview(&self, saved: &crate::theme::Appearance) -> bool {
        self.themes.browser.rapid_preview(saved)
    }
}

impl ThemeView for Launcher {
    fn browser(&mut self) -> &mut Browser {
        &mut self.themes.browser
    }

    fn prepare_preview(&self, cx: &App) -> Option<Start> {
        self.themes.browser.prepare_preview(cx, |_| None)
    }

    fn guide_loaded(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu
            && let Some(hit) = self.matches.get(self.selected)
        {
            menu.refresh_theme(&self.items[hit.index], &self.themes);
            self.results_revision += 1;
        }
    }

    fn preview_ended(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn finished(&mut self, action: Operation, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(action, Operation::Favorite(..)) {
            self.close(w, cx);
        }
    }
}

impl Launcher {
    fn read_devices(&mut self, cx: &mut Context<Self>) {
        if !self.model.read(cx).launcher_client.is_configured() {
            return;
        }
        let session = self.session;
        let reply = crate::quick_settings::read_devices(&self.model, cx);
        self.device_read = Some(cx.spawn(async move |this, cx| {
            let ready = matches!(reply.recv().await, Ok(Ok(())));
            let _ = this.update(cx, |this, cx| {
                if this.session != session {
                    return;
                }
                this.devices_failed = !ready;
                if ready {
                    log::info!("SHELL launcher devices=ready");
                }
                this.set_apps(this.model.read(cx).apps.clone(), cx);
                cx.notify();
            });
        }));
    }

    fn listing(&self) -> bool {
        self.mode == Mode::Applications || self.themes.parent.is_some()
    }

    pub(crate) fn shows_applications(&self) -> bool {
        self.mode == Mode::Applications
    }

    fn prepare_open(&mut self, mode: Mode, apps: Vec<AppEntry>, window: &mut Window, cx: &mut Context<Self>) {
        self.handoff = None;
        self.session += 1;
        self.devices_failed = false;
        self.themes = themes::Themes::new(self.model.clone(), cx);
        self.set_mode(mode, window, cx);
        self.input
            .update(cx, |input, cx| input.set_placeholder(self.layout.placeholder(), cx));
        self.confirming = None;
        self.items = entries(apps, self.model.read(cx));
        self.query.clear();
        self.rank(cx);
        self.selected = 0;
        self.navigated = false;
        self.scroll_rows = 0.;
        self.error = None;
        self.busy = false;
        self.menu = None;
        self.input.update(cx, TextInput::clear);
        window.focus(&self.input.focus_handle(cx), cx);
        window.set_layer_mapped(true);
        if mode == Mode::Search {
            self.read_devices(cx);
        }
        cx.notify();
    }

    fn rank(&mut self, cx: &App) {
        let model = self.model.read(cx);
        let history = &model.launcher_history;
        self.results_revision += 1;
        self.selection_change = None;
        self.matches = if self.themes.parent.is_some() {
            self.themes.ranked(&self.items, &self.query, model)
        } else if self.mode == Mode::Applications {
            search::apps(&self.items, self.query.trim(), &history.usage, usage::now())
        } else if crowbar_calc::launcher_expression(&self.query) {
            Vec::new()
        } else if self.query.trim().is_empty() {
            home::home(&history.usage, &self.items, &model.dock.pins, usage::now())
        } else {
            search::ranked(&self.items, &Query::parse(&self.query), &history.usage, usage::now())
        };
        self.ask_sends = self.ask_fallback() == Some(true);
    }

    fn can_choose(&self, cx: &App) -> bool {
        self.handoff.is_none()
            && !self.busy
            && !self.themes.browser.busy
            && self.menu.is_none()
            && !self.input.read(cx).is_composing()
    }

    fn selected_app(&self) -> Option<&AppEntry> {
        let item = self.selected_item()?;
        match &item.kind {
            ItemKind::Window { app: Some(id), .. } => self.items.iter().find(|i| i.id == *id)?.app(),
            _ => item.app(),
        }
    }

    fn lost_selection(&self) -> Option<&'static str> {
        match self.selection_change {
            Some(SelectionChange::Lost { reason, .. }) => Some(reason),
            _ => None,
        }
    }

    fn selected_item(&self) -> Option<&LauncherItem> {
        if self.lost_selection().is_some() {
            return None;
        }
        self.matches.get(self.selected).map(|hit| &self.items[hit.index])
    }

    fn select_result(&mut self, index: usize) {
        if self.selected != index {
            self.confirming = None;
        }
        if self.lost_selection().is_some() {
            self.selection_change = None;
        }
        self.navigated = true;
        self.selected = index;
    }

    pub(crate) fn set_apps(&mut self, apps: Vec<AppEntry>, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let mut items = entries(apps, model);
        if self.error.as_deref() == Some(CHECKING_DEVICES)
            && !model.quick_requests.reading()
            && model.quick_requests.pending().is_none()
        {
            self.error = None;
            cx.notify();
        }
        if self.devices_failed {
            items.retain(|item| !matches!(item.kind, ItemKind::Command(command) if command.is_control()));
        }
        if items != self.items {
            self.refresh_ranking(Some(items), cx);
        } else if self
            .menu
            .as_ref()
            .is_some_and(|menu| menu.is_scale() || menu.review().is_some())
        {
            cx.notify();
        }
    }

    fn ask_fallback(&self) -> Option<bool> {
        match self.items[self.matches.first()?.index].kind {
            ItemKind::Ask { send } => Some(send),
            _ => None,
        }
    }

    fn refresh_ranking(&mut self, items: Option<Vec<LauncherItem>>, cx: &mut Context<Self>) {
        let offered_ask = self.ask_fallback().is_some();
        let sending_was_offered = self.ask_sends;
        let updated = self.selection_change == Some(SelectionChange::ThreadUpdated(self.selected));
        let keeps_app = self.navigated
            || self.mode == Mode::Applications
            || items
                .as_ref()
                .is_some_and(|items| !apps_of(items).eq(apps_of(&self.items)));
        let current = self.selected_item();
        let (thread, missing) = match current.map(|item| &item.kind) {
            Some(ItemKind::Thread { status, .. }) => (Some(*status), Some("Thread unavailable")),
            Some(ItemKind::Command(Command::AgentActivity(_))) => (None, Some("Activity changed")),
            Some(ItemKind::Project { .. }) => (None, Some("Project unavailable")),
            Some(ItemKind::ProjectAction(_)) => (None, Some("Action unavailable")),
            Some(ItemKind::App(_)) if keeps_app => (None, Some("App removed")),
            Some(ItemKind::Offer(_)) => (None, Some("App installed")),
            Some(ItemKind::DesktopAction { .. }) if keeps_app => (None, Some("Action unavailable")),
            _ => (None, self.lost_selection()),
        };
        let offer = current.and_then(LauncherItem::offered).cloned();
        let asked = current.is_some_and(|item| matches!(item.kind, ItemKind::Ask { .. }));
        let is_moved = self.navigated || self.selected != 0;
        let follows = is_moved || self.menu.is_some() || self.busy || missing.is_some();
        let selected = match &self.selection_change {
            Some(SelectionChange::Lost { id, .. }) => Some(id.clone()),
            _ => current.map(|item| item.id.clone()),
        };
        if let Some(items) = items {
            self.items = items;
            if let Some(menu) = &mut self.menu {
                menu.refresh_target(&self.items);
            }
        }
        self.rank(cx);
        let is_ask = |item: &&LauncherItem| matches!(item.kind, ItemKind::Ask { .. });
        let mut shown = self.matches.iter().map(|hit| &self.items[hit.index]);
        let first = shown.find(|item| offered_ask || !is_ask(item));
        let offer_is_first = first.is_some_and(|item| item.offered().is_some());
        let follows = follows || offer_is_first;
        if follows
            && asked
            && self.ask_fallback().is_none()
            && let Some(index) = self.items.iter().position(|i| matches!(i.kind, ItemKind::Ask { .. }))
        {
            let spans = Vec::new();
            self.matches.insert(0, Hit { index, spans });
            self.ask_sends = self.ask_fallback() == Some(true);
        }
        let selected = selected.filter(|_| follows);
        let place_of = |is_it: &dyn Fn(&LauncherItem) -> bool| {
            let mut items = self.matches.iter().map(|hit| &self.items[hit.index]);
            items.position(is_it)
        };
        let new_index = selected.as_ref().and_then(|id| place_of(&|item| item.id == *id));
        let new_index = new_index.or_else(|| {
            let offer = offer.as_ref().filter(|_| !self.navigated)?;
            place_of(&|item| item.app().is_some_and(|app| app.is_of(offer)))
        });
        let lost_selection = selected.is_some() && new_index.is_none();
        let hide_ask = (!offered_ask || lost_selection) && self.ask_fallback().is_some();
        if hide_ask {
            self.matches.remove(0);
        }
        self.ask_sends = sending_was_offered && self.ask_sends && !hide_ask;
        if let Some(index) = new_index {
            self.selected = index.saturating_sub(usize::from(hide_ask));
        } else if let Some(id) = selected {
            let entry = self.items.iter().position(|item| item.id == id);
            if let Some(index) = entry
                && let Some(previous) = thread
                && let ItemKind::Thread { status, .. } = self.items[index].kind
                && (updated || previous.active() || previous != status)
            {
                self.follow_thread(index);
            } else {
                let gone = missing.unwrap_or("Results changed");
                let reason = if entry.is_some() { "No longer matches" } else { gone };
                self.selection_change = Some(SelectionChange::Lost { id, reason });
            }
        } else if offer_is_first {
            self.selection_change = Some(SelectionChange::Lost {
                id: String::new(),
                reason: "Results changed",
            });
        }
        if let Some(mut menu) = self.menu.take() {
            menu.follow_app(self.selected_item());
            self.menu = Some(menu);
        }
        self.reveal();
        if let Some(act) = self.confirming
            && !matches!(self.selected_item().map(|item| &item.kind), Some(ItemKind::Command(Command::Power(current))) if *current == act)
        {
            self.confirming = None;
        }
        cx.notify();
    }

    fn follow_thread(&mut self, index: usize) {
        let position = if self.query.trim().is_empty() {
            let waiting = self.matches.partition_point(|hit| self.items[hit.index].kind.waiting());
            if self.matches.len() > waiting + home::RECENT {
                self.matches.remove(waiting + home::RECENT - 1);
            }
            waiting
        } else {
            self.selected.min(self.matches.len())
        };
        self.selected = position;
        self.matches.insert(
            position,
            Hit {
                index,
                spans: Vec::new(),
            },
        );
        self.selection_change = Some(SelectionChange::ThreadUpdated(position));
    }

    pub(crate) fn history_loaded(&mut self, cx: &mut Context<Self>) {
        self.refresh_ranking(None, cx);
    }

    fn offset(&self) -> usize {
        self.scroll_rows.round() as usize
    }

    fn reveal(&mut self) {
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        let (columns, rows) = self.layout.shape();
        let row = self.selected / columns;
        let first = row.saturating_sub(rows - 1);
        let last = row.min(self.matches.len().div_ceil(columns).saturating_sub(rows));
        self.scroll_rows = self.offset().clamp(first, last) as f32;
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            if !event.modifiers.modified() && menu.matches.len() > self.layout.rows {
                let stride = px(self.layout.stride());
                let delta = event.delta.pixel_delta(stride).y / stride;
                menu.selected = (menu.selected as f32 - delta)
                    .round()
                    .clamp(0., (menu.matches.len() - 1) as f32) as usize;
                cx.notify();
            }
            return;
        }
        let (columns, rows) = self.layout.shape();
        let total = self.matches.len().div_ceil(columns);
        if !self.can_choose(cx) || event.modifiers.modified() || total <= rows {
            self.scroll_rows = self.offset() as f32;
            return;
        }
        let stride = px(self.layout.row_stride());
        let delta = event.delta.pixel_delta(stride).y / stride;
        let previous = self.offset();
        self.scroll_rows = (self.scroll_rows - delta).clamp(0., (total - rows) as f32);
        let offset = self.offset();
        if offset != previous {
            self.confirming = None;
            let kept = self.selected.saturating_sub(previous * columns).min(rows * columns - 1);
            self.select_result((offset * columns + kept).min(self.matches.len() - 1));
            cx.notify();
        }
    }

    fn page(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.can_choose(cx) || self.matches.is_empty() {
            return;
        }
        let (columns, rows) = self.layout.shape();
        let move_by = |i: usize, page: usize| {
            if forward { i + page } else { i.saturating_sub(page) }
        };
        self.confirming = None;
        self.scroll_rows = move_by(self.offset(), rows) as f32;
        self.select_result(move_by(self.selected, rows * columns));
        self.reveal();
        cx.notify();
    }

    pub(super) fn ask_agent(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.confirming = None;
        let text = Query::parse(&self.query).text;
        if text.is_empty() || !self.can_choose(cx) {
            return;
        }
        self.open_agent_action(
            ThreadAction::LauncherPrompt {
                text: text.into(),
                send,
            },
            window,
            cx,
        );
    }

    pub(super) fn open_agent_action(&mut self, action: ThreadAction, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let send = matches!(action, ThreadAction::LauncherPrompt { send: true, .. });
        if let Some(why) = m.agent.refuses_prompt(send) {
            self.error = Some(why.into());
            cx.notify();
            return;
        }
        let visit = if matches!(
            action,
            ThreadAction::InspectProject(_) | ThreadAction::ProjectConversation(_)
        ) {
            self.selected_item()
                .map(|item| Choice::new(&item.id, Query::parse(&self.query).text))
        } else {
            None
        };
        let opened = drawer::open_from_launcher(&self.model, action, window, cx);
        self.finish_agent_action(opened, visit, window, cx);
    }

    fn finish_agent_action(
        &mut self,
        opened: bool,
        visit: Option<Choice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !opened {
            self.error = Some("Could not open the Agent’s surface. Try again.".into());
            cx.notify();
            return;
        }
        if let Some(visit) = visit {
            self.model.update(cx, |m, _| m.launcher_history.record(visit));
        }
        self.end_session(cx);
        self.handoff = handoff::Handoff::begin(self, window, cx);
        if self.handoff.is_some() {
            window.focus(&self.menu_focus, cx);
            cx.notify();
        } else {
            window.set_layer_mapped(false);
        }
    }

    fn launch_new(&mut self, cx: &mut Context<Self>) {
        if self.can_choose(cx)
            && let Some(app) = self.selected_app()
        {
            let target = match app.actions.iter().find(|action| action.id == "new-window") {
                Some(action) => SearchLaunch::Action(app.path.clone(), action.id.clone()),
                None => SearchLaunch::App(app.path.clone()),
            };
            self.launch(target, cx);
        }
    }

    fn launch_action(&mut self, app: String, action: String, cx: &mut Context<Self>) {
        let Some(entry) = self
            .model
            .read(cx)
            .apps
            .iter()
            .find(|entry| entry.id == app && entry.actions.iter().any(|a| a.id == action))
        else {
            self.error = Some("This action is unavailable. Choose another app.".into());
            cx.notify();
            return;
        };
        self.launch(SearchLaunch::Action(entry.path.clone(), action), cx);
    }

    fn launch(&mut self, target: SearchLaunch, cx: &mut Context<Self>) {
        let Some(item) = self.selected_item() else { return };
        let choice = match &item.kind {
            ItemKind::Window { app: Some(id), .. } => Choice::new(id, ""),
            _ => Choice::new(&item.id, Query::parse(&self.query).text),
        };
        self.start(target, Some(choice), cx);
    }

    fn open_software(&mut self, link: SoftwareLink, cx: &mut Context<Self>) {
        self.start(SearchLaunch::Software(link), None, cx);
    }

    fn start(&mut self, target: SearchLaunch, choice: Option<Choice>, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        let m = self.model.read(cx);
        m.launcher_client
            .launch_from_search(target, m.compositor.clone(), m.tx.carrying(), choice);
        cx.notify();
    }
}

fn apps_of(items: &[LauncherItem]) -> impl Iterator<Item = &AppEntry> {
    items.iter().filter_map(LauncherItem::app)
}

/// Whether an entry is an app the dock can keep: not one of the launcher's
/// own actions, and named as the launcher service keeps a pin.
fn pinnable(app: &AppEntry) -> bool {
    crowbar_protocol::launcher::is_dock_pin_id(&app.id)
}

pub(crate) fn refresh_entries(model: &Entity<Model>, cx: &mut App) {
    if let Some(w) = model.read(cx).popover::<Launcher>() {
        let apps = model.read(cx).apps.clone();
        let _ = w.update(cx, |v, _, cx| v.set_apps(apps, cx));
    }
}

fn open_kept_window(model: Entity<Model>, shown: Option<Mode>, cx: &mut App) -> anyhow::Result<WindowHandle<Launcher>> {
    let items = entries(model.read(cx).apps.clone(), model.read(cx));
    let model_for_view = model.clone();
    let window = cx.open_window(
        layer(
            LAUNCHER_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let p = model_for_view.read(cx).palette();
            let mode = shown.unwrap_or(Mode::Search);
            let layout = view::Layout::fit(w.viewport_size(), 0, p, mode);
            let input = cx.new(|cx| {
                TextInput::new(layout.placeholder(), 1024, cx)
                    .with_aria_label(mode.field_label())
                    .with_style(TextInputStyle::Bare)
                    .with_text_size(15.)
                    .with_inner_padding(4.)
                    .with_tab_stop(false)
                    .with_submit_cancel_keys(false)
            });
            w.focus(&input.focus_handle(cx), cx);
            if shown.is_none() {
                w.set_layer_mapped(false);
            }
            cx.new(|cx| {
                let subscription = cx.observe(&input, |this: &mut Launcher, input, cx| {
                    let query = input.read(cx).text().to_string();
                    if query != this.query {
                        this.confirming = None;
                        this.query = query;
                        this.rank(cx);
                        this.selected = 0;
                        this.navigated = false;
                        this.scroll_rows = 0.;
                        this.error = None;
                        cx.notify();
                    }
                });
                let mut launcher = Launcher {
                    matches: Vec::new(),
                    selection_change: None,
                    ask_sends: false,
                    layout,
                    menu_focus: cx.focus_handle(),
                    themes: themes::Themes::new(model_for_view.clone(), cx),
                    _activation: cx.observe_window_activation(w, |this: &mut Launcher, w, cx| {
                        if !w.is_window_active()
                            && (this.handoff.is_some() || this.model.read(cx).popover::<Launcher>().is_some())
                        {
                            this.close(w, cx);
                        }
                    }),
                    model: model_for_view,
                    input,
                    mode,
                    items,
                    query: String::new(),
                    selected: 0,
                    navigated: false,
                    scroll_rows: 0.,
                    results_revision: 0,
                    error: None,
                    busy: false,
                    menu: None,
                    session: 0,
                    handoff: None,
                    devices_failed: false,
                    device_read: None,
                    confirming: None,
                    _subscription: subscription,
                };
                launcher.rank(cx);
                if shown == Some(Mode::Search) {
                    launcher.read_devices(cx);
                }
                launcher
            })
        },
    )?;
    model.update(cx, |m, _| {
        m.launcher_window = Some(window.into());
    });
    Ok(window)
}

/// Creates the launcher's layer window at startup, unmapped, so opening it maps
/// the kept surface instead of creating a new window and GPU swapchain.
pub(crate) fn preload(model: Entity<Model>, cx: &mut App) {
    model.update(cx, |m, _| {
        m.launcher_history = History::start(m.launcher_client.clone(), m.tx.carrying());
    });
    if let Err(e) = open_kept_window(model, None, cx) {
        log::error!("Preloading launcher: {e}");
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    toggle_mode(model, Mode::Search, cx);
}

pub(crate) fn toggle_applications(model: Entity<Model>, cx: &mut App) {
    toggle_mode(model, Mode::Applications, cx);
}

fn toggle_mode(model: Entity<Model>, mode: Mode, cx: &mut App) {
    if let Some(open) = model.read(cx).popover::<Launcher>() {
        let switched = open.update(cx, |view, _, cx| {
            let other = view.mode != mode;
            if other {
                view.end_session(cx);
            }
            other
        });
        if !switched.unwrap_or_default() {
            log::info!("SHELL {} open=false", mode.log_name());
            close_active_popover(&model, cx);
            return;
        }
    } else {
        close_active_popover(&model, cx);
    }
    log::info!("SHELL {} open=true", mode.log_name());
    let (apps, client, tx, kept) = {
        let m = model.read(cx);
        (
            m.apps.clone(),
            m.launcher_client.clone(),
            m.tx.carrying(),
            m.launcher_window.and_then(|w| w.downcast::<Launcher>()),
        )
    };
    catalog::refresh(client, tx);
    if mode == Mode::Search {
        refresh_scripts(&model, false, cx);
    }
    if let Some(window) = kept
        && window
            .update(cx, |view, w, cx| view.prepare_open(mode, apps, w, cx))
            .is_ok()
    {
        model.update(cx, |m, cx| {
            m.active_popover = Some(ActivePopover::new(window));
            cx.notify();
        });
        return;
    }
    match open_kept_window(model.clone(), Some(mode), cx) {
        Ok(w) => model.update(cx, |m, cx| {
            m.active_popover = Some(ActivePopover::new(w));
            cx.notify();
        }),
        Err(e) => log::error!("Opening {}: {e}", mode.log_name()),
    }
}

#[cfg(test)]
mod tests;
