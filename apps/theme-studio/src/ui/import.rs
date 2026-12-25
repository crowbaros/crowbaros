// SPDX-License-Identifier: MIT

mod link;
mod market;

use super::{
    Action, Key, Page, Studio,
    controls::{Choice, Control, Look, page_tabs, quiet},
    fetch::{self, Fetch},
    library::RowId,
    session::Session,
    work::{Job, Listing},
};
use crowbar_actions::{
    ActionError, ErrorKind,
    appearance::library::{self, marketplace::MarketTheme},
};
use crowbar_theme::Appearance;
use crowbar_ui::scroll;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;
use market::Market;
use std::sync::atomic::Ordering;

const BUTTON: f32 = 80.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Source {
    #[default]
    File,
    Link,
    Market,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Command {
    Source(Source),
    File,
    Fetch,
    Stop,
    Tone(Option<Appearance>),
    Card(usize),
    Everything,
    Reload,
}

enum Wanted {
    Address(String),
    Listed(Box<MarketTheme>),
}

impl Wanted {
    fn name(&self) -> &str {
        match self {
            Self::Address(address) => address,
            Self::Listed(theme) => theme.name(),
        }
    }

    fn slug(&self) -> Option<&str> {
        match self {
            Self::Address(_) => None,
            Self::Listed(theme) => Some(theme.slug()),
        }
    }
}

struct Pending {
    fetch: Fetch,
    name: String,
    slug: Option<String>,
    source: Source,
    back: Key,
}

pub(super) struct Workspace {
    source: Source,
    address: Entity<InputState>,
    market: Option<Box<Market>>,
    pending: Option<Pending>,
    _typing: Subscription,
}

impl Workspace {
    fn new(w: &mut Window, cx: &mut Context<Studio>) -> Self {
        let (address, typing) = link::field(w, cx);
        Self {
            source: Source::default(),
            address,
            market: None,
            pending: None,
            _typing: typing,
        }
    }

    pub(super) fn put_away(mut self: Box<Self>, w: &mut Window) -> Box<Self> {
        self.pending = None;
        if let Some(market) = &mut self.market {
            market.rest(w);
        }
        self
    }

    pub(super) fn writing(&self, w: &Window, cx: &App) -> bool {
        let field = match self.source {
            Source::Link => &self.address,
            Source::Market => match &self.market {
                Some(market) => &market.query,
                None => return false,
            },
            Source::File => return false,
        };
        field.read(cx).focus_handle(cx).is_focused(w)
    }

    pub(super) fn has_grid(&self) -> bool {
        self.source == Source::Market
    }

    pub(super) fn is_fetching(&self) -> bool {
        self.pending.is_some()
    }

    #[cfg(test)]
    pub(super) fn settled(&self) -> bool {
        self.market.as_ref().is_none_or(|market| market.settled())
    }

    #[cfg(test)]
    pub(super) fn pictures(&self) -> usize {
        self.market.as_ref().map_or(0, |market| market.loaded())
    }

    fn holds(&self, slug: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.slug.as_deref() == Some(slug))
    }
}

fn page(s: &Studio) -> Option<&Workspace> {
    match &s.page {
        Some(Page::Import(page)) => Some(page),
        _ => None,
    }
}

fn page_mut(s: &mut Studio) -> Option<&mut Workspace> {
    match &mut s.page {
        Some(Page::Import(page)) => Some(page),
        _ => None,
    }
}

pub(super) fn open(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let page = s.import.take().unwrap_or_else(|| Box::new(Workspace::new(w, cx)));
    let source = page.source;
    s.enter_page(Page::Import(page));
    show(s, source, w, cx);
    match source {
        Source::File => s.focus_on(Key::ImportFile, w, cx),
        Source::Link => link::focus(s, w, cx),
        Source::Market => market::focus(s, w, cx),
    }
}

pub(super) fn find(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    if page(s).is_some_and(|page| page.source == Source::Market) {
        market::search(s, w, cx);
    }
}

