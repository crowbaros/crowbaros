// SPDX-License-Identifier: MIT
use anyhow::{Context as _, bail};
use crowbar_protocol::recorder::{Source, State, Target};
use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use super::bar::{bar_snapshot, bar_theme_catalog, bar_threads};
use crate::{
    agent::{AgentController, AgentViewSnapshot},
    capture::FrozenOutput,
    chrome,
    compositor::{self, CompositorClient},
    events,
    launcher_client::LauncherClient,
    model::{Model, ModelInit},
    record,
    recorder::{self, Client, Input, Sight},
    theme::{Preferences, Theme},
    ui::{self, Assets, BAR_HEIGHT, layer},
    unlock::UnlockClient,
};

/// The recording gallery's scenes, by name.
pub(crate) const RECORD_SCENES: [&str; 18] = [
    "picker",
    "picker-window",
    "picker-modes",
    "countdown",
    "countdown-camera",
    "starting",
    "recording",
    "microphone",
    "paused",
    "menu",
    "saving",
    "floating",
    "agent",
    "agent-menu",
    "picker-cameras",
    "camera",
    "camera-menu",
    "camera-keys",
];

/// How long a scene is given to draw before the next key.
const SETTLE: Duration = Duration::from_millis(200);

pub(super) struct RecordOptions {
    pub(super) scene: String,
    pub(super) theme: Theme,
    pub(super) large_text: bool,
}

pub(super) fn record_options(args: Vec<String>) -> anyhow::Result<RecordOptions> {
    let mut args = args.into_iter();
    let scene = args
        .next()
        .with_context(|| format!("Name a scene: {}", RECORD_SCENES.join(", ")))?;
    if !RECORD_SCENES.contains(&scene.as_str()) {
        bail!("No scene {scene}. The scenes: {}", RECORD_SCENES.join(", "));
    }
    let mut out = RecordOptions {
        scene,
        theme: Theme::Dark,
        large_text: false,
    };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match (flag.as_str(), value.as_str()) {
            ("--theme", "dark") => out.theme = Theme::Dark,
            ("--theme", "light") => out.theme = Theme::Light,
            ("--theme", "warm-paper") => out.theme = Theme::WarmPaper,
            ("--theme", other) => bail!("No theme {other}: dark, light, or warm-paper"),
            ("--text", "default") => out.large_text = false,
            ("--text", "large") => out.large_text = true,
            ("--text", other) => bail!("No text size {other}: default or large"),
            (other, _) => bail!("Unknown flag {other}"),
        }
    }
    Ok(out)
}

const CAMERAS: [(&str, &str); 2] = [("a", "Integrated Camera"), ("b", "Desk Camera")];

/// A person of two shades in place of a camera's frame.
fn show_a_camera(model: &Entity<Model>, cx: &mut App) {
    const SIDE: u32 = 400;
    model.update(cx, |m, _| {
        m.recording.area = Some(recorder::Area {
            display: size(px(1280.), px(800.)),
            recorded: None,
        });
    });
    record::tell(model, Input::Camera(Some(CAMERAS[0].0.into())), cx);
    let pixels = (0..SIDE * SIDE)
        .flat_map(|at| {
            let (x, y) = ((at % SIDE) as f32, (at / SIDE) as f32);
            let head = (x - 200.).hypot(y - 160.) < 75. || ((x - 200.) / 1.3).hypot(y - 400.) < 140.;
            if head {
                [0x9a, 0xb4, 0xd8, 0xff]
            } else {
                [0x6b, 0x58, 0x3c, 0xff]
            }
        })
        .collect();
    let turn = model.read_with(cx, |m, _| {
        let mirror = m.recording.camera.mirror.as_ref()?;
        mirror.give_frame(recorder::Frame { side: SIDE, pixels });
        Some(mirror.turn)
    });
    if let Some(turn) = turn {
        record::heard(model, recorder::Event::Camera(turn, Sight::Frame), cx);
    }
}

