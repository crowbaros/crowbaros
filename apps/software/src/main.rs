// SPDX-License-Identifier: MIT
mod ui;

use crowbar_actions::watch::TimeFormatWatcher;
use crowbar_actions::windows::{SocketWindows, show_running_app};
use crowbar_protocol::settings::{ControlReply, ControlRequest, software_control_socket_for_current_user};
use crowbar_ui::bootstrap_component_app;
use crowbar_ui::settings_navigation::{AcquireOutcome, SettingsNavigation, SingleInstanceGuard, acquire_or_forward};
use crowbaros_software::calls::ThisMachine;
use crowbaros_software::model::links::opening;
use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_component::Root;
use std::process::ExitCode;
use std::sync::Arc;
use ui::Software;
use ui::updates::{Calls, Updates};

const APP_ID: &str = "com.crowbaros.Software";

fn init(cx: &mut App) {
    bootstrap_component_app(cx);
    ui::bind_keys(cx);
}

fn only_window(link: Option<String>) -> Result<(SingleInstanceGuard, SettingsNavigation), ExitCode> {
    let socket = software_control_socket_for_current_user();
    let said = match acquire_or_forward(&socket, &ControlRequest::Navigate { target: link }) {
        Ok(AcquireOutcome::Primary(listener)) => return Ok(SettingsNavigation::start(listener)),
        Ok(AcquireOutcome::Forwarded(ControlReply::Ok { .. })) => {
            let token = std::env::var_os("XDG_ACTIVATION_TOKEN");
            let _ = show_running_app(&SocketWindows::from_env(), APP_ID, token);
            return Err(ExitCode::SUCCESS);
        }
        Ok(AcquireOutcome::Forwarded(ControlReply::Error { message })) => message,
        Err(error) => error.to_string(),
    };
    eprintln!("Software: {said}");
    Err(ExitCode::FAILURE)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        println!("crowbaros-software {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if rustix::process::geteuid().is_root() {
        eprintln!("Open Software as the person's account.");
        return ExitCode::FAILURE;
    }
    #[cfg(feature = "gallery")]
    let picture = match args.split_first() {
        Some((first, rest)) if first == "--gallery" => match ui::gallery::Picture::read(rest) {
            Ok(picture) => Some(picture),
            Err(why) => {
                eprintln!("Software: {why}");
                return ExitCode::from(2);
            }
        },
        _ => None,
    };
    #[cfg(feature = "gallery")]
    let is_real = picture.is_none();
    #[cfg(not(feature = "gallery"))]
    let is_real = true;
    let only = match is_real.then(|| only_window(args.first().cloned())).transpose() {
        Ok(only) => only,
        Err(code) => return code,
    };
    let (_guard, navigation) = only.unzip();
    let opens_on = opening(args.first().map(String::as_str));
    gpui_platform::application()
        .with_assets(gpui_kit_assets::Assets)
        .run(crowbar_ui::with_user_theme(move |cx| {
            init(cx);
            crowbar_ui::time_format::follow(cx, |updates| {
                TimeFormatWatcher::for_user(move |format| updates.force_send(format).is_ok()).ok()
            });
            let bounds = Bounds::centered(None, size(px(1120.), px(760.)), cx);
            #[expect(clippy::expect_used, reason = "startup window creation cannot recover on failure")]
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(440.), px(340.))),
                    app_id: Some(APP_ID.into()),
                    ..Default::default()
                },
                |w, cx| {
                    let software = cx.new(|cx| {
                        #[cfg(feature = "gallery")]
                        if let Some(picture) = &picture {
                            return ui::gallery::window(picture, w, cx);
                        }
                        let updates = cx.new(|cx| Updates::new(Calls::REAL, None, cx));
                        Software::new(Arc::new(ThisMachine), updates, opens_on, w, cx)
                    });
                    if let Some(navigation) = navigation {
                        navigation.attach(&software, w, cx, Software::navigate);
                    }
                    cx.new(|cx| Root::new(software, w, cx))
                },
            )
            .expect("open the Software window");
        }));
    ExitCode::SUCCESS
}
