// SPDX-License-Identifier: MIT
//! Chooses a font by name among everything installed, and installs one of the catalog's in place.

use super::{
    Page, Settings, Tools, controls, edit,
    packs::{self, About, Shelf},
    parts::{LABEL_LEAD, Measures, note, reveal},
};
use crate::{
    pages::{
        choices::activate,
        common::{fresh_click, tab_focus},
    },
    scroll,
    theme::Palette,
};
use crowbar_actions::packs::{FontFamily, FontRefusal, FontSource, Kind, PACKS, Pack, font_title};
use crowbar_theme::typography::FontName;
use crowbar_ui::{
    FontBook, FontRole, FontState, Icon, TEXT_LABEL, TEXT_SUPPORTING, TextInput, TextInputEvent, TextInputStyle,
    compact::{focus_ring, search_field, signal},
    file_size,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, Pixels, Role, ScrollStrategy,
    Stateful, Subscription, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px, relative, rgb, rgba,
    uniform_list,
};
use std::ops::Range;

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const ROW: f32 = 36.;
const ROWS: usize = 9;
const PANEL_LEAD: f32 = LABEL_LEAD + 42.;

#[derive(Clone, PartialEq)]
enum Entry {
    Family(FontFamily),
    Heading,
    Offer(&'static Pack),
}

impl Entry {
    fn chooses(&self) -> bool {
        *self != Self::Heading
    }

    fn name(&self) -> Option<&str> {
        match self {
            Self::Family(family) => Some(family.name.as_str()),
            Self::Offer(pack) => Some(pack.family),
            Self::Heading => None,
        }
    }
}

pub(super) struct Picker {
    role: FontRole,
    trigger: FocusHandle,
    search: Entity<TextInput>,
    list: FocusHandle,
    add: FocusHandle,
    more: FocusHandle,
    scroll: UniformListScrollHandle,
    open: bool,
    place: bool,
    settled: bool,
    found: Vec<Entry>,
    highlight: usize,
    tail: f32,
    shape: (Pixels, usize),
    _search: Subscription,
}

fn matches(family: &str, query: &str) -> bool {
    let title = font_title(family);
    let joined = title.replace(' ', "");
    let names = format!("{title} {family} {joined}").to_lowercase();
    query.split_whitespace().all(|word| names.contains(word))
}

fn assign(this: &mut Settings, role: FontRole, name: FontName, cx: &mut Context<Settings>) {
    edit(this, cx, |preferences| match role {
        FontRole::Interface => preferences.typography.interface = name,
        FontRole::Monospace => preferences.typography.monospace = name,
    });
}

fn at(role: FontRole) -> usize {
    Shelf::role(role)
}

fn host(pack: &Pack) -> &'static str {
    pack.site.split('/').next().unwrap_or(pack.site)
}

pub(super) fn source(pack: &Pack, roomy: bool) -> String {
    let site = if roomy { pack.site } else { host(pack) };
    format!("{} from {site}", file_size(pack.bytes()))
}