fn frozen(target: &compositor::Target) -> anyhow::Result<FrozenOutput> {
    let (width, height) = (target.width as u32, target.height as u32);
    let bgra = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let window = (160..820).contains(&x) && (120..560).contains(&y);
            let shade = if window { 0xe8 } else { 0x30 + (y * 0x40 / height) as u8 };
            [shade, shade, shade, 0xff]
        })
        .collect();
    FrozenOutput::from_target(target, width, height, bgra)
}

/// Brings the desktop of a scene up to where the scene shows it.
pub(super) fn stage(model: &Entity<Model>, scene: &str, cx: &mut App) -> anyhow::Result<()> {
    model.update(cx, |m, _| {
        m.snapshot = bar_snapshot("plain");
        m.snapshot.clients[0].fullscreen = scene == "floating";
        m.clock = "Mon, Dec 21 · 9:15 AM".into();
        m.lock_time = "9:15 AM".into();
        if scene.starts_with("agent") {
            m.agent.handle_event(bar_threads());
        }
        if scene.contains("camera") {
            m.recording.client = Client::capture_with(&CAMERAS).0;
            m.recording.camera.there = m.recording.client.cameras();
        }
    });
    let target = compositor::Target {
        output: "Virtual-1".into(),
        width: 1280,
        height: 800,
        scale_120: 120,
        pointer: Some((420., 300.)),
        windows: vec![[160, 120, 660, 440]],
        window_ids: vec!["0x2".into()],
    };
    let recorded = Target::Display {
        output: target.output.clone(),
    };
    let threads = |scene: &str| scene.starts_with("agent").then(|| "t-bank".to_owned());
    let state = match scene {
        "starting" => State::Starting {
            id: 1,
            target: recorded,
            thread: None,
        },
        "saving" => State::Saving,
        "recording" | "microphone" | "paused" | "menu" | "floating" | "agent" | "agent-menu" | "camera"
        | "camera-menu" | "camera-keys" => State::Recording {
            id: 1,
            target: recorded,
            elapsed_ms: 754_000,
            paused: scene == "paused",
            desktop_sound: Source::On,
            microphone: if matches!(scene, "microphone" | "menu" | "agent-menu" | "camera") {
                Source::On
            } else {
                Source::Off
            },
            camera: Source::Off,
            thread: threads(scene),
        },
        _ => {
            model.update(cx, |m, cx| {
                m.recording.flow.step(Input::Toggle, cx.background_executor().now());
            });
            let picture = Arc::new(frozen(&target)?);
            let picker = record::show_picker(model, target, picture, cx)?;
            record::tell(model, Input::Opened, cx);
            let keys: &'static [&'static str] = match scene {
                "picker-window" => &["w"],
                "picker-modes" => &["m"],
                "picker-cameras" => &["b", "shift-b"],
                "countdown" => &["w", "enter"],
                "countdown-camera" => &["b", "w", "enter"],
                _ => &[],
            };
            let waits = scene == "countdown-camera";
            let (model, picker) = (model.clone(), AnyWindowHandle::from(picker));
            cx.spawn(async move |cx| {
                for key in keys {
                    cx.background_executor().timer(SETTLE).await;
                    let Ok(key) = Keystroke::parse(key) else { return };
                    let _ = picker.update(cx, |_, w, cx| w.dispatch_keystroke(key, cx));
                }
                cx.update(|cx| {
                    if let Some(countdown) = model.read(cx).popover::<record::Countdown>() {
                        let _ = countdown.update(cx, |view, _, _| view.hold());
                        if waits {
                            record::tell(&model, Input::CountedDown, cx);
                            let _ = countdown.update(cx, |_, _, cx| cx.notify());
                        }
                    }
                });
            })
            .detach();
            return Ok(());
        }
    };
    record::heard(model, recorder::Event::State(state), cx);
    if scene.starts_with("camera") {
        show_a_camera(model, cx);
    }
    if matches!(scene, "menu" | "agent-menu" | "camera-menu" | "camera-keys") {
        record::toggle_menu(model, cx);
    }
    if scene == "camera-keys" {
        model.update(cx, |m, _| m.recording.camera.placing = true);
    }
    Ok(())
}

