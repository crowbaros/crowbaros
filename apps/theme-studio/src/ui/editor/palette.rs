// SPDX-License-Identifier: MIT

use super::super::{
    Action, Key, Studio,
    controls::{Choice, heading, quiet, ringed, segments},
    picker,
};
use crowbar_theme::{Appearance, extract::Study, hex};
use crowbar_ui::{Icon, bind_activate, compact, scroll};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;

const SWATCH: f32 = 24.;

fn mood_name(study: Study) -> (&'static str, &'static str) {
    match study {
        Study::Natural => ("Natural", "The accent as it is"),
        Study::Muted => ("Muted", "Less color"),
        Study::Vivid => ("Vivid", "A stronger accent"),
        Study::Monochrome => ("Mono", "Shades of gray"),
    }
}

fn labelled(s: &Studio, label: &'static str, control: impl IntoElement) -> Div {
    let p = s.palette;
    if s.layout.content() < p.text_size().grow(280.) {
        return div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(quiet(p, label))
            .child(div().w_full().min_w_0().child(control));
    }
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(quiet(p, label).flex_none().w(p.grow(48.)))
        .child(div().flex_1().min_w_0().child(control))
}

fn accents(s: &mut Studio, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
    let p = s.palette;
    let Some(theme) = s.theme() else {
        return div().id("accents");
    };
    let samples = theme.accents();
    let chosen = theme.accent_sample();
    let shown = theme.colors().accent;
    let at = samples.iter().position(|&(sample, _)| sample == chosen);
    let count = samples.len();
    let ring = |selected: bool, focused: bool| {
        div()
            .size(px(SWATCH))
            .p(px(2.))
            .rounded_full()
            .border_2()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |d| d.border_color(rgb(p.line)))
            .when(selected, |d| d.border_color(rgb(p.text)))
            .when(focused, |d| d.border_dashed().border_color(rgb(p.focus)))
    };
    let mut row = div()
        .id("accents")
        .role(Role::RadioGroup)
        .aria_label("Accent")
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(2.));
    for (index, (sample, given)) in samples.into_iter().enumerate() {
        let color = given.rgb();
        let selected = at == Some(index);
        let focus = s
            .controls
            .handle(Key::Accent(index), cx)
            .tab_stop(index == at.unwrap_or(0));
        let focused = ringed(&focus, w);
        let studio = cx.weak_entity();
        let dot = ring(selected, focused)
            .id(("accent", index))
            .role(Role::RadioButton)
            .aria_label(format!("Accent {}", hex(color)))
            .aria_selected(selected)
            .aria_toggled(if selected { Toggled::True } else { Toggled::False })
            .track_focus(&focus)
            .child(compact::color_sample(p, color).size_full().rounded_full())
            .tooltip(move |w, cx| Tooltip::new(hex(color)).build(w, cx))
            .map(|d| scroll::target(d, focused));
        row = row.child(bind_activate(dot, true, move |w, cx| {
            let _ = studio.update(cx, |s, cx| s.execute(Action::Accent(sample), w, cx));
        }));
    }
    let open = s.picker.open == Some(None);
    let focus = s.controls.handle(Key::CustomAccent, cx);
    let focused = ringed(&focus, w);
    let studio = cx.weak_entity();
    let own = at.is_none().then_some(shown);
    let custom = ring(own.is_some() || open, focused)
        .id("custom-accent")
        .role(Role::Button)
        .aria_label("Custom accent")
        .aria_value(hex(shown))
        .aria_expanded(open)
        .track_focus(&focus)
        .flex()
        .items_center()
        .justify_center()
        .map(|d| match own {
            Some(color) => d.child(compact::color_sample(p, color).size_full().rounded_full()),
            None => d.bg(rgb(p.surface_elevated)).child(p.icon(Icon::Plus, p.text, 14.)),
        })
        .tooltip(|w, cx| Tooltip::new("Choose another accent").build(w, cx))
        .map(|d| scroll::target(d, focused));
    row.child(bind_activate(custom, true, move |w, cx| {
        let _ = studio.update(cx, |s, cx| s.execute(Action::Color(None), w, cx));
    }))
    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
        let Some(at) = (0..count).find(|&index| s.focused(&Key::Accent(index), w)) else {
            return;
        };
        let next = match event.keystroke.key.as_str() {
            "left" => at.saturating_sub(1),
            "right" => (at + 1).min(count - 1),
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        s.focus_on(Key::Accent(next), w, cx);
        cx.stop_propagation();
        cx.notify();
    }))
}

pub(super) fn view(s: &mut Studio, width: f32, w: &Window, cx: &mut Context<Studio>) -> Div {
    let p = s.palette;
    let Some(theme) = s.theme() else { return div() };
    let (tone, mood) = (theme.appearance(), theme.mood());
    let tones = Appearance::ALL
        .into_iter()
        .map(|choice| Choice {
            key: Key::Tone(choice),
            label: choice.label(),
            name: choice.label(),
            selected: tone == choice,
            help: Some("Switch between dark and light · Ctrl+L".into()),
            action: Action::Tone(choice),
        })
        .collect();
    let moods = Study::ALL
        .into_iter()
        .enumerate()
        .map(|(index, study)| {
            let (label, help) = mood_name(study);
            Choice {
                key: Key::Mood(study),
                label,
                name: study.label(),
                selected: mood == Some(study),
                help: Some(format!("{help} · Ctrl+{}", index + 1)),
                action: Action::Mood(study),
            }
        })
        .collect();
    let tones = segments("Tone", tones, &mut s.controls, p, w, cx).max_w(p.grow(280.));
    let moods = segments("Mood", moods, &mut s.controls, p, w, cx).max_w(p.grow(360.));
    let accents = accents(s, w, cx);
    let split = width >= p.text_size().grow(600.);
    let tone = labelled(s, "Tone", tones);
    let mood = labelled(s, "Mood", moods);
    let accent = labelled(s, "Accent", accents);
    let rows = if split {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().gap(px(24.)).child(tone.flex_1()).child(mood.flex_1()))
    } else {
        div().flex().flex_col().gap(px(8.)).child(tone).child(mood)
    };
    let picking = (s.picker.open == Some(None)).then(|| picker::view(s, None, width, w, cx));
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(heading(p, "Palette"))
        .child(rows.child(accent))
        .children(picking)
}
