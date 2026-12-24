// SPDX-License-Identifier: MIT
//! Lever Settings: the CrowbarOS app for setting up harness instances,
//! new-thread defaults, and the Agent's surface.

#[cfg(all(test, feature = "gallery"))]
mod action_tests;
mod backend;
mod drawer_place;
#[cfg(feature = "gallery")]
mod gallery;
mod state;
mod view;

#[cfg(all(test, feature = "gallery"))]
mod tree_tests;

use backend::{LeverBackend, LiveLeverBackend};
use crowbar_actions::windows::{SocketWindows, show_running_app};
use crowbar_protocol::settings::{
    ControlReply, ControlRequest, LeverSettingsTarget, SettingsApp, parse_lever_settings_arg,
};
use crowbar_ui::settings_navigation::{AcquireOutcome, acquire_or_forward};
use crowbar_ui::{bind_text_input_keys, bootstrap_app};
use gpui::{App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use state::{LeverSettingsState, PageId, ProviderSettingsState};
use std::path::PathBuf;
use std::sync::Arc;
use view::{Escape, LeverSettingsView, Next, Previous, Quit, SaveInstructions};

pub const APP_ID: &str = SettingsApp::LeverSettings.app_id();

#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Run {
        page: Option<PageId>,
        project: Option<String>,
        socket: Option<PathBuf>,
        #[cfg(feature = "gallery")]
        gallery: Option<String>,
    },
    ExitOk,
}

fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    let mut page: Option<PageId> = None;
    let mut project = None;
    let mut socket: Option<PathBuf> = None;
    #[cfg(feature = "gallery")]
    let mut gallery: Option<String> = None;

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("crowbaros-lever-settings {}", env!("CARGO_PKG_VERSION"));
                return Ok(CliAction::ExitOk);
            }
            "--help" | "-h" => {
                println!(
                    "crowbaros-lever-settings [--page harnesses|threads|projects|general|providers|capabilities] [--socket PATH] [crowbar-lever-settings://PAGE]"
                );
                return Ok(CliAction::ExitOk);
            }
            "--page" => {
                let val = iter
                    .next()
                    .ok_or("--page requires harnesses, threads, projects, general, providers, or capabilities")?;
                let parsed = parse_lever_settings_arg(val).ok_or_else(|| {
                    format!("unknown page '{val}' (expected harnesses, threads, projects, general, providers, or capabilities)")
                })?;
                page = Some(PageId::from_protocol(parsed.page));
                project = parsed.project_id;
            }
            "--socket" => {
                let val = iter.next().ok_or("--socket requires a path")?;
                socket = Some(PathBuf::from(val));
            }
            #[cfg(feature = "gallery")]
            "--gallery" => {
                let val = iter.next().ok_or("--gallery requires a scene name")?;
                gallery = Some(val.clone());
            }
            other => {
                if let Some(parsed) = parse_lever_settings_arg(other) {
                    page = Some(PageId::from_protocol(parsed.page));
                    project = parsed.project_id;
                } else {
                    return Err(format!("unknown argument '{other}'"));
                }
            }
        }
    }

    Ok(CliAction::Run {
        page,
        project,
        socket,
        #[cfg(feature = "gallery")]
        gallery,
    })
}

fn main() -> std::process::ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let action = match parse_cli(&args) {
        Ok(CliAction::ExitOk) => return std::process::ExitCode::SUCCESS,
        Ok(action) => action,
        Err(err) => {
            eprintln!("Lever Settings: {err}");
            return std::process::ExitCode::from(2);
        }
    };

    let CliAction::Run {
        page,
        project,
        socket,
        #[cfg(feature = "gallery")]
        gallery,
    } = action
    else {
        return std::process::ExitCode::SUCCESS;
    };

    #[cfg(feature = "gallery")]
    let is_gallery_run = gallery.is_some();
    #[cfg(not(feature = "gallery"))]
    let is_gallery_run = false;

    let (instance_guard, nav_rx) = if !is_gallery_run && socket.is_none() {
        let target = page.map(|page| {
            LeverSettingsTarget {
                page: page.to_protocol(),
                project_id: project.clone(),
            }
            .uri()
        });
        let nav_request = ControlRequest::Navigate {
            target,
            trial_invitation: None,
        };
        match acquire_or_forward(
            &SettingsApp::LeverSettings.control_socket_for_current_user(),
            &nav_request,
        ) {
            Ok(AcquireOutcome::Forwarded(reply)) => {
                return match reply {
                    ControlReply::Ok { .. } => {
                        let _ = show_running_app(
                            &SocketWindows::from_env(),
                            APP_ID,
                            std::env::var_os("XDG_ACTIVATION_TOKEN"),
                        );
                        std::process::ExitCode::SUCCESS
                    }
                    ControlReply::Error { message } => {
                        eprintln!("Lever Settings: {message}");
                        std::process::ExitCode::FAILURE
                    }
                };
            }
            Ok(AcquireOutcome::Primary(listener)) => {
                let (guard, rx) = crowbar_ui::SettingsNavigation::start(listener);
                (Some(guard), Some(rx))
            }
            Err(err) => {
                eprintln!("Lever Settings: {err}");
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        (None, None)
    };

    let initial_page = page.unwrap_or(PageId::Harnesses);

    #[cfg(feature = "gallery")]
    let (initial_state, providers, backend, live_rx): (
        LeverSettingsState,
        ProviderSettingsState,
        Arc<dyn LeverBackend>,
        Option<async_channel::Receiver<backend::LiveEvent>>,
    ) = if let Some(scene) = gallery {
        let state = match gallery::state_for_scene(&scene) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("Lever Settings: {err}");
                return std::process::ExitCode::from(2);
            }
        };
        let (backend, providers) = gallery::GalleryBackend::for_scene(&scene);
        (state, providers, Arc::new(backend), None)
    } else {
        live_setup(initial_page, socket)
    };

    #[cfg(not(feature = "gallery"))]
    let (initial_state, providers, backend, live_rx) = live_setup(initial_page, socket);

    let _instance_guard = instance_guard;
    gpui_platform::application()
        .with_assets(crowbar_ui::harness_marks::HarnessMarkAssets)
        .run(move |cx: &mut App| {
            bootstrap_app(cx);
            bind_settings_keys(cx);
            let bounds = Bounds::centered(None, size(px(980.), px(720.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(800.), px(640.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Lever Settings".into()),
                        ..Default::default()
                    }),
                    app_id: Some(APP_ID.into()),
                    ..Default::default()
                },
                move |window, cx| {
                    let entity = cx.new(|cx| {
                        #[cfg(feature = "gallery")]
                        let is_gallery = live_rx.is_none();
                        let view =
                            LeverSettingsView::new(initial_state, providers, backend, live_rx, project, window, cx);
                        #[cfg(feature = "gallery")]
                        if is_gallery {
                            return gallery_view(view, window, cx);
                        }
                        view
                    });
                    let weak = entity.downgrade();
                    window.on_window_should_close(cx, move |_window, cx| {
                        weak.update(cx, |this, cx| {
                            let ok = this.request_close(cx);
                            if !ok {
                                cx.notify();
                            }
                            ok
                        })
                        .unwrap_or(true)
                    });
                    if let Some(navigation) = nav_rx {
                        navigation.attach(&entity, window, cx, LeverSettingsView::handle_external_navigation);
                    }
                    entity
                },
            )
            .expect("Wayland window must open");
            cx.activate(true);
        });
    std::process::ExitCode::SUCCESS
}

