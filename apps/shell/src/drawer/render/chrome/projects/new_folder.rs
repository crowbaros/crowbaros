use super::*;
use crate::drawer::focus::{reveal_input, reveal_on_focus};

impl AgentSurface {
    pub(super) fn new_folder_field(
        &self,
        input: &Entity<crowbar_ui::TextInput>,
        control: &'static str,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = project_field(&self.frame, input.clone(), control, None, p, window, cx).flex_none();
        let scroll = self.project_review_scroll();
        reveal_input(field, control, &input.focus_handle(cx), scroll, window, cx)
    }

    pub(super) fn parent_row(
        &self,
        available: bool,
        proj: &ProjectFormState,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = self.new_folder_field(&self.clone_fields().parent, "project-parent", p, window, cx);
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
        let browse = reveal_on_focus(browse, &[self.project_review_scroll()], window, cx);
        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(field.flex_1().min_w(p.grow(160.)))
            .child(browse)
    }
}

pub(super) fn new_folder_line(proj: &ProjectFormState, problem: Option<&str>, verb: &'static str, p: Palette) -> Div {
    let unnamed = proj.name.trim().is_empty();
    let says = match problem {
        None => verb,
        Some(_) if unnamed => "Choose a name for the new folder.",
        Some(why) => why,
    };
    div()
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
                    .min_w_0()
                    .max_w_full()
                    .max_h(p.mono.line(72.))
                    .overflow_y_scroll()
                    .font(literal_font(p.mono))
                    .text_size(p.mono.px(style::SMALL))
                    .line_height(p.mono.line(18.))
                    .text_color(rgb(p.text))
                    .child(proj.folder.clone()),
            )
        })
}
