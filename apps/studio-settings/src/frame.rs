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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Pages,
    Error,
}

pub(crate) struct Navigation {
    pub(crate) panel: Option<Panel>,
    pub(crate) blocked_by_draft: bool,
    details: FocusHandle,
    message: ScrollHandle,
    pages: FocusHandle,
    fullscreen: FocusHandle,
    list: FocusHandle,
    scroll: ScrollHandle,
    pub(crate) content: ScrollHandle,
    pub(crate) reader: FocusHandle,
    pub(crate) browsing: bool,
    pub(crate) reveal: bool,
}

impl Navigation {
    pub(crate) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            panel: None,
            blocked_by_draft: false,
            details: tab_focus(cx),
            message: ScrollHandle::new(),
            pages: tab_focus(cx),
            fullscreen: tab_focus(cx),
            list: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            content: ScrollHandle::new(),
            reader: cx.focus_handle(),
            browsing: false,
            reveal: false,
        }
    }
}

fn show_screen_button(window: &Window) -> bool {
    window.is_fullscreen() || window.viewport_size().height < px(196.)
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
        let controls = &self.window_controls_focus;
        let on_titlebar = [&controls.minimize, &controls.maximize, &controls.close]
            .iter()
            .any(|handle| handle.is_focused(window));
        let lost_control = (on_titlebar && !Layout::has_titlebar(window))
            || (self.navigation.fullscreen.is_focused(window) && !show_screen_button(window));
        if self.close_guard.confirming_close {
            self.navigation.panel = None;
            let in_prompt = self.keep_editing_focus.is_focused(window) || self.discard_close_focus.is_focused(window);
            if lost_control || (layout != Layout::Sidebar && !on_titlebar && !in_prompt) {
                window.focus(&self.keep_editing_focus, cx);
            }
            return;
        }
        let focused = self.sidebar_focus.iter().position(|f| f.is_focused(window));
        if layout != Layout::Compact {
            self.navigation.panel = None;
        }
        if self.page == PageId::Displays
            && self
                .pages
                .displays
                .prepare_mode_confirmation(on_titlebar && !lost_control, window, cx)
        {
            self.navigation.panel = None;
            return;
        }
        let had_details = self.navigation.details.is_focused(window) || self.reload_focus.is_focused(window);
        if (had_details || self.navigation.panel == Some(Panel::Error))
            && self.pages.active(self.page).error().is_none()
        {
            self.navigation.panel = None;
            window.focus(self.page_focus(window), cx);
        }
        if self.navigation.panel == Some(Panel::Pages) {
            if lost_control {
                self.focus_current_page(window, cx);
            } else if let Some(index) = focused {
                let scroll = &self.navigation.scroll;
                if window.last_input_was_keyboard() {
                    scroll.scroll_to_item(index);
                } else if !(scroll.top_item()..=scroll.bottom_item()).contains(&index) {
                    window.focus(&self.navigation.list, cx);
                }
            }
        } else if (layout == Layout::SingleRow && !on_titlebar)
            || (layout == Layout::Compact && focused.is_some())
            || (layout == Layout::Sidebar
                && (self.navigation.pages.is_focused(window)
                    || self.navigation.list.is_focused(window)
                    || self.navigation.details.is_focused(window)))
            || (layout == Layout::Compact && self.navigation.panel.is_none() && self.reload_focus.is_focused(window))
            || lost_control
        {
            window.focus(self.page_focus(window), cx);
        }
    }

    fn focus_current_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.navigation.scroll.scroll_to_item(self.page.index());
        window.focus(&self.sidebar_focus[self.page.index()], cx);
    }

    pub(crate) fn toggle_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard.confirming_close {
            return;
        }
        if self.navigation.panel != Some(Panel::Pages) && Layout::fit(window) == Layout::Compact {
            self.navigation.panel = Some(Panel::Pages);
            self.focus_current_page(window, cx);
        } else {
            self.navigation.panel = None;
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
        let short = Layout::tight(w);
        let label = match (short, full) {
            (true, true) => "Exit",
            (true, false) => "Expand",
            _ => name,
        };
        small(
            p,
            page_action_button(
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
            ),
        )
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
        let history = self.page == PageId::Appearance && self.pages.appearance.browsing_history();
        let label = if history {
            "History"
        } else if self.page == PageId::Appearance && self.pages.appearance.browsing_profiles() {
            "Profiles"
        } else {
            self.page.label()
        };
        if single {
            return row
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("settings-heading")
                        .role(Role::Heading)
                        .aria_label(label)
                        .text_size(p.interface.px(12.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .truncate()
                        .min_w_0()
                        .flex_1()
                        .child(label),
                )
                .when_some(self.draft_scope(), |row, scope| row.child(scope_label(scope, true, p)))
                .child(self.screen_button(p, w, cx));
        }
        let open = self.navigation.panel == Some(Panel::Pages);
        let scope = self.draft_scope().filter(|_| {
            !open
                && (self.pages.appearance.state.compact_notice().is_some()
                    || self.pages.appearance.state.error.is_some())
        });
        let caption = if open {
            "Back"
        } else if scope.is_some() && Layout::tight(w) {
            "Pages"
        } else {
            label
        };
        let select = page_action_button(
            PageAction {
                id: "settings-pages".into(),
                focus: &self.navigation.pages,
                label: caption.into(),
                p,
                primary: false,
                enabled: true,
            },
            w,
            cx,
            Self::toggle_pages,
        );
        let select = small(p, crowbar_ui::compact::quiet_action(select, p))
            .aria_keyshortcuts("Control+L")
            .aria_expanded(open)
            .when(self.navigation.pages.is_focused(w), |b| {
                b.border_color(rgb(crowbar_ui::compact::signal(p)))
            })
            .when(!open, |b| {
                b.aria_label(format!("Settings pages: {label}"))
                    .gap_2()
                    .child(disclosure(p, false))
            });
        row.h(p.grow(Layout::PAGE_BAR))
            .when(history && !open, |row| {
                row.children(self.pages.appearance.history_back(p, w, cx))
            })
            .child(select)
            .when(open, |row| {
                row.child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child("Settings"),
                )
            })
            .child(div().flex_1())
            .when_some(scope, |row, scope| row.child(scope_label(scope, true, p)))
            .when(show_screen_button(w), |row| row.child(self.screen_button(p, w, cx)))
    }

    pub(crate) fn page_tab(&self, page: PageId, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let selected = self.page == page;
        let focus = &self.sidebar_focus[page.index()];
        page_action_button(
            PageAction {
                id: ("sidebar", page.index()).into(),
                focus,
                label: crowbar_ui::ButtonLabel::leading(page.icon(), page.label()),
                p,
                primary: selected,
                enabled: true,
            },
            w,
            cx,
            move |this, w, cx| this.select_page(page, w, cx),
        )
        .role(Role::Tab)
        .aria_selected(selected)
        .line_height(p.interface.line(23.))
        .justify_start()
        .flex_none()
        .px_2()
        .when(!selected && !focus.is_focused(w), |tab| {
            tab.border_color(gpui::transparent_black())
        })
    }

    pub(crate) fn sidebar_tabs(&self, roomy: bool, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let tabs = PageId::ALL.map(|page| {
            let tab = self.page_tab(page, p, w, cx).h(p.grow(Layout::TAB)).rounded(px(7.));
            crate::scroll::target(tab, self.sidebar_focus[page.index()].is_focused(w))
        });
        let list = div()
            .flex()
            .flex_col()
            .gap(px(if roomy { 4. } else { 1. }))
            .children(tabs);
        crate::scroll::follow(list, &self.navigation.scroll, !self.navigation.browsing, None)
            .id("settings-tabs")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.navigation.scroll)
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
            .children(PageId::ALL.map(|page| self.page_tab(page, p, w, cx).h(p.grow(28.)).rounded(px(6.))));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(crate::scroll::bar(&self.navigation.scroll, p))
    }

    fn draft_scope(&self) -> Option<PreviewScope> {
        (self.page == PageId::Appearance)
            .then(|| self.pages.appearance.state.preview_scope())
            .flatten()
    }
}

