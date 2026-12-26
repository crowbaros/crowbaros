// SPDX-License-Identifier: MIT

use super::parts::{group_title, muted, page, stack};
use super::view::View;
use crowbar_actions::vendor_apps::recipe::Group;
use crowbaros_software::model::act::{Act, Route};
use crowbaros_software::model::discover::{EMPTY, groups};
use gpui::{App, Div, Role, Window, div, prelude::*, px};

pub(super) fn body(view: &View<'_>, only: Option<Group>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let choices = std::iter::once(None).chain(Group::ALL.map(Some)).map(|group| {
        let label = group.map_or("All", Group::label);
        (label.to_owned(), group == only, Act::Go(Route::Discover(group)))
    });
    let tabs = super::tabs::tabs(view, "Groups", choices.collect(), w, cx);
    let mut body = page().child(
        stack(12.)
            .children(pen.page_title(view.layout, "Discover", w, cx))
            .child(tabs),
    );
    let groups = groups(view.shelf, only);
    if groups.is_empty() {
        return body.child(muted("no-apps", Role::Label, EMPTY, pen.p));
    }
    for (group, apps) in groups {
        let rows: Vec<_> = apps.into_iter().map(|app| pen.app_row(app, view, w, cx)).collect();
        body = body.child(
            stack(8.)
                .child(group_title(group.as_str(), group.label(), pen.p))
                .child(
                    div()
                        .grid()
                        .grid_cols(view.layout.columns(pen.p, w))
                        .gap_x(px(24.))
                        .children(rows),
                ),
        );
    }
    body
}
