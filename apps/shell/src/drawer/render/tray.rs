// SPDX-License-Identifier: MIT
use super::{super::focus::reveal_on_focus, *};

pub(super) struct Tray<'a, 'view> {
    pub(super) surface: &'a AgentSurface,
    pub(super) scroll: ScrollHandle,
    pub(super) palette: Palette,
    pub(super) window: &'a mut Window,
    pub(super) cx: &'a mut Context<'view, AgentSurface>,
}

impl Tray<'_, '_> {
    pub(super) fn button(
        &mut self,
        id: String,
        label: String,
        activate: impl Fn(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) + Clone + 'static,
    ) -> Stateful<Div> {
        let p = self.palette;
        let button = div()
            .id(SharedString::from(id.clone()))
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .relative()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .cursor_pointer()
            .flex()
            .items_center()
            .child(self.surface.visible_control(id));
        activate_once(button, activate, self.cx)
    }

    pub(super) fn action(
        &mut self,
        id: String,
        label: String,
        activate: impl Fn(&mut AgentSurface, &mut Window, &mut Context<AgentSurface>) + Clone + 'static,
    ) -> Stateful<Div> {
        let button = self.button(id, label, activate);
        reveal_on_focus(button, &[&self.scroll], self.window, self.cx)
    }
}
