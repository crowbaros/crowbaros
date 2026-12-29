// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::{
    focus::reveal_labeled_input,
    private_input::{Choice, NamedForm, Panel, PasteAs},
};

impl AgentSurface {
    fn private_button(&self, id: &'static str, label: &'static str, primary: bool, p: Palette) -> Stateful<Div> {
        controls::button_frame(
            id.into(),
            label.into(),
            true,
            controls::button_colors(p, primary),
            primary,
            p,
        )
        .justify_center()
        .px(px(8.))
        .text_size(p.interface.px(style::SMALL))
        .hover(move |s| {
            if primary {
                s.opacity(0.9)
            } else {
                s.bg(rgb(style::hover_fill(p)))
            }
        })
        .child(self.control(id.into(), false))
        .child(label)
    }

    pub(super) fn attachment_options(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.private_entry().is_some_and(|e| matches!(e.panel, Panel::Menu(_)));
        let trigger = div()
            .id("composer-attach-menu")
            .role(Role::Button)
            .aria_label("Attach")
            .aria_description("Attach files, insert paths or add a secret")
            .aria_expanded(open)
            .relative()
            .tab_index(0)
            .flex_none()
            .size(px(24.))
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new("More attachments", p)).into())
            .child(icon(if open { "chevron-down" } else { "chevron-up" }, p.muted, 13.))
            .child(self.control("attach-menu".into(), false));
        activate_once(trigger, Self::toggle_attach_menu, cx)
    }

    pub(super) fn private_panel_for_draft(
        &self,
        column: f32,
        window: &mut Window,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let entry = self.private_entry()?;
        let panel = match &entry.panel {
            Panel::Form(panel) => self.secret_attachment(panel, window, p, cx),
            Panel::Menu(handles) => self.attach_choices(handles, p, cx),
            Panel::Paste(choice) => self.paste_choices(choice, p, cx),
        };
        Some(
            div()
                .w(px(column))
                .mx_auto()
                .flex_none()
                .px(px(style::GUTTER))
                .py(px(4.))
                .child(panel),
        )
    }

    fn attach_choices(&self, handles: &[FocusHandle; 3], p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut menu = div()
            .id("attach-choices")
            .role(Role::Group)
            .aria_label("Attach")
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .p(px(4.));
        for (index, (id, label)) in [
            ("attach-menu-files", "Attach files"),
            ("attach-menu-paths", "Insert file paths only"),
            ("add-secret", "Add a secret"),
        ]
        .into_iter()
        .enumerate()
        {
            let action = self
                .private_button(id, label, false, p)
                .w_full()
                .justify_start()
                .track_focus(&handles[index]);
            menu = menu.child(activate_once(
                action,
                move |this, w, cx| {
                    this.clear_private_entry(cx);
                    if index == 2 {
                        this.open_secret_form(None, w, cx);
                    } else {
                        this.open_file_picker(index == 1, w, cx);
                    }
                },
                cx,
            ));
        }
        menu
    }

    fn secret_attachment(
        &self,
        panel: &NamedForm,
        window: &mut Window,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let reveal = panel.form.field_to_reveal(window, cx);
        let scope = "The Agent gets the name and a file path. Apps on your account can read the file for up to 24 hours. Stop clears it.";
        let mut fields = div()
            .id("attached-secret-fields")
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .gap(px(8.))
            .child(div().flex_none().text_color(rgb(p.muted)).child(scope));
        for (index, (id, label)) in [("secret-name", "Public name"), ("secret-value", "Secret value")]
            .into_iter()
            .enumerate()
        {
            fields = fields.child(
                div()
                    .relative()
                    .w_full()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when(reveal == Some(index), |row| {
                        row.child(reveal_labeled_input(&panel.scroll))
                    })
                    .child(label)
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(panel.form.inputs[index].clone())
                            .child(self.control(id.into(), false)),
                    ),
            );
        }
        let cancel = activate_once(
            self.private_button("cancel-secret", "Cancel", false, p),
            |this, w, cx| {
                this.dismiss_private_entry(w, cx);
            },
            cx,
        );
        let add = activate_once(
            self.private_button("confirm-secret", "Add secret", true, p),
            Self::add_secret,
            cx,
        );
        div()
            .id("attach-secret-form")
            .role(Role::Group)
            .aria_label("Add a secret")
            .aria_description(scope)
            .w_full()
            .max_h((window.viewport_size().height - p.grow(108.)).max(p.grow(146.)))
            .flex()
            .flex_col()
            .rounded(px(style::RADIUS_M))
            .bg(rgb(style::block_fill(p)))
            .border_1()
            .border_color(rgb(p.line))
            .p(px(10.))
            .gap(px(8.))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(p.interface.px(style::BODY))
                    .child("Add a secret"),
            )
            .child(fields)
            .when_some(panel.error, |body, error| {
                body.child(
                    div()
                        .id("secret-name-error")
                        .role(Role::Alert)
                        .aria_label(error)
                        .flex_none()
                        .text_color(rgb(p.warning()))
                        .child(error),
                )
            })
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.))
                    .child(cancel)
                    .child(add),
            )
    }

    fn paste_choices(&self, choice: &Choice, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let status = "This looks like a key. Pasting as text saves it in the draft.";
        let can_keep = self.can_keep_private(cx);
        let can_fill = self.paste_destination(choice, cx).is_some();
        let mut actions = div().w_full().flex().flex_wrap().gap(px(4.));
        let mut first = true;
        for (id, label, action, show) in [
            ("keep-private", "Keep private", PasteAs::Private, can_keep),
            ("fill-secret", "Fill request", PasteAs::Answer, can_fill),
            ("paste-as-text", "Paste as text", PasteAs::Text, true),
        ] {
            if show {
                let b = self
                    .private_button(id, label, false, p)
                    .when(first, |b| b.track_focus(&choice.first));
                first = false;
                actions = actions.child(activate_once(
                    b,
                    move |this, w, cx| this.choose_paste(action, w, cx),
                    cx,
                ));
            }
        }
        let cancel = style::icon_button("cancel-key-paste", "close", "Cancel paste", true, p)
            .aria_keyshortcuts("Escape")
            .child(self.control("cancel-key-paste".into(), false));
        let cancel = activate_once(
            cancel,
            |this, w, cx| {
                this.dismiss_private_entry(w, cx);
            },
            cx,
        );
        div()
            .id("private-paste-choices")
            .role(Role::Group)
            .aria_label("Key detected")
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(p.interface.px(style::SMALL))
            .line_height(p.interface.line(18.))
            .text_color(rgb(p.text))
            .child(
                div()
                    .flex()
                    .w_full()
                    .gap(px(6.))
                    .items_center()
                    .child(
                        div()
                            .id("key-detected")
                            .role(Role::Status)
                            .aria_label(status)
                            .flex_1()
                            .min_w_0()
                            .child(status),
                    )
                    .child(cancel),
            )
            .child(actions)
    }
}