fn scope_label(scope: PreviewScope, short: bool, p: Palette) -> Stateful<Div> {
    let caption = if short { scope.short() } else { scope.label() };
    div()
        .id("settings-preview")
        .debug_selector(move || caption.into())
        .role(Role::Status)
        .aria_label(scope.label())
        .min_w_0()
        .truncate()
        .text_size(p.interface.px(12.))
        .text_color(rgb(crowbar_ui::compact::signal(p)))
        .child(caption)
}

impl Settings {
    pub(crate) fn confirm_compact(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let single = Layout::fit(w) == Layout::SingleRow;
        let tight = Layout::tight(w);
        let keep = small(
            p,
            page_action_button(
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
            ),
        )
        .aria_label("Keep editing");
        let discard = small(
            p,
            page_action_button(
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
                |this, w, cx| {
                    if this.close_guard.confirming_close {
                        this.discard_and_close(w, cx);
                    }
                },
            ),
        )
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
                    .text_size(p.interface.px(if single { 12. } else { 13. }))
                    .child(if single { "Close?" } else { question }),
            )
            .child(div().flex().items_center().gap_1().child(keep).child(discard))
    }

    pub(crate) fn compact_status(&self, status: String, p: Palette, window: &Window) -> Div {
        let scope = self.draft_scope();
        let bluetooth;
        let notice = match self.page {
            PageId::Appearance => self.pages.appearance.state.compact_notice(),
            PageId::Displays => self.pages.displays.state.compact_notice(),
            PageId::Windows => self.pages.windows.focused_app(window),
            PageId::Network => self.pages.network.state.compact_notice(),
            PageId::Storage => self.pages.storage.compact_notice(window),
            PageId::Sound => self
                .pages
                .sound
                .clipped_name(window)
                .or_else(|| self.pages.sound.state.compact_notice()),
            PageId::About => self.pages.about.state.compact_notice(),
            PageId::DefaultApps => self.pages.default_apps.state.compact_notice(),
            PageId::Input => self.pages.input.state.compact_notice(),
            PageId::Power => self.pages.power.state.compact_notice(),
            PageId::DateTime => self.pages.date_time.compact_notice(),
            PageId::Bluetooth => {
                bluetooth = self.pages.bluetooth.state.compact_notice();
                bluetooth.as_deref()
            }
        };
        let notice = if self.navigation.blocked_by_draft && self.pages.active(self.page).has_unsaved_edits() {
            Some("Save or undo first")
        } else {
            notice
        };
        let label = match (scope, notice) {
            (Some(scope), None) => scope_label(scope, Layout::tight(window), p).aria_description(status),
            _ => {
                let caption = notice.map_or_else(|| status.clone(), str::to_owned);
                div()
                    .id("settings-status")
                    .role(Role::Status)
                    .aria_label(caption.clone())
                    .when(notice.is_some(), |d| d.aria_description(status))
                    .text_size(p.interface.px(12.))
                    .min_w_0()
                    .truncate()
                    .child(caption)
            }
        };
        div().flex().flex_none().items_center().gap_1().child(label.flex_1())
    }
}

