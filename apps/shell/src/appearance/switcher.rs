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
    SetBackground { id: String, background: String },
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
            let identity = m.preferences.identity(
                &catalog.active,
                m.wallpaper.as_ref().map(|w| &w.info),
                &catalog.shipped_backgrounds,
            );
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
            if let Some(active) = active {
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
            w.focus(&focus, cx);
            cx.new(|_| ThemeSwitcher {
                model: shared,
                focus,
                busy: false,
                message: None,
                controls: FocusPool::new(),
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
