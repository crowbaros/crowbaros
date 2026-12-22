// SPDX-License-Identifier: MIT
use anyhow::{Context as _, bail};
use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::sync::{Arc, Mutex};

use super::fixtures::{HOME, summary};
use crate::{
    agent::{AgentController, AgentEvent, AgentIntent, AgentViewSnapshot},
    chrome,
    compositor::{ActiveWindowUse, Client, CompositorClient, Snapshot, Workspace},
    drawer::{apply_effects_from_app, handle_agent_event},
    events,
    launcher_client::LauncherClient,
    model::{Model, ModelInit},
    theme::{Preferences, Theme, Wallpaper},
    ui::{self, Assets, BAR_HEIGHT, layer},
    unlock::UnlockClient,
};

/// The bar gallery's scenes, by name.
pub(crate) const BAR_SCENES: [&str; 7] = [
    "plain",
    "agent-workspaces",
    "visiting",
    "menu",
    "themes",
    "yolo",
    "minimized",
];

/// What the bar gallery shows: a scene, in a theme.
pub(super) struct BarOptions {
    pub(super) scene: String,
    pub(super) theme: Theme,
}

pub(super) fn bar_options(args: Vec<String>) -> anyhow::Result<BarOptions> {
    let mut args = args.into_iter();
    let scene = args
        .next()
        .with_context(|| format!("Name a scene: {}", BAR_SCENES.join(", ")))?;
    if !BAR_SCENES.contains(&scene.as_str()) {
        bail!("No scene {scene}. The scenes: {}", BAR_SCENES.join(", "));
    }
    let mut out = BarOptions {
        scene,
        theme: Theme::Dark,
    };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--theme" => {
                out.theme = match value.as_str() {
                    "dark" => Theme::Dark,
                    "light" => Theme::Light,
                    "warm-paper" => Theme::WarmPaper,
                    other => bail!("No theme {other}: dark, light, or warm-paper"),
                }
            }
            // Accept and ignore --display-width so capture scripts can share flags between bar and drawer.
            "--display-width" => {
                let _: f32 = value.parse().context("--display-width takes pixels")?;
            }
            other => bail!("Unknown flag {other}"),
        }
    }
    Ok(out)
}

/// The desktop a bar scene shows: the person's terminal on workspace 1 with
/// the keyboard, and, but for `plain`, two threads' windows.
pub(super) fn bar_snapshot(scene: &str) -> Snapshot {
    let window = |id: &str, class: &str, title: &str, workspace: i32, thread: Option<&str>| Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: workspace },
        attention: false,
        fullscreen: false,
        placement: Default::default(),
        minimized: false,
        output: "Virtual-1".into(),
        thread: thread.map(str::to_string),
        agent: thread.is_some(),
    };
    let mut foot = window("0x2", "foot", "foot — ~/src", 1, None);
    if scene == "minimized" {
        foot.minimized = true;
    }
    let active = if scene == "minimized" {
        Client::default()
    } else {
        foot.clone()
    };
    let mut clients = vec![foot];
    if scene == "minimized" {
        let mut ws3_min = window("0x6", "com.crowbaros.Editor", "notes.md", 3, None);
        ws3_min.minimized = true;
        let mut ws5_urgent = window("0x7", "com.crowbaros.Files", "Downloads", 5, None);
        ws5_urgent.minimized = true;
        ws5_urgent.attention = true;
        clients.extend([
            window("0x8", "chromium-browser", "CrowbarOS", 2, None),
            ws3_min,
            ws5_urgent,
        ]);
    }
    if scene != "plain" {
        let mut ws2_thread = window("0x4", "foot", "make check", 2, Some("t-build"));
        if scene == "menu" || scene == "minimized" {
            ws2_thread.minimized = true;
        }
        clients.extend([
            window(
                "0x3",
                "foot",
                "~/build",
                crate::compositor::AGENT_WORKSPACE,
                Some("t-build"),
            ),
            ws2_thread,
            window(
                "0x5",
                "chromium",
                "Bank sign-in",
                crate::compositor::AGENT_WORKSPACE,
                Some("t-bank"),
            ),
        ]);
    }
    Snapshot {
        workspace: 1,
        clients,
        active,
        connected: true,
        locked: false,
        visiting: (scene == "visiting").then(|| "t-build".to_string()),
    }
}

