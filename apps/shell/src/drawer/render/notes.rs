// SPDX-License-Identifier: MIT
use super::*;
use crate::composer::Composer;
use crate::drawer::focus::reveal_on_focus;
use crate::drawer::notes::NoteForm;
use crowbar_protocol::lever::{NoteKind, NoteSource};
use std::path::Path;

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

pub(super) fn field_box(focused: bool, p: Palette) -> Div {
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
    pub(super) folders: Vec<String>,
    pub(super) shortened: bool,
    pub(super) pick: fn(&mut AgentSurface, NoteKind, &mut Context<AgentSurface>),
}

pub(super) fn fields(
    surface: &AgentSurface,
    fields: Fields<'_>,
    p: Palette,
    window: &mut Window,
    cx: &mut Context<AgentSurface>,
) -> [Div; 3] {
    let Fields {
        form,
        scope,
        fill,
        folders,
        shortened,
        pick,
    } = fields;
    let group = |title: &'static str| {
        let title = line(title, p.muted, p).font_weight(FontWeight::SEMIBOLD);
        div().w_full().flex_none().flex().flex_col().gap(px(6.)).child(title)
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
        kinds = kinds.child(activate_button(
            reveal_on_focus(chip, &[&form.scroll], window, cx),
            move |this, _, cx| pick(this, kind, cx),
            cx,
        ));
    }
    let field = |name: &str, field: &Entity<Composer>, height: f32| {
        field_box(field.focus_handle(cx).is_focused(window), p)
            .min_h(p.grow(height))
            .py(px(6.))
            .flex()
            .child(field.clone())
            .child(surface.control(format!("{scope}-{name}"), false))
    };
    let hint = shortened.then(|| {
        line(
            "Only the first 4 KB fit in a note. Keep the part that matters.",
            p.muted,
            p,
        )
        .id("note-shortened")
        .role(Role::Status)
    });
    let typed = form.source.read(cx).text().trim().to_owned();
    let (says, ink) = match NoteSource::parse(&typed) {
        None if typed.is_empty() => (SOURCE_HELP.into(), p.muted),
        None => (SOURCE_HELP.into(), p.danger()),
        Some(NoteSource::Passage(..)) => (surface.note_source_name(&typed, cx), p.muted),
        Some(NoteSource::Web(_)) => ("Web address".into(), p.muted),
        Some(NoteSource::File(path)) if folders.iter().any(|folder| Path::new(path) == Path::new(folder)) => {
            ("This is the project folder. Choose a file in it.".into(), p.danger())
        }
        Some(NoteSource::File(path))
            if path.starts_with('/') && !folders.iter().any(|folder| Path::new(path).starts_with(folder)) =>
        {
            ("This file is not in the project".into(), p.danger())
        }
        Some(NoteSource::File(_)) => ("File in the project".to_owned(), p.muted),
    };
    let ink = crowbar_theme::ensure_contrast(ink, fill, 4.5);
    let help = line(says.clone(), ink, p)
        .id("note-source-says")
        .role(Role::Status)
        .aria_label(says);
    [
        group("Kind").child(kinds),
        group("Note").child(field("text", &form.text, 72.)).children(hint),
        group("Source").child(field("source", &form.source, 34.)).child(help),
    ]
}
