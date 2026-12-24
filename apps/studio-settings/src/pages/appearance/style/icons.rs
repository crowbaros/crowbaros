// SPDX-License-Identifier: MIT

mod cursors;

use super::{Editor, Field, Rows, Settings, controls, edit};
use crowbar_actions::{appearance::AppearancePreferences, fulcrum::FulcrumBridge};
use crowbar_theme::icons::{FolderColor, IconStyle, Treatment};
use crowbar_ui::{Icon, compact::focus_ring};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

pub(super) struct Controls {
    sample: FocusHandle,
    treatment: Field,
    folder: Field,
    cursors: cursors::Controls,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            sample: cx.focus_handle(),
            treatment: Field::new("Icon treatment", cx),
            folder: Field::new("Folder color", cx),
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
            || self.sample.is_focused(window)
            || self.cursors.focused(window)
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>) -> Div {
        let p = editor.tools.palette;
        let icons = editor.state.preferences().icons;
        let width = editor.tools.width();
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
                icons.treatment,
                &Treatment::ALL,
                |treatment| {
                    let mut sample = p;
                    sample.icons.treatment = treatment;
                    sample.icon(Icon::Settings, p.text, 18.)
                },
                |preferences, treatment| preferences.icons.treatment = treatment,
            ))
            .child(choice(
                &editor.rows,
                &self.folder,
                icons.folder,
                &FolderColor::ALL,
                |color| p.icon(Icon::Folder, p.folder_ink(color), 18.),
                |preferences, folder| preferences.icons.folder = folder,
            ));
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
                    .child(self.preview(editor, icons, width, stack))
                    .child(fields),
            )
            .child(self.cursors.render(editor, width, stack))
    }

    fn preview(&self, editor: &Editor<'_, '_>, icons: IconStyle, width: f32, stack: bool) -> Div {
        let p = editor.tools.palette;
        let window = editor.tools.window;
        let focus = self
            .sample
            .clone()
            .tab_stop(stack || crate::layout::Layout::short(window));
        let small = width < 280. || crate::layout::Layout::short(window);
        let size = if small { 18. } else { 30. };
        let caption = icons.to_string();
        let sample = div()
            .id("icon-preview")
            .debug_selector(|| "Icon sample".into())
            .role(Role::Group)
            .aria_label(format!("Icon preview: {caption}"))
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
                            .line_height(p.interface.line(18.))
                            .text_center()
                            .px_0()
                    })
                    .child(caption),
            )
    }
}

fn choice<T: Copy + PartialEq + std::fmt::Display + 'static, E: IntoElement + Styled>(
    rows: &Rows<'_>,
    field: &Field,
    current: T,
    choices: &'static [T],
    preview: impl Fn(T) -> E,
    assign: impl Fn(&mut AppearancePreferences, T) + 'static,
) -> Div {
    rows.illustrated_row(
        field,
        current.to_string(),
        choices.iter().map(|item| (item.to_string(), *item == current)),
        |index| Some(preview(choices[index])),
        move |this, index, cx| edit(this, cx, |preferences| assign(preferences, choices[index])),
    )
}