/// The threads a bar scene knows of, so each chip shows its thread's title.
pub(super) fn bar_threads() -> AgentEvent {
    AgentEvent::Threads {
        threads: vec![
            summary("t-build", "Fix the build", HOME, "working", 20, 0),
            summary("t-bank", "Sign in to the bank portal", HOME, "working", 60, 0),
        ],
        finished: true,
    }
}

/// The installed themes a bar scene knows of: the built-ins, with the one
/// matching `theme` active on the gallery’s default wallpaper.
pub(super) fn bar_theme_catalog(theme: Theme) -> anyhow::Result<crate::theme::ThemeCatalog> {
    let id = theme.theme_id();
    let active = crowbar_theme::builtin_theme(id).ok_or_else(|| anyhow::anyhow!("Unknown built-in theme: {id}"))?;
    let background = Some(Wallpaper::default().background_filename().to_owned());
    let shipped_backgrounds = Wallpaper::ALL
        .into_iter()
        .map(Wallpaper::background_filename)
        .filter(|name| active.backgrounds.iter().any(|bg| bg == name))
        .map(str::to_owned)
        .collect();
    Ok(crate::theme::ThemeCatalog {
        active_in_catalog: true,
        shipped_backgrounds,
        original_family: None,
        active: crowbar_theme::ActiveTheme::from_theme(active, false, background),
        themes: crowbar_theme::builtin_themes(),
    })
}

/// Shows the bar in a scene: `--bar-gallery <scene>`.
pub(crate) fn run_bar(args: Vec<String>) -> anyhow::Result<()> {
    let options = bar_options(args)?;
    let initial_themes = if options.scene == "themes" {
        Some(bar_theme_catalog(options.theme)?)
    } else {
        None
    };
    let (tx, _rx) = events::channel();
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        ui::bind_keys(cx);
        let controller = AgentController::new(true);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let preferences = Preferences {
            theme: options.theme,
            ..crate::theme::before_any_is_read()
        };
        let model = cx.new(|_| {
            Model::new(ModelInit {
                preferences,
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client: LauncherClient::from_env(),
                unlock_client: UnlockClient::from_env(),
                notify_link: None,
                agent_surface_moved: crate::notification_cards::follow_agent,
                person: crate::lock::person_label(),
            })
        });
        let scene = options.scene.clone();
        model.update(cx, |m, _| {
            m.snapshot = bar_snapshot(&scene);
            m.clock = "Fri, Dec 4 · 9:15 AM".into();
            if let Some(themes) = initial_themes {
                m.themes = Some(themes);
            }
        });
        if scene != "plain" {
            handle_agent_event(&model, bar_threads(), cx);
            let effects = model.update(cx, |m, _| {
                m.agent.handle_intent(AgentIntent::SharesState {
                    allowances: Vec::new(),
                    active_uses: vec![ActiveWindowUse {
                        thread: "t-bank".into(),
                        window: "0x5".into(),
                    }],
                    active_streams: Vec::new(),
                    stopped: false,
                })
            });
            apply_effects_from_app(&model, effects, cx);
        }
        if scene == "yolo" {
            let effects = model.update(cx, |m, _| {
                m.agent.handle_intent(AgentIntent::RootState {
                    yolo: true,
                    until: None,
                    allowances: Vec::new(),
                })
            });
            apply_effects_from_app(&model, effects, cx);
        }
        let bar_model = model.clone();
        let _ = cx.open_window(
            layer(
                "bar",
                Layer::Top,
                Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                0.,
                BAR_HEIGHT,
                Some(BAR_HEIGHT),
                KeyboardInteractivity::None,
            ),
            move |_, cx| cx.new(|_| chrome::Bar { model: bar_model }),
        );
        if scene == "menu" {
            // X offset (172px) aligns under the second workspace chip (t-build).
            crate::agent_workspaces::toggle_menu(model.clone(), "t-build".into(), 172., cx);
        }
        if scene == "themes" {
            crate::appearance::toggle_theme_switcher(model.clone(), cx);
        }
        cx.refresh_windows();
    });
    Ok(())
}
