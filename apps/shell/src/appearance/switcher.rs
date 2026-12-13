// SPDX-License-Identifier: MIT
//! Quick Theme Switcher popover: typed LauncherClient actions coordinated
//! through `ActivePopover` with explicit imports (no `use super::*`).

use crowbar_ui::{FocusPool, bind_activate};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

use crate::launcher_client::{LauncherClient, THEME_STUDIO_DESKTOP};
use crate::{
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    ui::{BAR_HEIGHT, Close, layer},
};

#[derive(Clone)]
enum SwitcherAction {
    ApplyTheme(String),
    SetBackground {
        id: String,
        background: String,
    },
    Follow {
        id: String,
        appearance_revision: u64,
        wallpaper_revision: String,
    },
    CycleBackground,
    CreateTheme,
}

struct SwitcherButtonSpec {
    id: ElementId,
    control: SwitcherControl,
    label: String,
    action: SwitcherAction,
    selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum SwitcherControl {
    Theme(String),
    Background(String),
    Follow,
    NextBackground,
    CreateTheme,
}

impl SwitcherAction {
    fn execute(self, launcher: &LauncherClient) -> Result<Option<String>, String> {
        match self {
            SwitcherAction::ApplyTheme(id) => launcher.apply_theme(&id, None).map_err(|e| e.to_string()),
            SwitcherAction::SetBackground { id, background } => {
                launcher.set_background(&id, &background).map_err(|e| e.to_string())
            }
            SwitcherAction::Follow {
                id,
                appearance_revision,
                wallpaper_revision,
            } => launcher
                .follow_theme_wallpaper(&id, appearance_revision, &wallpaper_revision)
                .map_err(|e| e.to_string()),
            SwitcherAction::CycleBackground => launcher.cycle_background().map_err(|e| e.to_string()),
            SwitcherAction::CreateTheme => launcher
                .launch_desktop_sync(THEME_STUDIO_DESKTOP)
                .map(|()| None)
                .map_err(|e| e.to_string()),
        }
    }

    fn closes_on_success(&self) -> bool {
        matches!(self, SwitcherAction::CreateTheme)
    }
}

pub(crate) struct ThemeSwitcher {
    model: Entity<Model>,
    focus: FocusHandle,
    busy: bool,
    message: Option<String>,
    controls: FocusPool<SwitcherControl>,
}

impl Popover for ThemeSwitcher {
    fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        w.remove_window();
        cx.refresh_windows();
    }
}

impl ThemeSwitcher {
    fn run_action(&mut self, action: SwitcherAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.message = None;
        cx.notify();
        let closes = action.closes_on_success();
        let launcher = self.model.read(cx).launcher_client.clone();
        let model = self.model.clone();
        let task = cx.background_executor().spawn(async move { action.execute(&launcher) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let launched = closes && result.is_ok();
            let _ = view.update(cx, |s, cx| {
                s.busy = false;
                s.message = result.unwrap_or_else(Some);
                cx.notify();
            });
            if launched {
                cx.update(|cx| {
                    if model.read(cx).popover::<ThemeSwitcher>().is_some() {
                        close_active_popover(&model, cx);
                    }
                });
            }
        })
        .detach();
    }

    fn button(&mut self, spec: SwitcherButtonSpec, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.model.read(cx).palette();
        let focus = self.controls.handle(spec.control, cx);
        let focused = focus.is_focused(w);
        let entity = cx.entity().downgrade();
        let el = div()
            .id(spec.id)
            .track_focus(&focus)
            .px(px(10.))
            .py(px(8.))
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(if focused || spec.selected { p.focus } else { p.line }))
            .when(focused, gpui::Styled::border_dashed)
            .bg(rgb(if spec.selected { p.surface } else { p.canvas }))
            .text_color(rgb(p.text))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.surface)))
            .child(spec.label)
            .when(self.busy, |d| d.opacity(0.5));
        let action = spec.action;
        bind_activate(el, !self.busy, move |_, cx| {
            let _ = entity.update(cx, |s, cx| s.run_action(action.clone(), cx));
        })
    }
}

