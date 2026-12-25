// SPDX-License-Identifier: MIT

use super::{
    Action, Key, Studio,
    controls::{Choice, Control, RADIUS, quiet, ringed, tabs},
    library::{Row, RowId},
};
use crowbar_theme::{Appearance, ThemeColors};
use crowbar_ui::{Icon, UiPalette, bind_activate, compact};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

pub(super) fn rows(s: &Studio) -> Vec<Row> {
    s.library.rows(s.session.iter().chain(&s.kept))
}

fn cursor(s: &Studio, rows: &[Row]) -> usize {
    rows.iter()
        .position(|row| s.library.cursor.as_ref() == Some(&row.id))
        .unwrap_or(0)
}

pub(super) fn focus_row(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
    let rows = rows(s);
    let at = cursor(s, &rows);
    match rows.get(at) {
        Some(row) => {
            s.library.cursor = Some(row.id.clone());
            s.library.scroll.scroll_to_item(at);
            s.focus_on(Key::Row(row.id.clone()), w, cx);
        }
        None => s.focus.focus(w, cx),
    }
}

fn list_key(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
    let rows = rows(s);
    if rows.is_empty() || event.keystroke.modifiers.modified() {
        return;
    }
    let searching = s.find.read(cx).focus_handle(cx).is_focused(w);
    let at = cursor(s, &rows);
    let next = match event.keystroke.key.as_str() {
        "down" if searching => at,
        _ if searching => return,
        "down" => (at + 1).min(rows.len() - 1),
        "up" => at.saturating_sub(1),
        "home" => 0,
        "end" => rows.len() - 1,
        "pagedown" => (at + 10).min(rows.len() - 1),
        "pageup" => at.saturating_sub(10),
        _ => return,
    };
    s.library.cursor = Some(rows[next].id.clone());
    focus_row(s, w, cx);
    cx.stop_propagation();
    cx.notify();
}

fn swatch(p: UiPalette, colors: &ThemeColors) -> Div {
    let parts = [colors.canvas, colors.surface_elevated, colors.text, colors.accent];
    div()
        .flex_none()
        .flex()
        .w(px(44.))
        .h(px(20.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(p.line))
        .children(parts.into_iter().enumerate().map(|(index, color)| {
            div()
                .flex_1()
                .h_full()
                .bg(rgb(color))
                .when(index == 0, |d| d.rounded_l(px(4.)))
                .when(index == 3, |d| d.rounded_r(px(4.)))
        }))
}

fn item(s: &mut Studio, row: &Row, stop: bool, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let hidden = s.library.shows_hidden;
    let shown = match (&s.session, &s.broken) {
        (Some(session), _) => Some(RowId::of(session)),
        (None, broken) => broken.clone().map(RowId::Theme),
    };
    let open = !hidden && shown.as_ref() == Some(&row.id);
    let active = !hidden && matches!(&row.id, RowId::Theme(id) if s.active.as_ref() == Some(id));
    let waits = matches!(&row.id, RowId::Theme(id) if s.desktop_waits(id));
    let focus = s.controls.handle(Key::Row(row.id.clone()), cx).tab_stop(stop);
    let focused = ringed(&focus, w);
    let mut facts = vec![row.tone.label()];
    if active {
        facts.push(if waits {
            "On the desktop, not yet as it is here"
        } else {
            "On the desktop"
        });
    }
    if row.edited && !hidden {
        facts.push("Edited");
    }
    if row.unsaved {
        facts.push("Unsaved changes");
    }
    let facts = facts.join(" · ");
    let tip = format!("{} · {facts}", row.name);
    let studio = cx.weak_entity();
    let id = row.id.clone();
    let tile = div()
        .id(ElementId::Name(format!("{:?}", row.id).into()))
        .role(Role::ListBoxOption)
        .aria_label(if hidden {
            format!("Restore {}", row.name)
        } else {
            row.name.clone()
        })
        .aria_value(facts)
        .aria_selected(open)
        .track_focus(&focus)
        .w_full()
        .h(p.grow(36.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(8.))
        .rounded(px(RADIUS))
        .border_2()
        .border_color(transparent_black())
        .cursor_pointer()
        .when(open, |d| d.bg(rgba(p.selection_bg())))
        .when(!open, |d| d.hover(move |d| d.bg(rgb(p.surface_elevated))))
        .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
        .child(swatch(p, &row.colors))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(open, |d| d.font_weight(p.interface.emphasis()))
                .child(row.name.clone()),
        )
        .when(hidden, |d| d.child(quiet(p, "Restore").flex_none()))
        .when(!hidden && row.unsaved, |d| {
            d.child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(compact::signal(p))),
            )
        })
        .when(!hidden && !row.unsaved && row.edited, |d| {
            d.child(p.icon(Icon::Pencil, p.muted, 14.).flex_none())
        })
        .when(active, |d| {
            d.child(p.icon(Icon::Check, compact::signal(p), 16.).flex_none())
        })
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
    bind_activate(tile, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::Choose(id.clone()), w, cx));
    })
}

