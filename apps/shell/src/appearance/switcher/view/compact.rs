// SPDX-License-Identifier: MIT

use super::{Control, Filter, Layout, ThemeSwitcher, label, row};
use crate::ui::{hint, icon};
use crowbar_ui::compact::search_field;
use gpui::{prelude::*, *};

impl ThemeSwitcher {
    pub(super) fn small_action(
        &mut self,
        control: Control,
        title: &'static str,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.action(control, title, enabled, w, cx)
            .flex_none()
            .h(px(26.))
            .px(px(5.))
            .text_size(px(11.5))
    }

    fn small_heading(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.model.read(cx).palette();
        let heading = row().h(px(28.)).flex_none().gap(px(5.));
        let heading = if self.browser.wallpapers
            && let Some(index) = self.browser.index()
        {
            heading
                .child(
                    self.small_action(Control::Themes, "‹ Themes", true, w, cx)
                        .aria_label("Themes"),
                )
                .child(
                    label(self.browser.themes[index].name.clone())
                        .flex_1()
                        .text_size(px(12.)),
                )
        } else {
            let clear = (!self.browser.query.is_empty() || self.browser.filter != Filter::All).then(|| {
                self.small_action(Control::Clear, "×", true, w, cx)
                    .aria_label("Clear search")
            });
            let search = search_field(&self.input, clear, p.ui, w, cx)
                .flex_1()
                .h(px(28.))
                .pl(px(6.))
                .pr_0()
                .gap_0();
            heading
                .child(search)
                .when(!self.backgrounds().is_empty() || self.can_follow(), |row| {
                    let button = if layout.width >= 260. {
                        self.small_action(Control::Wallpapers, "Wallpapers", true, w, cx)
                    } else {
                        hint(
                            self.small_action(Control::Wallpapers, "", true, w, cx)
                                .w(px(26.))
                                .px_0()
                                .aria_label("Wallpapers")
                                .child(icon("image", p.text, 15.)),
                            "Wallpapers".into(),
                            p,
                        )
                    };
                    row.child(button)
                })
        };
        heading.child(
            self.small_action(Control::More, "•••", true, w, cx)
                .aria_label("Theme options")
                .w(px(28.))
                .px_0(),
        )
    }

    fn small_status(&self, layout: &Layout, cx: &App) -> String {
        if let Some((_, warning)) = &self.warning {
            return warning.clone();
        }
        if let Some(message) = &self.message {
            return message.clone();
        }
        if layout.results == 0 {
            return if self.browser.themes.is_empty() {
                "Loading installed themes…"
            } else if self.browser.query.is_empty() && self.browser.filter == Filter::Favorites {
                "No favorite themes yet"
            } else if self.browser.query.is_empty() && self.browser.filter == Filter::Recent {
                "No recent themes yet"
            } else {
                "No matching themes"
            }
            .into();
        }
        if self.pending.is_some() || self.live.is_some() && self.displayed(cx).is_none() {
            return "Loading preview…".into();
        }
        if self.browser.wallpapers && self.can_follow() {
            return "Unpins your picture".into();
        }
        if let Some(live) = self.displayed(cx) {
            return format!("Preview · {}", self.browser.themes[live.choice.index].name);
        }
        if self.browser.defaults {
            return "Showing original designs".into();
        }
        if self.model.read(cx).preferences.studio {
            return "Studio Mode · Neutral desktop".into();
        }
        if self.browser.pin.is_some() {
            return "Picture pinned".into();
        }
        self.browser
            .saved_name
            .as_ref()
            .map_or_else(|| "Browsing themes".into(), |name| format!("Saved · {name}"))
    }

    pub(super) fn compact_panel(
        &mut self,
        panel: Stateful<Div>,
        layout: &Layout,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.model.read(cx).palette();
        let message = self.small_status(layout, cx);
        let status = label(message.clone())
            .id("theme-status")
            .role(Role::Status)
            .aria_label(message.clone())
            .flex_none()
            .h(px(16.))
            .line_height(px(16.))
            .text_size(px(11.5))
            .text_color(rgb(p.muted))
            .text_center();
        let ready = self.displayed(cx).is_some();
        let trial = self.live.is_some() || self.pending.is_some();
        let mut actions = row().flex_none().gap(px(5.)).justify_end();
        if ready {
            actions = actions.child(self.small_action(Control::Keep, "Keep", true, w, cx).w(px(46.)));
        } else if layout.results > 0 && self.browser.pin.is_none() {
            actions = actions.child(
                label(format!("{} of {}", layout.position + 1, layout.results))
                    .flex_1()
                    .text_size(px(11.5))
                    .text_color(rgb(p.muted)),
            );
        }
        let dismiss = if trial { "Cancel" } else { "Close" };
        actions = actions
            .child(self.small_action(Control::Customize, "Customize", ready || !trial, w, cx))
            .child(self.small_action(Control::Cancel, dismiss, true, w, cx).w(px(54.)));
        panel
            .p(px(6.))
            .gap(px(4.))
            .child(self.small_heading(layout, w, cx))
            .child(self.strip(layout, w, cx))
            .child(hint(status, message, p))
            .child(actions)
    }
}
