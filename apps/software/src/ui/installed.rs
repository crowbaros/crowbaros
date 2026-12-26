// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::parts::{actions, lines, muted, page, prose, stack, text};
use super::view::{Pen, View};
use crowbar_actions::text::size;
use crowbaros_software::model::act::{Act, Route};
use crowbaros_software::model::installed::{
    NOTHING_YET, PART_OF_THE_SYSTEM, WHAT_COMES_HERE, apps, count_words, line_with_setup,
};
use crowbaros_software::model::item::AppItem;
use crowbaros_software::model::page::{Button, Look, RowEnd, remove_button, row_end};
use crowbaros_software::model::shelf::{Part, Shelf};
use gpui::{App, Div, Role, Stateful, Window, prelude::*};

pub(super) const BROWSE: &str = "browse";

pub(super) fn body(view: &View<'_>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let apps = apps(view.shelf);
    let title = pen.page_title(view.layout, "Installed", w, cx);
    let problems = view
        .shelf
        .warnings
        .iter()
        .enumerate()
        .map(|(at, warning)| super::parts::small(("warning", at), Role::Label, warning.clone(), pen.p));
    let end = stack(8.)
        .child(pen.quiet("page-note", Role::Label, PART_OF_THE_SYSTEM))
        .children(problems);
    let unread = pen.unread(&view.shelf.packages, Part::Packages, w, cx);
    if let Some(unread) = unread.filter(|_| apps.is_empty()) {
        return page().children(title).child(unread).child(end);
    }
    if apps.is_empty() {
        let mut browse = Pen::plain("Browse apps", Act::Go(Route::Discover(None)));
        browse.look = Look::Primary;
        return page()
            .children(title)
            .child(
                prose(pen.p).child(
                    stack(12.)
                        .items_start()
                        .child(text("page-line", Role::Status, NOTHING_YET).font_weight(pen.p.interface.emphasis()))
                        .child(muted("what-comes-here", Role::Label, WHAT_COMES_HERE, pen.p))
                        .child(pen.button(BROWSE, &browse, w, cx)),
                ),
            )
            .child(end);
    }
    let count = muted("page-line", Role::Status, count_words(apps.len()), pen.p);
    let rows: Vec<_> = apps.into_iter().map(|app| row(app, view, w, cx)).collect();
    page()
        .child(stack(4.).children(title).child(count))
        .child(lines(pen.p).children(rows))
        .children(pen.unread(&view.shelf.packages, Part::Packages, w, cx))
        .child(end)
}

pub(super) fn is_empty(shelf: &Shelf) -> bool {
    shelf.packages.ready().is_some() && apps(shelf).is_empty()
}

fn row(app: &AppItem, view: &View<'_>, w: &mut Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let key = app.id.key();
    let (line, is_wide) = (line_with_setup(app, view.shelf), view.layout == Layout::Sidebar);
    let bytes = app.bytes.filter(|_| is_wide).map(|bytes| pen.aside(size(bytes)));
    let end = match row_end(app, view.shelf) {
        RowEnd::Button(open) => RowEnd::Button(Button {
            look: Look::Plain,
            ..open
        }),
        RowEnd::Installed => RowEnd::Nothing,
        end => end,
    };
    let is_working = matches!(end, RowEnd::Percent(_) | RowEnd::Working);
    let remove = remove_button(app, view.shelf)
        .filter(|_| is_wide && !is_working)
        .map(|remove| pen.small(&format!("remove-{key}"), &remove, w, cx));
    let spoken = [
        Some(app.name.as_str()),
        app.package(),
        Some(line.as_str()),
        app.whose(),
        app.is_installed().then_some("installed"),
    ];
    let spoken: Vec<&str> = spoken.into_iter().flatten().collect();
    pen.row(&key, spoken.join(", "))
        .child(pen.app(app, app.whose(), line, view.layout, w, cx))
        .children(bytes)
        .child(
            actions()
                .flex_none()
                .items_center()
                .gap(gpui::px(12.))
                .child(pen.row_end(&key, end, view.shelf, w, cx))
                .children(remove),
        )
}
