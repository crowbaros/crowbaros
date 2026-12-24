// SPDX-License-Identifier: MIT

use super::{Editor, Field, Rows, Settings, Tools, controls, edit, tab_focus};
use crate::{layout, pages::appearance::tools::compact_height, theme::Palette};
use crowbar_theme::{
    accessibility::ContrastMode,
    style::{Border, Corners, Density, Shadow, Size, Style, StyleEdits, StyleField, StyleSettings},
};
use gpui::{Context, Div, FocusHandle, RenderImage, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

pub(super) struct Controls {
    fields: [Field; StyleField::ALL.len()],
    preview: FocusHandle,
    adjust: FocusHandle,
    reset: FocusHandle,
    expanded: bool,
}

fn values<T, const N: usize>(options: [T; N], slot: fn(&mut StyleEdits) -> &mut Option<T>) -> Vec<StyleEdits> {
    options
        .into_iter()
        .map(|value| {
            let mut edit = StyleEdits::default();
            *slot(&mut edit) = Some(value);
            edit
        })
        .collect()
}

fn options(field: StyleField) -> Vec<StyleEdits> {
    let sizes = [Size::Inherit, Size::Small, Size::Medium, Size::Large];
    match field {
        StyleField::Style => values([Style::Crowbar, Style::Sharp, Style::Soft, Style::Minimal], |e| {
            &mut e.style
        }),
        StyleField::Density => values([Density::Compact, Density::Comfortable, Density::Spacious], |e| {
            &mut e.density
        }),
        StyleField::BarHeight => values(sizes, |e| &mut e.bar_height),
        StyleField::DockIcons => values(sizes, |e| &mut e.dock_icons),
        StyleField::FrameBorder => values([Border::Inherit, Border::None, Border::Thin, Border::Bold], |e| {
            &mut e.frame_border
        }),
        StyleField::Corners => values(
            [Corners::Inherit, Corners::Square, Corners::Rounded, Corners::Soft],
            |e| &mut e.corners,
        ),
        StyleField::Shadow => values([Shadow::Inherit, Shadow::None, Shadow::Soft, Shadow::Deep], |e| {
            &mut e.shadow
        }),
    }
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            fields: StyleField::ALL.map(|field| Field::new(field.label(), cx)),
            preview: cx.focus_handle(),
            adjust: tab_focus(cx),
            reset: tab_focus(cx),
            expanded: false,
        }
    }

    pub(super) fn focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.fields[0].focus(window, cx);
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        self.preview.is_focused(window)
            || self.adjust.is_focused(window)
            || self.reset.is_focused(window)
            || self.fields.iter().any(|field| field.is_focused(window))
    }

    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if !self.expanded || !self.focused(window) {
            return false;
        }
        self.expanded = false;
        window.focus(&self.adjust, cx);
        cx.notify();
        true
    }

    fn row(&self, rows: &Rows<'_>, settings: StyleSettings, index: usize) -> Div {
        let field = StyleField::ALL[index];
        let edits = options(field);
        let labels = edits
            .iter()
            .map(|edit| {
                let mut candidate = settings;
                edit.apply(&mut candidate);
                (field.value(candidate).to_owned(), candidate == settings)
            })
            .collect::<Vec<_>>();
        rows.row(
            &self.fields[index],
            field.value(settings).to_owned(),
            labels,
            move |this, choice, cx| {
                edit(this, cx, |preferences| edits[choice].apply(&mut preferences.visuals));
            },
        )
    }

    fn adjust(&self, tools: &Tools<'_, '_>) -> gpui::Stateful<Div> {
        tools
            .link(
                "adjust-style",
                &self.adjust,
                "Fine-tune style",
                true,
                |this, window, cx| {
                    let controls = controls(this);
                    controls.choices.hide();
                    controls.desktop.expanded ^= true;
                    window.focus(&controls.desktop.adjust, cx);
                    this.navigation.reveal = true;
                    cx.notify();
                },
            )
            .aria_description("Bar height, dock icons, frame border, corners and shadow")
            .aria_expanded(self.expanded)
            .gap_2()
            .child(layout::disclosure(tools.palette, self.expanded))
    }

    fn reset(&self, tools: &Tools<'_, '_>, enabled: bool) -> gpui::Stateful<Div> {
        tools
            .link(
                "reset-style",
                &self.reset,
                "Reset style",
                enabled,
                |this, window, cx| {
                    let controls = controls(this);
                    controls.choices.hide();
                    controls.desktop.fields[0].focus(window, cx);
                    edit(this, cx, |preferences| preferences.visuals = StyleSettings::default());
                },
            )
            .aria_description("Use Crowbar, Comfortable density and inherited sizes. Keep the theme.")
    }

    pub(super) fn render(&self, editor: &Editor<'_, '_>, image: Option<Arc<RenderImage>>) -> Div {
        let Editor {
            state,
            reader,
            tools,
            ref rows,
            editable,
            ..
        } = *editor;
        let p = tools.palette;
        let window = tools.window;
        let settings = state.preferences().visuals;
        let available = tools.width();
        let stack = available < 568.;
        let width = if stack {
            (available - 16.).clamp(1., 320.)
        } else {
            (available * 0.44).min(390.)
        };
        let max_height = (compact_height(state.needs_footer(), window) - 12.).max(24.);
        let preview_width = width.min(max_height * 16. / 9.);
        let preview_focus = self.preview.clone().tab_stop(stack || preview_width < width);
        let can_reset = editable && !settings.is_default();
        let fields = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w_0()
            .when(stack, |d| d.flex_none().w_full())
            .child(editor.heading("Desktop style"))
            .child(self.row(rows, settings, 0))
            .child(self.row(rows, settings, 1))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(self.adjust(tools))
                    .when(!self.expanded, |d| d.child(self.reset(tools, can_reset))),
            )
            .when(self.expanded, |d| {
                d.children((2..StyleField::ALL.len()).map(|i| self.row(rows, settings, i)))
                    .child(div().flex().child(self.reset(tools, can_reset)))
            });
        div()
            .flex()
            .gap_4()
            .px_3()
            .py(px(10.))
            .bg(rgb(p.surface))
            .rounded(px(10.))
            .when(stack, |d| d.flex_col().gap_2().px_2().items_center())
            .child(
                sample(image, p, (width, preview_width), settings, &preview_focus, window)
                    .id("style-details")
                    .role(Role::Group)
                    .aria_label("Desktop style details")
                    .track_focus(reader),
            )
            .child(fields)
    }
}