pub(super) fn clear_search(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> bool {
    page(s).is_some_and(|page| page.source == Source::Market) && market::clear_search(s, w, cx)
}

fn show(s: &mut Studio, source: Source, w: &mut Window, cx: &mut Context<Studio>) {
    if let Some(page) = page_mut(s) {
        page.source = source;
    }
    if source == Source::Market {
        market::open(s, w, cx);
    }
}

pub(super) fn command(s: &mut Studio, command: Command, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(page) = page(s) else { return };
    match command {
        Command::Stop => stop(s, w, cx),
        Command::File | Command::Fetch | Command::Card(_) if page.is_fetching() => (),
        Command::Source(source) if source == page.source => (),
        Command::Source(source) => {
            s.quiet();
            s.page_scroll = ScrollHandle::new();
            show(s, source, w, cx);
        }
        Command::File => {
            s.quiet();
            s.pick("Import", Key::ImportFile, Job::Import, w, cx);
        }
        Command::Fetch => {
            let address = page.address.read(cx).value().trim().to_owned();
            if !address.is_empty() {
                start(s, Wanted::Address(address), link::BACK, w, cx);
            }
        }
        Command::Tone(_) | Command::Card(_) | Command::Everything | Command::Reload => {
            market::command(s, command, w, cx);
        }
    }
}

fn stop(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let Some(pending) = page_mut(s).and_then(|page| page.pending.take()) else {
        return;
    };
    return_to(s, &pending, w, cx);
    s.say("Import stopped.");
}

fn return_to(s: &mut Studio, pending: &Pending, w: &mut Window, cx: &mut Context<Studio>) {
    if page(s).is_none_or(|page| page.source != pending.source) {
        s.focus.focus(w, cx);
    } else if pending.back == link::BACK {
        link::focus(s, w, cx);
    } else {
        s.focus_on(pending.back.clone(), w, cx);
    }
}

fn start(s: &mut Studio, wanted: Wanted, back: Key, w: &mut Window, cx: &mut Context<Studio>) {
    s.quiet();
    let (name, slug) = (wanted.name().to_owned(), wanted.slug().map(str::to_owned));
    let paths = s.paths.clone();
    let (fetch, worker) = Fetch::start(cx);
    let rx = fetch::apart(move |tx| {
        let made = worker.watch(|watch| {
            let imported = match &wanted {
                Wanted::Address(address) => library::import_omarchy(&paths, address, false, watch),
                Wanted::Listed(theme) => library::import_listed(&paths, theme, false, watch),
            }?;
            let saved = library::save_imported(&paths, &imported, watch.cancelled)?;
            let (name, videos) = (imported.theme.name.clone(), imported.videos);
            Ok::<_, ActionError>((name, videos, Session::from_market(imported, saved)?))
        });
        let _ = tx.try_send((made, Listing::read(&paths)));
    });
    let stop = fetch.stop();
    cx.spawn_in(w, async move |this, cx| {
        let answer = rx.recv().await;
        let _ = this.update_in(cx, |s, w, cx| {
            let made = match answer {
                Ok((made, listing)) => {
                    s.list(listing, cx);
                    made
                }
                Err(_) => Err(ActionError::internal("The import did not start. Try again.")),
            };
            if stop.load(Ordering::Acquire) {
                if let Ok((_, _, session)) = made {
                    came_anyway(s, session, w);
                    cx.notify();
                }
                return;
            }
            let Some(pending) = page_mut(s).and_then(|page| page.pending.take()) else {
                return;
            };
            cx.notify();
            match made {
                Ok((name, videos, session)) => {
                    enter(s, session, &name, videos, w, cx);
                }
                Err(error) => {
                    return_to(s, &pending, w, cx);
                    let outdated = error.kind == ErrorKind::Conflict;
                    if let Some(slug) = pending.slug.filter(|_| outdated) {
                        market::read_again(s, slug, w, cx);
                    }
                    s.fail(if error.kind == ErrorKind::PermissionDenied {
                        format!("Could not save the theme. {}", error.message)
                    } else {
                        error.message
                    });
                }
            }
        });
    })
    .detach();
    if let Some(page) = page_mut(s) {
        page.pending = Some(Pending {
            fetch,
            name,
            slug,
            source: page.source,
            back,
        });
    }
    s.focus_on(Key::ImportStep(Command::Stop), w, cx);
}

fn came_anyway(s: &mut Studio, session: Session, w: &mut Window) {
    let title = session.title();
    session.release(w);
    if !s.busy && page(s).is_none_or(|page| !page.is_fetching()) {
        s.say(format!("“{title}” was already in your library when you stopped."));
    }
}

fn enter(s: &mut Studio, session: Session, asked: &str, videos: usize, w: &mut Window, cx: &mut Context<Studio>) {
    let row = RowId::of(&session);
    let renamed = session.title();
    let renamed = Some(renamed).filter(|title| title != asked);
    s.show_library(w, cx);
    s.enter(session, w, cx);
    if s.layout.docked {
        s.focus_on(Key::Row(row), w, cx);
    } else {
        s.focus.focus(w, cx);
    }
    let added = match renamed {
        Some(title) => format!("Added to your library as “{title}”."),
        None => "Added to your library.".to_owned(),
    };
    s.say(match videos {
        0 => added,
        1 => format!("{added} 1 video was left out."),
        count => format!("{added} {count} videos were left out."),
    });
}

fn progress(s: &mut Studio, gap: f32, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let pending = page(s)?.pending.as_ref()?;
    let told = fetch::view(
        "import-status",
        p,
        &format!("Importing {}", pending.name),
        pending.fetch.progress(),
        s.layout.width < p.text_size().grow(440.),
    );
    let stop = Control::text(
        Key::ImportStep(Command::Stop),
        "Cancel",
        Action::ImportStep(Command::Stop),
    )
    .look(Look::Tinted)
    .shortcut("Esc");
    Some(
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(gap))
            .child(told)
            .child(stop.draw(&mut s.controls, p, w, cx).flex_none().min_w(p.grow(BUTTON))),
    )
}