/// Shows recording in a scene: `--record-gallery <scene>`.
pub(crate) fn run_record(args: Vec<String>) -> anyhow::Result<()> {
    let options = record_options(args)?;
    let mut themes = bar_theme_catalog(options.theme)?;
    if options.large_text {
        themes.active.text_size = crowbar_theme::typography::TextSize::STOPS[7];
    }
    let (tx, _rx) = events::channel();
    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        ui::bind_keys(cx);
        let model = record_model(options.theme, themes, tx, cx);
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
        if let Err(error) = stage(&model, &options.scene, cx) {
            log::error!("Showing {}: {error}", options.scene);
        }
        cx.refresh_windows();
    });
    Ok(())
}

pub(super) fn record_model(
    theme: Theme,
    themes: crate::theme::ThemeCatalog,
    tx: events::Sender,
    cx: &mut App,
) -> Entity<Model> {
    let controller = AgentController::new(true);
    let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
        state: controller.state().clone(),
        ..Default::default()
    }));
    let model = cx.new(|_| {
        Model::new(ModelInit {
            preferences: Preferences {
                theme,
                ..crate::theme::before_any_is_read()
            },
            agent: controller,
            agent_tx: None,
            agent_view,
            tx,
            compositor: CompositorClient::disconnected(),
            launcher_client: LauncherClient::default(),
            unlock_client: UnlockClient::default(),
            notify_link: None,
            agent_surface_moved: crate::notification_cards::follow_agent,
            person: crate::lock::person_label(),
        })
    });
    model.update(cx, |m, _| m.themes = Some(themes));
    model
}

#[cfg(test)]
mod tests {
    use super::{RECORD_SCENES, SETTLE, bar_theme_catalog, record_model, record_options, stage};
    use crate::{chrome, events, recorder, theme::Theme};
    use gpui::TestAppContext;

    #[test]
    fn every_recording_scene_and_flag_is_read() {
        for name in RECORD_SCENES {
            let args = [name, "--theme", "light", "--text", "large"].map(String::from);
            let options = record_options(args.to_vec()).unwrap();
            assert_eq!((options.scene.as_str(), options.theme), (name, Theme::Light));
            assert!(options.large_text);
        }
        for bad in [
            vec![],
            vec!["nowhere"],
            vec!["picker", "--text", "huge"],
            vec!["picker", "--theme"],
        ] {
            assert!(
                record_options(bad.iter().map(ToString::to_string).collect()).is_err(),
                "{bad:?}"
            );
        }
    }

    #[gpui::test]
    fn every_recording_scene_shows_what_it_is_named_for(cx: &mut TestAppContext) {
        for name in RECORD_SCENES {
            let (tx, _rx) = events::channel();
            let model = cx.update(|cx| {
                crowbar_ui::load_fonts(cx);
                record_model(Theme::Dark, bar_theme_catalog(Theme::Dark).unwrap(), tx, cx)
            });
            cx.add_window(|_, _| chrome::Bar { model: model.clone() });
            cx.update(|cx| stage(&model, name, cx)).unwrap();
            for _ in 0..3 {
                cx.run_until_parked();
                cx.executor().advance_clock(SETTLE);
            }
            cx.run_until_parked();
            model.read_with(cx, |m, _| {
                let flow = &m.recording.flow;
                assert_eq!(
                    flow.waits_for(recorder::Layer::Picker),
                    name.starts_with("picker"),
                    "{name}"
                );
                assert_eq!(
                    flow.waits_for(recorder::Layer::Countdown),
                    name.starts_with("countdown"),
                    "{name}"
                );
                let marked = !(name.starts_with("picker") || name == "countdown");
                assert_eq!(flow.waits_for_the_camera(), name == "countdown-camera", "{name}");
                assert_eq!(flow.mark().is_some(), marked, "{name}");
                let floats = m
                    .recording
                    .marks
                    .iter()
                    .any(|mark| mark.form == recorder::Form::Floating);
                assert_eq!(floats, name == "floating", "{name}");
            });
        }
    }
}
