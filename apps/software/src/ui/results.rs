// SPDX-License-Identifier: MIT

use super::layout::Layout;
use super::parts::{group_title, heading, lines, muted, page, prose, stack};
use super::view::{Pen, View};
use crowbaros_software::model::act::Act;
use crowbaros_software::model::page::{RowEnd, package_end};
use crowbaros_software::model::search::{LOOKING, NOT_FOUND, NOT_TESTED, PackageHit, search};
use crowbaros_software::model::shelf::{Loaded, Part};
use gpui::{App, Div, Role, Stateful, Window, prelude::*, px};

pub(super) fn body(view: &View<'_>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let query = view.opened.query.trim();
    let found = search(view.shelf, query, view.opened.shown);
    if found.is_empty() && matches!(found.void, Loaded::Ready(())) {
        let title = heading("page-title", format!("Nothing called “{query}”"), p);
        let why = muted("page-line", Role::Status, NOT_FOUND, p);
        return page().child(stack(12.).pt(px(24.)).child(title).child(prose(p).child(why)));
    }
    let mut body = page().child(heading("page-title", format!("“{query}”"), p));
    if !found.apps.is_empty() {
        let rows: Vec<_> = found
            .apps
            .into_iter()
            .map(|app| pen.app_row(app, view, w, cx).mx_0().px_0().rounded_none())
            .collect();
        body = body.child(
            stack(8.)
                .child(group_title("apps", "Apps", p))
                .child(lines(p).children(rows)),
        );
    }
    let packages = match found.void {
        Loaded::Loading => stack(8.).child(muted("void-state", Role::Status, LOOKING, p)),
        Loaded::Failed(why) => stack(12.)
            .items_start()
            .child(muted("void-state", Role::Alert, why, p))
            .child(pen.button("void-again", &Pen::plain("Try again", Act::Retry(Part::Void)), w, cx)),
        Loaded::Ready(()) if found.packages.is_empty() => return body,
        Loaded::Ready(()) => {
            let rows: Vec<_> = found.packages.iter().map(|hit| package(hit, view, w, cx)).collect();
            let more = (found.more > 0).then(|| {
                pen.button("more", &Pen::plain("Show more", Act::ShowMore), w, cx)
                    .self_start()
            });
            stack(8.)
                .child(pen.quiet("not-tested", Role::Label, NOT_TESTED))
                .child(lines(p).children(rows))
                .children(more)
        }
    };
    body.child(
        stack(8.)
            .child(group_title("packages", "Other Void packages", p))
            .child(packages),
    )
}

fn package(hit: &PackageHit<'_>, view: &View<'_>, w: &mut Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let row = hit.row;
    let key = format!("package-{}", row.name);
    let end = package_end(&row.name, hit.is_installed, view.shelf);
    let is_there = matches!(end, RowEnd::Nothing).then(|| pen.aside("Installed"));
    let installed = if hit.is_installed { ", installed" } else { "" };
    let version = (view.layout == Layout::Sidebar).then(|| {
        pen.aside(row.version.clone())
            .font(pen.p.mono.font())
            .text_size(pen.p.mono.px(11.))
    });
    pen.row(&key, format!("{}, {}{installed}", row.name, row.line))
        .child(pen.package(&row.name, &row.line, view.layout, w, cx))
        .children(version)
        .child(pen.row_end(&key, end, view.shelf, w, cx))
        .children(is_there)
}
