// SPDX-License-Identifier: MIT

use super::agent;
use super::layout::Layout;
use super::parts::{group_title, lines, muted, page, prose, stack};
use super::view::{Pen, View};
use crowbaros_software::model::act::Act;
use crowbaros_software::model::item::{AppItem, State};
use crowbaros_software::model::page::package_end;
use crowbaros_software::model::search::{NOT_FOUND, NOT_TESTED, PackageHit, search};
use crowbaros_software::model::shelf::{Loaded, Part};
use gpui::{App, Div, Role, Stateful, Window, prelude::*, px};

pub(super) fn body(view: &View<'_>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let query = view.opened.query.trim();
    let found = search(view.shelf, query, view.opened.shown);
    if found.is_empty() && matches!(found.void, Loaded::Ready(())) {
        let title = pen.title(format!("Nothing called “{query}”"), w, cx);
        let why = muted("page-line", Role::Status, NOT_FOUND, p);
        let as_a_website = super::website::offer(view, query, w, cx);
        let ask = agent::ask(view, query, as_a_website, w, cx);
        let nothing = stack(12.).pt(px(24.)).child(title).child(prose(p).child(why));
        return page().child(nothing.child(ask));
    }
    let mut body = page().child(pen.title(format!("“{query}”"), w, cx));
    if found.is_empty() && view.shelf.void_incomplete && matches!(found.void, Loaded::Failed(_)) {
        let as_a_website = super::website::offer(view, query, w, cx);
        let ask = agent::ask(view, query, as_a_website, w, cx);
        return body.children(pen.unread(&found.void, Part::Void, w, cx)).child(ask);
    }
    if !found.apps.is_empty() {
        let rows: Vec<_> = found
            .apps
            .into_iter()
            .map(|app| {
                let app = AppItem {
                    line: view.shelf.line_with_apps(app, query),
                    ..app.clone()
                };
                pen.app_row(&app, view, w, cx).mx_0().px_0().rounded_none()
            })
            .collect();
        body = body.child(
            stack(8.)
                .child(group_title("apps", "Apps", p))
                .child(lines(p).children(rows)),
        );
    }
    let unread = pen.unread(&found.void, Part::Void, w, cx);
    if found.packages.is_empty() && unread.is_none() {
        return body;
    }
    let rows: Vec<_> = found.packages.iter().map(|hit| package(hit, view, w, cx)).collect();
    let more = (found.more > 0).then(|| {
        pen.button("more", &Pen::plain("Show more", Act::ShowMore), w, cx)
            .self_start()
    });
    let packages = (!rows.is_empty()).then(|| {
        stack(8.)
            .child(pen.quiet("not-tested", Role::Label, NOT_TESTED))
            .children(pen.unread(&view.shelf.packages, Part::Packages, w, cx))
            .child(lines(p).children(rows))
            .children(more)
    });
    body.child(
        stack(8.)
            .child(group_title("packages", "Other Void packages", p))
            .children(unread)
            .children(packages),
    )
}

fn package(hit: &PackageHit<'_>, view: &View<'_>, w: &mut Window, cx: &mut App) -> Stateful<Div> {
    let pen = view.pen;
    let row = hit.row;
    let mut item = row.item();
    item.line = row.line_with_apps(&view.opened.query);
    if view.shelf.package(&row.name).is_some() {
        item.state = State::Installed;
    }
    let key = item.id.key();
    let end = package_end(&row.name, view.shelf);
    let version = (view.layout == Layout::Sidebar).then(|| {
        pen.aside(row.version.clone())
            .font(pen.p.mono.font())
            .text_size(pen.p.mono.px(11.))
    });
    pen.row(&key, item.spoken())
        .child(pen.package(&item, view.layout, w, cx))
        .children(version)
        .child(pen.row_end(&key, end, view.shelf, w, cx))
}
