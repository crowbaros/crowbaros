// SPDX-License-Identifier: MIT

use super::Notice;
use super::layout::Layout;
use super::parts::{across, numbers, strip};
use super::view::View;
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_ui::compact::{PageTab, disclosure, page_after, page_tab};
use crowbar_ui::{Icon, RADIUS_CONTROL, UiPalette, bind_activate};
use crowbaros_software::model::act::{Act, Fold, Listed, Route};
use crowbaros_software::model::elsewhere::elsewhere;
use crowbaros_software::model::page::{SEE_UPDATES, Sign, Working, working};
use crowbaros_software::model::shelf::OFFLINE;
use gpui::{AnyElement, App, Div, Entity, KeyDownEvent, Role, Stateful, Window, div, prelude::*, px, rgb};
use gpui_component::input::InputState;

pub(super) const PAGES: [(&str, Icon, Route); 4] = [
    ("Discover", Icon::Apps, Route::Discover(None)),
    ("Installed", Icon::Application, Route::Installed),
    ("Updates", Icon::Refresh, Route::Updates),
    ("System packages", Icon::Package, Route::System(Listed::Installed)),
];
pub(super) const BAR: &str = "pages";
pub(super) const IN_SHORT: &str = "work in short";
const UPDATES: usize = 2;
pub(super) const SEARCH: &str = "Search apps and packages";

pub(super) const fn page_of(route: &Route) -> usize {
    match route {
        Route::Discover(_) | Route::Search | Route::Item(_) | Route::Website => 0,
        Route::Installed | Route::Remove(_) => 1,
        Route::Updates => UPDATES,
        Route::System(_) => 3,
    }
}

pub(super) fn tab_id(at: usize) -> String {
    format!("page-tab-{at}")
}

pub(super) fn pages(view: &View<'_>, page: usize, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let handles: Vec<_> = (0..PAGES.len())
        .map(|at| pen.focus(&tab_id(at), cx).tab_stop(at == page))
        .collect();
    let waiting = view.shelf.updates.count();
    let mut tabs = Vec::new();
    for (at, (label, icon, route)) in PAGES.into_iter().enumerate() {
        let is_last = at + 1 == PAGES.len();
        let tab = PageTab {
            id: ("page-tab", at).into(),
            icon,
            label: label.into(),
            selected: at == page,
            focus: &handles[at],
        };
        let tab = page_tab(tab, p, w, pen.does(Act::Go(route)))
            .h(p.grow(34.))
            .px(px(if is_last { 4. } else { 10. }))
            .gap(px(if is_last { 7. } else { 10. }))
            .whitespace_nowrap()
            .when(at == UPDATES && waiting > 0, |tab| {
                tab.aria_label(format!("Updates, {waiting} ready"))
                    .child(div().flex_1())
                    .child(div().text_size(p.interface.px(12.)).child(waiting.to_string()))
            });
        tabs.push(tab);
    }
    let system = tabs.pop();
    let working = working(view.shelf).filter(|working| page != UPDATES || working.at != Route::Updates);
    let job = working.map(|working| under_way(view, working, w, cx));
    div()
        .id("page-list")
        .role(Role::TabList)
        .aria_label("Pages")
        .bg(rgb(p.surface))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .overflow_y_scroll()
        .on_key_down(move |event: &KeyDownEvent, w, cx| {
            let focused = handles.iter().position(|handle| handle.is_focused(w));
            if let Some(next) = page_after(event, focused, 0..=PAGES.len() - 1, PAGES.len()) {
                w.focus(&handles[next], cx);
                cx.stop_propagation();
            }
        })
        .children(tabs)
        .child(div().flex_1())
        .children(job)
        .children(system)
}

fn under_way(view: &View<'_>, working: Working, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let stage = working.how_far();
    let focus = pen.focus("page-list-job", cx);
    let shown = div()
        .id("page-list-job")
        .role(Role::Button)
        .aria_label(format!("{}, {stage}", working.title))
        .track_focus(&focus)
        .flex_none()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(RADIUS_CONTROL))
        .flex()
        .flex_col()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(p.interface.px(12.))
        .child(div().truncate().font_weight(p.interface.emphasis()).child(working.name))
        .children(
            working
                .host
                .map(|host| super::parts::text("page-list-host", Role::Label, host).text_color(rgb(p.muted))),
        )
        .children(pen.percent_bar("page-list-progress", working.title, working.percent))
        .child(numbers(div()).text_color(rgb(p.muted)).child(stage));
    let shown = super::parts::marked(shown, &focus, p, w);
    bind_activate(shown, true, pen.does(Act::Go(working.at)))
}

