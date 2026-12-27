// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::parts::{marked, muted, page, rule, stack};
use super::view::View;
use crowbar_ui::{UiPalette, bind_activate};
use crowbaros_software::model::act::{Act, Listed, Route};
use crowbaros_software::model::item::ItemId;
use crowbaros_software::model::page::{package_end, remove_package_button};
use crowbaros_software::model::shelf::{Part, VoidRow};
use crowbaros_software::model::system::{SystemRow, WHAT_THEY_ARE, count_words};
use gpui::{
    AnyElement, App, Div, KeyDownEvent, Pixels, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb,
};
use std::collections::BTreeSet;
use std::ops::Range;

const NAME: f32 = 137.;
const VERSION: f32 = 162.;
const REASON: f32 = 160.;
const ABOVE_THE_ROWS: f32 = 210.;
const BEYOND_THE_EDGE: usize = 24;
const LEAST_SEEN: f32 = 1000.;
const WHAT_IT_IS: f32 = 170.;
const BETWEEN: f32 = 12.;
const WRONG: &str = "what is wrong";

pub(super) fn body(view: &View<'_>, listed: Listed, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let shelf = view.shelf;
    let counted = |label: &str, count: Option<usize>| match count {
        Some(count) => format!("{label} {}", count_words(count)),
        None => label.to_owned(),
    };
    let choices = vec![
        (
            counted("Installed", shelf.packages.ready().map(Vec::len)),
            listed == Listed::Installed,
            Act::Go(Route::System(Listed::Installed)),
        ),
        (
            counted("All of Void", shelf.void.ready().map(Vec::len)),
            listed == Listed::AllOfVoid,
            Act::Go(Route::System(Listed::AllOfVoid)),
        ),
    ];
    let top = stack(12.)
        .children(pen.page_title(view.layout, "System packages", w, cx))
        .child(muted("page-line", Role::Label, WHAT_THEY_ARE, p))
        .child(super::tabs::tabs(view, "Which packages", choices, w, cx));
    let list = match listed {
        Listed::Installed => shelf.packages.ready().map(|rows| {
            let rows = Rows {
                reason: "Why it's here",
                count: rows.len(),
                height: p.grow(35.),
                name: &|at| &rows[at].name,
                draw: &|at, columns, w, cx| installed(&rows[at], columns, view, w, cx),
            };
            table(view, &rows, w, cx)
        }),
        Listed::AllOfVoid => shelf.void.ready().map(|rows| {
            let rows = Rows {
                reason: "",
                count: rows.len(),
                height: p.grow(47.),
                name: &|at| &rows[at].name,
                draw: &|at, _, w, cx| offered(&rows[at], view, w, cx),
            };
            table(view, &rows, w, cx)
        }),
    };
    let of_void = pen
        .unread(&shelf.full_index(), Part::Void, w, cx)
        .filter(|_| listed == Listed::AllOfVoid);
    let packages = pen
        .unread(&shelf.packages, Part::Packages, w, cx)
        .filter(|_| of_void.is_none() || list.is_some());
    page().child(top).children(of_void).children(packages).children(list)
}

fn in_view(view: &View<'_>, row: Pixels, count: usize) -> Range<usize> {
    let seen = view.scroll.bounds().size.height.max(px(LEAST_SEEN));
    let top = -view.scroll.offset().y - px(ABOVE_THE_ROWS);
    let first = ((top / row).max(0.) as usize).saturating_sub(BEYOND_THE_EDGE);
    let last = ((top + seen) / row).max(0.) as usize + BEYOND_THE_EDGE;
    first.min(count)..last.min(count)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Columns {
    All,
    WithoutVersion,
    NameAndReason,
}

impl Columns {
    fn fit(view: &View<'_>, w: &Window) -> Self {
        let p = view.pen.p;
        let room = view.layout.room(p, w) - p.grow(NAME) - p.grow(REASON) - px(2. * BETWEEN);
        if view.layout == Layout::Compact || room < p.grow(WHAT_IT_IS) {
            Self::NameAndReason
        } else if room < p.grow(WHAT_IT_IS) + p.grow(VERSION) + px(BETWEEN) {
            Self::WithoutVersion
        } else {
            Self::All
        }
    }
}

struct Rows<'a> {
    reason: &'static str,
    count: usize,
    height: Pixels,
    name: &'a dyn Fn(usize) -> &'a str,
    draw: &'a dyn Fn(usize, Columns, &mut Window, &mut App) -> Cells,
}

