use super::super::super::controls::overflow;
use super::*;
use crate::drawer::focus::{reveal_group, track_picker_focus};

pub(super) struct FieldNote {
    line: Option<AnyElement>,
    says: String,
}

impl FieldNote {
    pub(super) fn new(line: impl IntoElement, says: impl Into<String>) -> Self {
        Self {
            line: Some(line.into_any_element()),
            says: says.into(),
        }
    }

    pub(super) fn elsewhere(says: Option<&str>) -> Self {
        Self {
            line: None,
            says: says.unwrap_or_default().into(),
        }
    }

    pub(super) fn beside(mut self, says: Option<&str>) -> Self {
        self.says.push_str(says.unwrap_or_default());
        self
    }

    pub(super) fn into_line(self) -> Option<AnyElement> {
        self.line
    }

    fn under(self, label: &'static str, row: Div, p: Palette) -> (Stateful<Div>, String) {
        let group = div()
            .id(label)
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(project_label(label, p))
            .child(row)
            .children(self.line);
        (group, self.says)
    }
}

impl AgentSurface {
    pub(super) fn field_group(
        &self,
        input: &Entity<crowbar_ui::TextInput>,
        (label, control): (&'static str, &'static str),
        note: FieldNote,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let field = project_field(&self.frame, input.clone(), control, None, p, window, cx).flex_none();
        let (group, says) = note.under(label, field, p);
        let focused = input.focus_handle(cx).is_focused(window);
        reveal_group(group, focused, &says, self.project_review_scroll(), window, cx)
    }

    pub(super) fn parent_group(
        &self,
        available: bool,
        note: FieldNote,
        proj: &ProjectFormState,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let input = &self.clone_fields().parent;
        let field = project_field(&self.frame, input.clone(), "project-parent", None, p, window, cx).flex_none();
        let browse = self
            .button(
                "project-parent-browse",
                "Browse…",
                ThreadAction::BrowseProjectParent,
                available && !proj.browse_loading,
                p,
                cx,
            )
            .flex_none()
            .aria_label("Browse for a parent folder");
        let (browse, focus) = track_picker_focus(browse, window, cx);
        let focused = focus.focused || input.focus_handle(cx).is_focused(window);
        let row = div()
            .w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(field.flex_1().min_w(p.grow(160.)))
            .child(browse);
        let (group, says) = note.under("Parent folder", row, p);
        reveal_group(group, focused, &says, self.project_review_scroll(), window, cx)
    }

    pub(super) fn scrolling_form(&self, body: Stateful<Div>, p: Palette) -> Div {
        let scroll = self.project_review_scroll();
        div()
            .relative()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(body.w_full().min_h_0().overflow_y_scroll().track_scroll(scroll))
            .child(overflow(scroll.clone(), p.elevated(), p, false))
    }

    pub(super) fn parent_hint(&self, why: &str, p: Palette) -> FieldNote {
        let line = div()
            .w_full()
            .flex_none()
            .relative()
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(20.))
            .text_color(rgb(p.danger()))
            .child(why.to_owned())
            .child(tracked(&self.frame, "project-parent-hint".into(), false));
        FieldNote::new(line, why)
    }

    pub(super) fn refusal_note(&self, why: &str, p: Palette) -> FieldNote {
        let card = div()
            .id("project-clone-error")
            .role(Role::Alert)
            .aria_label(why.to_owned())
            .w_full()
            .flex_none()
            .relative()
            .child(failure_card(why.to_owned(), p))
            .child(tracked(&self.frame, "project-clone-error".into(), false));
        FieldNote::new(card, why)
    }
}

pub(super) fn destination_note(
    frame: &std::rc::Rc<std::cell::RefCell<ControlFrame>>,
    proj: &ProjectFormState,
    problem: Option<&str>,
    verb: &'static str,
    p: Palette,
) -> FieldNote {
    let unnamed = proj.name.trim().is_empty();
    let says = match problem {
        None => verb,
        Some(_) if unnamed => "Choose a name for the new folder.",
        Some(why) => why,
    };
    let line = div()
        .w_full()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .text_size(p.interface.px(style::UI))
        .line_height(p.interface.line(20.))
        .text_color(rgb(if problem.is_some() && !unnamed {
            p.danger()
        } else {
            p.muted
        }))
        .child(div().max_w_full().child(says.to_owned()))
        .when(problem.is_none(), |line| {
            line.child(
                div()
                    .id("project-destination")
                    .role(Role::Label)
                    .aria_label(format!("{verb} {}", proj.folder))
                    .relative()
                    .min_w_0()
                    .max_w_full()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::SMALL))
                    .line_height(p.mono.line(18.))
                    .text_color(rgb(p.text))
                    .child(proj.folder.clone())
                    .child(tracked(frame, "project-destination".into(), false)),
            )
        });
    FieldNote::new(line, format!("{says} {}", proj.folder))
}
