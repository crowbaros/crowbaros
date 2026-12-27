// SPDX-License-Identifier: MIT
//! Shell control socket (`control.sock`), bounded settings bridge
//! (`CROWBAR_DISPLAY_SOCKET`) for Studio Settings, and saved preference restore.

use anyhow::{Context, Result, bail};
use crowbar_actions::fulcrum::{SOCKET_ENV, configure_input_request, configure_power_request};
use crowbar_actions::input::{INPUT_SCHEMA_VERSION, InputSettings};
use crowbar_actions::power::{POWER_SCHEMA_VERSION, PowerSettings};
use crowbar_actions::windows::placement::{WindowUpdate, WindowsSettings};
use crowbar_ipc::line::read_bounded_line;
use crowbar_protocol::settings_bridge::{FieldKind, Refusal, Reply, ReplyKind, Request};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::agent::AgentViewSnapshot;
use crate::compositor::{Adapter, CompositorClient};
use crate::events::{Event, Sender};
use crate::launcher_client::LauncherClient;
use crate::quote_intake::is_the_persons;

fn runtime() -> Result<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is required")?)
        .join("crowbaros-shell");
    fs::create_dir_all(&dir)?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

pub(crate) fn send(command: &str) -> Result<()> {
    let mut s = UnixStream::connect(runtime()?.join("control.sock")).context("CrowbarOS shell is not running")?;
    s.set_write_timeout(Some(Duration::from_secs(1)))?;
    s.write_all(command.as_bytes())?;
    Ok(())
}

pub(crate) fn server(
    tx: Sender,
    compositor: CompositorClient,
    agent_view: Arc<Mutex<AgentViewSnapshot>>,
) -> Result<File> {
    let dir = runtime()?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("lock"))?;
    lock.try_lock().context("CrowbarOS shell is already running")?;
    let path = dir.join("control.sock");
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            if !same_user(&s) {
                continue;
            }
            let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
            let mut bytes = [0u8; 32];
            if let Ok(n) = s.read(&mut bytes) {
                let event = match &bytes[..n] {
                    b"snapshot" => {
                        let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                        if let Ok(snapshot) = compositor.snapshot() {
                            let _ = serde_json::to_writer(&mut s, &snapshot);
                        }
                        continue;
                    }
                    b"agent" => {
                        let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
                        let view = agent_view.lock().ok().map(|guard| guard.clone());
                        if let Some(view) = view {
                            let _ = serde_json::to_writer(&mut s, &view);
                        }
                        continue;
                    }
                    b"launcher" => Event::Toggle,
                    b"quit" => Event::Quit,
                    _ => continue,
                };
                let _ = tx.send(event);
            }
        }
    });
    Ok(lock)
}

fn same_user(stream: &UnixStream) -> bool {
    let uid = crowbar_ipc::peer::current_euid();
    crowbar_ipc::peer_uid(stream).ok() == Some(uid)
}

const NO_AGENT_LOCK_AFTER_SIGN_IN: Duration = Duration::from_secs(60);

fn lock(from_person: bool, adapter: &dyn Adapter) -> Result<serde_json::Value> {
    adapter.pump();
    let just_signed_in = adapter
        .unlocked_for()
        .is_some_and(|since| since < NO_AGENT_LOCK_AFTER_SIGN_IN);
    if just_signed_in && !from_person {
        bail!("The person signed in less than a minute ago, so only they can lock the desktop now");
    }
    adapter.lock(true)?;
    Ok(serde_json::json!(Reply::Ok))
}

fn handle_display_request(line: &str, adapter: &dyn Adapter) -> serde_json::Value {
    handle_display_request_from(true, line, adapter)
}

fn handle_display_request_from(from_person: bool, line: &str, adapter: &dyn Adapter) -> serde_json::Value {
    let request = match Request::read(line) {
        Ok(request) => request,
        Err(refused) => return refusal(&refusal_text(&refused)),
    };
    let answer = match &request {
        Request::Outputs => adapter.outputs(),
        Request::FrameCapabilities => adapter
            .frame_capabilities()
            .map(|caps| serde_json::json!(Reply::FrameCapabilities(*caps))),
        Request::InputConfig => adapter.input_config(),
        Request::PowerConfig => adapter.power_config(),
        Request::WindowPlacementConfig => adapter.window_placement_config(),
        Request::ConfigureOutput(_)
        | Request::TrialOutput(_)
        | Request::ConfirmOutput(_)
        | Request::RevertOutput(_) => adapter.configure_output(serde_json::json!(request)),
        Request::ConfigureInput(_) => configure(&request, |sent| adapter.configure_input(sent)),
        Request::ConfigurePower(_) => configure(&request, |sent| adapter.configure_power(sent)),
        Request::Lock => lock(from_person, adapter),
        Request::ConfigureWindowDefault(_) => configure(&request, |sent| adapter.configure_window_default(sent)),
        Request::ConfigureWindowApp(_) => configure(&request, |sent| adapter.configure_window_app(sent)),
        Request::ClearWindowPlacement(_) => configure(&request, |sent| adapter.clear_window_placement(sent)),
    };
    answer.unwrap_or_else(|e| refusal(&e.to_string()))
}