fn beside(row: usize, count: usize) -> Range<usize> {
    row.saturating_sub(1)..(row + 2).min(count)
}

fn row_held(view: &View<'_>, rows: &Rows<'_>, w: &Window, cx: &mut App) -> Option<usize> {
    let held = view.held.borrow();
    let (at, name) = held.as_ref()?;
    let is_it = |at: &usize| (rows.name)(*at) == name;
    let stayed = Some(*at).filter(|at| *at < rows.count && is_it(at));
    let at = stayed.or_else(|| (0..rows.count).find(is_it))?;
    beside(at, rows.count).find(|at| {
        let key = ItemId::Package((rows.name)(*at).to_owned()).key();
        view.pen.is_in_row(&key, w, cx)
    })
}

struct Cells {
    name: String,
    line: String,
    version: String,
    is_wrong: bool,
    spoken: String,
    end: AnyElement,
}

fn table(view: &View<'_>, rows: &Rows<'_>, w: &mut Window, cx: &mut App) -> Div {
    let p = view.pen.p;
    let (count, height) = (rows.count, rows.height);
    let columns = Columns::fit(view, w);
    let held = row_held(view, rows, w, cx).map(|at| beside(at, count));
    let drawn: BTreeSet<usize> = in_view(view, height, count).chain(held.into_iter().flatten()).collect();
    let title = |words: &'static str| {
        div()
            .text_size(p.interface.px(12.))
            .font_weight(p.interface.emphasis())
            .text_color(rgb(p.muted))
            .child(words)
    };
    let head = laid_out(
        div().h(p.grow(31.)).border_b_1().border_color(rgb(rule(p))),
        title("Package"),
        (title("What it is"), title("Version")),
        title(rows.reason).into_any_element(),
        columns,
        p,
    );
    let gap = |rows: usize| div().h(height * rows as f32).into_any_element();
    let mut names = Vec::new();
    let mut children = Vec::new();
    let mut next = 0;
    for at in drawn {
        let cells = (rows.draw)(at, columns, w, cx);
        let key = ItemId::Package(cells.name.clone()).key();
        names.push(view.pen.focus(&format!("page-{key}"), cx));
        if view.pen.is_in_row(&key, w, cx) {
            view.held.replace(Some((at, cells.name.clone())));
        }
        children.push(gap(at - next));
        children.push(row(cells, view, height, columns, w, cx).into_any_element());
        next = at + 1;
    }
    children.push(gap(count - next));
    div().child(head).child(
        div()
            .id("packages")
            .role(Role::List)
            .aria_label("Packages")
            .on_key_down(move |event: &KeyDownEvent, w, cx| {
                let Some(at) = names.iter().position(|name| name.is_focused(w)) else {
                    return;
                };
                let to = match event.keystroke.key.as_str() {
                    _ if event.keystroke.modifiers.modified() => return,
                    "up" => at.checked_sub(1),
                    "down" => Some(at + 1),
                    _ => return,
                };
                if let Some(name) = to.and_then(|to| names.get(to)) {
                    w.focus(name, cx);
                }
                cx.stop_propagation();
            })
            .children(children),
    )
}

