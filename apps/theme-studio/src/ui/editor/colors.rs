// SPDX-License-Identifier: MIT

use super::super::{
    Action, Key, Studio,
    controls::{RADIUS, heading, quiet, ringed},
    picker,
};
use crowbar_theme::{
    ThemeColors,
    editing::{Group, Link, Role as Ink},
    hex,
};
use crowbar_ui::{bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

fn cell(s: &mut Studio, role: Ink, colors: &ThemeColors, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let color = role.rgb(colors);
    let slot = role.ansi_index();
    let open = s.picker.open == Some(Some(role));
    let link = s.theme().map_or(Link::Linked, |theme| theme.link(role));
    let focus = s
        .controls
        .handle(Key::Color(role), cx)
        .tab_stop(s.picker.cursor == role);
    let focused = ringed(&focus, w);
    let tip = (slot.is_some() && !open).then(|| format!("{} · {}", role.label(), hex(color)));
    let studio = cx.weak_entity();
    let frame = div()
        .id(ElementId::Name(format!("color-{role}").into()))
        .role(Role::Button)
        .aria_label(role.label())
        .aria_value(format!("{} · {}", hex(color), link.label()))
        .aria_description(role.usage())
        .aria_expanded(open)
        .track_focus(&focus)
        .min_w_0()
        .rounded(px(RADIUS))
        .border_2()
        .border_color(transparent_black())
        .cursor_pointer()
        .when(open, |d| d.bg(rgba(p.selection_bg())))
        .when(!open, |d| d.hover(move |d| d.bg(rgb(p.surface))))
        .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
        .when_some(tip, |d, tip| {
            d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        })
        .map(|d| scroll::target(d, focused));
    let tile = if slot.is_some() {
        frame
            .flex_1()
            .p(px(2.))
            .child(compact::color_sample(p, color).w_full().h(px(28.)).rounded(px(5.)))
    } else {
        frame
            .flex_1()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(p.grow(44.))
            .px(px(6.))
            .child(
                compact::color_sample(p, color)
                    .size(px(28.))
                    .flex_none()
                    .rounded(px(6.)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().line_height(p.interface.line(18.)).child(role.label()))
                    .child(
                        quiet(p, hex(color))
                            .font(p.mono.font())
                            .text_size(p.mono.px(11.))
                            .line_height(p.mono.line(14.)),
                    ),
            )
    };
    bind_activate(tile, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::Color(Some(role)), w, cx));
    })
}

fn group(s: &mut Studio, group: Group, colors: &ThemeColors, width: f32, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let columns = picker::columns(group);
    let roles: Vec<_> = group.roles().collect();
    let mut body = div().flex().flex_col();
    for row in roles.chunks(columns) {
        let mut line = div().flex().gap(px(if columns > 2 { 0. } else { 4. }));
        for &role in row {
            line = line.child(cell(s, role, colors, w, cx));
        }
        for _ in row.len()..columns {
            line = line.child(div().flex_1());
        }
        body = body.child(line);
        if let Some(Some(role)) = s.picker.open
            && row.contains(&role)
        {
            body = body.child(picker::view(s, Some(role), width, w, cx));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(quiet(p, group.label()))
        .child(body.mx(px(if columns > 2 { -4. } else { -8. })))
}

pub(super) fn view(s: &mut Studio, width: f32, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(session) = &s.session else { return div() };
    let colors = session.theme.colors();
    let columns = s.layout.columns();
    let gap = 32.;
    let each = (width - gap * (columns - 1) as f32) / columns as f32;
    let sides: Vec<&[Group]> = if columns == 1 {
        vec![&picker::GROUPS]
    } else {
        vec![&picker::GROUPS[..3], &picker::GROUPS[3..]]
    };
    let mut row = div().flex().items_start().gap(px(gap));
    for groups in sides {
        let mut column = div().w(px(each)).flex_none().flex().flex_col().gap(px(20.));
        for &one in groups {
            column = column.child(group(s, one, &colors, each, w, cx));
        }
        row = row.child(column);
    }
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .on_key_down(cx.listener(picker::cell_key))
        .child(heading(p, "Colors").pb(px(4.)))
        .child(row)
}
