use super::*;

impl AgentSurface {
    pub(super) fn task_action_button(
        &self,
        id: String,
        name: String,
        identity: u64,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = window
            .use_keyed_state(("task-workspace-focus", gpui::hash(&id)), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let ink = evidence::link_ink(p);
        let tip = style::Tip::new(name.clone(), p).live(("task-workspace-tip", gpui::hash(&id)), window, cx);
        div()
            .id(("task-window", gpui::hash(&(&id, identity))))
            .relative()
            .role(Role::Button)
            .aria_label(name)
            .tab_index(0)
            .track_focus(&focus)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(4.))
            .h(p.grow(24.))
            .text_size(p.interface.px(style::SMALL))
            .text_color(rgb(ink))
            .font_weight(FontWeight::SEMIBOLD)
            .border_1()
            .border_color(transparent_black())
            .rounded(px(style::RADIUS_S))
            .cursor_pointer()
            .focus(style::button_focus(p))
            .hover(move |s| s.bg(rgb(style::hover_fill(p))))
            .active(move |s| s.bg(rgb(p.surface)))
            .child(self.workspace_control(id, focus))
            .tooltip(move |_, _| tip.clone().into())
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            })
    }
}
