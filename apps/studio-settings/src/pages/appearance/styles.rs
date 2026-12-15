// SPDX-License-Identifier: MIT

use super::{AppearanceState, Palette, Settings, Tools, pictures::Thumbnail, tab_focus};
use crate::pages::choices::{Choices, Field, Rows};
use crowbar_theme::style::{
    Border, Corners, Density, Effects, Opacity, Shadow, Size, Style, StyleEdits, StyleField, StyleSettings,
};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};

pub(super) struct Controls {
    pub(super) choices: Choices,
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
        StyleField::Style => values(
            [
                Style::Crowbar,
                Style::Minimal,
                Style::Glass,
                Style::Sharp,
                Style::Soft,
                Style::Classic,
            ],
            |e| &mut e.style,
        ),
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
        StyleField::Opacity => values(
            [Opacity::Inherit, Opacity::Opaque, Opacity::Tinted, Opacity::Glass],
            |e| &mut e.opacity,
        ),
        StyleField::Effects => values([Effects::Automatic, Effects::Full, Effects::Minimal], |e| {
            &mut e.effects
        }),
    }
}

fn edit_style(this: &mut Settings, edit: impl FnOnce(&mut StyleSettings), cx: &mut Context<Settings>) {
    let state = &mut this.pages.appearance.state;
    if state.in_flight() || state.load_error || this.close_guard.confirming_close {
        return;
    }
    state.change_personalization(|prefs| edit(&mut prefs.visuals));
    state.mark_changed();
    state.log_preview();
    this.close_guard.keep_editing();
    cx.notify();
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            choices: Choices::default(),
            fields: StyleField::ALL.map(|field| Field::new(field.label(), cx)),
            preview: cx.focus_handle(),
            adjust: tab_focus(cx),
            reset: tab_focus(cx),
            expanded: false,
        }
    }

    pub(super) fn focus(&mut self, window: &mut Window, cx: &mut Context<Settings>) {
        self.choices.hide();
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
                edit_style(this, |settings| edits[choice].apply(settings), cx);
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
                    let controls = &mut this.pages.appearance.inspector.styles;
                    controls.choices.hide();
                    controls.expanded = !controls.expanded;
                    window.focus(&controls.adjust, cx);
                    this.navigation.reveal = true;
                    cx.notify();
                },
            )
            .aria_description("Bar height, dock icons, frame border, corners, shadow, opacity and effects")
            .aria_expanded(self.expanded)
            .gap_2()
            .child(crate::layout::disclosure(self.expanded))
    }

    fn reset(&self, tools: &Tools<'_, '_>, enabled: bool) -> gpui::Stateful<Div> {
        tools
            .link(
                "reset-style",
                &self.reset,
                "Reset style",
                enabled,
                |this, window, cx| {
                    let controls = &mut this.pages.appearance.inspector.styles;
                    controls.choices.hide();
                    controls.fields[0].focus(window, cx);
                    this.navigation.reveal = true;
                    edit_style(this, |settings| *settings = StyleSettings::default(), cx);
                },
            )
            .aria_description("Use Crowbar, Comfortable density, Automatic effects and inherited sizes and materials. Keep the theme.")
    }

    pub(super) fn render(
        &self,
        state: &AppearanceState,
        scroll: &gpui::ScrollHandle,
        image: Option<&Thumbnail>,
        reader: &FocusHandle,
        change_view: &FocusHandle,
        tools: Tools<'_, '_>,
    ) -> Div {
        let Tools { palette: p, window, cx } = tools;
        let settings = state.visuals();
        let editable = !state.in_flight() && !state.load_error;
        let rows = self
            .choices
            .rows(
                |this| &mut this.pages.appearance.inspector.styles.choices,
                editable,
                p,
                window,
                cx,
            )
            .within(scroll, reader);
        let available = super::content_width(window);
        let stack = available < 568.;
        let width = if stack {
            (available - 16.).clamp(1., 320.)
        } else {
            (available * 0.44).min(390.)
        };
        let max_height = (super::compact_content_height(state, window) - 12.).max(24.);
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .pl_2()
                            .text_size(p.interface.px(15.))
                            .font_weight(p.interface.emphasis())
                            .child("Desktop style"),
                    )
                    .child(
                        tools.link("show-details", change_view, "‹ Theme details", true, |this, w, cx| {
                            this.pages.appearance.show_details(w, cx);
                            this.navigation.reveal = true;
                        }),
                    ),
            )
            .child(self.row(&rows, settings, 0))
            .child(self.row(&rows, settings, 1))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(self.adjust(&tools))
                    .when(!self.expanded, |d| d.child(self.reset(&tools, can_reset))),
            )
            .when(self.expanded, |d| {
                d.children((2..StyleField::ALL.len()).map(|i| self.row(&rows, settings, i)))
                    .child(div().flex().child(self.reset(&tools, can_reset)))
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
    image: Option<&Thumbnail>,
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
    let sizes = format!("Bar {} px · Dock icons {} px", style.bar_height, style.dock_icon);
    let material = if settings.effects == Effects::Minimal {
        "Opaque".into()
    } else if style.opacity.choice != style.opacity.value {
        "Opaque for contrast".into()
    } else {
        format!("{}% opacity", style.opacity.value)
    };
    let caption = format!("{sizes} · {material}");
    let note = match settings.effects {
        Effects::Minimal => "Minimal keeps surfaces opaque and hides shadows.",
        _ if style.opacity.choice < 100 => "Opacity applies to the bar and dock. Frames stay opaque without blur.",
        Effects::Full => "Full uses all supported effects.",
        Effects::Automatic => "Automatic adapts to the effects your desktop supports.",
    };
    div()
        .flex()
        .flex_col()
        .w(px(width))
        .gap_1()
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
        .child(
            div().flex().justify_center().child(
                crowbar_ui::styled_desktop_scene(image.map(|tile| tile.image.clone()), p, preview_width, style)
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
                        "{caption} · Frame border {} px · Corners {} px · Shadow {} px. {note}",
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
        .child(note)
}