fn refusal(message: &str) -> serde_json::Value {
    serde_json::json!(Reply::Error {
        message: message.into()
    })
}

fn configure(request: &Request, apply: impl FnOnce(serde_json::Value) -> Result<()>) -> Result<serde_json::Value> {
    apply(serde_json::to_value(request)?)?;
    Ok(serde_json::json!(Reply::Ok))
}

fn refusal_text(refused: &Refusal) -> String {
    match refused {
        Refusal::NotAnObject => "Display request must be a JSON object".into(),
        Refusal::NoOp => "Display request must name its op".into(),
        Refusal::UnknownOp => "This operation is not available on the settings bridge".into(),
        Refusal::QueryWithFields(op) => format!("{} takes no additional fields", op.name()),
        Refusal::UnknownField(op, extra) => format!("{} takes no field {extra:?}", op.name()),
        Refusal::InvalidPlacement(reason) => (*reason).to_owned(),
        Refusal::BadValue(op, field) => {
            let name = field.name;
            match field.kind {
                FieldKind::OutputName => format!("{} requires a non-empty output name", op.name()),
                FieldKind::LayoutName => format!("{name} must be a non-empty layout name"),
                FieldKind::WholeNumber | FieldKind::RequiredWholeNumber | FieldKind::BasisPoints => {
                    format!("{name} must be a whole number")
                }
                FieldKind::RequiredAppId | FieldKind::AppId => format!("{name} must be a valid app ID"),
                FieldKind::RequiredPlacementMode => format!("{name} must be custom or app_default"),
                FieldKind::NonNegativeInteger => format!("{name} must be a non-negative integer"),
                FieldKind::Boolean => format!("{name} must be a boolean"),
            }
        }
    }
}

/// Restores a preference saved at the actions library's schema version
/// through the same validation as a live settings request. The file cannot
/// choose an operation or omit fields.
fn restore_preference(kind: &str, saved: serde_json::Value, adapter: &dyn Adapter) -> Result<()> {
    if kind == "windows" {
        let settings = if saved.is_null() {
            WindowsSettings::default()
        } else {
            serde_json::from_value(saved).context("Invalid saved windows preferences")?
        };
        settings.validate().map_err(|error| anyhow::anyhow!(error.message))?;
        let apply = |change: &WindowUpdate| -> Result<bool> {
            let reply = handle_display_request(&serde_json::to_string(&change.request())?, adapter);
            Ok(ReplyKind::of(&reply) == Some(ReplyKind::Ok))
        };
        for change in settings.replay() {
            if !apply(&change)? {
                if change != WindowUpdate::ClearAll && !apply(&WindowUpdate::ClearAll)? {
                    bail!("Saved window placement was rejected and the partial placement could not be cleared");
                }
                bail!("Saved window placement was rejected");
            }
        }
        return Ok(());
    }
    if saved.is_null() {
        return Ok(());
    }
    let request = match kind {
        "input" => configure_input_request(&saved_settings::<InputSettings>(kind, saved, INPUT_SCHEMA_VERSION)?),
        "power" => configure_power_request(&saved_settings::<PowerSettings>(kind, saved, POWER_SCHEMA_VERSION)?),
        _ => bail!("Unknown preference kind"),
    };
    let reply = handle_display_request(&serde_json::to_string(&request)?, adapter);
    if ReplyKind::of(&reply) != Some(ReplyKind::Ok) {
        bail!("Saved {kind} preferences were rejected");
    }
    Ok(())
}

fn saved_settings<T: Default + Serialize + DeserializeOwned>(
    kind: &str,
    saved: serde_json::Value,
    schema_version: u32,
) -> Result<T> {
    let fields = saved.as_object().context("Preferences must be an object")?;
    let written = serde_json::to_value(T::default())?;
    let has_the_written_fields = written
        .as_object()
        .is_some_and(|written| written.len() == fields.len() && written.keys().all(|field| fields.contains_key(field)));
    if !has_the_written_fields || fields.get("schema_version") != Some(&serde_json::json!(schema_version)) {
        bail!("Invalid or unsupported saved {kind} preferences");
    }
    serde_json::from_value(saved).map_err(|_| anyhow::anyhow!("Saved {kind} preferences were rejected"))
}

