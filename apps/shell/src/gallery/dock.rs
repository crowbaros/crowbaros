// SPDX-License-Identifier: MIT
use anyhow::{Context as _, bail};
use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::sync::{Arc, Mutex};

use super::fixtures::{HOME, summary};
use crate::{
    agent::{AgentController, AgentEvent, AgentViewSnapshot},
    catalog::AppEntry,
    chrome,
    compositor::{Client, CompositorClient, Snapshot, Workspace},
    dock,
    drawer::handle_agent_event,
    events,
    launcher_client::LauncherClient,
    model::{self, Model, ModelInit},
    theme::{Preferences, Theme},
    ui::{self, Assets, DOCK_HEIGHT, DOCK_LAYER_HEIGHT, layer},
    unlock::UnlockClient,
};

/// The dock gallery's scenes, by name.
pub(crate) const DOCK_SCENES: [&str; 3] = ["shelf", "overflow", "menu"];

/// What the dock gallery shows: a scene, in a theme.
pub(super) struct DockOptions {
    pub(super) scene: String,
    pub(super) theme: Theme,
    pub(super) display_width: f32,
}

pub(super) fn dock_options(args: Vec<String>) -> anyhow::Result<DockOptions> {
    let mut args = args.into_iter();
    let scene = args
        .next()
        .with_context(|| format!("Name a scene: {}", DOCK_SCENES.join(", ")))?;
    if !DOCK_SCENES.contains(&scene.as_str()) {
        bail!("No scene {scene}. The scenes: {}", DOCK_SCENES.join(", "));
    }
    let mut out = DockOptions {
        scene,
        theme: Theme::Dark,
        display_width: 1280.,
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
            "--display-width" => out.display_width = value.parse().context("--display-width takes pixels")?,
            other => bail!("Unknown flag {other}"),
        }
    }
    Ok(out)
}

pub(super) fn dock_apps() -> Vec<AppEntry> {
    let entry = |id: &str, name: &str, wm_class: &str| AppEntry {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        path: format!("/usr/share/applications/{id}").into(),
        wm_class: wm_class.into(),
        keywords: String::new(),
        icon_name: String::new(),
    };
    vec![
        entry("com.crowbaros.Files.desktop", "Files", "com.crowbaros.Files"),
        entry("chromium.desktop", "Chromium", "chromium-browser"),
        entry("foot.desktop", "Terminal", "foot"),
        entry(
            "com.crowbaros.StudioSettings.desktop",
            "Studio Settings",
            "com.crowbaros.StudioSettings",
        ),
        entry("com.crowbaros.Editor.desktop", "Editor", "com.crowbaros.Editor"),
        entry("com.crowbaros.Viewer.desktop", "Viewer", "com.crowbaros.Viewer"),
    ]
}

fn dock_client(id: &str, class: &str, title: &str, workspace: i32, minimized: bool, thread: Option<&str>) -> Client {
    Client {
        address: id.into(),
        class: class.into(),
        title: title.into(),
        workspace: Workspace { id: workspace },
        attention: false,
        fullscreen: false,
        minimized,
        output: "Virtual-1".into(),
        thread: thread.map(str::to_string),
    }
}

/// The desktop snapshot for a dock gallery scene.
pub(super) fn dock_snapshot(scene: &str) -> Snapshot {
    let active_foot = dock_client("0x1", "foot", "~/Code/crowbaros", 1, false, None);
    let clients = match scene {
        "shelf" => {
            let mut urgent_editor = dock_client("0x6", "com.crowbaros.Editor", "notes.md", 3, true, None);
            urgent_editor.attention = true;
            vec![
                active_foot.clone(),
                dock_client("0x2", "chromium-browser", "CrowbarOS Docs", 1, false, None),
                dock_client("0x3", "com.crowbaros.Files", "~/Documents", 2, true, None),
                urgent_editor,
                dock_client("0x4", "scratch-tool", "scratch-tool", 1, true, None),
                dock_client("0x5", "foot", "make check", 2, true, Some("t-build")),
            ]
        }
        "overflow" => vec![
            active_foot.clone(),
            dock_client("0x2", "com.crowbaros.Files", "~/Documents", 2, true, None),
            dock_client("0x3", "chromium-browser", "Issue #467", 1, true, None),
            dock_client("0x4", "com.crowbaros.Editor", "README.md", 1, true, None),
            dock_client("0x5", "scratch-tool", "scratch-tool", 2, true, None),
            dock_client("0x6", "foot", "make check", 2, true, Some("t-build")),
            dock_client("0x7", "com.crowbaros.Editor", "bar.rs", 3, true, None),
            dock_client("0x8", "com.crowbaros.StudioSettings", "Appearance", 4, true, None),
        ],
        "menu" => vec![
            active_foot.clone(),
            dock_client("0x2", "foot", "htop", 2, false, None),
            dock_client("0x3", "foot", "deploy logs", 3, true, None),
            dock_client("0x4", "com.crowbaros.Files", "~/Documents", 1, true, None),
        ],
        _ => vec![active_foot.clone()],
    };
    Snapshot {
        workspace: 1,
        clients,
        active: active_foot,
        connected: true,
        locked: false,
        visiting: None,
    }
}

/// Shows the dock in a scene: `--dock-gallery <scene>`.
pub(crate) fn run_dock(args: Vec<String>) -> anyhow::Result<()> {
    let options = dock_options(args)?;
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
        let display_width = options.display_width;
        handle_agent_event(
            &model,
            AgentEvent::Threads {
                threads: vec![summary("t-build", "Fix the build", HOME, "working", 20, 0)],
                finished: true,
            },
            cx,
        );
        let (slot_count, shelf_slots, fit, dock_width) = model.update(cx, |m, _| {
            m.apps = dock_apps();
            m.dock = dock::Dock::default();
            m.snapshot = dock_snapshot(&scene);
            model::reconcile_dock(m);
            let slot_count = m.dock.slots.len();
            let shelf_entries =
                dock::minimized_shelf_entries(&m.dock.pins, &m.apps, &m.dock.minimized_order, &m.snapshot);
            let shelf_slots = dock::shelf_slot_count(shelf_entries.len());
            let fit = chrome::dock_fit_with_shelf(slot_count, shelf_slots, Some(display_width));
            let dock_width = chrome::dock_layer_width_with_shelf(slot_count, shelf_slots, Some(display_width));
            (slot_count, shelf_slots, fit, dock_width)
        });
        let dock_model = model.clone();
        let _ = cx.open_window(
            layer(
                "dock",
                Layer::Top,
                Anchor::BOTTOM,
                dock_width,
                DOCK_LAYER_HEIGHT,
                Some(DOCK_HEIGHT),
                KeyboardInteractivity::None,
            ),
            move |_, cx| {
                cx.new(|_| chrome::Dock {
                    model: dock_model,
                    hovered: None,
                    width: dock_width,
                    drawn: false,
                    pulse_redraw: None,
                })
            },
        );
        if scene == "overflow" {
            let offset = chrome::shelf_slot_offset(slot_count, shelf_slots, dock::MAX_SHELF_ICONS, fit);
            chrome::toggle_minimized_overflow(model.clone(), offset, cx);
        }
        if scene == "menu" {
            let terminal_index = model
                .read(cx)
                .dock
                .slots
                .iter()
                .position(|id| id == "foot.desktop")
                .unwrap_or(2);
            let offset = chrome::slot_offset_with_shelf(slot_count, shelf_slots, terminal_index + 1, fit);
            chrome::toggle_dock_menu(model.clone(), "foot.desktop".into(), offset, cx);
        }
        cx.refresh_windows();
    });
    Ok(())
}
