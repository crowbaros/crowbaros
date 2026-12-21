// SPDX-License-Identifier: MIT

use super::{Control, Filter, Layout, SMALL_ACTION, SMALL_HEADING, ThemeSwitcher, label, row};
use crate::ui::hint;
use crowbar_theme::accessibility::ContrastMode;
use crowbar_ui::compact::search_field;
use crowbar_ui::{ButtonLabel, Icon};
use gpui::{prelude::*, *};

impl ThemeSwitcher {
    pub(super) fn small_action(
        &mut self,
        control: Control,
        title: impl Into<ButtonLabel>,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.browser.model.read(cx).palette();
        self.action(control, title, enabled, w, cx)
            .flex_none()
            .h(p.grow(SMALL_ACTION))
            .px(px(5.))
            .text_size(p.interface.px(11.5))
    }

    fn small_heading(&mut self, layout: &Layout, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.browser.model.read(cx).palette();
        let heading = row().h(p.grow(SMALL_HEADING)).flex_none().gap(px(5.));
        let heading = if self.browser.wallpapers
            && (layout.wallpapers || self.can_follow())
            && let Some(index) = self.browser.index()
        {
            let name = if self.can_follow() {
                self.browser.saved_name.as_deref().unwrap_or("Saved theme")
            } else {
                &self.browser.themes[index].name
            };
            let title = label(name.to_owned())
                .id("wallpaper-theme")
                .role(Role::Heading)
                .aria_label(format!("Wallpapers for {name}"))
                .flex_1()
                .text_size(p.interface.px(12.));
            heading
                .child(
                    self.small_action(
                        Control::Themes,
                        ButtonLabel::leading(Icon::ChevronLeft, "Themes"),
                        true,
                        w,
                        cx,
                    )
                    .aria_label("Themes"),
                )
                .child(title)
        } else {
            let clear = (!self.browser.query.is_empty() || self.browser.filter != Filter::All).then(|| {
                self.small_action(
                    Control::Clear,
                    ButtonLabel::icon(Icon::Close, "Clear search"),
                    true,
                    w,
                    cx,
                )
            });
            let search = search_field(&self.input, clear, p.ui, w, cx)
                .flex_1()
                .h(p.grow(SMALL_HEADING))
                .pl(px(6.))
                .pr_0()
                .gap_0();
            heading
                .child(search)
                .when(!self.backgrounds().is_empty() || self.can_follow(), |row| {
                    let button = if layout.holds(260.) {
                        self.small_action(Control::Wallpapers, "Wallpapers", true, w, cx)
                    } else {
                        hint(
                            self.small_action(
                                Control::Wallpapers,
                                ButtonLabel::icon(Icon::Image, "Wallpapers"),
                                true,
                                w,
                                cx,
                            )
                            .w(px(26.))
                            .px_0(),
                            "Wallpapers".into(),
                            p,
                        )
                    };
                    row.child(button)
                })
        };
        heading.child(
            self.small_action(
                Control::More,
                ButtonLabel::icon(Icon::More, "Theme options"),
                true,
                w,
                cx,
            )
            .w(px(28.))
            .px_0(),
        )
    }

    fn small_status(&self, layout: &Layout, ready: bool, contrast: ContrastMode, cx: &App) -> String {
        if let Some((_, warning)) = &self.browser.warning {
            return warning.clone();
        }
        if let Some(message) = &self.browser.message {
            return message.clone();
        }
        if layout.results == 0 {
            return self.empty_message().into();
        }
        if self.browser.pending.is_some() || self.browser.live.is_some() && self.displayed(cx).is_none() {
            return "Loading preview…".into();
        }
        if self.browser.wallpapers && self.can_follow() {
            return "Unpins your picture".into();
        }
        if let Some(live) = self.displayed(cx)
            && !ready
        {
            return format!("Preview · {}", self.browser.themes[live.choice.index].name);
        }
        let narrow = ready && !layout.holds(235.);
        if narrow && contrast == ContrastMode::Adjusted {
            return "Safer colors".into();
        }
        if let Some(note) = contrast.notice() {
            return note.into();
        }
        if self.browser.defaults {
            return "Theme defaults".into();
        }
        if self.browser.model.read(cx).preferences.studio {
            return "Studio Mode".into();
        }
        if self.browser.pin.is_some() {
            return "Picture pinned".into();
        }
        let count = format!("{}/{}", layout.position + 1, layout.results);
        let label = match self.browser.filter {
            Filter::Favorites if !layout.wallpapers => "Favorites",
            Filter::Recent if !layout.wallpapers => "Recent",
            _ if ready => "Preview",
            _ if self.browser.active.is_some() && self.browser.active == self.browser.index() => "Saved",
            _ => return count,
        };
        if narrow {
            label.to_owned()
        } else {
            format!("{label} · {count}")
        }
    }

    pub(super) fn compact_panel(
        &mut self,
        panel: Stateful<Div>,
        layout: &Layout,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.browser.model.read(cx).palette();
        let ready = self.keep_target(w, cx).is_some();
        let message = self.small_status(layout, ready, p.contrast, cx);
        let detail = p.contrast.notice().filter(|&note| note != message);
        let status = label(message.clone())
            .id("theme-status")
            .role(Role::Status)
            .aria_label(message.clone())
            .when_some(detail, StatefulInteractiveElement::aria_description)
            .flex_1()
            .h(p.grow(16.))
            .line_height(p.interface.line(16.))
            .text_size(p.interface.px(11.5))
            .text_color(rgb(p.muted));
        let help = match detail {
            Some(note) => format!("{message} · {note}"),
            None => message,
        };
        let trial = self.browser.live.is_some() || self.browser.pending.is_some();
        let dismiss = if trial { "Cancel" } else { "Close" };
        let actions = row()
            .flex_none()
            .gap(px(5.))
            .child(hint(status, help, p))
            .when(ready, |row| {
                row.child(self.small_action(Control::Keep, "Keep", true, w, cx).w(p.grow(46.)))
            })
            .child(self.small_action(Control::Cancel, dismiss, true, w, cx).w(p.grow(54.)));
        panel
            .px(px(6.))
            .py(px(5.))
            .gap(px(6.))
            .child(self.small_heading(layout, w, cx))
            .child(self.strip(layout, w, cx))
            .child(actions)
    }
}
