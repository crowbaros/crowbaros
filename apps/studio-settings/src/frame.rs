use crate::layout::{Layout, disclosure, small};
use crate::{
    Settings,
    pages::{
        PageId,
        appearance::PreviewScope,
        common::{PageAction, page_action_button, tab_focus},
    },
    theme::Palette,
};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, ScrollHandle, Stateful, Window, div, prelude::*, px, rgb};

pub(crate) struct Navigation {
    pub(crate) open: bool,
    pages: FocusHandle,
    fullscreen: FocusHandle,
    list: FocusHandle,
    scroll: ScrollHandle,
    pub(crate) browsing: bool,
}

impl Navigation {
    pub(crate) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            open: false,
            pages: tab_focus(cx),
            fullscreen: tab_focus(cx),
            list: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            browsing: false,
        }
    }
}

impl Settings {
    pub(crate) fn page_focus(&self, window: &Window) -> &FocusHandle {
        match Layout::fit(window) {
            Layout::Sidebar => &self.sidebar_focus[self.page.index()],
            Layout::Compact => &self.navigation.pages,
            Layout::SingleRow => &self.navigation.fullscreen,
        }
    }

    pub(crate) fn prepare_frame(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard.confirming_close {
            self.navigation.open = false;
            return;
        }
        let focused = self.sidebar_focus.iter().position(|f| f.is_focused(window));
        if layout != Layout::Compact {
            self.navigation.open = false;
        }
        if self.navigation.open {
            if let Some(index) = focused {
                let scroll = &self.navigation.scroll;
                if window.last_input_was_keyboard() {
                    scroll.scroll_to_item(index);
                } else if !(scroll.top_item()..=scroll.bottom_item()).contains(&index) {
                    window.focus(&self.navigation.list, cx);
                }
            }
        } else if layout == Layout::SingleRow
            || (layout == Layout::Compact && focused.is_some())
            || (layout == Layout::Sidebar
                && (self.navigation.pages.is_focused(window) || self.navigation.list.is_focused(window)))
            || (self.navigation.fullscreen.is_focused(window) && !window.is_fullscreen())
        {
            window.focus(self.page_focus(window), cx);
        }
    }