impl Settings {
    pub(crate) fn reload_button(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let active = self.pages.active(self.page);
        page_action_button(
            PageAction {
                id: "error-reload".into(),
                focus: if self.page == PageId::Appearance {
                    &self.reload_focus
                } else {
                    &self.footer_refresh_focus
                },
                label: active.reload_label().into(),
                p,
                primary: false,
                enabled: !self.pages.any_save_busy() && active.can_refresh(),
            },
            w,
            cx,
            |this, w, cx| this.reload(&crate::Reload, w, cx),
        )
        .map(crate::pages::common::fresh_click)
    }

    pub(crate) fn page_error(&self, layout: Layout) -> Option<String> {
        let page = self.pages.active(self.page);
        let message = page.error()?;
        let status = match (layout, self.page) {
            (Layout::Compact, PageId::Appearance) => {
                let rows = self.pages.appearance.state.personalization_conflicts();
                (!rows.is_empty()).then(|| rows.join("\n"))
            }
            (Layout::Compact, PageId::Displays) => Some(page.footer_status()),
            (Layout::Compact, PageId::Storage) => self.pages.storage.snapshot_result(),
            _ => None,
        };
        match status {
            Some(status) => Some(format!("{status}\n{message}")),
            None => Some(message),
        }
    }

    pub(crate) fn error_action(&self, message: String, p: Palette, w: &Window, cx: &Context<Self>) -> Div {
        let button = page_action_button(
            PageAction {
                id: "settings-details".into(),
                focus: &self.navigation.details,
                label: "Error details".into(),
                p,
                primary: false,
                enabled: true,
            },
            w,
            cx,
            |this, w, cx| {
                this.navigation.panel = Some(Panel::Error);
                this.navigation.message.set_offset(Default::default());
                w.focus(&this.navigation.pages, cx);
                cx.notify();
            },
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(small(p, button).aria_description(message))
            .child(div().flex_1())
    }

    pub(crate) fn dismiss_error(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.navigation.panel = None;
        w.focus(&self.navigation.details, cx);
        cx.notify();
    }

    pub(crate) fn error_details(&self, message: String, p: Palette, w: &Window, cx: &Context<Self>) -> Div {
        let back = page_action_button(
            PageAction {
                id: "error-back".into(),
                focus: &self.navigation.pages,
                label: "Back".into(),
                p,
                primary: false,
                enabled: true,
            },
            w,
            cx,
            Self::dismiss_error,
        );
        let handle = &self.navigation.message;
        div()
            .when(self.page != PageId::Appearance, |panel| {
                panel.on_action(cx.listener(Self::reload))
            })
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if crate::scroll::read(&this.navigation.message, event) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_1()
                    .flex_none()
                    .bg(rgb(p.surface))
                    .child(small(p, back))
                    .when(
                        self.pages.active(self.page).footer_mode() == crate::pages::FooterMode::Refresh
                            || self.page == PageId::Appearance,
                        |row| row.child(small(p, self.reload_button(p, w, cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("error-scroller")
                            .track_scroll(handle)
                            .overflow_y_scroll()
                            .size_full()
                            .py_1()
                            .pl_2()
                            .pr(px(18.))
                            .child(
                                div()
                                    .id("settings-error")
                                    .role(Role::Alert)
                                    .aria_label(message.clone())
                                    .text_size(p.interface.px(13.))
                                    .line_height(p.interface.line(18.))
                                    .child(message),
                            ),
                    )
                    .child(crate::scroll::bar(handle, p)),
            )
    }
}
