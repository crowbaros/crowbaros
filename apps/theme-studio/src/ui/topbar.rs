// SPDX-License-Identifier: MIT

use super::{
    Action, Key, Page, Studio, WorkingTheme,
    controls::{Choice, Control, Look, RADIUS, status, tabs},
    menu,
};
use crowbar_ui::{Icon, UiPalette, window_controls};
use gpui::{prelude::*, *};
use gpui_component::{input::Input, tooltip::Tooltip};

fn opener(s: &mut Studio, key: Key, right: bool, control: Control, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let open = s.menu.as_ref().is_some_and(|menu| menu.opener == key);
    let menu = menu::anchored(s, &key, right, w, cx);
    let button = control.tips(!open).draw(&mut s.controls, p, w, cx).aria_expanded(open);
    let place = div()
        .absolute()
        .bottom_0()
        .map(|d| if right { d.right_0() } else { d.left_0() });
    div().flex_none().relative().child(button).child(place.children(menu))
}

pub(super) fn with_menu(s: &mut Studio, key: Key, control: Control, w: &Window, cx: &mut Context<Studio>) -> Div {
    opener(s, key, true, control, w, cx)
}

pub(super) fn name_field(s: &Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let focus = s.name.read(cx).focus_handle(cx);
    let focused = focus.is_focused(w);
    let enabled = s.takes_edits() && s.page.is_none();
    let name = s.name.read(cx).value();
    let frame = div()
        .flex_1()
        .min_w(px(48.))
        .max_w(p.grow(320.))
        .h(p.grow(32.))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    if focused {
        return frame.border_color(rgb(p.focus)).bg(rgb(p.canvas)).child(
            Input::new(&s.name)
                .appearance(false)
                .focus_bordered(false)
                .px(px(8.))
                .text_size(p.interface.px(15.))
                .font_weight(p.interface.emphasis())
                .aria_label("Theme name")
                .disabled(!enabled),
        );
    }
    let shown = if name.is_empty() {
        "Name this theme".into()
    } else {
        name.clone()
    };
    let tip = shown.clone();
    let still = div()
        .id("theme-name")
        .role(Role::TextInput)
        .aria_label("Theme name")
        .aria_value(name.clone())
        .aria_disabled(!enabled)
        .size_full()
        .px(px(8.))
        .flex()
        .items_center()
        .text_size(p.interface.px(15.))
        .font_weight(p.interface.emphasis())
        .when(name.is_empty(), |d| d.text_color(rgb(p.muted)))
        .child(div().min_w_0().truncate().child(shown))
        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        .when(enabled, |d| {
            d.track_focus(&focus.tab_stop(true))
                .cursor_text()
                .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.select_name(w, cx)))
        });
    frame
        .border_color(transparent_black())
        .when(enabled, |d| d.hover(move |d| d.border_color(rgb(p.line))))
        .child(still)
}

fn page_title(s: &Studio) -> &'static str {
    match &s.page {
        Some(Page::Import(_)) => "Import a theme",
        Some(Page::Export(_)) => "Export",
        Some(Page::Generation(_)) => "Generate a wallpaper",
        Some(Page::Versions(_)) => "Versions",
        Some(Page::Gallery(_)) => "Your wallpapers",
        None => "",
    }
}

fn leading(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let roomy = s.layout.roomy();
    let row = div().flex().flex_none().items_center().gap(px(2.));
    if s.page.is_some() {
        let back = Control::leading(Key::Back, Icon::ArrowLeft, "Back", Action::Back).shortcut("Esc");
        return row.child(back.draw(&mut s.controls, p, w, cx).px(px(8.)));
    }
    let shown = s.layout.docked || s.drawer;
    let toggle = Control::icon(
        Key::Library,
        Icon::List,
        if shown { "Hide the library" } else { "Show the library" },
        Action::Library,
    )
    .shortcut("Ctrl+B");
    let menu = Action::Menu(Key::New);
    let new = if roomy {
        Control::leading(Key::New, Icon::Plus, "New theme", menu)
    } else {
        Control::icon(Key::New, Icon::Plus, "New theme", menu)
    };
    let row = row
        .child(toggle.draw(&mut s.controls, p, w, cx).aria_expanded(shown))
        .child(opener(s, Key::New, false, new, w, cx));
    if !roomy {
        return row;
    }
    let import = Control::text(Key::Import, "Import", Action::Import).shortcut("Ctrl+P");
    row.child(import.draw(&mut s.controls, p, w, cx))
}