impl Render for ThemeSwitcher {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let catalog = m.themes.clone();
        let mut panel = div()
            .id("theme-panel")
            .w(px(380.))
            .max_h(px(760.))
            .p(px(18.))
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Themes"),
            );
        if let Some(catalog) = catalog {
            let info = m.wallpaper_info.as_ref();
            let appearance_revision = m.appearance_revision;
            let pin = info.filter(|picture| picture.origin.pinned()).map(|picture| {
                (
                    picture.revision.clone(),
                    crowbar_ui::wallpaper_label(Some(crowbar_theme::wallpaper::Status {
                        revision: appearance_revision,
                        origin: Some(picture.origin),
                    })),
                )
            });
            let identity = m
                .preferences
                .identity(&catalog.active, info, &catalog.shipped_backgrounds);
            let active = catalog
                .themes
                .iter()
                .find(|theme| catalog.active_in_catalog && theme.id == identity.theme_id);
            let mut list = div()
                .id("theme-list")
                .max_h(px(380.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(6.));
            for (i, theme) in catalog.themes.iter().enumerate() {
                list = list.child(
                    self.button(
                        SwitcherButtonSpec {
                            id: ("theme", i).into(),
                            control: SwitcherControl::Theme(theme.id.clone()),
                            label: theme.name.clone(),
                            action: SwitcherAction::ApplyTheme(theme.id.clone()),
                            selected: active == Some(theme),
                        },
                        w,
                        cx,
                    )
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div().flex().gap(px(3.)).children(
                            [
                                theme.colors.canvas,
                                theme.colors.surface,
                                theme.colors.text,
                                theme.colors.accent,
                            ]
                            .into_iter()
                            .map(|color| div().size(px(13.)).rounded(px(3.)).bg(rgb(color))),
                        ),
                    ),
                );
            }
            panel = panel.child(list);
            if let Some((wallpaper_revision, source)) = pin {
                panel = panel
                    .child(div().text_color(rgb(p.muted)).child(source))
                    .child(self.button(
                        SwitcherButtonSpec {
                            id: "follow-theme-wallpaper".into(),
                            control: SwitcherControl::Follow,
                            label: "Follow theme wallpaper".into(),
                            action: SwitcherAction::Follow {
                                id: identity.theme_id,
                                appearance_revision,
                                wallpaper_revision,
                            },
                            selected: false,
                        },
                        w,
                        cx,
                    ));
            } else if let Some(active) = active {
                let mut backgrounds = div()
                    .id("theme-backgrounds")
                    .max_h(px(130.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.));
                for (i, bg) in active.backgrounds.iter().enumerate() {
                    backgrounds = backgrounds.child(self.button(
                        SwitcherButtonSpec {
                            id: ("bg", i).into(),
                            control: SwitcherControl::Background(bg.clone()),
                            label: bg.clone(),
                            action: SwitcherAction::SetBackground {
                                id: active.id.clone(),
                                background: bg.clone(),
                            },
                            selected: identity.selected_background() == Some(bg.as_str()),
                        },
                        w,
                        cx,
                    ));
                }
                panel = panel
                    .child(div().text_color(rgb(p.muted)).child("Backgrounds"))
                    .child(backgrounds);
                if !active.backgrounds.is_empty() {
                    panel = panel.child(self.button(
                        SwitcherButtonSpec {
                            id: "next-background".into(),
                            control: SwitcherControl::NextBackground,
                            label: "Next background".into(),
                            action: SwitcherAction::CycleBackground,
                            selected: false,
                        },
                        w,
                        cx,
                    ));
                }
            }
        } else {
            panel = panel.child("Loading installed themes…");
        }
        panel = panel.child(self.button(
            SwitcherButtonSpec {
                id: "create-theme".into(),
                control: SwitcherControl::CreateTheme,
                label: "Create theme…".into(),
                action: SwitcherAction::CreateTheme,
                selected: false,
            },
            w,
            cx,
        ));
        if let Some(message) = &self.message {
            panel = panel.child(div().text_color(rgb(p.muted)).child(message.clone()));
        }
        div()
            .id("theme-backdrop")
            .size_full()
            .font_family("Manrope")
            .key_context("ThemeSwitcher")
            .track_focus(&self.focus)
            .pt(px(BAR_HEIGHT + 8.))
            .pr(px(12.))
            .flex()
            .justify_end()
            .items_start()
            .on_action(cx.listener(|s, _: &Close, w, cx| s.close(w, cx)))
            .on_key_down(|e, w, cx| {
                if e.keystroke.key == "tab" {
                    if e.keystroke.modifiers.shift {
                        w.focus_prev(cx);
                    } else {
                        w.focus_next(cx);
                    }
                    cx.stop_propagation();
                }
            })
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| s.close(w, cx)))
            .child(panel)
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<ThemeSwitcher>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    show(model, None, cx);
}