fn sample(
    image: Option<Arc<RenderImage>>,
    p: Palette,
    (width, preview_width): (f32, f32),
    settings: StyleSettings,
    focus: &FocusHandle,
    window: &Window,
) -> Div {
    let style = p.surface_style(settings);
    let name = format!(
        "Style preview: {} · {}",
        StyleField::Style.value(settings),
        StyleField::Density.value(settings)
    );
    let caption = format!("Bar {} px · Dock icons {} px", style.bar_height, style.dock_icon);
    div()
        .flex()
        .flex_col()
        .w(px(width))
        .gap_1()
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
        .child(
            div().flex().justify_center().child(
                crowbar_ui::styled_desktop_scene(image, p, preview_width, style)
                    .id("style-preview")
                    .debug_selector(|| "Style sample".into())
                    .track_focus(focus)
                    .map(|d| crate::scroll::target(d, focus.is_focused(window)))
                    .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                        crowbar_ui::compact::focus_ring(d, p)
                    })
                    .role(Role::Image)
                    .aria_label(name)
                    .aria_description(format!(
                        "{caption} · Frame border {} px · Corners {} px · Shadow {} px",
                        style.frame_border, style.corners, style.shadow
                    )),
            ),
        )
        .child(
            div()
                .id("style-caption")
                .role(Role::Status)
                .aria_label(caption.clone())
                .child(caption),
        )
        .when(p.contrast == ContrastMode::High, |d| {
            let note = "High contrast themes use bold borders and no shadows.";
            d.child(div().id("style-note").role(Role::Status).aria_label(note).child(note))
        })
}