fn applied_mark(s: &mut Studio, brief: bool, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let tip = if s.pinned() {
        "The desktop shows this theme with your pinned wallpaper"
    } else if s.left_alone().is_some() {
        "The desktop shows this theme with another wallpaper"
    } else {
        "The desktop shows this theme"
    };
    let focus = s.controls.handle(Key::Apply, cx);
    div()
        .id("applied")
        .role(Role::Button)
        .aria_label("Applied")
        .aria_disabled(true)
        .track_focus(&focus)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(p.grow(32.))
        .px(px(8.))
        .rounded(px(RADIUS))
        .border_2()
        .border_color(transparent_black())
        .when(focus.is_focused(w), |d| d.border_dashed().border_color(rgb(p.focus)))
        .text_color(rgb(p.muted))
        .child(p.icon(Icon::Check, p.muted, 16.).flex_none())
        .when(!brief, |d| d.child("Applied"))
        .tooltip(move |w, cx| Tooltip::new(tip).build(w, cx))
}

fn trailing(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let row = div().flex().flex_none().items_center().gap(px(4.));
    if s.page.is_some() {
        return row;
    }
    let more = Control::icon(Key::More, Icon::More, "Theme actions", Action::Menu(Key::More));
    let Some(session) = &s.session else {
        return if s.broken.is_some() {
            row.child(opener(s, Key::More, true, more, w, cx))
        } else {
            row
        };
    };
    let tight = s.layout.narrower_than(640.);
    let tiny = s.layout.narrower_than(400.);
    let (dirty, new, stale) = (session.dirty(), session.is_new(), s.superseded());
    let steps = session.holds_steps();
    if stale {
        let copy = Control::text(
            Key::EditCopy,
            if tight { "Copy" } else { "Edit a copy" },
            Action::Duplicate,
        )
        .look(Look::Primary)
        .help("Keep your edits as a new theme");
        let discard = if tight {
            Control::icon(Key::Latest, Icon::Trash, "Discard edits", Action::Latest)
        } else {
            Control::text(Key::Latest, "Discard edits", Action::Latest).help("Give up your edits of this theme")
        };
        return row
            .when(steps, |d| d.child(discard.draw(&mut s.controls, p, w, cx)))
            .child(copy.draw(&mut s.controls, p, w, cx));
    }
    let applied = s.is_applied();
    let ready = !session.loading;
    let revert = if new { "Discard" } else { "Revert" };
    let (undo, redo) = (session.can_step(true), session.can_step(false));
    let mut row = row;
    if (undo || redo) && !tight {
        for (key, icon, name, shortcut, action, enabled) in [
            (Key::Undo, Icon::Undo, "Undo", "Ctrl+Z", Action::Undo, undo),
            (Key::Redo, Icon::Redo, "Redo", "Ctrl+Shift+Z", Action::Redo, redo),
        ] {
            let control = Control::icon(key, icon, name, action)
                .shortcut(shortcut)
                .enabled(enabled);
            row = row.child(control.draw(&mut s.controls, p, w, cx));
        }
    }
    if dirty && !tight {
        let control = Control::text(Key::Revert, revert, Action::Revert).help(if new {
            "Drop this new theme"
        } else {
            "Go back to what is saved"
        });
        row = row.child(control.draw(&mut s.controls, p, w, cx));
    }
    if dirty && !tiny {
        let save = Control::text(Key::Save, "Save", Action::Save)
            .look(Look::Tinted)
            .help("Save without changing the desktop")
            .shortcut("Ctrl+S");
        row = row.child(save.draw(&mut s.controls, p, w, cx));
    }
    let apply = if applied {
        applied_mark(s, tiny, w, cx)
    } else {
        Control::text(Key::Apply, "Apply", Action::Apply)
            .look(Look::Primary)
            .enabled(ready)
            .help(if dirty {
                "Save and show it on the desktop"
            } else {
                "Show it on the desktop"
            })
            .shortcut("Ctrl+Shift+A")
            .draw(&mut s.controls, p, w, cx)
            .when(tiny, |d| d.px(px(8.)))
    };
    row = row.child(apply);
    row.child(opener(s, Key::More, true, more, w, cx))
}