fn heading(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let column = div().flex_none().flex().flex_col().gap(px(8.));
    if s.library.shows_hidden {
        let back = Control::leading(Key::Hidden, Icon::ArrowLeft, "Hidden themes", Action::Hidden(false))
            .help("Back to all themes")
            .shortcut("Esc");
        return column
            .child(back.draw(&mut s.controls, p, w, cx).px(px(6.)).justify_start())
            .child(
                quiet(
                    p,
                    "Shipped and installed themes you deleted. Choose one to bring it back.",
                )
                .px(px(8.)),
            );
    }
    let filters = [
        (None, "All", "All themes"),
        (Some(Appearance::Dark), "Dark", "Dark themes"),
        (Some(Appearance::Light), "Light", "Light themes"),
    ]
    .map(|(tone, label, name)| Choice {
        key: Key::Filter(tone),
        label,
        name,
        selected: s.library.tone == tone,
        help: None,
        action: Action::Filter(tone),
    });
    column
        .child(crowbar_ui::component_input(&s.find, w, cx).aria_label("Search themes"))
        .child(
            div()
                .px(px(8.))
                .child(tabs("Show themes", filters.into(), &mut s.controls, p, w, cx)),
        )
}

pub(super) fn view(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let rows = rows(s);
    let at = cursor(s, &rows);
    if !rows.is_empty() && std::mem::take(&mut s.library.reveal) {
        s.library.scroll.scroll_to_item(at);
    }
    let mut list = div()
        .id("themes")
        .role(Role::ListBox)
        .aria_label(if s.library.shows_hidden {
            "Hidden themes"
        } else {
            "Themes"
        })
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(&s.library.scroll);
    for (index, row) in rows.iter().enumerate() {
        list = list.child(item(s, row, index == at, w, cx));
    }
    if rows.is_empty() && s.library.read() {
        let text = if s.library.query.trim().is_empty() {
            "No themes here."
        } else {
            "No theme has this name."
        };
        list = list.child(quiet(p, text).p(px(8.)));
    }
    let hidden = s.library.hidden();
    let foot = (hidden > 0 && !s.library.shows_hidden).then(|| {
        Control::text(Key::Hidden, format!("Hidden themes ({hidden})"), Action::Hidden(true))
            .help("Bring back a theme you deleted")
            .draw(&mut s.controls, p, w, cx)
            .flex_none()
            .justify_start()
            .px(px(8.))
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted))
    });
    div()
        .flex_none()
        .w(px(s.layout.sidebar))
        .h_full()
        .track_focus(&s.library_focus)
        .on_key_down(cx.listener(list_key))
        .flex()
        .flex_col()
        .gap(px(8.))
        .px(px(12.))
        .pt(px(12.))
        .pb(px(8.))
        .bg(rgb(p.surface))
        .child(heading(s, w, cx))
        .child(list)
        .children(foot)
}

pub(super) fn drawer(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    div()
        .absolute()
        .inset_0()
        .flex()
        .child(view(s, w, cx).border_r_1().border_color(rgb(p.line)).occlude())
        .child(
            div()
                .id("drawer-scrim")
                .flex_1()
                .h_full()
                .occlude()
                .bg(rgba((p.canvas << 8) | 0xa0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, w, cx| s.execute(Action::Library, w, cx)),
                ),
        )
}