pub(crate) fn open_backgrounds(model: Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    let initial = if m.wallpaper_info.as_ref().is_some_and(|info| info.origin.pinned()) {
        Some(SwitcherControl::Follow)
    } else {
        m.themes.as_ref().and_then(|catalog| {
            let active = catalog
                .themes
                .iter()
                .find(|theme| catalog.active_in_catalog && theme.id == catalog.active.theme_id)?;
            let selected = active
                .backgrounds
                .iter()
                .find(|name| Some(*name) == catalog.active.background.as_ref());
            selected
                .or_else(|| active.backgrounds.first())
                .cloned()
                .map(SwitcherControl::Background)
        })
    };
    show(model, initial, cx);
}

fn show(model: Entity<Model>, initial: Option<SwitcherControl>, cx: &mut App) {
    close_active_popover(&model, cx);
    let shared = model.clone();
    match cx.open_window(
        layer(
            "theme-switcher",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            let mut controls = FocusPool::new();
            let target = initial.map(|control| controls.handle(control, cx));
            w.focus(target.as_ref().unwrap_or(&focus), cx);
            cx.new(|_| ThemeSwitcher {
                model: shared,
                focus,
                busy: false,
                message: None,
                controls,
            })
        },
    ) {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            log::info!("SHELL theme-switcher open=true");
        }
        Err(e) => log::error!("Opening theme switcher: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{LauncherClient, SwitcherControl, ThemeSwitcher, toggle};
    use crate::{tests::test_model, theme::ThemeCatalog, theme_catalog};
    use gpui::TestAppContext;

    fn open_switcher(
        client: LauncherClient,
        pin: Option<crowbar_theme::wallpaper::Origin>,
        cx: &mut TestAppContext,
    ) -> gpui::VisualTestContext {
        let model = test_model(client, cx);
        let design = crowbar_theme::builtin::nullkeel_dark();
        let saved = crate::theme::Appearance {
            trial_sequence: None,
            revision: 3,
            preferences: Default::default(),
            catalog: ThemeCatalog {
                active: crowbar_theme::ActiveTheme::fallback(),
                active_in_catalog: true,
                themes: vec![design],
                shipped_backgrounds: vec![],
                original_family: None,
            },
            wallpaper: pin.map(|origin| crowbar_theme::wallpaper::Info {
                revision: "ab".repeat(16),
                width: 3,
                height: 1,
                origin,
            }),
        };
        cx.update(|cx| {
            crate::apply_appearance(&model, theme_catalog::Update { saved, image: None }, cx);
            toggle(model.clone(), cx);
        });
        cx.run_until_parked();
        let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
        gpui::VisualTestContext::from_window(*handle, cx)
    }

    #[gpui::test]
    fn background_shortcut_focuses_the_saved_picture_or_the_pinned_choice(cx: &mut TestAppContext) {
        use crowbar_theme::wallpaper::Origin;

        for (pin, control) in [
            (None, SwitcherControl::Background("nightwatch.png".into())),
            (Some(Origin::Personal), SwitcherControl::Follow),
            (Some(Origin::Ambiguous), SwitcherControl::Follow),
        ] {
            let model = test_model(LauncherClient::default(), cx);
            let mut current = theme_catalog::fallback(false, None);
            current.saved.catalog.active_in_catalog = true;
            current.saved.catalog.themes = vec![crowbar_theme::builtin::nullkeel_dark()];
            current.saved.catalog.active.background = Some("nightwatch.png".into());
            current.saved.wallpaper = pin.map(|origin| crowbar_theme::wallpaper::Info {
                revision: "ab".repeat(16),
                width: 3,
                height: 1,
                origin,
            });
            cx.update(|cx| {
                crate::apply_appearance(&model, current, cx);
                crate::handle_events(&model, vec![crate::Event::BackgroundSwitcher], cx);
            });
            cx.run_until_parked();
            let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
            cx.update(|cx| {
                handle
                    .update(cx, |view, window, _| {
                        assert!(view.controls.get(&control).unwrap().is_focused(window));
                    })
                    .unwrap();
                crate::handle_events(&model, vec![crate::Event::ThemeSwitcher], cx);
                assert!(model.read(cx).popover::<ThemeSwitcher>().is_none());
            });
        }
    }

    #[gpui::test]
    fn pinned_pictures_hide_replacement_controls_even_when_the_pixels_are_unavailable(cx: &mut TestAppContext) {
        use crowbar_theme::wallpaper::Origin;
        for origin in [Origin::Personal, Origin::Ambiguous] {
            let mut window = open_switcher(LauncherClient::default(), Some(origin), cx);
            window.update(|w, cx| {
                let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
                let controls = &view.read(cx).controls;
                assert!(controls.get(&SwitcherControl::Theme("nullkeel-dark".into())).is_some());
                assert!(
                    controls
                        .get(&SwitcherControl::Background("nightwatch.png".into()))
                        .is_none()
                );
                assert!(controls.get(&SwitcherControl::NextBackground).is_none());
                assert!(controls.get(&SwitcherControl::Follow).is_some());
                w.remove_window();
            });
        }
    }

    fn activate_background(
        pin: Option<crowbar_theme::wallpaper::Origin>,
        control: SwitcherControl,
        cx: &mut TestAppContext,
    ) -> serde_json::Value {
        use crowbar_ipc::line::{read_request_line, write_json_line};
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        use std::{os::unix::net::UnixListener, time::Duration};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shell.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let mut window = open_switcher(LauncherClient::with_socket(path), pin, cx);
        window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            let focus = view.read(cx).controls.get(&control).unwrap().clone();
            w.focus(&focus, cx);
        });
        let server = std::thread::spawn(move || {
            let timeout = Duration::from_secs(3);
            let limit = Timespec::try_from(timeout).unwrap();
            assert_ne!(
                poll(&mut [PollFd::new(&listener, PollFlags::IN)], Some(&limit)).unwrap(),
                0
            );
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(timeout)).unwrap();
            let bytes = read_request_line(&mut stream, crowbar_protocol::launcher::MAX_SHELL_REQUEST_BYTES).unwrap();
            write_json_line(
                &mut stream,
                &serde_json::json!({"ok":true,"theme_id":"nullkeel-dark","revision":4}),
            )
            .unwrap();
            serde_json::from_slice(&bytes).unwrap()
        });
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        window.update(|w, cx| {
            let view = w.root::<ThemeSwitcher>().unwrap().unwrap();
            assert!(!view.read(cx).busy);
            assert!(view.read(cx).message.is_none());
            w.remove_window();
        });
        server.join().unwrap()
    }

    #[gpui::test]
    fn following_a_pin_names_the_picture_that_was_shown(cx: &mut TestAppContext) {
        assert_eq!(
            activate_background(
                Some(crowbar_theme::wallpaper::Origin::Personal),
                SwitcherControl::Follow,
                cx
            ),
            serde_json::json!({"op":"follow_theme_wallpaper","id":"nullkeel-dark","appearance_revision":3,"wallpaper_revision":"ab".repeat(16)})
        );
    }

    #[gpui::test]
    fn a_named_wallpaper_button_only_requests_a_background_change(cx: &mut TestAppContext) {
        assert_eq!(
            activate_background(None, SwitcherControl::Background("nightwatch.png".into()), cx),
            serde_json::json!({"op":"set_background","id":"nullkeel-dark","background":"nightwatch.png"})
        );
    }

    #[gpui::test]
    fn recovery_switcher_only_offers_backgrounds_for_a_verified_design(cx: &mut TestAppContext) {
        for (verified, local) in [(true, false), (false, false), (true, true)] {
            let model = test_model(LauncherClient::default(), cx);
            let catalog: ThemeCatalog = serde_json::from_value(serde_json::json!({
                "active": crowbar_theme::ActiveTheme::fallback(),
                "themes":[crowbar_theme::builtin::nullkeel_dark()],
                "active_in_catalog": verified
            }))
            .unwrap();
            model.update(cx, |m, _| {
                m.themes = Some(if local {
                    theme_catalog::fallback(true, Some(&catalog)).saved.catalog
                } else {
                    catalog
                });
            });
            cx.update(|cx| toggle(model.clone(), cx));
            cx.run_until_parked();
            let handle = model.read_with(cx, |m, _| m.popover::<ThemeSwitcher>().unwrap());
            cx.update(|cx| {
                handle
                    .update(cx, |view, _, _| {
                        assert!(
                            view.controls
                                .get(&SwitcherControl::Theme("nullkeel-dark".into()))
                                .is_some()
                        );
                        for key in [
                            SwitcherControl::NextBackground,
                            SwitcherControl::Background("nightwatch.png".into()),
                        ] {
                            assert_eq!(view.controls.get(&key).is_some(), verified && !local);
                        }
                    })
                    .unwrap();
            });
            cx.update(|cx| toggle(model.clone(), cx));
        }
    }
}