pub(super) fn bar(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) -> impl IntoElement + use<> {
    let p = s.palette;
    let leading = leading(s, w, cx);
    let docked = s.layout.docked && s.page.is_none();
    let leading = leading.when(docked, |d| d.w(px(s.layout.sidebar - 24.)));
    let tiny = s.layout.narrower_than(260.);
    let trailing = trailing(s, w, cx).when(tiny, |d| d.mr(px(-10.)));
    let message = (!s.error && !s.message.is_empty()).then(|| s.message.clone());
    let content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(12.))
        .map(|d| {
            if s.page.is_some() {
                d.child(
                    div()
                        .id("page-title")
                        .role(Role::Heading)
                        .aria_label(page_title(s))
                        .truncate()
                        .text_size(p.interface.px(15.))
                        .child(page_title(s)),
                )
            } else if s.session.is_some() && !s.layout.compact() {
                d.child(name_field(s, w, cx).when(docked, |d| d.ml(px(8.))))
            } else if s.session.is_some() {
                d
            } else {
                let broken = s.broken.as_ref().and_then(|id| s.library.entry(id));
                let title = broken.map_or("Theme Studio", |entry| entry.theme.name.as_str());
                d.child(
                    div()
                        .px(px(10.))
                        .when(docked, |d| d.ml(px(8.)))
                        .truncate()
                        .text_size(p.interface.px(15.))
                        .font_weight(p.interface.emphasis())
                        .child(title.to_owned()),
                )
            }
        })
        .children(message.map(|text| {
            let tip = text.clone();
            status("message", p, text)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .flex_1()
                .truncate()
                .text_size(p.interface.px(12.))
                .font_weight(FontWeight::NORMAL)
                .text_color(rgb(p.muted))
        }));
    let buttons = window_controls(p, w, {
        let studio = cx.weak_entity();
        move |w, cx| {
            let _ = studio.update(cx, |s, cx| s.execute(Action::Close, w, cx));
        }
    })
    .focus(&s.window_controls);
    crowbar_ui::titlebar("Theme Studio", buttons, p)
        .leading(leading)
        .title_content(content)
        .trailing(trailing)
}

fn strip(p: UiPalette, icon: Icon, ink: u32, text: String) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(12.))
        .px(px(16.))
        .py(px(8.))
        .bg(rgb(p.surface_elevated))
        .child(p.icon(icon, ink, 16.).flex_none())
        .child(status("notice", p, text).flex_1())
}

pub(super) fn notice(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Option<Stateful<Div>> {
    let p = s.palette;
    if s.error && !s.message.is_empty() {
        let close = Control::icon(Key::Dismiss, Icon::Close, "Dismiss", Action::Dismiss).shortcut("Esc");
        let strip = strip(p, Icon::Info, p.danger, s.message.clone())
            .child(close.draw(&mut s.controls, p, w, cx).size(p.grow(28.)));
        let height = p.grow(if s.layout.low() { 60. } else { 160. });
        return Some(
            div()
                .id("notice-strip")
                .flex_none()
                .max_h(height)
                .overflow_y_scroll()
                .child(strip),
        );
    }
    let id = s.theme().and_then(WorkingTheme::id);
    let text = if id.is_some_and(|id| s.library.entry(id).is_some()) {
        "This theme changed somewhere else. Edit a copy to keep your edits, or discard them to open the latest."
    } else {
        "This theme was deleted somewhere else. Edit a copy to keep your edits, or discard them."
    };
    let waits = s.session.as_ref().is_some_and(super::session::Session::holds_steps);
    (s.page.is_none() && waits && s.superseded()).then(|| {
        div()
            .id("notice-strip")
            .flex_none()
            .child(strip(p, Icon::Info, p.warning, text.to_owned()))
    })
}

pub(super) fn panes(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let preview = s.shows_preview || s.picker.sampler.is_some();
    let choices = [("Edit", false), ("Preview", true)]
        .map(|(label, pane)| Choice {
            key: Key::Pane(pane),
            label,
            name: label,
            selected: pane == preview,
            help: None,
            action: Action::Pane(pane),
        })
        .into();
    div()
        .flex_none()
        .px(px(s.layout.margin()))
        .pt(px(if s.layout.low() { 0. } else { 8. }))
        .pb(px(4.))
        .child(tabs("View", choices, &mut s.controls, p, w, cx))
}
