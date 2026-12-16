// SPDX-License-Identifier: MIT

mod cursors;

use super::{
    AppearanceState, Palette, Settings,
    editor::{self, Editor},
    tab_focus, toggled,
};
use crate::pages::choices::{Field, Rows};
use crowbar_actions::fulcrum::FulcrumBridge;
use crowbar_theme::{
    icons::{FolderColor, IconEdits, Reset, ResolvedIcons, Treatment},
    personalization::Source,
};
use crowbar_ui::{Icon, compact::focus_ring, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

pub(super) struct Controls {
    sample: FocusHandle,
    treatment: Field,
    folder: Field,
    lock: FocusHandle,
    cursors: cursors::Controls,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            sample: cx.focus_handle(),
            treatment: Field::new("Icon treatment", cx),
            folder: Field::new("Folder color", cx),
            lock: tab_focus(cx),
            cursors: cursors::Controls::new(cx),
        }
    }

    pub(super) fn open(
        &mut self,
        focus_cursor: bool,
        bridge: Arc<dyn FulcrumBridge>,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) {
        self.cursors.check_support(bridge, cx);
        if focus_cursor {
            self.cursors.focus(window, cx);
        } else {
            self.treatment.focus(window, cx);
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.treatment.is_focused(window)
            || self.folder.is_focused(window)
            || self.lock.is_focused(window)
            || self.sample.is_focused(window)
            || self.cursors.focused(window)
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>) -> Div {
        let tools = &editor.tools;
        let p = tools.palette;
        let icons = editor.state.icons();
        let resolved = icons.resolve(editor.state.displayed().studio);
        let locked = icons.locked.is_some();
        let width = super::content_width(tools.window);
        let stack = width < 568.;
        let fields = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .when(stack, |d| d.flex_none().w_full())
            .child(choice(
                &editor.rows,
                &self.treatment,
                icons.adjustment.treatment,
                &Treatment::ALL,
                |treatment| {
                    let mut sample = p;
                    sample.icons.treatment = treatment;
                    sample.icon(Icon::Settings, p.text, 18.)
                },
                |state, treatment| {
                    state.edit_icons(IconEdits {
                        treatment,
                        reset: Some(Reset::Treatment),
                        ..Default::default()
                    });
                },
            ))
            .child(choice(
                &editor.rows,
                &self.folder,
                icons.adjustment.folder,
                &FolderColor::ALL,
                |color| p.icon(Icon::Folder, p.folder_ink(color), 18.),
                |state, folder| {
                    state.edit_icons(IconEdits {
                        folder,
                        reset: Some(Reset::Folder),
                        ..Default::default()
                    });
                },
            ))
            .child(
                div().flex().child(
                    tools
                        .link(
                            "lock-icons",
                            &self.lock,
                            "Lock icons",
                            editor.editable,
                            move |this, w, cx| {
                                let inspector = &mut this.pages.appearance.inspector;
                                inspector.choices.hide();
                                w.focus(&inspector.icons.lock, cx);
                                editor::edit(this, cx, |state| {
                                    state.edit_icons(IconEdits {
                                        lock: Some(!locked),
                                        ..Default::default()
                                    });
                                });
                            },
                        )
                        .role(Role::Switch)
                        .aria_description("Keep the icon treatment and folder color across themes.")
                        .aria_toggled(toggled(locked))
                        .bg(gpui::transparent_black())
                        .gap_2()
                        .child(toggle_pill(locked, p)),
                ),
            )
            .when(locked, |d| {
                d.child(note(
                    p,
                    "icon-lock-hint",
                    "Unlock icons to use this theme’s choices.".into(),
                ))
            })
            .when(resolved.folder.source == Source::Studio, |d| {
                d.child(note(
                    p,
                    "icon-studio-hint",
                    format!(
                        "Studio Mode uses neutral folders and keeps {:?}.",
                        resolved.folder.choice
                    ),
                ))
            });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .when(stack, Styled::p_2)
            .bg(rgb(p.surface))
            .rounded(px(10.))
            .child(editor.heading("Icons & cursors"))
            .child(
                div()
                    .id("icon-details")
                    .role(Role::Group)
                    .aria_label("Icon details")
                    .track_focus(editor.reader)
                    .flex()
                    .gap_4()
                    .when(stack, |d| d.flex_col().gap_2())
                    .child(self.preview(editor, resolved, width, stack))
                    .child(fields),
            )
            .child(self.cursors.render(editor, width, stack))
    }

    fn preview(&self, editor: &Editor<'_, '_>, icons: ResolvedIcons, width: f32, stack: bool) -> Div {
        let p = editor.tools.palette;
        let window = editor.tools.window;
        let focus = self
            .sample
            .clone()
            .tab_stop(stack || crate::layout::Layout::short(window));
        let small = width < 280. || crate::layout::Layout::short(window);
        let size = if small { 18. } else { 30. };
        let pair = format!("{:?} · {:?}", icons.treatment.value, icons.folder.value);
        let caption = format!("{pair} folders");
        let detail = if icons.treatment.source == icons.folder.source {
            icons.treatment.source.label().to_owned()
        } else {
            format!(
                "Icons: {} · Folders: {}",
                icons.treatment.source.label(),
                icons.folder.source.label()
            )
        };
        let sample = div()
            .id("icon-preview")
            .debug_selector(|| "Icon sample".into())
            .role(Role::Group)
            .aria_label(format!("Icon preview: {caption}"))
            .aria_description(detail.clone())
            .track_focus(&focus)
            .map(|d| crate::scroll::target(d, focus.is_focused(window)))
            .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                focus_ring(d, p)
            })
            .bg(rgb(p.canvas))
            .rounded(px(7.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .py_4()
            .when(small, |d| d.py(px(2.)).gap(px(2.)))
            .child(div().flex().items_center().gap(px(size * 0.55)).children(
                [Icon::Folder, Icon::Downloads, Icon::Settings, Icon::Terminal].map(|icon| {
                    let ink = if matches!(icon, Icon::Folder | Icon::Downloads) {
                        p.icons.folder
                    } else {
                        p.text
                    };
                    p.icon(icon, ink, size)
                }),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(if small { 7. } else { 15. }))
                    .children(
                        [
                            Icon::Wifi,
                            Icon::Muted,
                            Icon::Bluetooth,
                            Icon::Search,
                            Icon::Copy,
                            Icon::Trash,
                        ]
                        .map(|icon| p.icon(icon, p.text, if small { 14. } else { 17. })),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .when(stack, Styled::w_full)
            .when(!stack, |d| d.w(px((width * 0.44).min(390.))))
            .child(sample)
            .child(
                div()
                    .debug_selector(|| "Icon caption".into())
                    .text_size(p.interface.px(13.))
                    .font_weight(p.interface.emphasis())
                    .px_2()
                    .when(small, |d| {
                        d.text_size(p.interface.px(12.))
                            .line_height(px(18.))
                            .text_center()
                            .px_0()
                    })
                    .child(if small { pair } else { caption }),
            )
            .child(note(p, "icon-source", detail))
    }
}

fn note(p: Palette, id: &'static str, label: String) -> gpui::Stateful<Div> {
    super::status(p, id, label, p.muted).px_2()
}

fn choice<T: Copy + PartialEq + std::fmt::Display + 'static, E: IntoElement + Styled>(
    rows: &Rows<'_>,
    field: &Field,
    current: Option<T>,
    choices: &'static [T],
    preview: impl Fn(T) -> E,
    edit: impl Fn(&mut AppearanceState, Option<T>) + 'static,
) -> Div {
    let label = |choice: Option<T>| choice.map_or_else(|| "Inherit".into(), |value| value.to_string());
    let options = std::iter::once(None).chain(choices.iter().copied().map(Some));
    let option = move |index: usize| index.checked_sub(1).map(|i| choices[i]);
    rows.illustrated_row(
        field,
        label(current),
        options.map(|item| (label(item), current == item)),
        |i| option(i).map(&preview),
        move |this, i, cx| editor::edit(this, cx, |state| edit(state, option(i))),
    )
}
