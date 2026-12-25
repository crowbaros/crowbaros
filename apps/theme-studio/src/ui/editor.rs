// SPDX-License-Identifier: MIT

mod colors;
mod left;
mod palette;
mod wallpapers;

pub(super) use left::{fetch as fetch_left, join as join_downloads, stop as stop_left};

use super::{
    Action, Key, Studio,
    controls::{Control, RADIUS, quiet, status},
    topbar,
};
use crowbar_ui::{Icon, scroll};
use gpui::{prelude::*, *};

fn import_report(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Div> {
    let p = s.palette;
    let open = s.shows_report;
    let session = s.session.as_ref()?;
    let report = session.report.as_ref()?;
    let rows: Vec<_> = report
        .rows()
        .into_iter()
        .map(|(label, text)| (label, text.to_owned()))
        .collect();
    let source = report.sourced().map(|source| match source.license {
        "" => source.project.to_owned(),
        license => format!("{license} · {}", source.project),
    });
    let source = source.or_else(|| Some(rows.first()?.1.clone()))?;
    let icon = if open { Icon::ChevronDown } else { Icon::ChevronRight };
    let toggle = Control::leading(Key::Report, icon, "What was imported", Action::Report).follow();
    let head = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            toggle
                .draw(&mut s.controls, p, w, cx)
                .aria_expanded(open)
                .ml(px(-8.))
                .px(px(6.)),
        )
        .when(!open, |d| d.child(quiet(p, source).flex_1().min_w_0().truncate()));
    let details = open.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(RADIUS + 2.))
            .bg(rgb(p.surface))
            .children(rows.into_iter().map(|(label, text)| {
                div()
                    .flex()
                    .gap(px(12.))
                    .child(quiet(p, label).w(p.grow(64.)).flex_none())
                    .child(status(label, p, text).flex_1().text_size(p.interface.px(12.)))
            }))
    });
    Some(div().flex().flex_col().gap(px(4.)).child(head).children(details))
}

pub(super) fn view(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let width = s.layout.content();
    let margin = s.layout.margin();
    let body = div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .when(s.layout.compact(), |d| {
            d.child(
                topbar::name_field(s, w, cx)
                    .max_w_full()
                    .ml(px(-10.))
                    .bg(rgb(p.surface)),
            )
        })
        .children(import_report(s, w, cx))
        .child(wallpapers::view(s, width, w, cx))
        .child(palette::view(s, width, w, cx))
        .child(colors::view(s, width, w, cx));
    let column = div()
        .w(px(width))
        .pt(px(if s.layout.low() { 8. } else { 16. }))
        .pb(px(32.))
        .child(body);
    scroll::follow(
        div().w_full().px(px(margin)).child(column),
        &s.editor_scroll,
        !s.scrolling,
        Some(&s.focus),
    )
    .id("editor")
    .w(px(s.layout.editor))
    .flex_none()
    .h_full()
    .overflow_y_scroll()
    .track_scroll(&s.editor_scroll)
    .on_scroll(cx.listener(|s, _, _, _| {
        s.scrolling = true;
        s.picker.reveal = false;
    }))
}