pub(super) fn bar(view: &View<'_>, route: &Route, page: usize, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let is_open = view.opened.are_pages_open;
    let name = PAGES[page].0;
    let focus = pen.focus(BAR, cx);
    let working = working(view.shelf).filter(|working| working.at != *route);
    let names_a_host = working.as_ref().is_some_and(|working| working.host.is_some());
    let working = working.map(|working| working.in_short());
    let spoken = match &working {
        _ if is_open => "Back".to_owned(),
        Some(working) => format!("Pages: {name}. {working}"),
        None => format!("Pages: {name}"),
    };
    let waiting = match view.shelf.updates.count() {
        0 => None,
        1 => Some("1 update".to_owned()),
        count => Some(format!("{count} updates")),
    };
    let bar = div()
        .id(BAR)
        .role(Role::Button)
        .aria_label(spoken)
        .aria_expanded(is_open)
        .track_focus(&focus)
        .flex_none()
        .min_h(p.grow(34.))
        .py(px(4.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .bg(rgb(p.surface))
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .px(px(4.))
                .mx(px(-4.))
                .rounded(px(4.))
                .font_weight(p.interface.emphasis())
                .when(super::parts::is_marked(&focus, w), |name| {
                    crowbar_ui::compact::focus_ring(name, p)
                })
                .child(if is_open { "Back" } else { name }),
        )
        .child(disclosure(p, is_open))
        .child(div().flex_1())
        .children(
            working
                .or(waiting)
                .map(|words| pen.aside(words).flex_shrink_1().min_w_0())
                .map(|words| words.debug_selector(|| IN_SHORT.into()))
                .map(|words| {
                    if names_a_host {
                        words.text_right()
                    } else {
                        words.truncate()
                    }
                }),
        );
    bind_activate(bar, true, pen.does(Act::Fold(Fold::Pages)))
}

pub(super) fn field(search: &Entity<InputState>, layout: Layout, p: UiPalette, w: &Window, cx: &App) -> Div {
    let is_wide = layout == Layout::Sidebar;
    let keys = is_wide.then(|| {
        div()
            .flex_none()
            .font(p.mono.font())
            .text_size(p.mono.px(11.))
            .text_color(rgb(p.muted))
            .child("Ctrl+L")
            .into_any_element()
    });
    let field = super::field::field(search, SEARCH, Some(Icon::Search), keys, p, w, cx);
    let (above, below) = if is_wide { (16., 12.) } else { (12., 8.) };
    div()
        .flex_none()
        .px(px(layout.inset()))
        .pt(px(above))
        .pb(px(below))
        .child(across().child(field))
}

pub(super) fn strips(
    view: &View<'_>,
    route: &Route,
    notice: Option<&Notice>,
    w: &Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let p = view.pen.p;
    let mut strips = Vec::new();
    if !view.shelf.online {
        let strip = strip(
            "offline",
            Role::Status,
            (Icon::WifiOff, p.warning),
            OFFLINE,
            None,
            view.layout,
            p,
        );
        strips.push(strip);
    }
    if says_that_it_goes_back(view, route) {
        let act = Act::Go(Route::Updates);
        let strip = strip(
            "goes-back",
            Role::Status,
            (Icon::Undo, p.warning),
            RESTORE_WAITS,
            [view.pen.link("goes-back-updates", SEE_UPDATES, SEE_UPDATES, act, w, cx)],
            view.layout,
            p,
        );
        strips.push(strip);
    }
    if let Some(notice) = notice {
        let (role, sign, words) = match notice {
            Notice::Problem(words) | Notice::CanTryAgain(words, _) => (Role::Alert, (Icon::Info, p.danger), words),
            Notice::Done(words) => (Role::Status, (Icon::Check, p.success), words),
        };
        let again = match notice {
            Notice::CanTryAgain(_, act) => Some(("notice-again", "Try again", "Try again".to_owned(), act.clone())),
            Notice::Problem(_) | Notice::Done(_) => None,
        };
        let again = again.map(|(id, words, name, act)| view.pen.link(id, words, name, act, w, cx));
        let strip = strip("notice", role, sign, words.to_owned(), again, view.layout, p);
        strips.push(strip);
    }
    strips.extend(ended(view, route, w, cx));
    strips
}

fn says_that_it_goes_back(view: &View<'_>, route: &Route) -> bool {
    view.shelf.goes_back && *route != Route::Updates
}

fn ended(view: &View<'_>, route: &Route, w: &Window, cx: &mut App) -> Option<AnyElement> {
    let pen = view.pen;
    let p = pen.p;
    let job = view.shelf.job.as_ref()?;
    let page = Route::of(&job.item);
    let has_a_page = page == Route::Website || view.shelf.item(&job.item).is_some();
    if has_a_page && *route == page {
        return None;
    }
    let mut panel = elsewhere(job, view.shelf)?;
    if says_that_it_goes_back(view, route) {
        panel = panel.beside_the_restore();
    }
    let words = panel.in_a_line();
    let details = panel.printed.filter(|_| has_a_page).map(|_| {
        let name = format!("Details: {}", panel.title);
        pen.link("ended-details", "Details", name, Act::Fold(Fold::Details), w, cx)
    });
    let name = format!("Dismiss {}", panel.title);
    let dismiss = pen.link("ended-dismiss", "Dismiss", name, Act::Seen, w, cx);
    let goes_on = panel.button.filter(|button| button.act != Act::Go(route.clone()));
    let goes_on = goes_on.map(|button| pen.ask("ended-goes-on", button, w, cx));
    let (role, sign) = match panel.sign {
        Sign::Done => (Role::Status, (Icon::Check, p.success)),
        Sign::Note => (Role::Status, (Icon::Info, p.muted)),
        Sign::Alert => (Role::Alert, (Icon::Info, p.danger)),
    };
    Some(strip(
        "ended",
        role,
        sign,
        words,
        details.into_iter().chain(goes_on).chain([dismiss]),
        view.layout,
        p,
    ))
}
