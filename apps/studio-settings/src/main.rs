// SPDX-License-Identifier: MIT
mod async_state;
mod bluetooth;
mod dbus_props;
mod default_apps;
mod displays;
mod fulcrum;
mod network;
mod pages;
mod session;
mod sound;
mod storage;
mod system_info;
mod theme;

use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_actions::input::InputPaths;
use crowbar_actions::power::PowerPaths;
use crowbar_actions::watch::{AppearanceWatcher, InputWatcher, PowerWatcher, WatchHandle};
use crowbar_ui::{
    DraftGuard, FONT_UI, SIDEBAR_WIDTH, bind_text_input_keys, bootstrap_app, confirm_bar, sidebar, status_footer,
    titlebar,
};
use gpui::{
    App, Application, Bounds, Context, FocusHandle, KeyBinding, TitlebarOptions, Window, WindowBounds, WindowOptions,
    actions, div, prelude::*, px, rgb, size,
};
use pages::common::{page_action_button, page_button, tab_focus};
use pages::{Backends, FooterMode, PageId, Pages};

actions!(studio, [Next, Previous, Save, Undo, Reload, Quit, CancelClose]);

pub struct Settings {
    root: FocusHandle,
    close_focus: FocusHandle,
    sidebar_focus: [FocusHandle; PageId::ALL.len()],
    reload_focus: FocusHandle,
    keep_editing_focus: FocusHandle,
    discard_close_focus: FocusHandle,
    footer_refresh_focus: FocusHandle,
    undo_focus: FocusHandle,
    save_focus: FocusHandle,
    _appearance_watch: Option<WatchHandle>,
    _input_watch: Option<WatchHandle>,
    _power_watch: Option<WatchHandle>,
    pub page: PageId,
    pub pages: Pages,
    pub close_guard: DraftGuard,
}