impl Picker {
    pub(super) fn new(role: FontRole, cx: &mut Context<Settings>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new("Search fonts", 64, cx)
                .with_style(TextInputStyle::Bare)
                .with_submit_cancel_keys(false)
                .with_line_height(20.)
                .with_text_size(13.)
                .with_aria_label(match role {
                    FontRole::Interface => "Search interface fonts",
                    FontRole::Monospace => "Search monospace fonts",
                })
        });
        let events = cx.subscribe(&search, move |this: &mut Settings, _, event, cx| {
            if matches!(event, TextInputEvent::Changed) {
                let current = role.of(this.pages.wallpapers.appearance.state.preferences().typography);
                let style = controls(this);
                style.shelf.move_on();
                let picker = &mut style.pickers[at(role)];
                picker.settled = false;
                picker.filter(&style.shelf, Some(current), cx);
                cx.notify();
            }
        });
        Self {
            role,
            trigger: tab_focus(cx),
            search,
            list: cx.focus_handle(),
            add: tab_focus(cx),
            more: tab_focus(cx),
            scroll: UniformListScrollHandle::new(),
            open: false,
            place: false,
            settled: false,
            found: Vec::new(),
            highlight: 0,
            tail: 0.,
            shape: Default::default(),
            _search: events,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn trigger(&self) -> &FocusHandle {
        &self.trigger
    }

    pub(super) fn refresh(&mut self, shelf: &Shelf, cx: &mut Context<Settings>) {
        if self.open {
            let at = self.highlight;
            let highlighted = self.found.get(at).and_then(Entry::name).map(str::to_owned);
            self.filter(shelf, None, cx);
            if let Some(name) = highlighted {
                let same = self.found.iter().position(|entry| entry.name() == Some(&name));
                self.highlight = same.unwrap_or_else(|| self.nearest(at));
            }
        }
    }

    fn nearest(&self, at: usize) -> usize {
        let at = at.min(self.found.len().saturating_sub(1));
        if self.found.get(at).is_none_or(Entry::chooses) {
            at
        } else {
            at.checked_sub(1).unwrap_or(at + 1)
        }
    }

    fn filter(&mut self, shelf: &Shelf, current: Option<FontName>, cx: &mut Context<Settings>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let kind = match self.role {
            FontRole::Interface => Kind::InterfaceFont,
            FontRole::Monospace => Kind::MonospaceFont,
        };
        let families = shelf.fonts[at(self.role)]
            .iter()
            .filter(|family| matches(family.name.as_str(), &query) || (family.symbols && matches("nerd font", &query)));
        self.found = families.cloned().map(Entry::Family).collect();
        let offers = PACKS
            .iter()
            .filter(|pack| pack.kind == kind && !shelf.has(pack) && matches(pack.family, &query))
            .filter(|pack| {
                !self
                    .found
                    .iter()
                    .any(|entry| matches!(entry, Entry::Family(family) if family.name.as_str() == pack.family))
            })
            .collect::<Vec<_>>();
        if !offers.is_empty() {
            self.found.push(Entry::Heading);
            self.found.extend(offers.into_iter().map(Entry::Offer));
        }
        let chosen = current.filter(|_| query.is_empty()).and_then(|current| {
            self.found
                .iter()
                .position(|entry| matches!(entry, Entry::Family(family) if family.name == current))
        });
        self.highlight = chosen.unwrap_or_else(|| self.found.iter().position(Entry::chooses).unwrap_or(0));
        self.place = true;
    }

    pub(super) fn open(&mut self, shelf: &Shelf, current: FontName, window: &mut Window, cx: &mut Context<Settings>) {
        self.open = true;
        self.settled = false;
        self.search.update(cx, TextInput::clear);
        self.filter(shelf, Some(current), cx);
        window.focus(&self.search.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.open {
            return false;
        }
        window.focus(&self.trigger, cx);
        self.hide(cx);
        true
    }

    pub(super) fn keep_focus(&self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let kept = self.open && self.inside(window, cx);
        if kept {
            window.focus(&self.search.focus_handle(cx), cx);
        }
        kept
    }

    pub(super) fn hide(&mut self, cx: &mut Context<Settings>) {
        if std::mem::take(&mut self.open) {
            self.found.clear();
            self.search.update(cx, TextInput::clear);
            cx.notify();
        }
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.open && !self.settled && self.search.focus_handle(cx).is_focused(window)
    }

    fn inside(&self, window: &Window, cx: &Context<Settings>) -> bool {
        self.search.focus_handle(cx).is_focused(window)
            || [&self.list, &self.add, &self.more]
                .iter()
                .any(|part| part.is_focused(window))
    }

    pub(super) fn prepare(&mut self, p: Palette, sticky: f32, window: &Window, cx: &mut Context<Settings>) {
        let shape = (p.grow(ROW), Self::rows_that_fit(p, sticky, window));
        self.place |= std::mem::replace(&mut self.shape, shape) != shape;
        if std::mem::take(&mut self.place) {
            let rows = shape.1;
            let first = self.highlight.saturating_sub((rows - 1) / 2);
            let headless = self.found.get(first + rows - 1) == Some(&Entry::Heading);
            self.tail = match self.found.len().checked_sub(rows) {
                None | Some(0) => 0.,
                Some(hidden) if headless && first < hidden => 1.5,
                Some(_) => 0.5,
            };
            self.scroll.scroll_to_item_strict(first, ScrollStrategy::Top);
        }
        self.search.update(cx, |input, _| input.set_palette(p));
    }

    fn rows_that_fit(p: Palette, sticky: f32, window: &Window) -> usize {
        let room = (super::room(p, window) - sticky - f32::from(p.grow(196.))) / f32::from(p.grow(ROW));
        (room.max(3.) as usize).min(ROWS)
    }

    fn offered_by(&self) -> Option<&'static str> {
        let mut hosts = self.found.iter().filter_map(|entry| match entry {
            Entry::Offer(pack) => Some(host(pack)),
            _ => None,
        });
        let first = hosts.next()?;
        hosts.all(|host| host == first).then_some(first)
    }

    fn offers(&self) -> usize {
        self.found
            .iter()
            .filter(|entry| matches!(entry, Entry::Offer(_)))
            .count()
    }

    fn show_offers(&mut self) {
        if let Some(heading) = self.found.iter().position(|entry| *entry == Entry::Heading) {
            self.highlight = heading + 1;
            self.scroll.scroll_to_item_strict(heading, ScrollStrategy::Top);
        }
    }

    fn step(&mut self, key: &str, rows: usize, in_list: bool) -> bool {
        let last = self.found.len().saturating_sub(1);
        let from = self.highlight;
        let (wanted, forward) = match key {
            "up" => (from.saturating_sub(1), false),
            "down" => ((from + 1).min(last), true),
            "pageup" => (from.saturating_sub(rows), false),
            "pagedown" => ((from + rows).min(last), true),
            "home" if in_list => (0, true),
            "end" if in_list => (last, false),
            _ => return false,
        };
        let step = |at: usize| {
            if forward {
                (at + 1).min(last)
            } else {
                at.saturating_sub(1)
            }
        };
        let next = if self.found.get(wanted).is_some_and(Entry::chooses) {
            wanted
        } else {
            step(wanted)
        };
        if self.found.get(next).is_some_and(Entry::chooses) {
            self.highlight = next;
            self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        }
        true
    }

    fn hint(&self, shelf: &Shelf) -> String {
        match self.found.get(self.highlight) {
            Some(Entry::Offer(pack)) if shelf.progress(pack).is_some() => "Enter stops the install".into(),
            Some(Entry::Offer(pack)) => format!("Enter installs it from {}, {}", pack.site, pack.license),
            Some(Entry::Family(family)) if family.source.removable() => "Enter chooses, Delete removes".into(),
            Some(Entry::Family(_)) => "Enter chooses".into(),
            _ => String::new(),
        }
    }

    pub(super) fn render(&self, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let chosen = self.role.of(page.state.preferences().typography);
        let state = FontBook::current(cx).state(self.role, chosen);
        let title = font_title(chosen.as_str()).to_owned();
        let role = self.role;
        let name = match role {
            FontRole::Interface => "Interface font",
            FontRole::Monospace => "Monospace font",
        };
        let focused = self.trigger.is_focused(window);
        let face = match role {
            FontRole::Interface => p.interface,
            FontRole::Monospace => p.mono,
        };
        let trigger = div()
            .id(name)
            .debug_selector(move || name.into())
            .role(Role::Button)
            .aria_label(format!("{name}: {title}"))
            .aria_expanded(self.open)
            .aria_disabled(!page.editable)
            .track_focus(&self.trigger)
            .map(|d| reveal(d, focused, LABEL_LEAD))
            .h(p.grow(36.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(9.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .cursor_pointer()
            .when(page.editable, |d| d.hover(move |s| s.bg(rgb(p.surface_elevated))))
            .when(focused && window.last_input_was_keyboard(), |d| focus_ring(d, p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(14.))
                    .map(|d| match state {
                        Some(FontState::Ready) => d.font(face.font()),
                        _ => d,
                    })
                    .child(title.clone()),
            )
            .child(crowbar_ui::compact::disclosure(p, self.open));
        let trigger = activate(trigger, page.editable, cx, move |this, window, cx| {
            let current = role.of(this.pages.wallpapers.appearance.state.preferences().typography);
            let style = controls(this);
            let was_open = style.pickers[at(role)].open;
            if !style.close_choices(window, cx) || !was_open {
                style.pickers[at(role)].open(&style.shelf, current, window, cx);
                style.read_shelf(cx);
            }
            this.navigation.reveal = true;
            this.navigation.browsing = false;
            cx.notify();
        });
        let problem = match state {
            Some(FontState::Missing) => Some(format!(
                "{title} is not installed. {} is shown until it is.",
                role.bundled()
            )),
            Some(FontState::Unusable) => Some(format!(
                "CrowbarOS cannot draw its own text in {title}. It shows {}.",
                role.bundled()
            )),
            _ => match page.shelf.refusal(chosen) {
                Some(FontRefusal::TooLarge) => Some(format!("The files of {title} are too large for them.")),
                Some(FontRefusal::NotTheFont) => Some(format!("They cannot read the files of {title}.")),
                Some(FontRefusal::Missing) | None => None,
            }
            .map(|why| format!("The bar, the dock and the Agent show {}. {why}", role.bundled())),
        };
        let said = page
            .shelf
            .said(About::Fonts)
            .filter(|_| role == FontRole::Monospace && !page.picking);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.))
            .child(trigger)
            .when_some(problem, |d, text| {
                d.child(tools.status((gpui::ElementId::from("font-problem"), name), text, p.muted))
            })
            .when(self.open, |d| d.child(self.panel(chosen, page, m, tools)))
            .when_some(said, |d, notice| d.child(super::said("font-notice", notice, tools)))
    }

    fn panel(&self, chosen: FontName, page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let sticky = super::sticky_height(p, page.picking, window);
        let rows = Self::rows_that_fit(p, sticky, window);
        let role = self.role;
        let list = if self.found.is_empty() {
            let text = match role {
                _ if !page.shelf.read => "Reading the installed fonts…",
                FontRole::Interface => "No interface font has this name.",
                FontRole::Monospace => "No monospace font has this name.",
            };
            tools
                .status("no-fonts", text, p.muted)
                .h(p.grow(ROW))
                .px(px(8.))
                .flex()
                .items_center()
                .into_any_element()
        } else {
            let from = self.offered_by();
            let wide = m.control() >= f32::from(p.grow(430.));
            let rows_in = cx.processor(move |this: &mut Settings, range: Range<usize>, window, cx| {
                let settings = cx.weak_entity();
                let style = controls(this);
                let (picker, shelf) = (&style.pickers[at(role)], &style.shelf);
                let in_list = picker.list.is_focused(window);
                let line = |index: usize| {
                    let entry = picker.found.get(index)?;
                    let family = match entry {
                        Entry::Family(family) => Some(family.name),
                        _ => None,
                    };
                    Some(Line {
                        entry: entry.clone(),
                        index,
                        role,
                        chosen: family == Some(chosen),
                        highlighted: index == picker.highlight,
                        in_list,
                        own_face: family.is_some_and(|name| shelf.draws(role, name, cx)),
                        progress: match entry {
                            Entry::Offer(pack) => shelf.progress(pack),
                            _ => None,
                        },
                        wide,
                        from,
                    })
                };
                #[cfg(test)]
                ROWS_DRAWN.set(ROWS_DRAWN.get() + range.len());
                range
                    .filter_map(line)
                    .map(|line| line.render(p, &settings))
                    .collect::<Vec<_>>()
            });
            div()
                .id("fonts")
                .role(Role::ListBox)
                .aria_label("Fonts")
                .track_focus(&self.list)
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .relative()
                .h(p.grow(ROW) * (rows.min(self.found.len()) as f32 - self.tail).max(1.))
                .child(
                    uniform_list("font-rows", self.found.len(), rows_in)
                        .track_scroll(&self.scroll)
                        .size_full(),
                )
                .child(scroll::bar_named(
                    "font-scroll",
                    &self.scroll.0.borrow().base_handle,
                    p,
                    window,
                ))
                .into_any_element()
        };
        let offers = self.offers();
        let quiet = |button: Stateful<Div>, focus: &FocusHandle| {
            fresh_click(button)
                .ml(px(-2.))
                .bg(gpui::transparent_black())
                .map(|d| reveal(d, focus.is_focused(window), PANEL_LEAD))
        };
        let add = tools.link("add-fonts", &self.add, "Add font files…", true, |_, _, cx| {
            packs::pick_files(cx);
        });
        let more = (offers > 0 && self.found.len() > rows).then(|| {
            let more = tools.link(
                "more-fonts",
                &self.more,
                format!("{offers} more to install"),
                true,
                move |this, window, cx| {
                    let picker = &mut controls(this).pickers[at(role)];
                    picker.show_offers();
                    window.focus(&picker.list, cx);
                    this.navigation.reveal = true;
                    cx.notify();
                },
            );
            quiet(more, &self.more)
        });
        let hint_lines = if m.control() < f32::from(p.grow(400.)) { 2. } else { 1. };
        let foot = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().px(px(8.)).min_h(p.interface.line(17.) * hint_lines).map(|line| {
                match page.shelf.said(About::Fonts) {
                    Some(notice) => line.child(super::said("font-notice", notice, tools)),
                    None => line.child(note(self.hint(page.shelf), p)),
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(more)
                    .child(
                        quiet(add, &self.add).aria_description("Or drop TTF, OTF and TTC files anywhere on this page"),
                    ),
            );
        let searching = self.search.focus_handle(cx).is_focused(window);
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.))
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.16)))
            .map(|d| reveal(d, self.inside(window, cx), PANEL_LEAD))
            .child(
                search_field(&self.search, None, p, window, cx)
                    .when(searching, |field| focus_ring(field.border_color(rgb(p.line)), p)),
            )
            .child(list)
            .child(foot)
            .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if press(this, role, event, rows, window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
    }
}