/// The launcher reads the person's private files; the shell alone applies
/// them to Fulcrum. This runs before accepting live settings changes, each
/// time the shell starts (including after the compositor restarts).
fn restore_saved_preferences(compositor: &CompositorClient, launcher: &LauncherClient) {
    for kind in ["input", "power", "windows"] {
        // runit starts launcher and shell independently; retry briefly while the launcher binds.
        let deadline = Instant::now() + Duration::from_secs(5);
        let saved = loop {
            match launcher.saved_preferences(kind) {
                Ok(prefs) => break Ok(prefs),
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
                Err(error) => break Err(error),
            }
        };
        let result = saved.and_then(|prefs| restore_preference(kind, prefs, compositor.adapter()?.as_ref()));
        match result {
            Ok(()) => log::info!("SHELL preferences restored kind={kind}"),
            Err(error) => log::warn!("Could not restore {kind} preferences: {error}"),
        }
    }
}

/// Exposes a strictly bounded Unix socket (`CROWBAR_DISPLAY_SOCKET`) that lets
/// Studio Settings inspect and configure settings via Fulcrum without giving
/// any app access to the shell's control channel.
pub(crate) fn start_display_bridge(compositor: CompositorClient, launcher: LauncherClient) {
    let Some(path) = std::env::var_os(SOCKET_ENV).map(PathBuf::from) else {
        return;
    };
    let allowed_uid = std::env::var("CROWBAR_DISPLAY_UID")
        .ok()
        .and_then(|s| s.parse::<u32>().ok());
    let self_uid = crowbar_ipc::peer::current_euid();
    let _ = fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            log::warn!("Display bridge {}: {e}", path.display());
            return;
        }
    };
    if let Err(e) = fs::set_permissions(&path, fs::Permissions::from_mode(0o660)) {
        log::warn!("Display bridge permissions {}: {e}", path.display());
        return;
    }
    log::info!("SHELL display-bridge listening={}", path.display());
    std::thread::spawn(move || {
        restore_saved_preferences(&compositor, &launcher);
        for stream in listener.incoming().flatten() {
            let Ok(uid) = crowbar_ipc::peer_uid(&stream) else {
                continue;
            };
            let allowed = uid == self_uid || allowed_uid == Some(uid);
            if !allowed {
                log::warn!("SHELL display-bridge refused uid={uid}");
                continue;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let reply = match read_bounded_line(&stream, 4096) {
                Ok(line) => match compositor.adapter() {
                    Ok(adapter) => handle_display_request_from(is_the_persons(&stream), &line, adapter.as_ref()),
                    Err(e) => refusal(&e.to_string()),
                },
                Err(_) => refusal("Invalid or oversized display request"),
            };
            if let Ok(mut bytes) = serde_json::to_vec(&reply) {
                bytes.push(b'\n');
                let _ = (&stream).write_all(&bytes);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::Compositor;
    use crate::compositor::test_support::{exchange_versions, framed, patient, read_frame, scripted};
    use std::thread::JoinHandle;

    #[test]
    fn saved_input_and_power_are_restored_through_the_bounded_bridge() {
        let (adapter, peer) = scripted(vec![
            (
                r#"{"op":"configure_input","layout":"gb","repeat_rate":40,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (
                r#"{"op":"configure_power","lock_after_secs":600,"suspend_after_secs":1800}"#,
                &[r#"{"reply":"ok"}"#],
            ),
        ]);
        restore_preference(
            "input",
            serde_json::json!({
                "schema_version": 1, "layout": "gb", "repeat_rate": 40,
                "repeat_delay": 300, "pointer_speed": 4, "natural_scroll": true,
            }),
            &adapter,
        )
        .unwrap();
        restore_preference(
            "power",
            serde_json::json!({
                "schema_version": 1, "lock_after_secs": 600, "suspend_after_secs": 1800,
            }),
            &adapter,
        )
        .unwrap();
        peer.join().unwrap();
    }

    #[test]
    fn saved_preferences_cannot_choose_ops_or_skip_validation() {
        let (adapter, peer) = scripted(vec![]);
        restore_preference("input", serde_json::Value::Null, &adapter).unwrap();
        for saved in [
            serde_json::json!({"schema_version": 2, "lock_after_secs": 600, "suspend_after_secs": 1800}),
            serde_json::json!({"schema_version": 1, "lock_after_secs": 600}),
            serde_json::json!({"schema_version": 1, "lock_after_secs": 600, "suspend_after_secs": 1800, "op": "unlock"}),
            serde_json::json!({"schema_version": 1, "lock_after_secs": "600", "suspend_after_secs": 1800}),
        ] {
            assert!(restore_preference("power", saved, &adapter).is_err());
        }
        peer.join().unwrap();
    }

    fn as_the_actions_library_saves<T: Serialize>(settings: &T) -> serde_json::Value {
        serde_json::from_slice(&serde_json::to_vec_pretty(settings).unwrap()).unwrap()
    }

    #[test]
    fn settings_as_the_actions_library_saves_them_are_restored_field_for_field() {
        let (adapter, peer) = scripted(vec![
            (
                r#"{"op":"configure_input","layout":"us","repeat_rate":25,"repeat_delay":200,"pointer_speed":0,"natural_scroll":false}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (
                r#"{"op":"configure_power","lock_after_secs":300,"suspend_after_secs":0}"#,
                &[r#"{"reply":"ok"}"#],
            ),
        ]);
        restore_preference(
            "input",
            as_the_actions_library_saves(&InputSettings::default()),
            &adapter,
        )
        .unwrap();
        restore_preference(
            "power",
            as_the_actions_library_saves(&PowerSettings::default()),
            &adapter,
        )
        .unwrap();
        peer.join().unwrap();
    }

    #[test]
    fn a_saved_file_is_refused_for_its_shape_and_then_for_its_values_without_reaching_the_compositor() {
        let (adapter, peer) = scripted(vec![]);
        let refusal =
            |kind: &str, saved: serde_json::Value| restore_preference(kind, saved, &adapter).unwrap_err().to_string();

        assert_eq!(
            refusal("input", serde_json::json!([1, "us", 25, 200, 0, false])),
            "Preferences must be an object"
        );
        assert_eq!(
            refusal("sound", serde_json::json!({"schema_version": 1})),
            "Unknown preference kind"
        );

        for saved in [
            serde_json::json!({
                "schema_version": 2, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1.0, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false, "op": "unlock",
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "scroll": false,
            }),
        ] {
            assert_eq!(
                refusal("input", saved.clone()),
                "Invalid or unsupported saved input preferences",
                "{saved}"
            );
        }

        for saved in [
            serde_json::json!({
                "schema_version": 1, "layout": "", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": 7, "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25.5,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": "200", "pointer_speed": 0, "natural_scroll": false,
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 0, "natural_scroll": "yes",
            }),
            serde_json::json!({
                "schema_version": 1, "layout": "us", "repeat_rate": 25,
                "repeat_delay": 200, "pointer_speed": 5_000_000_000_i64, "natural_scroll": false,
            }),
        ] {
            assert_eq!(
                refusal("input", saved.clone()),
                "Saved input preferences were rejected",
                "{saved}"
            );
        }

        for saved in [
            serde_json::json!({"schema_version": 1, "lock_after_secs": -5, "suspend_after_secs": 0}),
            serde_json::json!({"schema_version": 1, "lock_after_secs": 300, "suspend_after_secs": 5_000_000_000_u64}),
        ] {
            assert_eq!(
                refusal("power", saved.clone()),
                "Saved power preferences were rejected",
                "{saved}"
            );
        }

        peer.join().unwrap();
    }

    macro_rules! contract {
        ($message:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../compositor/tests/fixtures/settings-bridge/",
                $message,
                ".json"
            ))
        };
    }

    #[test]
    fn a_restart_validates_the_entire_file_before_clearing_and_replays_each_scope_once() {
        let (adapter, peer) = scripted(vec![
            (
                contract!("../shell-control/clear_window_placement.request"),
                &[contract!("../shell-control/clear_window_placement.reply")],
            ),
            (
                contract!("configure_window_default.request"),
                &[contract!("configure_window_default.reply")],
            ),
            (
                contract!("../shell-control/configure_window_app.request"),
                &[contract!("../shell-control/configure_window_app.reply")],
            ),
            (
                contract!("configure_window_app.request"),
                &[contract!("configure_window_app.reply")],
            ),
            (
                contract!("../shell-control/clear_window_placement.request"),
                &[contract!("../shell-control/clear_window_placement.reply")],
            ),
        ]);
        let saved = serde_json::json!({
            "schema_version":1,
            "global":{"x_bp":2000,"y_bp":1000,"width_bp":6000,"height_bp":7500,"apply_size":true},
            "apps":{
                "foot":{"mode":"app_default"},
                "org.example.Editor":{"mode":"custom","placement":{"x_bp":1200,"y_bp":800,"width_bp":5500,"height_bp":7000,"apply_size":false}}
            }
        });
        let mut bad = saved.clone();
        bad["apps"]["org.example.Editor"]["placement"]["x_bp"] = 9000.into();
        assert!(restore_preference("windows", bad, &adapter).is_err());
        assert!(restore_preference("windows", serde_json::json!({"schema_version":2}), &adapter).is_err());
        restore_preference("windows", saved, &adapter).unwrap();
        restore_preference("windows", serde_json::Value::Null, &adapter).unwrap();
        peer.join().unwrap();
    }

    #[test]
    fn a_refusal_during_replay_clears_the_partial_placement() {
        let clear = contract!("../shell-control/clear_window_placement.request");
        let (adapter, peer) = scripted(vec![
            (clear, &[contract!("../shell-control/clear_window_placement.reply")]),
            (
                contract!("configure_window_default.request"),
                &[contract!("configure_window_default.reply")],
            ),
            (
                contract!("../shell-control/configure_window_app.request"),
                &[r#"{"reply":"error","message":"rejected"}"#],
            ),
            (clear, &[contract!("../shell-control/clear_window_placement.reply")]),
        ]);
        let saved = serde_json::json!({
            "schema_version":1,
            "global":{"x_bp":2000,"y_bp":1000,"width_bp":6000,"height_bp":7500,"apply_size":true},
            "apps":{"foot":{"mode":"app_default"}}
        });
        assert!(restore_preference("windows", saved, &adapter).is_err());
        drop(adapter);
        peer.join().unwrap();
    }

    #[test]
    fn the_bridge_shares_the_negotiated_capabilities_without_granting_frame_control() {
        let request = contract!("../shell-control/frame_capabilities.request");
        let reply = contract!("../shell-control/frame_capabilities.reply");
        let (compositor, peer) = scripted(vec![(
            request,
            &[contract!("../shell-control/frame_capabilities.reply")],
        )]);
        for _ in 0..2 {
            assert_eq!(
                handle_display_request(request, &compositor),
                serde_json::from_str::<serde_json::Value>(reply).unwrap()
            );
        }
        for refused in [
            r#"{"op":"frame_capabilities","cursor":true}"#,
            contract!("../shell-control/set_frame_style.request"),
            contract!("../shell-control/set_theme.request"),
        ] {
            assert_eq!(
                ReplyKind::of(&handle_display_request(refused, &compositor)),
                Some(ReplyKind::Error)
            );
        }
        peer.join().unwrap();
    }

    #[test]
    fn display_bridge_passes_fulcrums_settings_bridge_contract_both_ways_unchanged() {
        const EXCHANGES: [(&str, &str); 14] = [
            (contract!("outputs.request"), contract!("outputs.reply")),
            (
                contract!("configure_output.request"),
                contract!("configure_output.reply"),
            ),
            (contract!("trial_output.request"), contract!("trial_output.reply")),
            (contract!("confirm_output.request"), contract!("confirm_output.reply")),
            (contract!("revert_output.request"), contract!("revert_output.reply")),
            (contract!("input_config.request"), contract!("input_config.reply")),
            (contract!("configure_input.request"), contract!("configure_input.reply")),
            (contract!("power_config.request"), contract!("power_config.reply")),
            (contract!("configure_power.request"), contract!("configure_power.reply")),
            (
                contract!("window_placement_config.request"),
                contract!("window_placement_config.reply"),
            ),
            (
                contract!("configure_window_default.request"),
                contract!("configure_window_default.reply"),
            ),
            (
                contract!("configure_window_app.request"),
                contract!("configure_window_app.reply"),
            ),
            (
                contract!("clear_window_placement.request"),
                contract!("clear_window_placement.reply"),
            ),
            (
                contract!("../shell-control/lock.request"),
                contract!("../shell-control/lock.reply"),
            ),
        ];
        let (compositor, peer) = scripted(vec![
            (EXCHANGES[0].0, &[EXCHANGES[0].1]),
            (EXCHANGES[1].0, &[EXCHANGES[1].1]),
            (EXCHANGES[2].0, &[EXCHANGES[2].1]),
            (EXCHANGES[3].0, &[EXCHANGES[3].1]),
            (EXCHANGES[4].0, &[EXCHANGES[4].1]),
            (EXCHANGES[5].0, &[EXCHANGES[5].1]),
            (EXCHANGES[6].0, &[EXCHANGES[6].1]),
            (EXCHANGES[7].0, &[EXCHANGES[7].1]),
            (EXCHANGES[8].0, &[EXCHANGES[8].1]),
            (EXCHANGES[9].0, &[EXCHANGES[9].1]),
            (EXCHANGES[10].0, &[EXCHANGES[10].1]),
            (EXCHANGES[11].0, &[EXCHANGES[11].1]),
            (EXCHANGES[12].0, &[EXCHANGES[12].1]),
            (EXCHANGES[13].0, &[EXCHANGES[13].1]),
        ]);

        for (request, reply) in EXCHANGES {
            let handed_back = handle_display_request(request, &compositor);
            let written: serde_json::Value = serde_json::from_str(reply).unwrap();
            assert_eq!(handed_back, written, "the reply to {request}");
        }

        peer.join().unwrap();
    }

    fn recording_what_fulcrum_is_sent(replies: Vec<&'static str>) -> (Compositor, JoinHandle<Vec<String>>) {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            exchange_versions(&mut theirs);
            replies
                .into_iter()
                .map(|reply| {
                    let sent = read_frame(&mut theirs);
                    theirs.write_all(&framed(reply)).unwrap();
                    sent
                })
                .collect()
        });
        (patient(ours, None), peer)
    }

    #[test]
    fn the_bridge_waits_for_a_lock_that_a_display_showing_nothing_holds_for_a_second() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let held = ours.try_clone().unwrap();
        let peer = std::thread::spawn(move || {
            exchange_versions(&mut theirs);
            read_frame(&mut theirs);
            std::thread::sleep(Duration::from_secs(1));
            theirs.write_all(&framed(r#"{"reply":"ok"}"#)).unwrap();
            theirs
        });
        let compositor = Compositor::new(ours, None).unwrap();
        let usual = held.read_timeout().unwrap();

        let reply = handle_display_request(contract!("../shell-control/lock.request"), &compositor);

        assert_eq!(reply, serde_json::json!({"reply": "ok"}));
        assert_eq!(held.read_timeout().unwrap(), usual);
        let _peer_end = peer.join().unwrap();
    }

    #[test]
    fn only_the_person_can_lock_the_desktop_again_right_after_they_sign_in() {
        const LOCK: &str = contract!("../shell-control/lock.request");
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let mut events = theirs.try_clone().unwrap();
        let peer = std::thread::spawn(move || {
            exchange_versions(&mut theirs);
            for _ in 0..3 {
                assert_eq!(read_frame(&mut theirs), r#"{"op":"lock"}"#);
                theirs
                    .write_all(&[framed(r#"{"event":"locked"}"#), framed(r#"{"reply":"ok"}"#)].concat())
                    .unwrap();
            }
            theirs
        });
        let compositor = patient(ours, None);
        let ok = serde_json::json!({"reply": "ok"});

        for _ in 0..2 {
            assert_eq!(handle_display_request_from(false, LOCK, &compositor), ok);
        }
        events.write_all(&framed(r#"{"event":"unlocked"}"#)).unwrap();
        for _ in 0..2 {
            assert_eq!(
                handle_display_request_from(false, LOCK, &compositor),
                refusal("The person signed in less than a minute ago, so only they can lock the desktop now")
            );
        }
        assert_eq!(handle_display_request_from(true, LOCK, &compositor), ok);
        let _peer_end = peer.join().unwrap();
    }

    #[test]
    fn display_bridge_refuses_in_its_own_words_and_sends_fulcrum_nothing() {
        const REFUSED: [(&str, &str); 29] = [
            ("not json", "Display request must be a JSON object"),
            (r#"["op","outputs"]"#, "Display request must be a JSON object"),
            (r#"{"name":"Virtual-1"}"#, "Display request must name its op"),
            (r#"{"op":7}"#, "Display request must name its op"),
            (
                r#"{"op":"unlock"}"#,
                "This operation is not available on the settings bridge",
            ),
            (
                r#"{"op":"focus_workspace","id":2}"#,
                "This operation is not available on the settings bridge",
            ),
            (r#"{"op":"outputs","extra":1}"#, "outputs takes no additional fields"),
            (
                r#"{"op":"input_config","layout":"gb"}"#,
                "input_config takes no additional fields",
            ),
            (
                r#"{"op":"power_config","extra":1}"#,
                "power_config takes no additional fields",
            ),
            (
                r#"{"op":"configure_output","name":"Virtual-1","evil":true}"#,
                r#"configure_output takes no field "evil""#,
            ),
            (
                r#"{"op":"configure_output","zebra":1,"layout":"gb","scale":"120"}"#,
                r#"configure_output takes no field "zebra""#,
            ),
            (
                r#"{"op":"configure_output","scale":120}"#,
                "configure_output requires a non-empty output name",
            ),
            (
                r#"{"op":"configure_output","name":"","scale":120}"#,
                "configure_output requires a non-empty output name",
            ),
            (
                r#"{"op":"configure_output","name":7,"scale":"120"}"#,
                "configure_output requires a non-empty output name",
            ),
            (
                r#"{"op":"configure_output","name":"Virtual-1","scale":"120"}"#,
                "scale must be a whole number",
            ),
            (
                r#"{"op":"configure_output","name":"Virtual-1","scale":1e2}"#,
                "scale must be a whole number",
            ),
            (
                r#"{"op":"configure_output","name":"Virtual-1","scale":"120","y":null,"width":1.5}"#,
                "width must be a whole number",
            ),
            (
                r#"{"op":"configure_output","name":"Virtual-1","refresh":18446744073709551615}"#,
                "refresh must be a whole number",
            ),
            (
                r#"{"op":"configure_input","evil":true}"#,
                r#"configure_input takes no field "evil""#,
            ),
            (
                r#"{"op":"configure_input","name":"Virtual-1"}"#,
                r#"configure_input takes no field "name""#,
            ),
            (
                r#"{"op":"configure_input","layout":""}"#,
                "layout must be a non-empty layout name",
            ),
            (
                r#"{"op":"configure_input","layout":7}"#,
                "layout must be a non-empty layout name",
            ),
            (
                r#"{"op":"configure_input","layout":"a-layout-name-of-thirty-three-byt"}"#,
                "layout must be a non-empty layout name",
            ),
            (
                r#"{"op":"configure_input","natural_scroll":"yes","repeat_delay":"300"}"#,
                "repeat_delay must be a whole number",
            ),
            (
                r#"{"op":"configure_input","pointer_speed":0.5}"#,
                "pointer_speed must be a whole number",
            ),
            (
                r#"{"op":"configure_input","natural_scroll":"yes"}"#,
                "natural_scroll must be a boolean",
            ),
            (
                r#"{"op":"configure_power","scale":120}"#,
                r#"configure_power takes no field "scale""#,
            ),
            (
                r#"{"op":"configure_power","lock_after_secs":-5}"#,
                "lock_after_secs must be a non-negative integer",
            ),
            (
                r#"{"op":"configure_power","suspend_after_secs":"1800","lock_after_secs":600}"#,
                "suspend_after_secs must be a non-negative integer",
            ),
        ];
        let (compositor, peer) = recording_what_fulcrum_is_sent(vec![]);

        for (request, message) in REFUSED {
            assert_eq!(
                handle_display_request(request, &compositor).to_string(),
                serde_json::json!({ "reply": "error", "message": message }).to_string(),
                "{request}"
            );
        }

        assert_eq!(peer.join().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn display_bridge_sends_fulcrum_each_request_cleaned_with_its_fields_in_the_contracts_order() {
        const OK: &str = r#"{"reply":"ok"}"#;
        const OUTPUTS: &str = r#"{"reply":"outputs","outputs":[],"more":{"b":1,"a":2}}"#;
        const INPUT: &str = r#"{"reply":"input_config","natural_scroll":false,"layout":"us"}"#;
        const POWER: &str = r#"{"reply":"power_config","suspend_after_secs":0,"lock_after_secs":300}"#;
        const NO_SUCH_OUTPUT: &str = r#"{"reply":"error","message":"no such output"}"#;
        const EXCHANGES: [(&str, &str, &str, &str); 13] = [
            (r#"{"op":"outputs"}"#, r#"{"op":"outputs"}"#, OUTPUTS, OUTPUTS),
            (
                r#" { "op" : "input_config" } "#,
                r#"{"op":"input_config"}"#,
                INPUT,
                INPUT,
            ),
            (r#"{"op":"power_config"}"#, r#"{"op":"power_config"}"#, POWER, POWER),
            (
                r#"{"scale":150,"name":"Virtual-1","op":"configure_output"}"#,
                r#"{"op":"configure_output","name":"Virtual-1","scale":150}"#,
                OK,
                OK,
            ),
            (
                r#"{"scale":180,"y":-1080,"x":2560,"refresh":59951,"height":1080,"width":1920,"name":"DP-1","op":"configure_output"}"#,
                r#"{"op":"configure_output","name":"DP-1","width":1920,"height":1080,"refresh":59951,"x":2560,"y":-1080,"scale":180}"#,
                OK,
                OK,
            ),
            (
                r#"{"op":"configure_output","name":"DP-1"}"#,
                r#"{"op":"configure_output","name":"DP-1"}"#,
                OK,
                OK,
            ),
            (
                r#"{"op":"configure_output","name":"DP-9","x":0,"y":0}"#,
                r#"{"op":"configure_output","name":"DP-9","x":0,"y":0}"#,
                NO_SUCH_OUTPUT,
                r#"{"reply":"error","message":"The compositor refused: \"no such output\""}"#,
            ),
            (r#"{"op":"configure_input"}"#, r#"{"op":"configure_input"}"#, OK, OK),
            (
                r#"{"natural_scroll":true,"pointer_speed":-4,"repeat_delay":300,"repeat_rate":5000000000,"layout":"gb","op":"configure_input"}"#,
                r#"{"op":"configure_input","layout":"gb","repeat_rate":5000000000,"repeat_delay":300,"pointer_speed":-4,"natural_scroll":true}"#,
                OK,
                OK,
            ),
            (
                r#"{"op":"configure_input","layout":"a-layout-name-of-thirty-two-byte"}"#,
                r#"{"op":"configure_input","layout":"a-layout-name-of-thirty-two-byte"}"#,
                OK,
                OK,
            ),
            (
                r#"{"op":"configure_input","natural_scroll":false,"layout":"Not A Layout"}"#,
                r#"{"op":"configure_input","layout":"Not A Layout","natural_scroll":false}"#,
                OK,
                OK,
            ),
            (
                r#"{"suspend_after_secs":18446744073709551615,"op":"configure_power"}"#,
                r#"{"op":"configure_power","suspend_after_secs":18446744073709551615}"#,
                OK,
                OK,
            ),
            (
                r#"{"suspend_after_secs":0,"lock_after_secs":600,"op":"configure_power"}"#,
                r#"{"op":"configure_power","lock_after_secs":600,"suspend_after_secs":0}"#,
                OK,
                OK,
            ),
        ];
        let (compositor, peer) =
            recording_what_fulcrum_is_sent(EXCHANGES.iter().map(|(_, _, fulcrum_says, _)| *fulcrum_says).collect());

        for (request, _, _, handed_back) in EXCHANGES {
            assert_eq!(
                handle_display_request(request, &compositor).to_string(),
                handed_back,
                "the reply to {request}"
            );
        }

        assert_eq!(
            peer.join().unwrap(),
            EXCHANGES.map(|(_, sent_to_fulcrum, _, _)| sent_to_fulcrum)
        );
    }

    #[test]
    fn display_bridge_forwards_outputs_and_configure_output_and_refuses_everything_else() {
        const OUTPUTS: &[&str] = &[concat!(
            r#"{"reply":"outputs","outputs":[{"name":"Virtual-1","identity":"QEMU","#,
            r#""width":1280,"height":960,"refresh":60000,"x":0,"y":0,"scale":120,"#,
            r#""modes":[{"width":1280,"height":960,"refresh":60000}]}]}"#,
        )];
        const INPUT_CFG: &[&str] = &[
            r#"{"reply":"input_config","layout":"us","repeat_rate":25,"repeat_delay":200,"pointer_speed":0,"natural_scroll":false}"#,
        ];
        const POWER_CFG: &[&str] = &[r#"{"reply":"power_config","lock_after_secs":300,"suspend_after_secs":0}"#];
        let (compositor, peer) = scripted(vec![
            (r#"{"op":"outputs"}"#, OUTPUTS),
            (
                r#"{"name":"Virtual-1","op":"configure_output","scale":150}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (r#"{"op":"input_config"}"#, INPUT_CFG),
            (
                r#"{"layout":"gb","natural_scroll":true,"op":"configure_input","pointer_speed":4,"repeat_delay":300,"repeat_rate":35}"#,
                &[r#"{"reply":"ok"}"#],
            ),
            (r#"{"op":"power_config"}"#, POWER_CFG),
            (
                r#"{"lock_after_secs":600,"op":"configure_power","suspend_after_secs":1800}"#,
                &[r#"{"reply":"ok"}"#],
            ),
        ]);

        let listed = handle_display_request(r#"{"op":"outputs"}"#, &compositor);
        assert_eq!(listed["reply"], "outputs");
        assert_eq!(listed["outputs"][0]["name"], "Virtual-1");

        let configured = handle_display_request(
            r#"{"op":"configure_output","name":"Virtual-1","scale":150}"#,
            &compositor,
        );
        assert_eq!(configured["reply"], "ok");

        let input = handle_display_request(r#"{"op":"input_config"}"#, &compositor);
        assert_eq!(input["reply"], "input_config");
        assert_eq!(input["layout"], "us");

        let set_input = handle_display_request(
            r#"{"op":"configure_input","layout":"gb","repeat_rate":35,"repeat_delay":300,"pointer_speed":4,"natural_scroll":true}"#,
            &compositor,
        );
        assert_eq!(set_input["reply"], "ok");

        let power = handle_display_request(r#"{"op":"power_config"}"#, &compositor);
        assert_eq!(power["reply"], "power_config");
        assert_eq!(power["lock_after_secs"], 300);

        let set_power = handle_display_request(
            r#"{"op":"configure_power","lock_after_secs":600,"suspend_after_secs":1800}"#,
            &compositor,
        );
        assert_eq!(set_power["reply"], "ok");

        for disallowed in [
            r#"{"op":"snapshot"}"#,
            r#"{"op":"lock"}"#,
            r#"{"op":"unlock"}"#,
            r#"{"op":"focus_workspace","id":2}"#,
            r#"{"op":"focus_window","id":"0x1"}"#,
            r#"{"op":"outputs","extra":1}"#,
            r#"{"op":"input_config","extra":1}"#,
            r#"{"op":"power_config","extra":1}"#,
            r#"{"op":"configure_output","name":"Virtual-1","evil":true}"#,
            r#"{"op":"configure_output","name":"","scale":120}"#,
            r#"{"op":"configure_output","name":"Virtual-1","scale":"120"}"#,
            r#"{"op":"configure_input","evil":true}"#,
            r#"{"op":"configure_input","layout":""}"#,
            r#"{"op":"configure_input","natural_scroll":"yes"}"#,
            r#"{"op":"configure_power","evil":true}"#,
            r#"{"op":"configure_power","lock_after_secs":-5}"#,
        ] {
            let reply = handle_display_request(disallowed, &compositor);
            assert_eq!(reply["reply"], "error", "expected refusal for {disallowed}");
        }

        peer.join().unwrap();
    }
}