fn laid_out(row: Div, name: Div, (what, version): (Div, Div), end: AnyElement, columns: Columns, p: UiPalette) -> Div {
    let is_wide = columns != Columns::NameAndReason;
    row.flex()
        .items_center()
        .gap(px(BETWEEN))
        .child(name.map(|name| {
            if is_wide {
                name.w(p.grow(NAME)).flex_none()
            } else {
                name.flex_1().min_w_0()
            }
        }))
        .when(is_wide, |row| row.child(what.flex_1().min_w_0().truncate()))
        .when(columns == Columns::All, |row| {
            row.child(version.w(p.grow(VERSION)).flex_none().truncate())
        })
        .child(
            div()
                .flex_none()
                .flex()
                .justify_end()
                .when(is_wide, |end| end.min_w(p.grow(REASON)))
                .child(end),
        )
}

fn row(cells: Cells, view: &View<'_>, height: Pixels, columns: Columns, w: &Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let p = pen.p;
    let id = format!("page-package-{}", cells.name);
    let focus = pen.focus(&id, cx);
    let open = Act::Go(Route::Item(ItemId::Package(cells.name.clone())));
    let link = div()
        .id(SharedString::from(id))
        .role(Role::Link)
        .aria_label(cells.name.clone())
        .track_focus(&focus)
        .min_w_0()
        .rounded(px(4.))
        .cursor_pointer()
        .font(p.mono.font())
        .text_size(p.mono.px(12.))
        .hover(gpui::Styled::underline)
        .child(div().truncate().child(cells.name.clone()));
    let link = bind_activate(marked(link, &focus, p, w), true, pen.does(open));
    let what = div()
        .text_color(rgb(if cells.is_wrong { p.warning } else { p.muted }))
        .when(cells.is_wrong, |what| what.debug_selector(|| WRONG.into()))
        .child(cells.line);
    let version = div().font(p.mono.font()).text_size(p.mono.px(11.)).child(cells.version);
    let drawn = div().h(height).border_b_1().border_color(rgb(rule(p)));
    let name = div().child(link);
    laid_out(drawn, name, (what, version), cells.end, columns, p)
        .id(SharedString::from(format!("row-package-{}", cells.name)))
        .role(Role::ListItem)
        .aria_label(cells.spoken)
}

fn installed(row: &SystemRow, columns: Columns, view: &View<'_>, w: &Window, cx: &mut App) -> Cells {
    let pen = view.pen;
    let why = row.why.words();
    let remove = remove_package_button(row, view.shelf).map(|ask| {
        let id = format!("remove-package-{}", row.name);
        pen.ask(&id, ask, w, cx)
    });
    let state = row.unfinished.unwrap_or(why);
    Cells {
        name: row.name.clone(),
        line: row.unfinished.map_or_else(|| row.line.clone(), str::to_owned),
        version: row.version.clone(),
        is_wrong: row.unfinished.is_some(),
        spoken: format!("{}, {}, {}, {state}", row.name, row.line, row.version),
        end: div()
            .text_size(pen.p.interface.px(12.))
            .text_color(rgb(pen.p.muted))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(if columns == Columns::NameAndReason {
                div()
                    .when(row.unfinished.is_some(), |state| state.debug_selector(|| WRONG.into()))
                    .child(state)
            } else {
                div().child(why)
            })
            .children(remove)
            .into_any_element(),
    }
}

fn offered(row: &VoidRow, view: &View<'_>, w: &Window, cx: &mut App) -> Cells {
    let pen = view.pen;
    let key = ItemId::Package(row.name.clone()).key();
    let end = package_end(&row.name, view.shelf);
    let end = pen.row_end(&key, end, view.shelf, w, cx);
    let installed = if view.shelf.package(&row.name).is_some() {
        ", installed"
    } else {
        ""
    };
    Cells {
        name: row.name.clone(),
        line: row.line.clone(),
        version: row.version.clone(),
        is_wrong: false,
        spoken: format!("{}, {}, {}{installed}", row.name, row.line, row.version),
        end,
    }
}
