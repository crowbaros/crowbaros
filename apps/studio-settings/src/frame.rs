use crate::layout::{Layout, small};
use crate::{
    Settings,
    pages::{
        PageId,
        common::{PageAction, page_action_button, tab_focus},
    },
    theme::Palette,
};
use crowbar_ui::compact::{PageTab, disclosure, page_after, page_tab};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, ScrollHandle, Stateful, Window, div, prelude::*, px, rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Panel {
    Pages,
    Error,
}

pub(crate) struct Navigation {
    pub(crate) panel: Option<Panel>,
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
        let had_details = self.navigation.details.is_focused(window);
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
        let focused = self.sidebar_focus.iter().position(|f| f.is_focused(window));
        let scroll = &self.navigation.scroll;
        let in_view = scroll.top_item()..=scroll.bottom_item();
        let Some(index) = page_after(event, focused, in_view, self.sidebar_focus.len()) else {
            return;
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
        let label = self.page.label();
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
                .child(self.screen_button(p, w, cx));
        }
        let open = self.navigation.panel == Some(Panel::Pages);
        let caption = if open {
            "Back"
        } else if self.page == PageId::RemoteAccess && show_screen_button(w) && w.viewport_size().width < p.grow(208.) {
            "Remote"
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
            .when(show_screen_button(w), |row| row.child(self.screen_button(p, w, cx)))
    }

    pub(crate) fn page_tab(&self, page: PageId, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let settings = cx.entity().downgrade();
        page_tab(
            PageTab {
                id: ("sidebar", page.index()).into(),
                icon: page.icon(),
                label: page.label().into(),
                selected: self.page == page,
                focus: &self.sidebar_focus[page.index()],
            },
            p,
            w,
            move |w, cx| {
                let _ = settings.update(cx, |this, cx| this.select_page(page, w, cx));
            },
        )
    }

    pub(crate) fn sidebar_tabs(&self, roomy: bool, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let height = if roomy {
            p.grow(Layout::TAB)
        } else {
            px(Layout::TAB).max(p.interface.line(23.) + px(6.))
        };
        let tabs = PageId::ALL.map(|page| {
            let tab = self.page_tab(page, p, w, cx).h(height).rounded(px(7.));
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
            .children(PageId::ALL.map(|page| {
                self.page_tab(page, p, w, cx)
                    .h(p.grow(28.))
                    .rounded(px(6.))
                    .when(Layout::tight(w), |tab| tab.px_1().gap_1())
            }));
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(list)
            .child(crate::scroll::bar(&self.navigation.scroll, p, w))
    }

    pub(crate) fn compact_status(&self, status: String, p: Palette, window: &Window) -> Div {
        let bluetooth;
        let notice = match self.page {
            PageId::Appearance | PageId::Wallpapers | PageId::RemoteAccess | PageId::McpServers => None,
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
        let caption = notice.map_or_else(|| status.clone(), str::to_owned);
        let label = div()
            .id("settings-status")
            .role(Role::Status)
            .aria_label(caption.clone())
            .when(notice.is_some(), |d| d.aria_description(status))
            .text_size(p.interface.px(12.))
            .min_w_0()
            .truncate()
            .child(caption);
        div().flex().flex_none().items_center().gap_1().child(label.flex_1())
    }
}

impl Settings {
    pub(crate) fn reload_button(&self, p: Palette, w: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let active = self.pages.active(self.page);
        page_action_button(
            PageAction {
                id: "error-reload".into(),
                focus: &self.footer_refresh_focus,
                label: "Refresh".into(),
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
            .on_action(cx.listener(Self::reload))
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
                    .when(self.pages.active(self.page).has_footer(), |row| {
                        row.child(small(p, self.reload_button(p, w, cx)))
                    }),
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
                    .child(crate::scroll::bar(handle, p, w)),
            )
    }
}