impl Settings {
    fn new(paths: AppearancePaths, backends: Backends, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("Studio Settings");
        let (tx, rx) = async_channel::unbounded();
        let watch_handle =
            match AppearanceWatcher::spawn_with(paths.clone(), move |snapshot| tx.send_blocking(snapshot).is_ok()) {
                Ok(handle) => {
                    cx.spawn(async move |this, cx| {
                        while let Ok(snapshot) = rx.recv().await {
                            let updated = this.update(cx, |this, cx| {
                                let appearance_unsaved = this.pages.appearance.state.has_unsaved_edits();
                                let appearance_busy = this.pages.appearance.state.busy;
                                this.pages.appearance.state.apply_external_snapshot(
                                    snapshot,
                                    appearance_unsaved,
                                    appearance_busy,
                                );
                                cx.notify();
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
                    log::warn!("STUDIO event=appearance-watch-failed {err}");
                    None
                }
            };
        let input_paths = InputPaths::in_dir(paths.config_dir().to_path_buf());
        let (input_tx, input_rx) = async_channel::unbounded();
        let input_watch_handle =
            match InputWatcher::spawn_with(input_paths, move |snapshot| input_tx.send_blocking(snapshot).is_ok()) {
                Ok(handle) => {
                    cx.spawn(async move |this, cx| {
                        while let Ok(snapshot) = input_rx.recv().await {
                            let updated = this.update(cx, |this, cx| {
                            if this.pages.input.state.apply_external_snapshot(snapshot) {
                                let cur = this.pages.input.state.current();
                                log::info!(
                                    "STUDIO event=input-external-update layout={} rate={} delay={} speed={} natural={}",
                                    cur.layout,
                                    cur.repeat_rate,
                                    cur.repeat_delay,
                                    cur.pointer_speed,
                                    cur.natural_scroll
                                );
                                cx.notify();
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
            };
        let power_paths = PowerPaths::in_dir(paths.config_dir().to_path_buf());
        let (power_tx, power_rx) = async_channel::unbounded();
        let power_watch_handle =
            match PowerWatcher::spawn_with(power_paths, move |snapshot| power_tx.send_blocking(snapshot).is_ok()) {
                Ok(handle) => {
                    cx.spawn(async move |this, cx| {
                        while let Ok(snapshot) = power_rx.recv().await {
                            let updated = this.update(cx, |this, cx| {
                                if this.pages.power.state.apply_external_snapshot(snapshot) {
                                    let cur = this.pages.power.state.current();
                                    log::info!(
                                        "STUDIO event=power-external-update lock={} suspend={}",
                                        cur.lock_after_secs,
                                        cur.suspend_after_secs
                                    );
                                    cx.notify();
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
            };
        let pages = Pages::new(paths, backends, window, cx);
        window.focus(pages.appearance.initial_focus());

        Self {
            root: cx.focus_handle(),
            close_focus: tab_focus(cx),
            sidebar_focus: std::array::from_fn(|_| tab_focus(cx)),
            reload_focus: tab_focus(cx),
            keep_editing_focus: tab_focus(cx),
            discard_close_focus: tab_focus(cx),
            footer_refresh_focus: tab_focus(cx),
            undo_focus: tab_focus(cx),
            save_focus: tab_focus(cx),
            _appearance_watch: watch_handle,
            _input_watch: input_watch_handle,
            _power_watch: power_watch_handle,
            page: PageId::Appearance,
            pages,
            close_guard: DraftGuard::default(),
        }
    }

    fn select_page(&mut self, next: PageId, window: &mut Window, cx: &mut Context<Self>) {
        if self.page != next {
            self.pages.active_mut(self.page).on_leave(cx);
        }
        self.page = next;
        window.focus(&self.sidebar_focus[next.index()]);
        self.pages.active_mut(next).on_enter(cx);
        cx.notify();
    }

    pub(crate) fn dismiss_close_confirmation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_guard.keep_editing();
        let target = if self.pages.active(self.page).footer_mode() == FooterMode::SaveUndo {
            &self.save_focus
        } else {
            &self.sidebar_focus[self.page.index()]
        };
        window.focus(target);
        cx.notify();
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.any_save_busy() {
            return;
        }
        if self.pages.active_mut(self.page).save(cx) && self.close_guard.confirming_close {
            self.dismiss_close_confirmation(window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.any_save_busy() {
            return;
        }
        if self.pages.active_mut(self.page).undo(cx) && self.close_guard.confirming_close {
            self.dismiss_close_confirmation(window, cx);
        }
    }

    fn reload(&mut self, _: &Reload, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.any_save_busy() {
            return;
        }
        if self.pages.active_mut(self.page).refresh(cx) && self.close_guard.confirming_close {
            self.dismiss_close_confirmation(window, cx);
        }
    }

    fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.any_save_busy() {
            return;
        }
        if !self.close_guard.request_close_if(self.pages.has_unsaved_edits()) {
            window.focus(&self.keep_editing_focus);
            cx.notify();
        } else {
            cx.quit();
        }
    }

    fn request_window_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.pages.any_save_busy() {
            return false;
        }
        if !self.close_guard.request_close_if(self.pages.has_unsaved_edits()) {
            window.focus(&self.keep_editing_focus);
            cx.notify();
            false
        } else {
            true
        }
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.pages.appearance.active_palette();
        self.pages.active_mut(self.page).prepare_render(p, cx);

        let save_busy = self.pages.any_save_busy();
        let active = self.pages.active(self.page);
        let footer_mode = active.footer_mode();
        let active_dirty = active.dirty();
        let can_primary = active.can_primary();
        let primary_label = active.primary_label();
        let can_refresh = active.can_refresh();
        let reload_label = active.reload_label();
        let active_error = active.error();
        let status = active.footer_status();
        let content = active.render(p, window, cx);

        let mut nav = sidebar(SIDEBAR_WIDTH, p);
        for page_id in PageId::ALL {
            nav = nav.child(page_action_button(
                ("sidebar", page_id.index()),
                &self.sidebar_focus[page_id.index()],
                page_id.label(),
                p,
                window,
                self.page == page_id,
                true,
                move |this, w, cx| this.select_page(page_id, w, cx),
                cx,
            ));
        }
        nav = nav
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child("CrowbarOS"));

        let footer = if self.close_guard.confirming_close {
            confirm_bar(
                "Discard unsaved changes?",
                p,
                page_action_button(
                    "footer-keep-editing",
                    &self.keep_editing_focus,
                    "Keep editing",
                    p,
                    window,
                    false,
                    true,
                    |this, window, cx| this.dismiss_close_confirmation(window, cx),
                    cx,
                ),
                page_action_button(
                    "footer-discard-close",
                    &self.discard_close_focus,
                    "Discard & close",
                    p,
                    window,
                    true,
                    !save_busy,
                    |this, _, cx| {
                        if !this.pages.any_save_busy() {
                            cx.quit();
                        }
                    },
                    cx,
                ),
            )
        } else {
            status_footer(status, p)
                .when(footer_mode == FooterMode::Refresh, |d| {
                    d.child(page_action_button(
                        "footer-refresh",
                        &self.footer_refresh_focus,
                        "Refresh",
                        p,
                        window,
                        false,
                        can_refresh && !save_busy,
                        |this, w, cx| this.reload(&Reload, w, cx),
                        cx,
                    ))
                })
                .when(footer_mode == FooterMode::SaveUndo, |d| {
                    d.child(page_action_button(
                        "footer-undo",
                        &self.undo_focus,
                        "Undo",
                        p,
                        window,
                        false,
                        active_dirty && !save_busy,
                        |this, w, cx| this.undo(&Undo, w, cx),
                        cx,
                    ))
                    .child(page_action_button(
                        "footer-save",
                        &self.save_focus,
                        primary_label,
                        p,
                        window,
                        true,
                        can_primary && !save_busy,
                        |this, w, cx| this.save(&Save, w, cx),
                        cx,
                    ))
                })
        };

        div()
            .id("studio-settings")
            .key_context("StudioSettings")
            .track_focus(&self.root)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::reload))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(|this, _: &Next, w, cx| {
                w.focus_next();
                cx.notify();
                log::info!("STUDIO event=focus-next");
                this.pages.active_mut(this.page).clear_transient_status();
            }))
            .on_action(cx.listener(|_, _: &Previous, w, cx| {
                w.focus_prev();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CancelClose, window, cx| {
                if this.pages.active_mut(this.page).cancel_escape(window, cx) {
                    return;
                }
                if this.close_guard.confirming_close {
                    this.dismiss_close_confirmation(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font_family(FONT_UI)
            .child(titlebar(
                "Studio Settings",
                page_action_button(
                    "titlebar-close",
                    &self.close_focus,
                    "Close",
                    p,
                    window,
                    false,
                    !save_busy,
                    |this, w, cx| this.quit(&Quit, w, cx),
                    cx,
                )
                .h(px(30.)),
                p,
            ))
            .child(
                div().flex().flex_1().min_h(px(0.)).child(nav).child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("settings-content")
                                .flex_1()
                                .min_h(px(0.))
                                .overflow_y_scroll()
                                .p_6()
                                .child(content),
                        )
                        .when_some(active_error, |d, error_msg| {
                            d.child(
                                div()
                                    .px_6()
                                    .py_3()
                                    .border_t_1()
                                    .border_color(rgb(p.line))
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .flex_shrink_0()
                                    .child(div().flex_1().min_w(px(0.)).text_size(px(12.)).child(error_msg))
                                    .child(
                                        page_button(
                                            "error-reload",
                                            &self.reload_focus,
                                            reload_label,
                                            p,
                                            window,
                                            false,
                                            !save_busy && can_refresh,
                                        )
                                        .flex_shrink_0()
                                        .on_click(cx.listener(|this, _, w, cx| this.reload(&Reload, w, cx))),
                                    ),
                            )
                        })
                        .child(footer),
                ),
            )
    }
}

fn cli() -> Result<bool, String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return Ok(false);
    }
    match args.as_slice() {
        [arg] if arg == "--version" => println!(
            "crowbaros-studio-settings {} (GPUI 0.2.2; Wayland)",
            env!("CARGO_PKG_VERSION")
        ),
        [arg] if arg == "--print-settings" => {
            let paths = AppearancePaths::for_user().map_err(|e| e.message)?;
            let prefs = appearance::load_preferences(&paths)
                .map_err(|e| e.message)?
                .unwrap_or_default();
            println!("{}", serde_json::to_string_pretty(&prefs).map_err(|e| e.to_string())?);
        }
        [arg] if arg == "--apply-session" => {
            let paths = AppearancePaths::for_user().map_err(|e| e.message)?;
            if let Some(p) = appearance::load_preferences(&paths).map_err(|e| e.message)? {
                session::restore_motion(p.reduced_motion)?;
            }
        }
        _ => {
            return Err("Usage: crowbaros-studio-settings [--version|--print-settings|--apply-session]".into());
        }
    }
    Ok(true)
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    match cli() {
        Ok(true) => return,
        Err(e) => {
            eprintln!("Studio Settings: {e}");
            std::process::exit(1);
        }
        _ => (),
    }
    let paths = AppearancePaths::for_user().unwrap_or_else(|e| {
        eprintln!("Studio Settings: {e}");
        std::process::exit(1)
    });
    Application::new().run(move |cx: &mut App| {
        bootstrap_app(cx);
        bind_text_input_keys(cx);
        cx.bind_keys([
            KeyBinding::new("tab", Next, Some("StudioSettings")),
            KeyBinding::new("shift-tab", Previous, Some("StudioSettings")),
            KeyBinding::new("ctrl-s", Save, Some("StudioSettings")),
            KeyBinding::new("ctrl-z", Undo, Some("StudioSettings")),
            KeyBinding::new("ctrl-q", Quit, Some("StudioSettings")),
            KeyBinding::new("escape", CancelClose, Some("StudioSettings")),
        ]);
        let bounds = Bounds::centered(None, size(px(980.), px(720.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(800.), px(640.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Studio Settings".into()),
                    ..Default::default()
                }),
                app_id: Some("com.crowbaros.StudioSettings".into()),
                ..Default::default()
            },
            |w, cx| {
                let entity = cx.new(|cx| Settings::new(paths, Backends::system(), w, cx));
                let weak = entity.downgrade();
                w.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |this, cx| this.request_window_close(window, cx))
                        .unwrap_or(true)
                });
                entity
            },
        )
        .expect("Wayland window must open");
        cx.activate(true);
    });
}