fn act(this: &mut Settings, role: FontRole, index: usize, cx: &mut Context<Settings>) {
    let style = controls(this);
    let picker = &mut style.pickers[at(role)];
    let Some(entry) = picker.found.get(index).cloned() else {
        return;
    };
    picker.highlight = index;
    picker.settled = matches!(entry, Entry::Family(_));
    match entry {
        Entry::Family(family) => assign(this, role, family.name, cx),
        Entry::Offer(pack) if style.shelf.progress(pack).is_some() => packs::cancel(this, pack, cx),
        Entry::Offer(pack) => packs::install(this, pack, cx),
        Entry::Heading => {}
    }
    this.navigation.reveal = true;
    cx.notify();
}

fn remove(this: &mut Settings, family: &FontFamily, cx: &mut Context<Settings>) {
    match &family.source {
        FontSource::Pack(id) => {
            if let Some(pack) = PACKS.iter().find(|pack| pack.id == id) {
                packs::remove(this, pack, cx);
            }
        }
        FontSource::Added => packs::remove_font(this, family.name, cx),
        FontSource::Bundled | FontSource::System => {}
    }
}

fn press(
    this: &mut Settings,
    role: FontRole,
    event: &KeyDownEvent,
    rows: usize,
    window: &mut Window,
    cx: &mut Context<Settings>,
) -> bool {
    let key = &event.keystroke;
    let picker = &mut controls(this).pickers[at(role)];
    if key.modifiers.control
        || key.modifiers.alt
        || key.modifiers.platform
        || picker.search.read(cx).is_composing()
        || !picker.inside(window, cx)
        || picker.add.is_focused(window)
        || picker.more.is_focused(window)
    {
        return false;
    }
    let in_list = picker.list.is_focused(window);
    if !key.modifiers.shift && picker.step(&key.key, rows, in_list) {
        window.focus(&picker.list, cx);
        controls(this).shelf.move_on();
        this.navigation.reveal = true;
        return true;
    }
    if event.is_held && (key.key == "enter" || in_list && matches!(key.key.as_str(), "space" | "delete")) {
        return true;
    }
    match key.key.as_str() {
        "escape" => return controls(this).close_choices(window, cx),
        "enter" => {
            let index = picker.highlight;
            act(this, role, index, cx);
            return true;
        }
        "space" if in_list => {
            let index = picker.highlight;
            act(this, role, index, cx);
            return true;
        }
        "delete" if in_list => {
            if let Some(Entry::Family(family)) = picker.found.get(picker.highlight).cloned() {
                remove(this, &family, cx);
            }
            return true;
        }
        _ if !in_list && !picker.settled => return false,
        _ => {}
    }
    let mut text = if picker.settled {
        String::new()
    } else {
        picker.search.read(cx).text().to_owned()
    };
    if key.key == "backspace" {
        text.pop();
    } else if let Some(typed) = key
        .key_char
        .as_deref()
        .filter(|typed| !typed.chars().any(char::is_control))
    {
        text.push_str(typed);
    } else {
        return false;
    }
    window.focus(&picker.search.focus_handle(cx), cx);
    picker.search.update(cx, |search, cx| search.set_text(text, cx));
    true
}

