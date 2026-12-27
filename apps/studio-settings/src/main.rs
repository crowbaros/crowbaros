// SPDX-License-Identifier: MIT
mod async_state;
mod bluetooth;
mod date_time;
mod displays;
mod frame;
mod fulcrum;
mod latest;
mod layout;
mod network;
mod pages;
mod scroll;
mod sound;
mod storage;
mod system_info;
mod theme;
#[cfg(test)]
mod tree_tests;

use crowbar_actions::appearance::{self, AppearancePaths, WallpaperTarget};
use crowbar_actions::idle_art::IdleArtPaths;
use crowbar_actions::input::InputPaths;
use crowbar_actions::power::PowerPaths;
use crowbar_actions::watch::{
    AppearanceWatcher, IdleArtWatcher, InputWatcher, PowerWatcher, TimeFormatWatcher, WatchHandle,
};
use crowbar_actions::windows::{SocketWindows, show_running_app};
use crowbar_protocol::settings::{ControlReply, ControlRequest, NavigateOutcome, SettingsApp};
use crowbar_ui::settings_navigation::{AcquireOutcome, acquire_or_forward};
use crowbar_ui::{
    FontBook, WindowControlFocus, bind_text_input_keys, bootstrap_app, sidebar, status_footer, titlebar,
    window_controls,
};
use frame::{Navigation, Panel};
use gpui::{
    App, Bounds, Context, FocusHandle, KeyBinding, Role, TitlebarOptions, Window, WindowBounds, WindowOptions, actions,
    div, prelude::*, px, rgb, size,
};
use layout::Layout;
use pages::appearance::Section;
use pages::common::{PageAction, page_action_button, tab_focus};
use pages::{Backends, PageId, PagePart, Pages, SettingsPage, WallpaperSection};

actions!(
    studio,
    [
        Next,
        Previous,
        SettingsPages,
        FullScreen,
        Undo,
        Reload,
        Quit,
        Cancel,
        SearchThemes,
        EditStyle,
        EditTypography,
        EditIcons,
        EditCursor,
        AddWallpapers,
        OpenStudio
    ]
);

pub(crate) struct Settings {
    root: FocusHandle,
    navigation: Navigation,
    display_size: Option<gpui::Size<gpui::Pixels>>,
    window_controls_focus: WindowControlFocus,
    sidebar_focus: [FocusHandle; PageId::ALL.len()],
    footer_refresh_focus: FocusHandle,
    appearance_watch: Option<WatchHandle>,
    _input_watch: Option<WatchHandle>,
    _power_watch: Option<WatchHandle>,
    _idle_art_watch: Option<WatchHandle>,
    restored_focus: bool,
    desktop_page: PageId,
    pub(crate) page: PageId,
    pub(crate) pages: Pages,
}

impl Settings {
    #[cfg(test)]
    fn new(paths: AppearancePaths, backends: Backends, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_at_page(paths, backends, PageId::Appearance, window, cx)
    }

