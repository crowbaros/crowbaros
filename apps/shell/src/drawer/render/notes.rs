// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::focus::{reveal_group, track_picker_focus};
use crate::drawer::notes::NoteForm;
use crowbar_protocol::lever::{ForkMessage, NoteKind, NoteSource, ThreadSummary};

const SOURCE_HELP: &str = "A message link, a web address or a file in the project. Leave it empty for none.";

pub(super) fn line(text: impl Into<SharedString>, ink: u32, p: Palette) -> Div {
    div()
        .w_full()
        .flex_none()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(ink))
        .child(text.into())
}

fn heading(text: &'static str, p: Palette) -> Div {
    line(text, p.muted, p).font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn chip(id: String, label: &'static str, on: bool, fill: u32, p: Palette) -> Stateful<Div> {
    let shade = style::mix(fill, p.text, if on { 0.14 } else { 0.05 });
    div()
        .id(SharedString::from(id))
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .relative()
        .flex_none()
        .min_h(p.grow(26.))
        .px(px(9.))
        .flex()
        .items_center()
        .rounded(px(style::RADIUS_S))
        .border_1()
        .border_color(if on { rgb(p.focus).into() } else { transparent_black() })
        .bg(rgb(shade))
        .text_size(p.interface.px(style::SMALL))
        .when(on, |chip| chip.font_weight(FontWeight::SEMIBOLD))
        .text_color(rgb(crowbar_theme::ensure_contrast(p.text, shade, 4.5)))
        .cursor_pointer()
        .hover(gpui::Styled::underline)
        .focus(move |s| s.border_dashed().border_color(rgb(p.text)))
        .child(label)
}

fn message_name(point: crowbar_protocol::lever::ForkPoint) -> String {
    match point.message {
        ForkMessage::Reply => format!("Reply {}", point.turn),
        ForkMessage::Message | ForkMessage::Steer(_) => format!("Message {}", point.turn),
    }
}

pub(super) fn source_name(source: &str, threads: &[ThreadSummary]) -> String {
    match NoteSource::parse(source) {
        Some(NoteSource::Passage(thread, point)) => {
            let row = threads.iter().find(|row| row.thread == thread);
            let title = row.map_or_else(|| "a thread".into(), |row| rows::row_title_or_untitled(&row.title));
            format!("{} in {title}", message_name(point))
        }
        _ => source.to_owned(),
    }
}

fn field_box(focused: bool, p: Palette) -> Div {
    div()
        .relative()
        .w_full()
        .flex_none()
        .px(px(8.))
        .rounded(px(style::RADIUS_M))
        .bg(rgb(crowbar_theme::color::mix(p.canvas, p.text, 0.03)))
        .border_1()
        .border_color(rgb(if focused { p.focus } else { p.line }))
}

pub(super) struct Fields<'a> {
    pub(super) form: &'a NoteForm,
    pub(super) scope: &'static str,
    pub(super) fill: u32,
    pub(super) scroll: &'a ScrollHandle,
    pub(super) threads: &'a [ThreadSummary],
    pub(super) shortened: bool,
}

pub(super) fn fields(
    surface: &AgentSurface,
    fields: &Fields<'_>,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> Vec<AnyElement> {
    let Fields {
        form,
        scope,
        fill,
        scroll,
        threads,
        shortened,
    } = *fields;
    let group = |id: &str| {
        div()
            .id(SharedString::from(format!("{scope}-{id}")))
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
    };
    let mut kinds = div()
        .id(SharedString::from(format!("{scope}-kinds")))
        .role(Role::RadioGroup)
        .aria_label("Kind")
        .w_full()
        .flex()
        .flex_wrap()
        .gap(px(4.));
    for kind in NoteKind::ALL {
        let id = format!("{scope}-kind:{}", kind.as_str());
        let chip = chip(id.clone(), kind.label(), form.kind == kind, fill, p).child(surface.control(id, false));
        let (chip, focus) = track_picker_focus(chip, window, cx);
        kinds = kinds.child(activate_button(
            chip.when(focus.reveal, |chip| {
                chip.child(crate::drawer::focus::reveal_picker_row(&[scroll]))
            }),
            move |this, _, cx| this.pick_note_kind(kind, cx),
            cx,
        ));
    }
    let writing = form.text.focus_handle(cx).is_focused(window);
    let written = form.text.read(cx).text();
    let text = field_box(writing, p)
        .min_h(p.grow(72.))
        .py(px(6.))
        .flex()
        .child(form.text.clone())
        .child(surface.control(format!("{scope}-text"), false));
    let hint = shortened.then(|| {
        line(
            "Only the first 4 KB fit in a note. Keep the part that matters.",
            p.muted,
            p,
        )
        .id("note-shortened")
        .role(Role::Status)
    });
    let text = group("text-group").child(heading("Note", p)).child(text).children(hint);
    let naming = form.source.focus_handle(cx).is_focused(window);
    let typed = form.source.read(cx).text().trim().to_owned();
    let (says, ink) = match NoteSource::parse(&typed) {
        None if typed.is_empty() => (SOURCE_HELP.to_owned(), p.muted),
        None => (SOURCE_HELP.to_owned(), p.danger()),
        Some(NoteSource::Passage(..)) => (source_name(&typed, threads), p.muted),
        Some(NoteSource::Web(_)) => ("Web address".into(), p.muted),
        Some(NoteSource::File(_)) => ("File in the project".into(), p.muted),
    };
    let ink = crowbar_theme::ensure_contrast(ink, fill, 4.5);
    let source = group("source-group")
        .child(heading("Source", p))
        .child(
            field_box(naming, p)
                .h(p.grow(34.))
                .flex()
                .items_center()
                .child(div().flex_1().min_w_0().child(form.source.clone()))
                .child(surface.control(format!("{scope}-source"), false)),
        )
        .child(
            line(says.clone(), ink, p)
                .id("note-source-says")
                .role(Role::Status)
                .aria_label(says.clone()),
        );
    let lines = written.lines().count().to_string();
    vec![
        group("kind-group")
            .child(heading("Kind", p))
            .child(kinds)
            .into_any_element(),
        reveal_group(text, writing, &lines, scroll, window, cx).into_any_element(),
        reveal_group(source, naming, &says, scroll, window, cx).into_any_element(),
    ]
}
