// SPDX-License-Identifier: MIT

use super::super::{
    Action, Key, Studio,
    controls::{Choice, Control, RADIUS, quiet, ringed, segments},
};
use super::{Target, color};
use crowbar_theme::{
    editing::{ColorFormat, ColorPlan, ContrastTargets, Link, ramp},
    hex,
};
use crowbar_ui::{Icon, bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

fn shades(s: &mut Studio, value: u32, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let shades = ramp(value);
    let count = shades.len();
    let at = (0..count)
        .find(|&index| s.focused(&Key::Shade(index), w))
        .unwrap_or(count / 2);
    let mut row = div()
        .id("shades")
        .role(Role::Group)
        .aria_label("Lighter and darker")
        .mx(px(-4.))
        .flex();
    for (index, shade) in shades.into_iter().enumerate() {
        let focus = s.controls.handle(Key::Shade(index), cx).tab_stop(index == at);
        let focused = ringed(&focus, w);
        let name = hex(shade);
        let studio = cx.weak_entity();
        let tile = div()
            .id(("shade", index))
            .role(Role::Button)
            .aria_label(format!("Use {name}"))
            .track_focus(&focus)
            .flex_1()
            .min_w_0()
            .h(px(28.))
            .p(px(2.))
            .rounded(px(6.))
            .border_2()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |d| d.border_color(rgb(p.line)))
            .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
            .child(compact::color_sample(p, shade).size_full().rounded(px(3.)))
            .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
            .map(|d| scroll::target(d, focused));
        row = row.child(bind_activate(tile, true, move |w, cx| {
            let _ = studio.update(cx, |s, cx| s.execute(Action::Shade(index), w, cx));
        }));
    }
    row.on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
        let Some(at) = (0..count).find(|&index| s.focused(&Key::Shade(index), w)) else {
            return;
        };
        let next = match event.keystroke.key.as_str() {
            "left" => at.saturating_sub(1),
            "right" => (at + 1).min(count - 1),
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        s.focus_on(Key::Shade(next), w, cx);
        cx.stop_propagation();
        cx.notify();
    }))
}

fn field(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let text = s.picker.field.read(cx).value();
    let focused = s.picker.field.read(cx).focus_handle(cx).is_focused(w);
    let problem = s.picker.format.parse(&text).err();
    let note = match problem {
        Some(_) => Some((s.picker.format.hint(), p.danger)),
        None if s.picker.reduced => Some(("Made less vivid to fit the display.", p.muted)),
        None => None,
    };
    let sample = Control::icon(Key::Sample, Icon::Sample, "Pick from the wallpaper", Action::Sample).follow();
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font(p.mono.font())
                        .child(crowbar_ui::component_input(&s.picker.field, w, cx).aria_label("Color value")),
                )
                .child(sample.draw(&mut s.controls, p, w, cx)),
        )
        .children(note.map(|(text, ink)| {
            quiet(p, text)
                .id("color-note")
                .role(Role::Status)
                .aria_label(text)
                .text_color(rgb(ink))
        }))
        .map(|d| scroll::target(d, focused))
}

fn formats(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let choices = ColorFormat::ALL
        .into_iter()
        .enumerate()
        .map(|(index, format)| Choice {
            key: Key::Format(format),
            label: format.label(),
            name: format.label(),
            selected: s.picker.format == format,
            help: Some(format!("{} · Ctrl+{}", format.label(), index + 1)),
            action: Action::Format(format),
        })
        .collect();
    segments("Color format", choices, &mut s.controls, p, w, cx).bg(rgb(p.canvas))
}

pub(in crate::ui) fn view(
    s: &mut Studio,
    target: Target,
    width: f32,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Stateful<Div> {
    let p = s.palette;
    let Some(theme) = s.session.as_ref().map(|session| &session.theme) else {
        return div().id("picker");
    };
    let value = color(theme, target);
    let vision = s.preview.vision;
    let colors = theme.colors();
    let (name, usage) = target.map_or(("Starting accent", "The palette grows from this color"), |role| {
        (role.label(), role.usage())
    });
    let targets = match target {
        Some(role) => theme.contrast_targets(role, vision),
        None if theme.mood().is_some() => ContrastTargets::accent(&colors),
        None => theme.contrast_targets(super::Ink::Accent, vision),
    };
    let source = target.and_then(|role| ColorPlan::default().follows(role));
    let custom = target.is_some_and(|role| theme.link(role) == Link::Custom);
    let split = width >= p.text_size().grow(460.);
    let follow = source.map(|source| {
        if custom {
            Control::text(Key::Follow, format!("Follow {}", source.label()), Action::Follow)
                .follow()
                .help(format!("Let it change with {} again", source.label()))
                .draw(&mut s.controls, p, w, cx)
                .h(p.grow(24.))
                .px(px(6.))
                .text_size(p.interface.px(12.))
                .into_any_element()
        } else {
            quiet(p, format!("Follows {}", source.label())).into_any_element()
        }
    });
    let wheel = s
        .picker
        .wheel
        .inline(value, targets, p, w, cx.listener(Studio::pick_color));
    let wheel = div()
        .id("picker-wheel")
        .child(wheel)
        .tooltip(|w, cx| Tooltip::new("The line marks where colors start to pass contrast").build(w, cx));
    let close = Control::icon(Key::ClosePicker, Icon::Close, "Close", Action::ClosePicker)
        .shortcut("Esc")
        .follow();
    let fields = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_w_0()
        .when(split, |d| d.w(px(width * 0.44)).flex_none())
        .child(formats(s, w, cx))
        .child(field(s, w, cx))
        .child(shades(s, value, w, cx));
    div()
        .id("picker")
        .role(Role::Group)
        .aria_label(format!("Edit {name}"))
        .w_full()
        .my(px(4.))
        .p(px(12.))
        .rounded(px(RADIUS + 2.))
        .bg(rgb(p.surface))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(p.interface.emphasis()).child(name))
                        .child(quiet(p, usage).truncate()),
                )
                .children(follow)
                .child(close.draw(&mut s.controls, p, w, cx).size(p.grow(28.))),
        )
        .child(
            div()
                .flex()
                .gap(px(12.))
                .when(!split, |d| d.flex_col().gap(px(8.)))
                .child(div().min_w_0().when(split, Styled::flex_1).child(wheel))
                .child(fields),
        )
        .map(|d| scroll::target(d, s.picker.reveal))
}
