// SPDX-License-Identifier: MIT

mod card;
mod pictures;

use super::{Action, Command, Key, Source, Studio, Wanted, page, page_mut, start};
use crate::ui::{
    controls::{Choice, Control, Look, segments, status, text_field},
    fetch,
    grid::{GAP, Grid},
    library::RowId,
};
use crowbar_actions::appearance::library::marketplace::{Catalog, MarketTheme, Trouble, is_address};
use crowbar_theme::Appearance;
use crowbar_ui::{Icon, UiPalette};
use gpui::{prelude::*, *};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use pictures::Pictures;
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

enum Told {
    Kept(Option<Catalog>),
    Answer(Result<Catalog, Trouble>),
}

struct Check {
    stop: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Check {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(super) struct Market {
    pub(super) query: Entity<InputState>,
    tone: Option<Appearance>,
    catalog: Option<Catalog>,
    newer: Option<Catalog>,
    shown: Vec<usize>,
    at: usize,
    problem: Option<Trouble>,
    changed: Option<String>,
    check: Option<Check>,
    pictures: Option<Pictures>,
    scroll: UniformListScrollHandle,
    rows: Range<usize>,
    _typing: Subscription,
}

impl Market {
    fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("Search themes")
                .validate(|text, _| text.len() <= 320)
        });
        let typing = cx.subscribe_in(&query, w, |s, field, event, w, cx| match event {
            InputEvent::Change => {
                let query = field.read(cx).value();
                if let Some(market) = market_mut(s) {
                    market.find(&query);
                }
                s.quiet();
                cx.notify();
            }
            InputEvent::PressEnter { .. } => enter(s, w, cx),
            _ => (),
        });
        Self {
            query,
            tone: None,
            catalog: None,
            newer: None,
            shown: Vec::new(),
            at: 0,
            problem: None,
            changed: None,
            check: None,
            pictures: None,
            scroll: UniformListScrollHandle::new(),
            rows: 0..0,
            _typing: typing,
        }
    }

    pub(super) fn rest(&mut self, w: &mut Window) {
        self.check = None;
        if let Some(pictures) = self.pictures.take() {
            pictures.release(w);
        }
    }

    #[cfg(test)]
    pub(super) fn settled(&self) -> bool {
        self.check.is_none()
    }

    #[cfg(test)]
    pub(super) fn loaded(&self) -> usize {
        self.pictures.as_ref().map_or(0, Pictures::count)
    }

    fn is_late(&self) -> bool {
        self.catalog.is_some() && self.problem.is_some()
    }

    fn theme(&self, place: usize) -> Option<&MarketTheme> {
        self.catalog.as_ref()?.themes().get(*self.shown.get(place)?)
    }

    fn find(&mut self, query: &str) {
        if let Some(newer) = self.newer.take() {
            self.catalog = Some(newer);
        }
        self.shown = match &self.catalog {
            Some(catalog) => catalog.find(query, self.tone),
            None => Vec::new(),
        };
        self.at = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn ask_again(&mut self) {
        if let Some(pictures) = &mut self.pictures {
            pictures.ask_again();
        }
    }

    fn is_untouched(&self, query: &str) -> bool {
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        self.at == 0 && query.is_empty() && self.tone.is_none() && offset >= px(0.)
    }

    /// Show the latest list with this theme in its place there, for a person who chose it from an
    /// earlier one.
    fn follow(&mut self, slug: &str, catalog: Catalog, query: &str) {
        let at = self.at;
        self.newer = Some(catalog);
        self.find(query);
        let place = (0..self.shown.len()).find(|&place| self.theme(place).is_some_and(|theme| theme.slug() == slug));
        self.at = place.unwrap_or(at.min(self.shown.len().saturating_sub(1)));
    }

    fn take(&mut self, catalog: Catalog, query: &str) {
        match &self.catalog {
            Some(known) if known.same_as(&catalog) => self.catalog = Some(catalog),
            Some(_) if !self.is_untouched(query) => self.newer = Some(catalog),
            _ => {
                self.catalog = Some(catalog);
                self.find(query);
            }
        }
    }
}