fn sources(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let chosen = page(s).map_or(Source::File, |page| page.source);
    let choices = [
        (Source::File, "File", None),
        (Source::Link, "Link", None),
        (
            Source::Market,
            "Marketplace",
            Some("Loads the list from themes.omarchy.org"),
        ),
    ]
    .map(|(source, label, help)| Choice {
        key: Key::ImportStep(Command::Source(source)),
        label,
        name: label,
        selected: chosen == source,
        help: help.map(str::to_owned),
        action: Action::ImportStep(Command::Source(source)),
    })
    .into();
    page_tabs("Import from", choices, &mut s.controls, p, w, cx)
}

pub(super) fn body(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let side = s.layout.side();
    let low = s.layout.low();
    let head = div().flex_none().px(px(side)).pt(px(if low { 2. } else { 12. })).child(
        div()
            .border_b_1()
            .border_color(rgba((p.line << 8) | 0x80))
            .child(sources(s, w, cx).ml(px(-8.))),
    );
    let source = page(s).map_or(Source::File, |page| page.source);
    let content = match source {
        Source::Market => market::view(s, w, cx).into_any_element(),
        Source::File | Source::Link => {
            let column = if source == Source::File {
                file(s, w, cx)
            } else {
                link::view(s, w, cx)
            };
            let column = div()
                .w_full()
                .max_w(p.grow(640.) + px(2. * side))
                .px(px(side))
                .py(px(if low { 8. } else { 24. }))
                .child(column);
            scroll::follow(div().child(column), &s.page_scroll, !s.scrolling, Some(&s.focus))
                .id("page")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&s.page_scroll)
                .on_scroll(cx.listener(|s, _, _, _| s.scrolling = true))
                .into_any_element()
        }
    };
    let strip = (source != Source::Link).then(|| progress(s, 16., w, cx)).flatten();
    let strip = strip.map(|progress| {
        div()
            .flex_none()
            .px(px(side))
            .py(px(if low { 4. } else { 10. }))
            .bg(rgb(p.surface_elevated))
            .child(progress)
    });
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(head)
        .child(content)
        .children(strip)
}

fn file(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let narrow = s.layout.compact();
    let known = [
        ("CrowbarOS", "the theme.json of a theme folder"),
        ("Omarchy", "colors.toml, with the pictures beside it"),
        ("Ghostty", "a theme or a .conf file"),
        ("Base16 and Base24", "a .yaml scheme"),
    ];
    let choose = Control::text(Key::ImportFile, "Choose file…", Action::ImportStep(Command::File))
        .look(Look::Primary)
        .enabled(page(s).is_some_and(|page| !page.is_fetching()))
        .follow();
    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .child(div().flex().flex_col().gap(px(6.)).children(known.map(|(name, file)| {
            div()
                .flex()
                .gap(px(12.))
                .when(narrow, |d| d.flex_col().gap_0().pb(px(4.)))
                .child(div().flex_none().w(p.grow(132.)).child(name))
                .child(div().flex_1().min_w_0().text_color(rgb(p.muted)).child(file))
        })))
        .child(div().flex().child(choose.draw(&mut s.controls, p, w, cx)))
        .child(quiet(
            p,
            "It opens as a new theme. Nothing is saved until you choose Save.",
        ))
}