    fn new_at_page(
        paths: AppearancePaths,
        backends: Backends,
        initial_page: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Studio Settings");
        cx.observe_window_bounds(window, Self::fit_display).detach();
        cx.observe_window_display(window, |this, window, cx| {
            this.fit_display(window, cx);
            if this.page == PageId::Windows && this.pages.windows.can_refresh() {
                this.pages.windows.refresh(cx);
            }
        })
        .detach();
        let handle = window.window_handle();
        cx.observe_keystrokes(move |this, event, w, _| {
            if event.action.is_some() && w.window_handle() == handle {
                this.navigation.browsing = false;
            }
        })
        .detach();
        cx.on_focus_lost(window, Self::restore_focus).detach();
        let (tx, rx) = async_channel::bounded(1);
        let watch_settings = backends.watch_settings;
        let watched = paths.clone();
        let open = cx.background_executor().spawn(async move {
            watch_settings
                .then(|| AppearanceWatcher::spawn_with_catalog(watched, move |_| tx.force_send(()).is_ok()))
                .transpose()
        });
        cx.spawn(async move |this, cx| {
            let handle = open.await;
            let opened = this.update(cx, |this, cx| {
                match handle {
                    Ok(handle) => this.appearance_watch = handle,
                    Err(err) => log::warn!("STUDIO event=appearance-watch-failed {err}"),
                }
                this.pages.wallpapers.appearance.read_store(cx);
            });
            if opened.is_err() {
                return;
            }
            while rx.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| this.pages.wallpapers.appearance.read_store(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let (input_watch_handle, power_watch_handle, idle_art_watch_handle) = if watch_settings {
            (
                Self::watch_input(&paths, cx),
                Self::watch_power(&paths, cx),
                backends
                    .idle_paths
                    .as_ref()
                    .ok()
                    .and_then(|paths| Self::watch_idle_art(paths.clone(), cx)),
            )
        } else {
            (None, None, None)
        };
        let pages = Pages::new(paths, backends, window, cx);

        let mut settings = Self {
            root: cx.focus_handle(),
            navigation: Navigation::new(cx),
            display_size: display_size(window, cx),
            window_controls_focus: WindowControlFocus::new(cx),
            sidebar_focus: std::array::from_fn(|_| tab_focus(cx)),
            footer_refresh_focus: tab_focus(cx),
            appearance_watch: None,
            _input_watch: input_watch_handle,
            _power_watch: power_watch_handle,
            _idle_art_watch: idle_art_watch_handle,
            restored_focus: false,
            desktop_page: if initial_page == PageId::Wallpapers {
                initial_page
            } else {
                PageId::Appearance
            },
            page: initial_page,
            pages,
        };
        if initial_page == PageId::Appearance {
            window.focus(settings.pages.wallpapers.appearance.initial_focus(), cx);
        } else {
            window.focus(settings.page_focus(window), cx);
            settings.pages.active_mut(initial_page).on_enter(cx);
        }
        settings
    }

    pub(crate) fn handle_external_navigation(
        &mut self,
        request: ControlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ControlReply {
        let ControlRequest::Navigate { target, .. } = request;
        let part = target.as_deref().and_then(PagePart::from_arg);
        let requested_page = match target.as_deref() {
            Some(raw) => match PageId::from_arg(raw) {
                Some(page) => Some(page),
                None => {
                    return ControlReply::Error {
                        message: format!("Unknown Studio Settings page '{raw}'"),
                    };
                }
            },
            None => None,
        };

        window.activate_window();
        cx.activate(true);

        self.navigation.browsing = false;
        if self.pages.any_save_busy() {
            cx.notify();
            return ControlReply::Ok {
                outcome: NavigateOutcome::BlockedByDraft,
            };
        }

        if let Some(next) = requested_page
            && next != self.page
        {
            if self.page == PageId::Displays && self.pages.displays.has_pending_mode_confirm() {
                cx.notify();
                return ControlReply::Ok {
                    outcome: NavigateOutcome::BlockedByDraft,
                };
            }
            self.select_page(next, window, cx);
            self.open_part(next, part, window, cx);
            return ControlReply::Ok {
                outcome: NavigateOutcome::Navigated,
            };
        }

        let covered = match self.navigation.panel {
            Some(Panel::Pages) => true,
            Some(Panel::Error) => requested_page.is_some(),
            None => false,
        };
        if covered {
            self.navigation.panel = None;
            window.focus(self.page_focus(window), cx);
        }
        if let Some(page) = requested_page {
            self.open_part(page, part, window, cx);
        }
        cx.notify();
        ControlReply::Ok {
            outcome: NavigateOutcome::Navigated,
        }
    }

    fn open_part(&mut self, page: PageId, part: Option<PagePart>, window: &mut Window, cx: &mut Context<Self>) {
        match part {
            Some(PagePart::TimeZonePicker) => self.pages.date_time.pick_time_zone(window, cx),
            Some(PagePart::LockScreen) => self.pages.wallpapers.open_tab(WallpaperTarget::Lock, window, cx),
            None if page == PageId::Wallpapers => self.pages.wallpapers.leave_lock_screen(window, cx),
            None => {}
        }
    }

    fn watch_input(paths: &AppearancePaths, cx: &mut Context<Self>) -> Option<WatchHandle> {
        let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
        let (input_tx, input_rx) = async_channel::unbounded();
        match InputWatcher::spawn_with(input_paths, move |snapshot| input_tx.send_blocking(snapshot).is_ok()) {
            Ok(handle) => {
                cx.spawn(async move |this, cx| {
                    while let Ok(snapshot) = input_rx.recv().await {
                        let updated = this.update(cx, |this, cx| {
                            if this.pages.input.state.should_refresh_for_external_snapshot(snapshot) {
                                log::info!("STUDIO event=input-external-update");
                                this.pages.input.refresh(cx);
                            }
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                Some(handle)
            }
            Err(err) => {
                log::warn!("STUDIO event=input-watch-failed {err}");
                None
            }
        }
    }

    fn watch_power(paths: &AppearancePaths, cx: &mut Context<Self>) -> Option<WatchHandle> {
        let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
        let (power_tx, power_rx) = async_channel::unbounded();
        match PowerWatcher::spawn_with(power_paths, move |snapshot| power_tx.send_blocking(snapshot).is_ok()) {
            Ok(handle) => {
                cx.spawn(async move |this, cx| {
                    while let Ok(snapshot) = power_rx.recv().await {
                        let updated = this.update(cx, |this, cx| {
                            if this.pages.power.state.should_refresh_for_external_snapshot(snapshot) {
                                log::info!("STUDIO event=power-external-update");
                                this.pages.power.refresh(cx);
                            }
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                Some(handle)
            }
            Err(err) => {
                log::warn!("STUDIO event=power-watch-failed {err}");
                None
            }
        }
    }

    fn watch_idle_art(idle_paths: IdleArtPaths, cx: &mut Context<Self>) -> Option<WatchHandle> {
        let (tx, rx) = async_channel::bounded(1);
        match IdleArtWatcher::spawn_with(idle_paths, move |_| tx.force_send(()).is_ok()) {
            Ok(handle) => {
                cx.spawn(async move |this, cx| {
                    while rx.recv().await.is_ok() {
                        let updated = this.update(cx, |this, cx| {
                            log::info!("STUDIO event=idle-art-external-update");
                            this.pages.power.refresh_idle_external(cx);
                        });
                        if updated.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                Some(handle)
            }
            Err(err) => {
                log::warn!("STUDIO event=idle-art-watch-failed {err}");
                None
            }
        }
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lost = window.focused(cx);
        self.pages.active_mut(self.page).restore_focus(window, cx);
        self.restored_focus = window.focused(cx) != lost;
    }

    fn confirm_restored_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.restored_focus) {
            cx.defer_in(window, |this, window, cx| {
                if !this.root.contains_focused(window, cx) {
                    this.restore_focus(window, cx);
                }
            });
        }
    }

    fn shows_desktop_page(&self) -> bool {
        matches!(self.page, PageId::Appearance | PageId::Wallpapers)
    }

    fn select_page(&mut self, next: PageId, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != next {
            self.pages.active_mut(self.page).on_leave(cx);
            self.navigation.content.set_offset(Default::default());
            self.navigation.reveal = false;
        }
        self.page = next;
        if self.shows_desktop_page() {
            self.desktop_page = next;
        }
        self.navigation.panel = None;
        self.fit_display(window, cx);
        window.focus(self.page_focus(window), cx);
        self.pages.active_mut(next).on_enter(cx);
        cx.notify();
    }

    pub(crate) fn open_wallpapers(&mut self, section: WallpaperSection, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("STUDIO event=open-wallpapers section={section:?}");
        self.select_page(PageId::Wallpapers, window, cx);
        self.pages.wallpapers.open(section, window, cx);
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pages.any_save_busy() && self.pages.active_mut(self.page).undo(cx) {
            self.pages.active_mut(self.page).close_choices(window, cx);
        }
    }

    fn reload(&mut self, _: &Reload, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.any_save_busy() || !self.pages.active(self.page).can_refresh() {
            return;
        }
        if !self.pages.active_mut(self.page).refresh(cx) {
            return;
        }
        if self.pages.active(self.page).keep_focus_on_refresh(window) {
            self.navigation.browsing = false;
            self.navigation.reveal = true;
        } else if self.pages.active(self.page).has_footer() && self.navigation.reader.contains_focused(window, cx) {
            window.focus(&self.footer_refresh_focus, cx);
        }
    }

    fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_window_close(window, cx) {
            cx.quit();
        }
    }

    fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pages.any_save_busy() {
            return false;
        }
        self.pages.windows.dismiss_guide(cx);
        if self.pages.displays.revert_pending_mode_sync() {
            cx.notify();
            return !self.pages.wallpapers.close_once_idle(cx);
        }
        self.page = PageId::Displays;
        self.pages.displays.focus_revert(window, cx);
        cx.notify();
        false
    }
}

impl Settings {
    fn fit_display(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.page, PageId::Displays | PageId::Windows) {
            return;
        }
        let Some(size) = display_size(window, cx) else { return };
        let previous = self.display_size.replace(size);
        if self.page == PageId::Windows && previous != Some(size) {
            self.pages.windows.refresh(cx);
        }
        self.navigation.reveal |= !self.navigation.browsing;
        if previous
            .is_some_and(|old| maximize_on_shrink(window.window_bounds(), window.window_decorations(), old, size))
        {
            window.zoom_window();
        }
    }

    fn window_frame(
        &self,
        layout: Layout,
        p: theme::Palette,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let save_busy = self.pages.any_save_busy();
        div()
            .id("studio-settings")
            .key_context("StudioSettings")
            .when(self.navigation.panel.is_none() && layout != Layout::SingleRow, |d| {
                d.on_key_down(cx.listener(|this, event, _, cx| {
                    if scroll::read(this.content(), event) {
                        this.navigation.browsing = true;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
            })
            .track_focus(&self.root)
            .capture_key_down(cx.listener(|this, _, _, _| this.navigation.browsing = false))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.navigation.browsing = true))
            .on_scroll(cx.listener(|this, _, _, _| this.navigation.browsing = true))
            .on_action(cx.listener(|this, _: &SettingsPages, w, cx| this.toggle_pages(w, cx)))
            .on_action(cx.listener(|_, _: &FullScreen, w, cx| {
                w.toggle_fullscreen();
                cx.notify();
            }))
            .when(self.navigation.panel.is_none() && layout != Layout::SingleRow, |d| {
                d.on_action(cx.listener(|this, undo: &Undo, window, cx| {
                    if !this.pages.wallpapers.typing(window, cx) {
                        this.undo(undo, window, cx);
                    }
                }))
                .on_action(cx.listener(Self::reload))
                .when(self.page == PageId::Appearance, |d| {
                    d.on_action(cx.listener(|this, _: &SearchThemes, window, cx| {
                        this.pages.wallpapers.appearance.focus_search(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &EditStyle, window, cx| {
                        this.pages
                            .wallpapers
                            .appearance
                            .open_section(Section::Desktop, window, cx);
                        this.navigation.reveal = true;
                    }))
                    .on_action(cx.listener(|this, _: &EditTypography, window, cx| {
                        this.pages
                            .wallpapers
                            .appearance
                            .open_section(Section::Typography, window, cx);
                        this.navigation.reveal = true;
                    }))
                    .on_action(cx.listener(|this, _: &EditIcons, window, cx| {
                        this.pages
                            .wallpapers
                            .appearance
                            .open_section(Section::Icons, window, cx);
                        this.navigation.reveal = true;
                    }))
                    .on_action(cx.listener(|this, _: &EditCursor, window, cx| {
                        this.pages
                            .wallpapers
                            .appearance
                            .open_section(Section::Cursor, window, cx);
                        this.navigation.reveal = true;
                    }))
                    .on_action(cx.listener(|this, _: &OpenStudio, _, cx| {
                        this.pages.wallpapers.appearance.open_studio(cx);
                    }))
                })
                .when(self.page == PageId::Wallpapers, |d| {
                    d.on_action(cx.listener(|this, _: &SearchThemes, window, cx| {
                        this.pages.wallpapers.focus_search(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &AddWallpapers, _, cx| {
                        this.pages.wallpapers.choose_files(cx);
                    }))
                })
            })
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(|this, _: &Next, w, cx| {
                w.focus_next(cx);
                cx.notify();
                log::info!("STUDIO event=focus-next");
                this.pages.active_mut(this.page).clear_transient_status();
            }))
            .on_action(cx.listener(|_, _: &Previous, w, cx| {
                w.focus_prev(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                if this.navigation.panel == Some(Panel::Error) {
                    this.dismiss_error(window, cx);
                } else if this.navigation.panel == Some(Panel::Pages) {
                    this.toggle_pages(window, cx);
                } else {
                    this.pages.active_mut(this.page).cancel_escape(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .py(px(Layout::fullscreen_edge(window)))
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(f32::from(window.rem_size())))
            .when(Layout::has_titlebar(window), |d| {
                d.child(titlebar(
                    "Studio Settings",
                    window_controls(p, window, {
                        let entity = cx.weak_entity();
                        move |w, cx| {
                            let _ = entity.update(cx, |this, cx| this.quit(&Quit, w, cx));
                        }
                    })
                    .focus(&self.window_controls_focus)
                    .close_enabled(!save_busy),
                    p,
                ))
            })
    }
}

impl Settings {
    fn content(&self) -> &gpui::ScrollHandle {
        let own = self.pages.active(self.page).scroll();
        own.unwrap_or(&self.navigation.content)
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.confirm_restored_focus(window, cx);
        let layout = Layout::fit(window);
        let hidden = !self.shows_desktop_page() || self.navigation.panel == Some(Panel::Pages);
        if self.pages.wallpapers.appearance.state.calls_back() && hidden {
            self.select_page(self.desktop_page, window, cx);
        }
        self.prepare_frame(layout, window, cx);
        let compact = layout != Layout::Sidebar;
        let p = self.pages.wallpapers.appearance.palette(&FontBook::current(cx));
        let frame = self.window_frame(layout, p, window, cx);
        if layout == Layout::SingleRow {
            if self.page == PageId::Displays
                && let Some(prompt) = self.pages.displays.single_row_confirmation(p, window, cx)
            {
                return frame.child(prompt);
            }
            return frame.child(self.frame_top(p, window, cx));
        }
        if self.navigation.panel == Some(Panel::Error)
            && let Some(message) = self.page_error(layout)
        {
            return frame.child(self.error_details(message, p, window, cx));
        }
        if self.navigation.panel == Some(Panel::Pages) {
            return frame
                .child(self.frame_top(p, window, cx))
                .child(self.page_list(p, window, cx));
        }
        self.pages
            .active_mut(self.page)
            .prepare_render(p, window, &self.footer_refresh_focus, cx);

        let save_busy = self.pages.any_save_busy();
        let active = self.pages.active(self.page);
        let can_refresh = active.can_refresh();
        let active_error = self.page_error(layout);
        let status = active.footer_status();
        let own_footer = active
            .footer(p, window, cx)
            .filter(|_| !compact || active_error.is_none());
        let show_footer = active.has_footer() || own_footer.is_some() || (compact && active_error.is_some());
        let inset = layout.inset(window);
        let vertical_inset = if self.page == PageId::Displays && Layout::single_line_controls(window) {
            2.
        } else if compact {
            6.
        } else if active.has_footer() {
            24.
        } else if pages::appearance::short_window(window) {
            12.
        } else {
            16.
        };
        let content = active
            .render(p, window, cx)
            .font(p.interface.font())
            .text_size(p.interface.px(f32::from(window.rem_size())));
        let top_row = active.top_row(p, window, cx);
        let handle = active.scroll().unwrap_or(&self.navigation.content);
        let reader = &self.navigation.reader;
        let reveal = std::mem::take(&mut self.navigation.reveal)
            || !self.navigation.browsing && window.last_input_was_keyboard();
        let content = scroll::follow(div().child(content), handle, reveal, Some(reader))
            .id("settings-content")
            .track_scroll(handle)
            .track_focus(reader)
            .role(Role::Group)
            .aria_label(format!("{} settings", self.page.label()))
            .on_action(cx.listener(|this, _: &Next, w, cx| {
                this.pages.active_mut(this.page).close_choices(w, cx);
                cx.propagate();
            }))
            .on_action(cx.listener(|this, _: &Previous, w, cx| {
                this.pages.active_mut(this.page).close_choices(w, cx);
                cx.propagate();
            }));

        let viewport = div()
            .flex()
            .flex_col()
            .relative()
            .flex_1()
            .min_h_0()
            .children(top_row.map(|row| div().flex_none().px(px(inset)).pt(px(4.)).child(row)))
            .child(
                content
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(px(vertical_inset))
                    .when(vertical_inset < 16., gpui::Styled::pb_2)
                    .px(px(inset)),
            )
            .child(scroll::bar(handle, p, window));
        let roomy = Layout::sidebar_has_room(PageId::ALL.len(), p, window);
        let mut nav = sidebar(layout.sidebar(p.text_size()), p)
            .border_r_0()
            .gap_1()
            .when(!roomy, |d| d.py(px(8.)).gap(px(1.)))
            .id("settings-sidebar")
            .role(Role::TabList)
            .aria_label("Settings pages")
            .child(self.sidebar_tabs(roomy, p, window, cx));
        let wide_full = window.is_fullscreen();
        nav = nav
            .when(wide_full, |d| d.child(self.screen_button(p, window, cx)))
            .when(!wide_full && roomy, |d| {
                d.child(
                    div()
                        .text_size(p.interface.px(12.))
                        .text_color(rgb(p.muted))
                        .child("CrowbarOS"),
                )
            });

        let footer_text = (!compact && !status.trim().is_empty()).then(|| status.clone());
        let line = if compact && let Some(message) = &active_error {
            self.error_action(message.clone(), p, window, cx)
        } else if compact {
            self.compact_status(status, p, window)
        } else {
            status_footer(status, p)
        };
        let footer = own_footer.unwrap_or_else(|| line.id("settings-footer"));
        let footer = footer
            .when_some(footer_text, |d, text| d.role(Role::Status).aria_label(text))
            .when(active.has_footer(), |d| {
                d.child(
                    page_action_button(
                        PageAction {
                            id: "footer-refresh".into(),
                            focus: &self.footer_refresh_focus,
                            label: "Refresh".into(),
                            p,
                            primary: false,
                            enabled: can_refresh && !save_busy,
                        },
                        window,
                        cx,
                        |this, w, cx| {
                            if !this.pages.active(this.page).keep_focus_on_refresh(w) {
                                w.focus(&this.footer_refresh_focus, cx);
                            }
                            this.reload(&Reload, w, cx);
                        },
                    )
                    .when(active.keep_focus_on_refresh(window), |button| {
                        button.on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    })
                    .when(compact, |b| layout::small(p, b))
                    .when(!compact, |button| {
                        layout::quiet(p, button).when(self.footer_refresh_focus.is_focused(window), |b| {
                            crowbar_ui::compact::focus_ring(b, p)
                        })
                    }),
                )
            });

        frame.when(compact, |d| d.child(self.frame_top(p, window, cx))).child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .when(!compact, |d| d.child(nav))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(viewport)
                        .when_some(active_error.filter(|_| !compact), |d, error_msg| {
                            d.child(
                                div()
                                    .px(px(inset))
                                    .py_3()
                                    .border_t_1()
                                    .border_color(rgb(p.line))
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .flex_shrink_0()
                                    .child(
                                        div()
                                            .id("settings-error")
                                            .role(Role::Status)
                                            .aria_label(error_msg.clone())
                                            .flex_1()
                                            .min_w(px(0.))
                                            .text_size(p.interface.px(12.))
                                            .child(error_msg),
                                    ),
                            )
                        })
                        .when(show_footer, |d| {
                            d.child(
                                footer
                                    .px(px(inset))
                                    .py_2()
                                    .border_t_0()
                                    .min_h(px(52.))
                                    .when(compact, |d| d.px(px(6.)).py(px(4.)).min_h(px(Layout::ACTIONS)))
                                    .bg(rgb(p.surface)),
                            )
                        }),
                ),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Run {
        page: Option<PageId>,
        part: Option<PagePart>,
    },
    PrintVersion,
    PrintHelp,
    PrintSettings,
}

fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    let mut page = None;
    let mut part = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => return Ok(CliAction::PrintVersion),
            "--help" | "-h" => return Ok(CliAction::PrintHelp),
            "--print-settings" => return Ok(CliAction::PrintSettings),
            "--page" => {
                let val = iter.next().ok_or(
                    "--page requires appearance, wallpapers, displays, network, sound, bluetooth, input, power, date-time, default-apps, about, or storage",
                )?;
                page = Some(PageId::from_arg(val).ok_or_else(|| {
                    format!(
                        "unknown page '{val}' (expected appearance, wallpapers, displays, network, sound, bluetooth, input, power, date-time, default-apps, about, or storage)"
                    )
                })?);
                part = PagePart::from_arg(val);
            }
            other => {
                if let Some(parsed) = PageId::from_arg(other) {
                    page = Some(parsed);
                    part = PagePart::from_arg(other);
                } else {
                    return Err(format!(
                        "Usage: crowbaros-studio-settings [--version|--print-settings|--page PAGE|crowbar-studio-settings://PAGE] (unexpected '{other}')"
                    ));
                }
            }
        }
    }
    Ok(CliAction::Run { page, part })
}

fn bind_settings_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-l", SettingsPages, Some("StudioSettings")),
        KeyBinding::new("f11", FullScreen, Some("StudioSettings")),
        KeyBinding::new("tab", Next, Some("StudioSettings")),
        KeyBinding::new("shift-tab", Previous, Some("StudioSettings")),
        KeyBinding::new("f5", Reload, Some("StudioSettings")),
        KeyBinding::new("ctrl-f", SearchThemes, Some("StudioSettings")),
        KeyBinding::new("ctrl-shift-i", EditStyle, Some("StudioSettings")),
        KeyBinding::new("ctrl-shift-t", EditTypography, Some("StudioSettings")),
        KeyBinding::new("ctrl-shift-o", EditIcons, Some("StudioSettings")),
        KeyBinding::new("ctrl-shift-p", EditCursor, Some("StudioSettings")),
        KeyBinding::new("ctrl-shift-e", OpenStudio, Some("StudioSettings")),
        KeyBinding::new("ctrl-o", AddWallpapers, Some("StudioSettings")),
        KeyBinding::new("ctrl-z", Undo, Some("StudioSettings")),
        KeyBinding::new("ctrl-q", Quit, Some("StudioSettings")),
        KeyBinding::new("escape", Cancel, Some("StudioSettings")),
    ]);
}

fn display_size(window: &Window, cx: &App) -> Option<gpui::Size<gpui::Pixels>> {
    let display = window.display(cx)?;
    Some(display.physical_size().map_or_else(
        || display.visible_bounds().size,
        |size| size.to_pixels(window.scale_factor()),
    ))
}

fn opening_size() -> gpui::Size<gpui::Pixels> {
    size(px(980.), px(720.))
}

fn has_opening_room(window: gpui::Size<gpui::Pixels>, display: gpui::Size<gpui::Pixels>) -> bool {
    display.width >= window.width + px(96.) && display.height >= window.height + px(128.)
}

fn maximize_on_shrink(
    window: WindowBounds,
    decorations: gpui::Decorations,
    before: gpui::Size<gpui::Pixels>,
    after: gpui::Size<gpui::Pixels>,
) -> bool {
    let WindowBounds::Windowed(bounds) = window else {
        return false;
    };
    if matches!(decorations, gpui::Decorations::Client { tiling } if tiling.is_tiled()) {
        return false;
    }
    let lost_room = bounds.size == opening_size() && !has_opening_room(bounds.size, after);
    let too_large = bounds.size.width >= after.width || bounds.size.height >= after.height;
    (after.width < before.width || after.height < before.height) && (lost_room || too_large)
}

fn opening_bounds(
    bounds: Bounds<gpui::Pixels>,
    primary: Option<gpui::Size<gpui::Pixels>>,
    displays: &[gpui::Size<gpui::Pixels>],
) -> WindowBounds {
    let screen = primary.or(match displays {
        [only] => Some(*only),
        _ => None,
    });
    match screen {
        Some(size) if !has_opening_room(bounds.size, size) => WindowBounds::Maximized(bounds),
        _ => WindowBounds::Windowed(bounds),
    }
}

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (requested_page, part) = match parse_cli(&args) {
        Ok(CliAction::PrintVersion) => {
            println!(
                "crowbaros-studio-settings {} (GPUI 0.3.15; Wayland)",
                env!("CARGO_PKG_VERSION")
            );
            return std::process::ExitCode::SUCCESS;
        }
        Ok(CliAction::PrintHelp) => {
            println!(
                "crowbaros-studio-settings [--version|--print-settings|--page appearance|wallpapers|displays|network|sound|bluetooth|input|power|date-time|default-apps|about|storage] [crowbar-studio-settings://PAGE]"
            );
            return std::process::ExitCode::SUCCESS;
        }
        Ok(CliAction::PrintSettings) => {
            let paths = match AppearancePaths::for_user() {
                Ok(paths) => paths,
                Err(e) => {
                    eprintln!("Studio Settings: {}", e.message);
                    return std::process::ExitCode::FAILURE;
                }
            };
            let saved = match appearance::get(&paths) {
                Ok(saved) => saved,
                Err(e) => {
                    eprintln!("Studio Settings: {}", e.message);
                    return std::process::ExitCode::FAILURE;
                }
            };
            match serde_json::to_string_pretty(&saved) {
                Ok(text) => println!("{text}"),
                Err(e) => {
                    eprintln!("Studio Settings: {e}");
                    return std::process::ExitCode::FAILURE;
                }
            }
            return std::process::ExitCode::SUCCESS;
        }
        Ok(CliAction::Run { page, part }) => (page, part),
        Err(e) => {
            eprintln!("Studio Settings: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let nav_request = ControlRequest::Navigate {
        target: part
            .map(PagePart::uri)
            .or_else(|| requested_page.map(|page| page.to_protocol().uri()))
            .map(str::to_owned),
    };
    let (_instance_guard, navigation) = match acquire_or_forward(
        &SettingsApp::StudioSettings.control_socket_for_current_user(),
        &nav_request,
    ) {
        Ok(AcquireOutcome::Forwarded(reply)) => {
            return match reply {
                ControlReply::Ok { .. } => {
                    let _ = show_running_app(
                        &SocketWindows::from_env(),
                        SettingsApp::StudioSettings.app_id(),
                        std::env::var_os("XDG_ACTIVATION_TOKEN"),
                    );
                    std::process::ExitCode::SUCCESS
                }
                ControlReply::Error { message } => {
                    eprintln!("Studio Settings: {message}");
                    std::process::ExitCode::FAILURE
                }
            };
        }
        Ok(AcquireOutcome::Primary(listener)) => crowbar_ui::SettingsNavigation::start(listener),
        Err(err) => {
            eprintln!("Studio Settings: {err}");
            return std::process::ExitCode::FAILURE;
        }
    };

    let paths = match AppearancePaths::for_user() {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("Studio Settings: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let initial_page = requested_page.unwrap_or(PageId::Appearance);
    gpui_platform::application().run(move |cx: &mut App| {
        bootstrap_app(cx);
        crowbar_ui::time_format::follow(cx, |updates| {
            TimeFormatWatcher::for_user(move |format| updates.force_send(format).is_ok()).ok()
        });
        bind_text_input_keys(cx);
        bind_settings_keys(cx);
        let bounds = Bounds::centered(None, opening_size(), cx);
        let primary = cx.primary_display().map(|display| display.visible_bounds().size);
        let displays = cx
            .displays()
            .iter()
            .map(|display| display.visible_bounds().size)
            .collect::<Vec<_>>();
        let placement = opening_bounds(bounds, primary, &displays);
        #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
        cx.open_window(
            WindowOptions {
                window_bounds: Some(placement),
                window_min_size: Some(size(px(800.), px(640.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Studio Settings".into()),
                    ..Default::default()
                }),
                app_id: Some(SettingsApp::StudioSettings.app_id().into()),
                ..Default::default()
            },
            move |w, cx| {
                let entity = cx.new(|cx| Settings::new_at_page(paths, Backends::system(), initial_page, w, cx));
                entity.update(cx, |this, cx| this.open_part(initial_page, part, w, cx));
                let weak = entity.downgrade();
                w.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |this, cx| this.request_window_close(window, cx))
                        .unwrap_or(true)
                });
                navigation.attach(&entity, w, cx, Settings::handle_external_navigation);
                entity
            },
        )
        .expect("Wayland window must open");
        cx.activate(true);
    });
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn cli_parses_page_flag_uri_and_existing_flags() {
        assert_eq!(parse_cli(&[]).unwrap(), CliAction::Run { page: None, part: None });
        assert_eq!(parse_cli(&["--version".into()]).unwrap(), CliAction::PrintVersion);
        assert_eq!(
            parse_cli(&["--print-settings".into()]).unwrap(),
            CliAction::PrintSettings
        );
        assert_eq!(
            parse_cli(&["--page".into(), "displays".into()]).unwrap(),
            CliAction::Run {
                page: Some(PageId::Displays),
                part: None
            }
        );
        assert_eq!(
            parse_cli(&["crowbar-studio-settings://default-apps".into()]).unwrap(),
            CliAction::Run {
                page: Some(PageId::DefaultApps),
                part: None
            }
        );
        for (slug, page, part) in [
            ("time-zone", PageId::DateTime, PagePart::TimeZonePicker),
            ("lock-screen", PageId::Wallpapers, PagePart::LockScreen),
        ] {
            assert_eq!(part.uri(), format!("crowbar-studio-settings://{slug}"));
            for args in [vec![part.uri().to_owned()], vec!["--page".to_owned(), slug.to_owned()]] {
                assert_eq!(
                    parse_cli(&args).unwrap(),
                    CliAction::Run {
                        page: Some(page),
                        part: Some(part)
                    }
                );
            }
        }
        assert!(parse_cli(&["--page".into(), "bogus".into()]).is_err());
        assert!(parse_cli(&["crowbar-studio-settings://displays/../about".into()]).is_err());
        assert!(parse_cli(&["crowbar-lever-settings://harnesses".into()]).is_err());
    }

    #[test]
    fn desktop_entry_accepts_uri_arguments_and_matches_app_id() {
        let entry =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/com.crowbaros.StudioSettings.desktop");
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.lines().any(|line| line == "Exec=crowbaros-studio-settings %u"));
        assert!(
            text.lines()
                .any(|line| line == format!("StartupWMClass={}", SettingsApp::StudioSettings.app_id()))
        );
    }
}