#[cfg(feature = "gallery")]
fn gallery_view(
    mut view: LeverSettingsView,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<LeverSettingsView>,
) -> LeverSettingsView {
    if view.state.page == PageId::Projects {
        view.projects.replace(Ok(vec![gallery::sample_project()]));
        if !view.providers.status.project_capabilities.is_empty() {
            view.open_project_images(window, cx);
        }
    }
    view
}

fn bind_settings_keys(cx: &mut App) {
    gpui_component::init(cx);
    bind_text_input_keys(cx);
    cx.bind_keys([
        KeyBinding::new("tab", Next, Some("LeverSettings")),
        KeyBinding::new("shift-tab", Previous, Some("LeverSettings")),
        KeyBinding::new("escape", Escape, Some("LeverSettings")),
        KeyBinding::new("ctrl-q", Quit, Some("LeverSettings")),
        KeyBinding::new("ctrl-s", SaveInstructions, Some("LeverSettings")),
        KeyBinding::new("tab", Next, Some("Instructions > Input")),
        KeyBinding::new("shift-tab", Previous, Some("Instructions > Input")),
        KeyBinding::new("escape", Escape, Some("Instructions > Input")),
    ]);
}

fn live_setup(
    page: PageId,
    socket: Option<PathBuf>,
) -> (
    LeverSettingsState,
    ProviderSettingsState,
    Arc<dyn LeverBackend>,
    Option<async_channel::Receiver<backend::LiveEvent>>,
) {
    let live = Arc::new(LiveLeverBackend::system(socket));
    let mut state = LeverSettingsState::new(page);
    state.drawer_place = live.read_drawer_place();
    let (tx, rx) = async_channel::unbounded();
    live.spawn_watcher(tx);
    (state, ProviderSettingsState::default(), live, Some(rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_page_flag_and_uri() {
        assert!(matches!(
            parse_cli(&[]).unwrap(),
            CliAction::Run {
                page: None,
                project: None,
                ..
            }
        ));

        let a = parse_cli(&["--page".into(), "threads".into()]).unwrap();
        assert!(matches!(
            a,
            CliAction::Run {
                page: Some(PageId::Threads),
                ..
            }
        ));

        let b = parse_cli(&["crowbar-lever-settings://harnesses".into()]).unwrap();
        assert!(matches!(
            b,
            CliAction::Run {
                page: Some(PageId::Harnesses),
                ..
            }
        ));

        let deep = parse_cli(&["crowbar-lever-settings://projects/p-123".into()]).unwrap();
        assert!(
            matches!(deep, CliAction::Run { page: Some(PageId::Projects), project: Some(id), .. } if id == "p-123")
        );
        assert!(parse_cli(&["crowbar-lever-settings://projects/../General".into()]).is_err());
        let c = parse_cli(&["--page".into(), "bogus".into()]);
        assert!(c.is_err());
    }

    #[test]
    fn the_window_and_the_desktop_entry_have_the_app_id_fulcrum_knows_lever_settings_by() {
        let known: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/app-ids/app-ids.json"
        )))
        .unwrap();
        assert_eq!(APP_ID, known["lever-settings"]);

        let entry = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("packaging/{APP_ID}.desktop"));
        let entry = std::fs::read_to_string(&entry).unwrap_or_else(|error| panic!("{}: {error}", entry.display()));
        assert!(
            entry.lines().any(|line| line == format!("StartupWMClass={APP_ID}")),
            "{entry}"
        );
    }
}
