// SPDX-License-Identifier: MIT

use super::parts::{group_title, muted, page, panel, stack, text};
use super::view::{Pen, View};
use crowbar_ui::Icon;
use crowbaros_software::model::act::{Act, Route, Tab};
use crowbaros_software::model::discover::{ANY_WEBSITE, EMPTY, WHAT_IT_GETS, groups, own_websites, web_apps};
use crowbaros_software::model::item::AppItem;
use crowbaros_software::model::website::ADD_A_WEBSITE;
use gpui::{App, Div, Role, Window, div, prelude::*, px};

pub(super) fn body(view: &View<'_>, only: Option<Tab>, w: &mut Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let choices = std::iter::once(None).chain(Tab::all().map(Some)).map(|tab| {
        let label = tab.map_or("All", Tab::label);
        (label.to_owned(), tab == only, Act::Go(Route::Discover(tab)))
    });
    let tabs = super::tabs::tabs(view, "Groups", choices.collect(), w, cx);
    let body = page().child(
        stack(12.)
            .children(pen.page_title(view.layout, "Discover", w, cx))
            .child(tabs),
    );
    let groups = match only {
        Some(Tab::WebApps) => return websites(view, body, w, cx),
        Some(Tab::Group(group)) => groups(view.shelf, Some(group)),
        None => groups(view.shelf, None),
    };
    if groups.is_empty() {
        return body.child(muted("no-apps", Role::Label, EMPTY, pen.p));
    }
    groups.into_iter().fold(body, |body, (group, apps)| {
        body.child(block(view, group.as_str(), group.label(), apps, w, cx))
    })
}

fn block(
    view: &View<'_>,
    id: &'static str,
    title: &'static str,
    apps: Vec<&AppItem>,
    w: &mut Window,
    cx: &mut App,
) -> Div {
    let p = view.pen.p;
    let rows: Vec<_> = apps.into_iter().map(|app| view.pen.app_row(app, view, w, cx)).collect();
    stack(8.).child(group_title(id, title, p)).child(
        div()
            .grid()
            .grid_cols(view.layout.columns(p, w))
            .gap_x(px(24.))
            .children(rows),
    )
}

fn websites(view: &View<'_>, body: Div, w: &mut Window, cx: &mut App) -> Div {
    let blocks = [
        ("own-websites", "Websites you added", own_websites(view.shelf)),
        ("web-apps", Tab::WebApps.label(), web_apps(view.shelf)),
    ];
    blocks
        .into_iter()
        .filter(|(.., apps)| !apps.is_empty())
        .fold(body.child(any_website(view, w, cx)), |body, (id, title, apps)| {
            body.child(block(view, id, title, apps, w, cx))
        })
}

fn any_website(view: &View<'_>, w: &Window, cx: &mut App) -> Div {
    let pen = view.pen;
    let p = pen.p;
    let words = super::parts::message(
        (Icon::Browser, p.text, 18.),
        text("any-website", Role::Heading, ANY_WEBSITE),
        text("what-it-gets", Role::Label, WHAT_IT_GETS),
        p,
    );
    let add = Pen::plain(ADD_A_WEBSITE, Act::Go(Route::Website));
    panel(p).child(
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(12.))
            .child(words.flex_1().min_w(p.grow(180.)))
            .child(pen.small("add-a-website", &add, w, cx)),
    )
}