    pub(crate) fn toggle_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard.confirming_close {
            return;
        }
        self.navigation.open = !self.navigation.open && Layout::fit(window) == Layout::Compact;
        if self.navigation.open {
            self.navigation.scroll.scroll_to_item(self.page.index());
            window.focus(&self.sidebar_focus[self.page.index()], cx);
        } else {
            window.focus(self.page_focus(window), cx);
        }
        cx.notify();
    }

    fn move_page(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let len = self.sidebar_focus.len();
        let current = self.sidebar_focus.iter().position(|f| f.is_focused(window));
        let index = match event.keystroke.key.as_str() {
            "down" => current.map_or_else(|| self.navigation.scroll.top_item(), |i| (i + 1) % len),
            "up" => current.map_or_else(|| self.navigation.scroll.bottom_item(), |i| (i + len - 1) % len),
            "home" => 0,
            "end" => len - 1,
            _ => return,
        };
        window.focus(&self.sidebar_focus[index], cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn screen_button(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let full = w.is_fullscreen();
        let name = if full { "Exit full screen" } else { "Full screen" };
        let short = w.viewport_size().width < px(252.);
        let label = match (short, full) {
            (true, true) => "Exit",
            (true, false) => "Expand",
            _ => name,
        };
        small(page_action_button(
            PageAction {
                id: "settings-fullscreen".into(),
                focus: &self.navigation.fullscreen,
                label: label.into(),
                p,
                primary: !full && Layout::fit(w) == Layout::SingleRow,
                enabled: true,
            },
            w,
            cx,
            |_, w, cx| {
                w.toggle_fullscreen();
                cx.notify();
            },
        ))
        .aria_label(name)
        .aria_keyshortcuts("F11")
    }

    pub(crate) fn frame_top(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Div {
        let single = Layout::fit(w) == Layout::SingleRow;
        let row = div()
            .flex()
            .items_center()
            .gap_1()
            .px(px(5.))
            .flex_none()
            .bg(rgb(p.surface));
        let label = self.page.label();
        if single {
            return row
                .h_full()
                .child(
                    div()
                        .id("settings-heading")
                        .role(Role::Heading)
                        .aria_label(label)
                        .text_size(px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .truncate()
                        .min_w_0()
                        .flex_1()
                        .child(label),
                )
                .when_some(self.draft_scope(), |row, scope| row.child(scope_label(scope, true, p)))
                .child(self.screen_button(p, w, cx));
        }
        let open = self.navigation.open;
        let select = page_action_button(
            PageAction {
                id: "settings-pages".into(),
                focus: &self.navigation.pages,
                label: if open { "Back" } else { label }.into(),
                p,
                primary: false,
                enabled: true,
            },
            w,
            cx,
            Self::toggle_pages,
        );
        let select = small(crowbar_ui::compact::quiet_action(select, p))
            .aria_keyshortcuts("Control+L")
            .when(self.navigation.pages.is_focused(w), |b| {
                b.border_color(rgb(crowbar_ui::compact::signal(p)))
            })
            .when(!open, |b| {
                b.aria_expanded(false)
                    .aria_label(format!("Settings pages: {label}"))
                    .gap_2()
                    .child(disclosure(false))
            });
        row.h(px(30.))
            .child(select)
            .when(open, |row| {
                row.child(div().text_size(px(12.)).text_color(rgb(p.muted)).child("Settings"))
            })
            .child(div().flex_1())
            .when_some(
                self.draft_scope().filter(|_| {
                    !open
                        && (self.pages.appearance.draft_notice().is_some()
                            || self.pages.appearance.state.error.is_some())
                }),
                |row, scope| row.child(scope_label(scope, true, p)),
            )
            .when(w.is_fullscreen() || w.viewport_size().height < px(196.), |row| {
                row.child(self.screen_button(p, w, cx))
            })
    }

    pub(crate) fn page_list(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Div {
        let list = div()
            .id("settings-pages-list")
            .role(Role::TabList)
            .aria_label("Settings pages")
            .track_focus(&self.navigation.list)
            .on_scroll(cx.listener(|this, _, w, cx| w.focus(&this.navigation.list, cx)))
            .on_key_down(cx.listener(Self::move_page))
            .track_scroll(&self.navigation.scroll)
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(2.))
            .pl(px(6.))
            .pr(px(18.))
            .py(px(3.))
            .children(PageId::ALL.map(|page| {
                let selected = self.page == page;
                let focus = &self.sidebar_focus[page.index()];
                let item = page_action_button(
                    PageAction {
                        id: ("sidebar", page.index()).into(),
                        focus,
                        label: page.label().into(),
                        p,
                        primary: selected,
                        enabled: true,
                    },
                    w,
                    cx,
                    move |this, w, cx| this.select_page(page, w, cx),
                );
                item.role(Role::Tab)
                    .aria_selected(selected)
                    .justify_start()
                    .flex_none()
                    .h(px(28.))
                    .px_2()
                    .rounded(px(6.))
                    .when(!selected && !focus.is_focused(w), |b| {
                        b.border_color(gpui::transparent_black())
                    })
            }));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(crate::scroll::bar(&self.navigation.scroll, p))
    }

    fn draft_scope(&self) -> Option<PreviewScope> {
        (self.page == PageId::Appearance)
            .then(|| self.pages.appearance.preview_scope())
            .flatten()
    }
}

fn scope_label(scope: PreviewScope, short: bool, p: Palette) -> Stateful<Div> {
    div()
        .id("settings-preview")
        .role(Role::Status)
        .aria_label(scope.label())
        .min_w_0()
        .truncate()
        .text_size(px(12.))
        .text_color(rgb(crowbar_ui::compact::signal(p)))
        .child(if short { scope.short() } else { scope.label() })
}

impl Settings {
    pub(crate) fn confirm_compact(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let single = Layout::fit(w) == Layout::SingleRow;
        let tight = w.viewport_size().width < px(252.);
        let keep = small(page_action_button(
            PageAction {
                id: "footer-keep-editing".into(),
                focus: &self.keep_editing_focus,
                label: if single { "Keep" } else { "Keep editing" }.into(),
                p,
                primary: true,
                enabled: true,
            },
            w,
            cx,
            Self::dismiss_close_confirmation,
        ))
        .aria_label("Keep editing");
        let discard = small(page_action_button(
            PageAction {
                id: "footer-discard-close".into(),
                focus: &self.discard_close_focus,
                label: if single || tight { "Discard" } else { "Discard & close" }.into(),
                p,
                primary: false,
                enabled: !self.pages.any_save_busy(),
            },
            w,
            cx,
            |this, _, cx| {
                if this.close_guard.confirming_close && !this.pages.any_save_busy() {
                    cx.quit();
                }
            },
        ))
        .aria_label("Discard & close")
        .map(crate::pages::common::fresh_click);
        let question = "Discard unsaved changes?";
        div()
            .id("settings-confirm")
            .role(Role::AlertDialog)
            .aria_label(question)
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .gap_1()
            .when(!single, |d| d.flex_col().gap_2())
            .child(
                div()
                    .text_size(px(if single { 12. } else { 13. }))
                    .child(if single { "Close?" } else { question }),
            )
            .child(div().flex().items_center().gap_1().child(keep).child(discard))
    }

    pub(crate) fn compact_status(&self, status: String, p: Palette) -> Div {
        let scope = self.draft_scope();
        let notice = scope.and_then(|_| self.pages.appearance.draft_notice());
        let label = match (scope, notice) {
            (Some(scope), None) => scope_label(scope, false, p).aria_description(status),
            _ => {
                let caption = notice.map_or_else(|| status.clone(), str::to_owned);
                div()
                    .id("settings-status")
                    .role(Role::Status)
                    .aria_label(caption.clone())
                    .when(notice.is_some(), |d| d.aria_description(status))
                    .text_size(px(12.))
                    .min_w_0()
                    .truncate()
                    .child(caption)
            }
        };
        div().flex().flex_none().items_center().gap_1().child(label.flex_1())
    }
}