struct Line {
    entry: Entry,
    index: usize,
    role: FontRole,
    chosen: bool,
    highlighted: bool,
    in_list: bool,
    own_face: bool,
    progress: Option<f32>,
    wide: bool,
    from: Option<&'static str>,
}

impl Line {
    fn render(&self, p: Palette, settings: &WeakEntity<Settings>) -> AnyElement {
        let line = div()
            .w_full()
            .h(p.grow(ROW))
            .pl(px(8.))
            .pr(px(16.))
            .flex()
            .items_center()
            .gap(px(8.));
        match &self.entry {
            Entry::Heading => line
                .items_end()
                .pb(px(5.))
                .child(
                    note(
                        self.from.map_or_else(
                            || "Available to install".to_owned(),
                            |host| format!("Available to install from {host}"),
                        ),
                        p,
                    )
                    .min_w_0()
                    .truncate()
                    .font_weight(p.interface.emphasis()),
                )
                .into_any_element(),
            Entry::Family(family) => self.family(line, family, p, settings).into_any_element(),
            Entry::Offer(pack) => self.offer(line, pack, p, settings).into_any_element(),
        }
    }

    fn option(&self, line: Div, name: &str, p: Palette, settings: &WeakEntity<Settings>, picks: bool) -> Stateful<Div> {
        let (index, role) = (self.index, self.role);
        let settings = settings.clone();
        let selector = name.to_owned();
        line.id(("font", index))
            .debug_selector(move || format!("Font {selector}"))
            .role(Role::ListBoxOption)
            .aria_label(name.to_owned())
            .aria_selected(self.chosen)
            .rounded(px(6.))
            .border_2()
            .border_color(gpui::transparent_black())
            .text_size(p.interface.px(TEXT_LABEL))
            .when(self.highlighted && self.in_list, |d| {
                d.aria_active_descendant().border_color(rgb(p.focus))
            })
            .when(self.highlighted, |d| d.bg(rgba(p.selection_bg())))
            .when(!self.highlighted && picks, |d| {
                d.hover(move |s| s.bg(rgb(p.surface_elevated)))
            })
            .when(picks, Styled::cursor_pointer)
            .map(fresh_click)
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, _, cx| {
                let _ = settings.update(cx, |this, cx| {
                    if picks {
                        act(this, role, index, cx);
                    } else {
                        controls(this).pickers[at(role)].highlight = index;
                        cx.notify();
                    }
                });
            })
    }

    fn family(&self, line: Div, family: &FontFamily, p: Palette, settings: &WeakEntity<Settings>) -> Stateful<Div> {
        let name = font_title(family.name.as_str()).to_owned();
        let face = gpui::font(family.name.to_string());
        let button = family.source.removable().then(|| {
            let (family, settings) = (family.clone(), settings.clone());
            press_button(("remove-font", self.index), format!("Remove {name}"), p, move |cx| {
                let _ = settings.update(cx, |this, cx| remove(this, &family, cx));
            })
            .px(px(5.))
            .child(p.icon(Icon::Trash, p.muted, p.grow(14.).into()))
        });
        self.option(line, &name, p, settings, true)
            .child(div().w(p.grow(14.)).flex_none().when(self.chosen, |mark| {
                mark.child(p.icon(Icon::Check, signal(p), p.grow(14.).into()))
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(p.interface.px(15.))
                    .when(self.own_face, |d| d.font(face))
                    .child(name.clone()),
            )
            .when(family.symbols && self.wide && !name.contains("Nerd Font"), |d| {
                d.child(note("Nerd Font", p).flex_none())
            })
            .children(button)
    }

    fn offer(&self, line: Div, pack: &'static Pack, p: Palette, settings: &WeakEntity<Settings>) -> Stateful<Div> {
        self.option(line, pack.name, p, settings, false)
            .aria_description(format!("{}, {}", source(pack, true), pack.license))
            .child(div().w(p.grow(14.)).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(pack.name))
            .when(self.progress.is_none(), |d| {
                d.child(note(file_size(pack.bytes()), p).flex_none().whitespace_nowrap())
            })
            .child(install_button(pack, self.progress, p, settings))
    }
}

fn press_button(
    id: impl Into<gpui::ElementId>,
    name: String,
    p: Palette,
    act: impl Fn(&mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .flex_none()
        .h(p.grow(24.))
        .px(px(9.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(p.interface.px(TEXT_SUPPORTING))
        .cursor_pointer()
        .hover(move |s| s.bg(rgba((p.text << 8) | 0x24)))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            act(cx);
        })
}

fn install_button(pack: &'static Pack, progress: Option<f32>, p: Palette, settings: &WeakEntity<Settings>) -> Div {
    let settings = settings.clone();
    let id = |what: &'static str| (gpui::ElementId::from(what), pack.id);
    let Some(done) = progress else {
        return div().flex_none().child(
            press_button(id("install"), format!("Install {}", pack.name), p, move |cx| {
                let _ = settings.update(cx, |this, cx| packs::install(this, pack, cx));
            })
            .bg(rgba((p.text << 8) | 0x11))
            .font_weight(p.interface.emphasis())
            .child("Install"),
        );
    };
    progress_of(pack, done, p).child(
        press_button(id("stop"), format!("Stop installing {}", pack.name), p, move |cx| {
            let _ = settings.update(cx, |this, cx| packs::cancel(this, pack, cx));
        })
        .child("Cancel"),
    )
}

pub(super) fn progress_of(pack: &'static Pack, done: f32, p: Palette) -> Div {
    let percent = (done * 100.) as u32;
    let label = if percent < 100 {
        format!("Downloading {}, {percent}%", pack.name)
    } else {
        format!("Unpacking {}", pack.name)
    };
    let words = if percent < 100 {
        format!("{percent}%")
    } else {
        "Unpacking…".into()
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .id((gpui::ElementId::from("progress"), pack.id))
                .role(Role::ProgressIndicator)
                .aria_label(label)
                .w(px(72.))
                .h(px(4.))
                .rounded_full()
                .bg(rgba((p.text << 8) | 0x24))
                .child(
                    div()
                        .h_full()
                        .w(relative(done.max(0.03)))
                        .rounded_full()
                        .bg(rgb(p.accent)),
                ),
        )
        .child(note(words, p).min_w(p.grow(30.)).whitespace_nowrap().text_right())
}