fn market(s: &Studio) -> Option<&Market> {
    page(s)?.market.as_deref()
}

fn market_mut(s: &mut Studio) -> Option<&mut Market> {
    page_mut(s)?.market.as_deref_mut()
}

fn typed(s: &Studio, cx: &App) -> String {
    market(s).map_or_else(String::new, |market| market.query.read(cx).value().trim().to_owned())
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if market(s).is_none() {
        let market = Box::new(Market::new(w, cx));
        if let Some(page) = page_mut(s) {
            page.market = Some(market);
        }
    }
    if market(s).is_some_and(|market| market.pictures.is_none()) {
        let pictures = Pictures::start(s, cx);
        if let Some(market) = market_mut(s) {
            market.pictures = Some(pictures);
        }
    }
    let settled = |market: &Market| market.check.is_some() || market.catalog.as_ref().is_some_and(Catalog::is_recent);
    if market(s).is_some_and(|market| !settled(market)) {
        check(s, false, w, cx);
    }
}

pub(super) fn read_again(s: &mut Studio, slug: String, w: &mut Window, cx: &mut Context<Studio>) {
    if let Some(market) = market_mut(s) {
        market.changed = Some(slug);
        check(s, true, w, cx);
    }
}

fn check(s: &mut Studio, again: bool, w: &mut Window, cx: &mut Context<Studio>) {
    let site = s.paths.marketplace();
    let known = market(s).and_then(|market| market.catalog.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let rx = fetch::apart(move |tx| {
        let known = known.or_else(|| {
            let kept = site.kept();
            let _ = tx.try_send(Told::Kept(kept.clone()));
            kept
        });
        if again || !known.as_ref().is_some_and(Catalog::is_recent) {
            let answer = site.refresh(known.as_ref(), &|| stopped.load(Ordering::Acquire));
            let _ = tx.try_send(Told::Answer(answer));
        }
    });
    let task = cx.spawn_in(w, async move |this, cx| {
        while let Ok(told) = rx.recv().await {
            let _ = this.update_in(cx, |s, w, cx| hear(s, told, w, cx));
        }
        let _ = this.update(cx, |s, cx| {
            if let Some(market) = market_mut(s) {
                market.check = None;
            }
            cx.notify();
        });
    });
    if let Some(market) = market_mut(s) {
        market.problem = None;
        market.check = Some(Check { stop, _task: task });
    }
}

fn hear(s: &mut Studio, told: Told, w: &mut Window, cx: &mut Context<Studio>) {
    let query = typed(s, cx);
    let on_card = market(s).is_some_and(|market| s.focused(&card_at(market.at), w));
    let Some(shown) = market_mut(s) else { return };
    let changed = match &told {
        Told::Answer(_) => shown.changed.take(),
        Told::Kept(_) => None,
    };
    match (told, changed) {
        (Told::Answer(Ok(catalog)), Some(slug)) => {
            shown.follow(&slug, catalog, &query);
            shown.ask_again();
            let place = shown.at;
            if on_card {
                point(s, place, w, cx);
            } else {
                reveal(s, place);
            }
        }
        (told, _) => take(shown, told, &query),
    }
    if market(s).is_some_and(|market| is_empty(market) && market.query.read(cx).focus_handle(cx).is_focused(w)) {
        focus(s, w, cx);
    }
    cx.notify();
}

fn take(market: &mut Market, told: Told, query: &str) {
    match told {
        Told::Kept(Some(catalog)) => market.take(catalog, query),
        Told::Answer(Ok(catalog)) => {
            market.take(catalog, query);
            market.ask_again();
        }
        Told::Kept(None) => (),
        Told::Answer(Err(trouble)) => market.problem = Some(trouble),
    }
}

fn is_empty(market: &Market) -> bool {
    market.catalog.is_none() && market.problem.is_some()
}

fn card_at(place: usize) -> Key {
    Key::ImportStep(Command::Card(place))
}

pub(super) fn focus(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    match market(s) {
        Some(market) if is_empty(market) => {
            let command = if market.problem.is_some_and(Trouble::may_pass) {
                Command::Reload
            } else {
                Command::Source(Source::Market)
            };
            s.focus_on(Key::ImportStep(command), w, cx);
        }
        Some(market) if market.at > 0 => {
            let place = market.at;
            point(s, place, w, cx);
        }
        _ => search(s, w, cx),
    }
}

pub(super) fn search(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if let Some(market) = market(s) {
        market.scroll.scroll_to_item(0, ScrollStrategy::Top);
        let query = market.query.clone();
        query.update(cx, |field, cx| field.focus(w, cx));
    }
}

pub(super) fn clear_search(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> bool {
    let Some(query) = market(s).map(|market| market.query.clone()) else {
        return false;
    };
    let field = query.read(cx);
    if field.value().is_empty() || !field.focus_handle(cx).is_focused(w) {
        return false;
    }
    query.update(cx, |field, cx| field.set_value("", w, cx));
    if let Some(market) = market_mut(s) {
        market.find("");
    }
    true
}

fn enter(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let query = typed(s, cx);
    if is_address(&query) {
        fetch_link(s, query, w, cx);
    } else if !query.is_empty() && market(s).is_some_and(|market| !market.shown.is_empty()) {
        point(s, 0, w, cx);
    }
}

fn fetch_link(s: &mut Studio, address: String, w: &mut Window, cx: &mut Context<Studio>) {
    if page(s).is_some_and(|page| !page.is_fetching()) {
        let back = Key::ImportStep(Command::Everything);
        start(s, Wanted::Address(address), back, w, cx);
    }
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let query = typed(s, cx);
    let Some(market) = market_mut(s) else { return };
    match command {
        Command::Tone(tone) => {
            market.tone = tone;
            market.find(&query);
        }
        Command::Everything if is_address(&query) => fetch_link(s, query, w, cx),
        Command::Everything => {
            market.tone = None;
            market.find(&query);
            focus(s, w, cx);
        }
        Command::Reload => {
            market.query.update(cx, |field, cx| field.focus(w, cx));
            market.ask_again();
            s.quiet();
            check(s, true, w, cx);
        }
        Command::Card(place) => choose(s, place, w, cx),
        _ => (),
    }
    cx.notify();
}

fn choose(s: &mut Studio, place: usize, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(theme) = market(s).and_then(|market| market.theme(place)).cloned() else {
        return;
    };
    if let Some(market) = market_mut(s) {
        market.at = place;
    }
    if let Some(id) = s.library.credited(&theme).map(str::to_owned) {
        s.show_library(w, cx);
        s.choose(RowId::Theme(id), w, cx);
        return;
    }
    start(s, Wanted::Listed(Box::new(theme)), card_at(place), w, cx);
    reveal(s, place);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Tones,
    Told,
    Search,
}

const TONES: f32 = 180.;
const COUNT: f32 = 84.;
const LATE: f32 = 204.;
const SEARCH: f32 = 260.;
const SEARCH_LEAST: f32 = 200.;

fn arrange(room: f32, late: bool, grow: impl Fn(f32) -> f32) -> Vec<Vec<Tool>> {
    let told = if late { LATE } else { COUNT };
    let fits = |parts: &[f32]| parts.iter().map(|part| grow(*part) + GAP).sum::<f32>() - GAP <= room;
    if fits(&[TONES, told, SEARCH_LEAST]) {
        vec![vec![Tool::Tones, Tool::Told, Tool::Search]]
    } else if fits(&[TONES, told]) {
        vec![vec![Tool::Search], vec![Tool::Tones, Tool::Told]]
    } else if late {
        vec![vec![Tool::Search], vec![Tool::Tones], vec![Tool::Told]]
    } else {
        vec![vec![Tool::Search], vec![Tool::Tones]]
    }
}

fn arranged(s: &Studio) -> Vec<Vec<Tool>> {
    let room = s.layout.width - 2. * s.layout.side();
    let late = market(s).is_some_and(Market::is_late);
    arrange(room, late, |part| f32::from(s.palette.grow(part)))
}

fn grid(s: &Studio) -> Grid {
    let p = s.palette;
    if s.layout.low() {
        let lead = arranged(s).len();
        return Grid::lines(s.layout, p.text_size().grow(220.), f32::from(p.grow(card::LINE)), lead);
    }
    let least = (s.layout.width * 0.085 + 96.).clamp(176., 264.);
    let least = least.max(p.text_size().grow(120.));
    Grid::fit(s.layout, least, f32::from(p.grow(card::CAPTION)))
}

fn reveal(s: &mut Studio, place: usize) {
    let row = grid(s).row_of(place);
    if let Some(market) = market_mut(s) {
        market.at = place;
        market.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
    }
}

fn point(s: &mut Studio, place: usize, w: &mut Window, cx: &mut Context<Studio>) {
    reveal(s, place);
    s.focus_on(card_at(place), w, cx);
}

fn pressed(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
    let grid = grid(s);
    let height = s.layout.height;
    let Some(market) = market(s) else { return };
    if event.keystroke.modifiers.modified() || market.shown.is_empty() {
        return;
    }
    let key = event.keystroke.key.as_str();
    let searching = market.query.read(cx).focus_handle(cx).is_focused(w);
    let on_card = s.focused(&card_at(market.at), w);
    let next = match key {
        "down" if searching => Some(market.at),
        "up" if on_card && market.at < grid.across => {
            search(s, w, cx);
            cx.stop_propagation();
            return;
        }
        _ if on_card => grid.step(market.at, key, market.shown.len(), height * 0.7),
        _ => None,
    };
    if let Some(next) = next {
        point(s, next, w, cx);
        cx.stop_propagation();
        cx.notify();
    }
}

fn age(age: Option<Duration>) -> String {
    let count = |number: u64, unit: &str| format!("{number} {unit}{} old", if number == 1 { "" } else { "s" });
    match age.map(|age| age.as_secs() / 60) {
        Some(0..60) => "under an hour old".into(),
        Some(minutes @ 60..1440) => count(minutes / 60, "hour"),
        Some(minutes @ 1440..525_600) => count(minutes / 1440, "day"),
        Some(_) => "very old list".into(),
        None => "older list".into(),
    }
}

fn tones(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let chosen = market(s).and_then(|market| market.tone);
    let choices = [
        (None, "All", "All marketplace themes"),
        (Some(Appearance::Dark), "Dark", "Dark marketplace themes"),
        (Some(Appearance::Light), "Light", "Light marketplace themes"),
    ]
    .map(|(tone, label, name)| Choice {
        key: Key::ImportStep(Command::Tone(tone)),
        label,
        name,
        selected: chosen == tone,
        help: None,
        action: Action::ImportStep(Command::Tone(tone)),
    });
    segments("Show marketplace themes", choices.into(), &mut s.controls, p, w, cx).flex_none()
}

fn tools(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Vec<Div>> {
    let p = s.palette;
    let market = market(s)?;
    let query = market.query.clone();
    let least = if market.is_late() { LATE } else { COUNT };
    let count = market.shown.len();
    let ready = market.catalog.is_some();
    let late = market.catalog.as_ref().zip(market.problem);
    let told = match late {
        Some((catalog, trouble)) => {
            let told = format!("{} · {}", trouble.label(), age(catalog.age()));
            let again = trouble.may_pass().then(|| {
                Control::text(
                    Key::ImportStep(Command::Reload),
                    "Try again",
                    Action::ImportStep(Command::Reload),
                )
            });
            let reason = trouble.message();
            Some(
                div()
                    .flex()
                    .items_center()
                    .child(
                        faint("market-age", p, told)
                            .truncate()
                            .tooltip(move |w, cx| Tooltip::new(reason.clone()).build(w, cx)),
                    )
                    .children(again.map(|again| again.draw(&mut s.controls, p, w, cx).text_size(p.interface.px(12.)))),
            )
        }
        None if ready && count > 0 => {
            let text = match count {
                1 => "1 theme".to_owned(),
                count => format!("{} themes", thousands(count)),
            };
            Some(div().flex().child(faint("market-count", p, text).truncate()))
        }
        None => None,
    };
    let search = div().child(
        text_field(&query, p, w, cx)
            .prefix(p.icon(Icon::Search, p.muted, 16.))
            .cleanable(true)
            .map(|field: Input| field.aria_label("Search the marketplace")),
    );
    let tones = tones(s, w, cx).w(p.grow(TONES));
    let rows = arranged(s);
    let told = div().flex_1().children(told);
    let (told, search) = if rows.len() == 1 {
        (
            told.min_w(p.grow(least)),
            search.w(p.grow(SEARCH)).min_w(p.grow(SEARCH_LEAST)),
        )
    } else {
        (told.min_w_0(), search.flex_1().min_w_0())
    };
    let (mut tones, mut told, mut search) = (Some(tones), Some(told), Some(search));
    let row = |tools: Vec<Tool>| {
        let row = div().flex_1().min_w_0().flex().items_center().gap(px(GAP));
        row.children(tools.into_iter().filter_map(|tool| match tool {
            Tool::Tones => tones.take().map(IntoElement::into_any_element),
            Tool::Told => told.take().map(IntoElement::into_any_element),
            Tool::Search => search.take().map(IntoElement::into_any_element),
        }))
    };
    Some(rows.into_iter().map(row).collect())
}

fn faint(id: &'static str, p: UiPalette, text: String) -> Stateful<Div> {
    status(id, p, text)
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
}

fn thousands(count: usize) -> String {
    if count < 1000 {
        count.to_string()
    } else {
        format!("{},{:03}", count / 1000, count % 1000)
    }
}

fn message(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let query = typed(s, cx);
    let market = market(s)?;
    let way = |label: &'static str, command| {
        Control::text(Key::ImportStep(command), label, Action::ImportStep(command)).look(Look::Tinted)
    };
    let (text, way) = if market.catalog.is_none() {
        let trouble = market.problem?;
        let again = trouble.may_pass().then(|| way("Try again", Command::Reload));
        (trouble.message(), again)
    } else if !market.shown.is_empty() {
        let trouble = market.problem.filter(|trouble| *trouble != Trouble::Away)?;
        if s.layout.low() {
            return None;
        }
        (trouble.message(), None)
    } else if is_address(&query) {
        (
            "This is a link to a theme.".to_owned(),
            Some(way("Import it", Command::Everything).look(Look::Primary)),
        )
    } else {
        let elsewhere = market.tone.is_some()
            && market
                .catalog
                .as_ref()
                .is_some_and(|catalog| !catalog.find(&query, None).is_empty());
        let kind = match market.tone {
            None => "theme",
            Some(Appearance::Dark) => "dark theme",
            Some(Appearance::Light) => "light theme",
        };
        (
            format!("No {kind} matches “{query}”."),
            elsewhere.then(|| way("Look in all themes", Command::Everything)),
        )
    };
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(status("market-message", p, text))
            .children(way.map(|way| way.draw(&mut s.controls, p, w, cx))),
    )
}

fn loading(s: &Studio, grid: Grid) -> Div {
    let p = s.palette;
    let ghost = |width: DefiniteLength, height: f32| div().w(width).h(px(height)).rounded(px(4.)).bg(rgb(p.surface));
    let card = move || {
        div()
            .flex_none()
            .w(px(grid.width))
            .h(px(grid.row))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(ghost(relative(1.), f32::from(grid.picture.height)).rounded(px(8.)))
            .when(!grid.inline, |d| {
                d.child(ghost(relative(0.5), 10.)).child(ghost(relative(0.3), 8.))
            })
    };
    let rows = ((s.layout.height / grid.row) as usize + 1).min(8);
    div()
        .id("market-loading")
        .role(Role::Status)
        .aria_label("Loading the marketplace")
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .px(px(grid.side))
        .pt(px(4.))
        .children((0..rows).map(|_| div().flex().gap(px(GAP)).children((0..grid.across).map(|_| card()))))
        .map(|d| div().flex_1().min_h_0().flex().child(d))
}

pub(super) fn view(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Div {
    let low = s.layout.low();
    let grid = grid(s);
    let message = message(s, w, cx);
    let waits = market(s).is_some_and(|market| market.catalog.is_none() && market.problem.is_none());
    let count = market(s).map_or(0, |market| market.shown.len());
    let empty = market(s).is_some_and(is_empty);
    let head = (!empty && (!low || waits || count == 0))
        .then(|| tools(s, w, cx))
        .flatten();
    let list = market(s).map(|market| market.scroll.clone()).map(|scroll| {
        uniform_list(
            "market-grid",
            grid.rows(count),
            cx.processor(move |s: &mut Studio, rows: Range<usize>, w, cx| {
                if let Some(market) = market_mut(s) {
                    market.rows = rows.clone();
                }
                cx.defer_in(w, move |s, w, _| pictures::follow(s, grid, w));
                let lead = if rows.start < grid.lead { tools(s, w, cx) } else { None };
                let mut lead = lead.into_iter().flatten().skip(rows.start);
                rows.map(|row| {
                    if row < grid.lead {
                        let line = div().w_full().h(px(grid.row)).flex().items_center().px(px(grid.side));
                        return line.children(lead.next());
                    }
                    let mut line = div()
                        .flex()
                        .items_start()
                        .h(px(grid.row))
                        .pt(px(4.))
                        .px(px(grid.side))
                        .gap(px(GAP));
                    for place in grid.places(row..row + 1, count) {
                        line = line.children(card::view(s, place, grid, w, cx));
                    }
                    line
                })
                .collect()
            }),
        )
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0()
    });
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_key_down(cx.listener(pressed))
        .children(head.map(|rows| {
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(8.))
                .px(px(grid.side))
                .py(px(if low { 4. } else { 12. }))
                .children(rows.into_iter().map(|row| div().flex().child(row)))
        }))
        .children(message.map(|message| {
            div()
                .flex_none()
                .px(px(grid.side))
                .py(px(if empty { 16. } else { 8. }))
                .child(message)
        }))
        .map(|d| {
            if waits {
                d.child(loading(s, grid))
            } else if count == 0 {
                d.child(div().flex_1())
            } else {
                d.children(list)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::{COUNT, GAP, LATE, SEARCH_LEAST, TONES, Tool, arrange};

    #[test]
    fn the_tools_fit_their_rows_at_every_width_and_text_size() {
        for growth in [1., 1.25, 1.54] {
            let grow = |part: f32| part * growth;
            for width in 189..=3840 {
                let room = width as f32;
                for late in [false, true] {
                    let rows = arrange(room, late, grow);
                    let used = |row: &Vec<Tool>| {
                        let parts = row.iter().map(|tool| match tool {
                            Tool::Tones => TONES,
                            Tool::Told if late => LATE,
                            Tool::Told => COUNT,
                            Tool::Search => SEARCH_LEAST,
                        });
                        parts.map(|part| grow(part) + GAP).sum::<f32>() - GAP
                    };
                    assert!(
                        rows.iter().all(|row| row.len() == 1 || used(row) <= room),
                        "{room}: {rows:?}"
                    );
                    let shown = |tool: Tool| rows.iter().flatten().filter(|shown| **shown == tool).count();
                    assert_eq!((shown(Tool::Search), shown(Tool::Tones)), (1, 1));
                    assert!(shown(Tool::Told) == 1 || !late && rows.len() == 2);
                }
            }
        }
    }
}
