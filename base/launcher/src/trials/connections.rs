// SPDX-License-Identifier: MIT

mod live;

use crate::{Account, InFlight, PersonServer, ShellServer, SystemRunner, WriteLocks, tests::Home};
use crowbar_actions::appearance::{self, AppearancePaths, AppearanceSetArgs};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{PersonRequest, Request, TrialCommand, TrialLock};
use serde_json::Value;
use std::{
    io::BufReader,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

struct Desktop {
    home: Home,
    person: Arc<PersonServer>,
    shell: Arc<ShellServer>,
}

type Stream = BufReader<UnixStream>;

fn next(stream: &mut Stream) -> Value {
    let line = crowbar_ipc::line::read_buffered_bounded_bytes(stream, 1024 * 1024, false).unwrap();
    serde_json::from_slice(&line).unwrap()
}

fn pair() -> (UnixStream, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    client.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    (client, server)
}

fn servers(home: &Path) -> (Arc<PersonServer>, Arc<ShellServer>) {
    let account = Account {
        name: "alex".into(),
        uid: crate::sys::uid(),
        gid: 0,
        dir: home.into(),
        shell: "/bin/sh".into(),
    };
    let writes = Arc::new(WriteLocks::default());
    let shell = Arc::new(ShellServer {
        person: account.clone(),
        shell_uid: account.uid,
        backlight_root: home.into(),
        picker_busy: AtomicBool::new(false),
        appearance_watch: InFlight::new(1),
        spelling_watch: InFlight::new(1),
        time_format_watch: InFlight::new(1),
        writes: Arc::clone(&writes),
        in_flight: InFlight::new(16),
    });
    let person = Arc::new(PersonServer {
        person: account,
        writes,
        in_flight: InFlight::new(16),
    });
    (person, shell)
}

#[test]
#[ignore = "peer for the saved appearance journey"]
fn appearance_journey_launcher() {
    use std::{io::Write, os::unix::net::UnixListener};
    let (home, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
    let (person, shell) = servers(&home);
    let clients = UnixListener::bind("person").unwrap();
    let desktop = UnixListener::bind("shell").unwrap();
    crate::person_state::recover_applications(&person.person);
    std::thread::spawn(move || {
        let slots = person.in_flight.clone();
        crate::serve_bounded(&clients, &slots, "test-person", move |connection| {
            person.serve_person_connection(connection, &mut crate::tests::FakeRunner::new());
        });
    });
    writeln!(driver, "ready").unwrap();
    let slots = shell.in_flight.clone();
    crate::serve_bounded(&desktop, &slots, "test-shell", move |connection| {
        shell.serve_shell_connection(
            connection,
            Path::new("/no-picker"),
            &mut crate::tests::FakeRunner::new(),
        );
    });
}

#[test]
#[ignore = "peer for the saved appearance journey"]
fn appearance_journey_editor() {
    use std::io::{Read, Write};
    let (_, mut driver) = crowbar_theme::saved_appearance_fixtures::journey_account().unwrap();
    let owner = appearance::connected_trial(
        &AppearancePaths::for_user().unwrap(),
        &appearance::ThemePreviewArgs {
            draft: None,
            id: "nullkeel-light".into(),
            background: None,
        },
    )
    .unwrap();
    writeln!(driver, "{}", serde_json::to_string(owner.info()).unwrap()).unwrap();
    driver.read_exact(&mut [0]).unwrap();
    drop(owner);
}

impl Desktop {
    fn new() -> Self {
        let home = Home::new();
        let (person, shell) = servers(home.path());
        let mut paths = Vec::new();
        for (name, red) in [("east.png", 35), ("west.png", 170)] {
            let path = home.path().join(name);
            image::RgbaImage::from_pixel(2, 1, image::Rgba([red, 30, 60, 255]))
                .save(&path)
                .unwrap();
            paths.push(path);
        }
        home.store()
            .save_custom_theme(
                "Harbor",
                crowbar_theme::builtin::nord().colors,
                crowbar_theme::Appearance::Dark,
                &paths,
            )
            .unwrap();
        Self { home, person, shell }
    }

    fn person(&self, request: PersonRequest) -> Stream {
        let (mut client, server) = pair();
        let person = self.person.clone();
        std::thread::spawn(move || person.serve_person_connection(server, &mut SystemRunner));
        write_json_line(&mut client, &request).unwrap();
        BufReader::new(client)
    }

    fn shell(&self, request: Request) -> Stream {
        self.shell_line(serde_json::to_value(request).unwrap())
    }

    fn shell_socket(&self) -> UnixStream {
        let (client, server) = pair();
        let shell = self.shell.clone();
        std::thread::spawn(move || shell.serve_shell_connection(server, Path::new("/no-picker"), &mut SystemRunner));
        client
    }

    fn shell_line(&self, request: Value) -> Stream {
        let mut client = self.shell_socket();
        write_json_line(&mut client, &request).unwrap();
        BufReader::new(client)
    }

    fn command(&self, command: TrialCommand) -> Value {
        next(&mut self.person(PersonRequest::ThemeTrial { command }))
    }

    fn watch(&self) -> Stream {
        let mut watch = self.shell(Request::WatchAppearance {});
        assert_eq!(next(&mut watch)["sequence"], 1);
        write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
        assert_eq!(next(&mut watch)["sequence"], 2);
        watch
    }

    fn browse(&self, file: &str) -> appearance::ConnectedTrial {
        let store = self.home.store();
        let design = store.get_theme("harbor").unwrap();
        let review = crowbar_protocol::launcher::TrialReview {
            base_revision: store.display_appearance().unwrap().revision(),
            design: appearance::catalog_fingerprint(&design).unwrap(),
            digest: Some(
                appearance::preview_background(&self.paths(), &design, file)
                    .unwrap()
                    .digest,
            ),
            wallpaper_only: false,
        };
        appearance::ConnectedTrial::browse_on(self.shell_socket(), &selection(Some(file)), review).unwrap()
    }

    fn snapshot(&self) -> Value {
        next(&mut self.shell(Request::Appearance {}))
    }

    fn paths(&self) -> AppearancePaths {
        AppearancePaths::from(&self.home.store())
    }
}

fn preview(connected: bool) -> TrialCommand {
    TrialCommand::Preview {
        id: "harbor".into(),
        background: Some("west.png".into()),
        connected,
    }
}

#[test]
fn shell_and_native_clients_follow_the_preview_and_cancel_reveals_the_latest_save() {
    let d = Desktop::new();
    assert_eq!(d.command(preview(false))["ok"], false);
    let mut watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let opened = d.command(preview(false));
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(opened["base_revision"], 0);
    let id = opened["trial_id"].as_str().unwrap();
    let changed = next(&mut watch);
    assert_eq!(changed["revision"], 0);
    assert_eq!(changed["sequence"], 3);
    let palette = next(&mut native);
    assert_eq!(palette["active"]["theme_id"], "harbor");
    let mut later = d.person(PersonRequest::WatchThemeTrial {});
    assert_eq!(next(&mut later), palette);
    let snapshot = d.snapshot();
    assert_eq!(snapshot["active"]["theme_id"], "harbor");
    assert_eq!(snapshot["trial_sequence"], opened["sequence"]);
    assert!(snapshot.get("requires_receipt").is_none());
    assert_eq!(snapshot["active"]["background"], "west.png");
    assert_eq!(
        snapshot["wallpaper"]["revision"],
        snapshot["active"]["background_revision"]
    );
    assert!(!snapshot.to_string().contains(id));
    assert!(!snapshot.to_string().contains(d.home.path().to_str().unwrap()));
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let image = next(&mut d.shell(Request::WallpaperPixels {
        revision: revision.clone(),
    }));
    assert_eq!(image["ok"], true);
    assert!(!d.home.store().appearance_directory().exists());
    assert!(!d.home.folder().join("ghostty.conf").exists());
    assert!(!d.home.folder().join("appearance.lock").exists());
    let saved = appearance::set(
        &d.paths(),
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            high_contrast: Some(true),
            cursor: crowbar_theme::cursor::CursorEdits {
                family: Some(crowbar_theme::cursor::Family::Solid),
                size: Some(crowbar_theme::cursor::Size::try_from(40).unwrap()),
                lock_size: Some(true),
                ..Default::default()
            },
            icons: crowbar_theme::icons::IconEdits {
                treatment: Some(crowbar_theme::icons::Treatment::Duotone),
                folder: Some(crowbar_theme::icons::FolderColor::Blue),
                lock: Some(true),
                ..Default::default()
            },
            typography: crowbar_theme::typography::FontEdits {
                pairing: Some(crowbar_theme::typography::Pairing::Modern),
                lock_monospace: Some(true),
                ..Default::default()
            },
            visuals: crowbar_theme::style::StyleEdits {
                style: Some(crowbar_theme::style::Style::Sharp),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    assert_eq!(d.snapshot()["active"]["theme_id"], "harbor");
    assert_eq!(d.snapshot()["active"]["visuals"]["style"], "sharp");
    assert_eq!(d.snapshot()["preferences"]["high_contrast"], true);
    assert_eq!(d.snapshot()["active"]["contrast"], "high");
    assert_ne!(d.snapshot()["active"]["colors"], palette["active"]["colors"]);
    assert_eq!(palette["active"]["contrast"], "standard");
    let typography = &d.snapshot()["active"]["typography"];
    assert_eq!(typography["locked"]["monospace"]["family"], "jetbrains-mono");
    assert!(typography["adjustment"]["interface"].is_null());
    let icons = &d.snapshot()["active"]["icons"];
    assert_eq!(icons["locked"]["treatment"], "duotone");
    assert_eq!(icons["locked"]["folder"], "blue");
    assert!(icons["adjustment"]["treatment"].is_null());
    let cursor = &d.snapshot()["active"]["cursor"];
    assert_eq!(cursor["locked"]["size"], 40);
    assert!(cursor["adjustment"]["family"].is_null());
    assert!(cursor["locked"]["family"].is_null());
    let canceled = d.command(TrialCommand::Cancel {
        trial_id: id.to_owned(),
    });
    assert_eq!(canceled["revision"], saved.revision);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    let after = d.snapshot();
    assert_eq!(after["active"]["theme_id"], saved.theme_id);
    assert_eq!(after["active"]["visuals"]["style"], "sharp");
    assert_eq!(
        after["active"]["typography"]["adjustment"]["interface"]["family"],
        "inter"
    );
    assert_eq!(after["preferences"]["reduced_motion"], false);
    assert_eq!(after["preferences"]["high_contrast"], true);
    assert_eq!(after["active"]["contrast"], "high");
    assert_eq!(after["active"]["colors"]["canvas"], "#000000");
    assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision }))["ok"], false);
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 1);
    assert_eq!(appearance::get(&d.paths()).unwrap(), saved);
}

#[test]
fn a_connected_owner_or_the_shell_disconnecting_and_locking_clear_every_trial() {
    let d = Desktop::new();
    let mut watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let mut holder = d.person(PersonRequest::ThemeTrial { command: preview(true) });
    assert_eq!(next(&mut holder)["ok"], true);
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    drop(holder);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], true);
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], false);
    write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
    for _ in 0..10 {
        if d.command(preview(false))["ok"] == true {
            break;
        }
        let _ = next(&mut watch);
    }
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    drop(watch);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(d.command(preview(false))["ok"], false);
    assert!(!d.home.store().appearance_directory().exists());
}

#[test]
fn binary_wallpaper_records_match_the_preview_and_save_and_refuse_stale_revisions() {
    use std::io::Read;
    let d = Desktop::new();
    let _watch = d.watch();
    let receipt = d.command(preview(false));
    let revision = d.snapshot()["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let read = || {
        let mut stream = d.shell(Request::WallpaperPixels {
            revision: revision.clone(),
        });
        let reply = next(&mut stream);
        assert_eq!(reply["ok"], true);
        assert!(reply.get("data").is_none());
        let mut record = Vec::new();
        stream.read_to_end(&mut record).unwrap();
        assert_eq!(reply["bytes"], record.len());
        assert_eq!(crowbar_theme::wallpaper::decode(&record).unwrap().0.revision, revision);
        record
    };
    let record = read();
    assert_eq!(
        d.command(TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(receipt["trial_id"].as_str().unwrap().to_owned()),
        })["ok"],
        true
    );
    assert_eq!(record, read());
    let mut stale = d.shell(Request::WallpaperPixels {
        revision: "not-current".into(),
    });
    assert_eq!(next(&mut stale)["ok"], false);
    assert_eq!(stale.read(&mut [0]).unwrap(), 0);
}

#[test]
fn applying_a_trial_publishes_the_transferred_pixels_once_and_rejects_replay() {
    let d = Desktop::new();
    let _watch = d.watch();
    let receipt = d.command(preview(false));
    let id = receipt["trial_id"].as_str().unwrap().to_owned();
    let snapshot = d.snapshot();
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let before = next(&mut d.shell(Request::WallpaperPixels {
        revision: revision.clone(),
    }));
    let apply = TrialCommand::Apply {
        id: "harbor".into(),
        background: None,
        trial_id: Some(id),
    };
    assert_eq!(
        next(&mut d.shell(Request::ThemeTrial { command: apply.clone() }))["ok"],
        false
    );
    let result = d.command(apply.clone());
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["appearance"]["revision"], 1);
    assert_eq!(result["applications"]["revision"], 1);
    assert_eq!(result["appearance"]["selected_background"], "west.png");
    assert!(d.snapshot()["trial_sequence"].is_null());
    assert_eq!(d.command(apply)["ok"], false);
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 1);
    assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision })), before);
    assert!(d.home.folder().join("ghostty.conf").is_file());
}

#[test]
fn the_switcher_gets_path_free_browsing_hints_and_only_the_reviewed_catalog_art() {
    use base64::Engine;
    use serde_json::json;

    let d = Desktop::new();
    let _watch = d.watch();
    let ask = |request| next(&mut d.shell_line(request));
    let browse = || ask(json!({"op":"browse_themes"}));
    let catalog = browse();
    assert_eq!(catalog["ok"], true, "{catalog}");
    assert_eq!(catalog["revision"], 0);
    assert!(!catalog.to_string().contains(d.home.path().to_str().unwrap()));
    let harbor = |catalog: &Value| {
        catalog["choices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "harbor")
            .unwrap()
            .clone()
    };
    let mark = harbor(&catalog);
    assert_eq!(mark["favorite"], false);
    assert_eq!(mark["personal_theme"], true);
    assert_eq!(mark["background"], "east.png");
    assert!(mark["recent_rank"].is_null());
    let design = &mark["design"];
    let favorite =
        |expected: &Value| ask(json!({"op":"favorite_theme","id":"harbor","design":expected,"favorite":true}));
    let tile = |expected: &Value, file: &str| {
        ask(json!({
            "op":"theme_thumbnail","id":"harbor","design":expected,"background":file
        }))
    };
    let wrong = json!([0u8; 32].to_vec());
    assert_eq!(favorite(&wrong)["ok"], false);
    assert_eq!(tile(&wrong, "west.png")["ok"], false);
    for name in ["../west.png", "not-listed.png", "/west.png"] {
        assert_eq!(tile(design, name)["ok"], false);
    }
    let picture = tile(design, "west.png");
    assert_eq!(picture["ok"], true, "{picture}");
    assert_eq!(
        (picture["width"].as_u64(), picture["height"].as_u64()),
        (Some(2), Some(1))
    );
    let rgba = base64::engine::general_purpose::STANDARD
        .decode(picture["rgba"].as_str().unwrap())
        .unwrap();
    assert_eq!(rgba, [170, 30, 60, 255, 170, 30, 60, 255]);
    assert_eq!(favorite(design)["ok"], true);
    assert_eq!(harbor(&browse())["favorite"], true);
    assert!(!d.home.store().appearance_directory().exists());
    let paths = d.paths();
    appearance::apply_theme_result(&paths, "harbor", Some("west.png")).unwrap();
    appearance::apply_theme_result(&paths, "nord", None).unwrap();
    let later = browse();
    assert_eq!(later["revision"], 2);
    assert_eq!(harbor(&later)["recent_rank"], 2);
    assert_eq!(harbor(&later)["background"], "west.png");
}

#[test]
fn a_live_tile_must_match_the_reviewed_design_picture_and_saved_revision() {
    use serde_json::json;

    let d = Desktop::new();
    let _watch = d.watch();
    let paths = d.paths();
    let harbor = d.home.store().get_theme("harbor").unwrap();
    let design = appearance::catalog_fingerprint(&harbor).unwrap();
    let digest = appearance::preview_background(&paths, &harbor, "west.png")
        .unwrap()
        .digest;
    let request = |revision, design: [u8; 32], digest: [u8; 32], only| {
        json!({"op":"theme_trial", "command":{"action":"browse","id":"harbor","background":"west.png",
            "review":{"base_revision":revision,"design":design,"digest":digest,"wallpaper_only":only}}})
    };
    let mut owner = d.shell_line(request(0, design, digest, false));
    let receipt = next(&mut owner);
    assert_eq!(receipt["ok"], true, "{receipt}");
    let shown = d.snapshot();
    assert_eq!(shown["trial_sequence"], receipt["sequence"]);
    assert_eq!(shown["requires_receipt"], true);
    assert_eq!(shown["active"]["theme_id"], "harbor");
    for invalid in [
        request(1, design, digest, false),
        request(0, [0; 32], digest, false),
        request(0, design, [0; 32], false),
        request(0, design, digest, true),
    ] {
        assert_eq!(next(&mut d.shell_line(invalid))["ok"], false);
        assert_eq!(d.snapshot(), shown);
    }
    assert!(!d.home.store().appearance_directory().exists());
    drop(owner);
    appearance::apply_theme_result(&paths, "harbor", Some("east.png")).unwrap();
    let mut change = d.shell_line(request(1, design, digest, true));
    let photo = next(&mut change);
    assert_eq!(photo["ok"], true, "{photo}");
    let applied = next(&mut d.shell(Request::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: Some("west.png".into()),
            trial_id: Some(photo["trial_id"].as_str().unwrap().into()),
        },
    }));
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(applied["appearance"]["revision"], 2);
    assert_eq!(applied["appearance"]["selected_background"], "west.png");
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 2);
}

#[test]
fn switcher_arrows_replace_a_connected_preview_and_only_enter_can_commit_it_once() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let east = d.browse("east.png");
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    let west = d.browse("west.png");
    assert_eq!(next(&mut native)["active"]["background"], "west.png");
    assert!(east.info().sequence < west.info().sequence);
    assert!(east.apply_on(d.shell_socket()).is_err());
    drop(east);
    let visible = d.snapshot();
    assert_eq!(visible["trial_sequence"], west.info().sequence);
    assert!(!d.home.store().appearance_directory().exists());
    let saved = west.apply_on(d.shell_socket()).unwrap();
    assert_eq!(saved.appearance.revision, 1);
    assert_eq!(saved.appearance.selected_background.as_deref(), Some("west.png"));
    assert!(next(&mut native)["active"].is_null());
    assert!(west.apply_on(d.shell_socket()).is_err());
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 1);
    let dismissed = d.browse("east.png");
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    let latest = appearance::set(
        &d.paths(),
        &AppearanceSetArgs {
            reduced_motion: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    drop(dismissed);
    assert!(next(&mut native)["active"].is_null());
    let restored = d.snapshot();
    assert_eq!(restored["revision"], latest.revision);
    assert_eq!(restored["active"]["background"], "west.png");
    assert_eq!(restored["preferences"]["reduced_motion"], false);
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 2);
}

#[test]
fn customize_hands_the_exact_picture_to_settings_without_publishing_or_flashing_the_saved_theme() {
    let d = Desktop::new();
    let _watch = d.watch();
    let original = d.browse("west.png");
    let shown = d.snapshot();
    let id = &original.info().trial_id;
    let launch = &d.shell.writes.trials;
    assert!(launch.customize(id, |_| Err("Cannot launch.".into())).is_err());
    assert_eq!(d.snapshot(), shown);
    let (paths, worker) = d.endpoint(3);
    let mut editor = None;
    launch
        .customize(id, |invitation| {
            let token = "0123abcd".to_owned().try_into().unwrap();
            let command = crate::app::customize_command(&d.shell.person, invitation, Some(&token));
            assert!(
                command
                    .get_envs()
                    .any(|(name, value)| name == "XDG_ACTIVATION_TOKEN" && value == Some("0123abcd".as_ref()))
            );
            assert_eq!(command.get_program(), "/usr/bin/gio");
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                ["launch", crowbar_protocol::launcher::STUDIO_SETTINGS_DESKTOP]
            );
            assert!(
                command
                    .get_envs()
                    .any(|(name, value)| name == crowbar_protocol::launcher::TRIAL_INVITATION_ENV
                        && value == Some(invitation.as_ref()))
            );
            assert!(appearance::accept_trial(&paths, invitation, 1).is_err());
            let accepted = appearance::accept_trial(&paths, invitation, 0).unwrap();
            assert!(appearance::accept_trial(&paths, invitation, 0).is_err());
            editor = Some(accepted);
            Ok(())
        })
        .unwrap();
    drop(original);
    let accepted = editor.unwrap();
    assert_eq!(accepted.design.id, "harbor");
    assert_eq!(accepted.owner.info().background.as_deref(), Some("west.png"));
    assert_eq!(
        accepted.digest,
        Some(
            appearance::preview_background(&paths, &accepted.design, "west.png")
                .unwrap()
                .digest
        )
    );
    let transferred = d.snapshot();
    assert_eq!(transferred["wallpaper"], shown["wallpaper"]);
    assert_eq!(transferred["active"], shown["active"]);
    assert_eq!(transferred["revision"], 0);
    assert_eq!(transferred["trial_sequence"], accepted.owner.info().sequence);
    assert!(transferred.get("requires_receipt").is_none());
    assert!(!d.home.store().appearance_directory().exists());
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert_eq!(next(&mut native)["active"]["background"], "west.png");
    drop(accepted);
    assert!(next(&mut native)["active"].is_null());
    assert!(!d.home.store().appearance_directory().exists());
    worker.join().unwrap();
}

#[test]
fn the_switcher_cannot_preview_a_replacement_for_a_pinned_picture() {
    let d = Desktop::new();
    let _watch = d.watch();
    let paths = d.paths();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[37; 4]).unwrap();
    let pinned = d.snapshot();
    let mut stale = d.shell(Request::ThemeTrial { command: preview(true) });
    assert_eq!(next(&mut stale)["ok"], false);
    assert_eq!(d.snapshot(), pinned);
    let mut owner = d.shell(Request::ThemeTrial {
        command: TrialCommand::Preview {
            id: "harbor".into(),
            background: None,
            connected: true,
        },
    });
    let shown = next(&mut owner);
    assert_eq!(shown["keeps_photo"], true);
    let visible = d.snapshot();
    assert_eq!(visible["trial_sequence"], shown["sequence"]);
    assert_eq!(visible["wallpaper"], pinned["wallpaper"]);
    assert_eq!(visible["revision"], pinned["revision"]);
}

#[test]
fn direct_switcher_writes_cannot_silently_save_under_another_persons_preview() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut owner = d.person(PersonRequest::ThemeTrial { command: preview(true) });
    let opened = next(&mut owner);
    assert_eq!(opened["ok"], true);
    for request in [
        Request::ApplyTheme {
            id: "harbor".into(),
            background: Some("east.png".into()),
        },
        Request::CycleBackground {},
    ] {
        assert_eq!(next(&mut d.shell(request))["ok"], false);
        assert_eq!(d.snapshot()["trial_sequence"], opened["sequence"]);
        assert!(!d.home.store().appearance_directory().exists());
    }
}

#[test]
fn a_lock_while_two_callers_wait_to_apply_the_same_ticket_prevents_publication() {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let d = Desktop::new();
    let mut watch = d.watch();
    let opened = d.command(preview(false));
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    let apply = PersonRequest::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(opened["trial_id"].as_str().unwrap().to_owned()),
        },
    };
    let guard = d.home.store().lock_appearance().unwrap();
    let mut requests = [d.person(apply.clone()), d.person(apply)];
    let mut fds = requests
        .each_ref()
        .map(|stream| PollFd::new(stream.get_ref(), PollFlags::IN));
    assert_eq!(
        poll(&mut fds, Some(&Timespec::try_from(Duration::from_secs(3)).unwrap())).unwrap(),
        1
    );
    let refused = usize::from(fds[0].revents().is_empty());
    assert_eq!(next(&mut requests[refused])["ok"], false);
    write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
    assert!(next(&mut native)["active"].is_null());
    drop(guard);
    assert_eq!(next(&mut requests[1 - refused])["ok"], false);
    assert!(!d.home.store().appearance_directory().exists());
    assert!(!d.home.folder().join("ghostty.conf").exists());
}

#[test]
fn competing_apply_requests_commit_a_single_history_record() {
    let d = Desktop::new();
    let _watch = d.watch();
    let opened = d.command(preview(false));
    let apply = PersonRequest::ThemeTrial {
        command: TrialCommand::Apply {
            id: "harbor".into(),
            background: None,
            trial_id: Some(opened["trial_id"].as_str().unwrap().to_owned()),
        },
    };
    let mut candidates = [d.person(apply.clone()), d.person(apply)];
    let results = candidates.each_mut().map(next);
    assert_eq!(results.iter().filter(|v| v["ok"] == true).count(), 1);
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 1);
    assert_eq!(d.snapshot()["revision"], 1);
}

impl Desktop {
    fn endpoint(&self, requests: usize) -> (AppearancePaths, std::thread::JoinHandle<()>) {
        let path = self.home.path().join("launcher");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let worker = crate::tests::accept_person_connections(self.person.clone(), listener, requests, || SystemRunner);
        (self.paths().with_launcher_socket(path), worker)
    }
}

fn selection(file: Option<&str>) -> appearance::ThemePreviewArgs {
    appearance::ThemePreviewArgs {
        draft: None,
        id: "harbor".into(),
        background: file.map(str::to_owned),
    }
}

fn keep(trial: &appearance::TrialInfo) -> appearance::ThemeApplyArgs {
    appearance::ThemeApplyArgs {
        draft: None,
        id: trial.theme_id.clone(),
        background: None,
        trial_id: Some(trial.trial_id.clone()),
    }
}

#[test]
fn actions_share_a_live_preview_and_only_the_newest_receipt_can_be_kept() {
    let d = Desktop::new();
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let (paths, worker) = d.endpoint(9);
    let held = appearance::connected_trial(&paths, &selection(Some("east.png"))).unwrap();
    assert_eq!(next(&mut native)["active"]["background"], "east.png");
    assert_eq!(
        appearance::current_trial(&paths).unwrap().unwrap().trial_id,
        held.info().trial_id
    );
    drop(held);
    assert!(next(&mut native)["active"].is_null());
    let first = appearance::preview_theme(&paths, &selection(Some("east.png"))).unwrap();
    let last = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    assert!(last.sequence > first.sequence);
    assert_ne!(first.trial_id, last.trial_id);
    assert!(appearance::apply_named_theme(&paths, &keep(&first)).is_err());
    assert!(
        appearance::cancel_trial(
            &paths,
            &appearance::ThemeCancelArgs {
                trial_id: first.trial_id
            }
        )
        .is_err()
    );
    let selected = d.snapshot();
    assert_eq!(selected["active"]["background"], "west.png");
    assert!(!d.home.store().appearance_directory().exists());
    let applied = appearance::apply_named_theme(&paths, &keep(&last)).unwrap();
    assert_eq!(applied.appearance.revision, 1);
    assert_eq!(applied.applications.revision, 1);
    assert_eq!(applied.appearance.selected_background.as_deref(), Some("west.png"));
    assert_eq!(
        applied.appearance.wallpaper_revision.as_deref(),
        selected["wallpaper"]["revision"].as_str()
    );
    assert!(appearance::current_trial(&paths).unwrap().is_none());
    assert!(appearance::apply_named_theme(&paths, &keep(&last)).is_err());
    worker.join().unwrap();
    assert_eq!(d.home.store().appearance_history().unwrap().len(), 1);
}

#[test]
fn a_personal_photo_survives_preview_apply_and_an_explicit_wallpaper_can_be_canceled() {
    let d = Desktop::new();
    let _watch = d.watch();
    let (paths, worker) = d.endpoint(4);
    let (start, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &start, 1, 1, &[77, 31, 8, 255]).unwrap();
    let photo = d.snapshot()["wallpaper"].clone();
    assert!(!photo.is_null());
    let trial = appearance::preview_theme(&paths, &selection(None)).unwrap();
    assert_eq!(trial.base_revision, 1);
    assert!(trial.keeps_photo);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    let applied = appearance::apply_named_theme(&paths, &keep(&trial)).unwrap();
    assert_eq!(applied.appearance.revision, 2);
    assert_eq!(applied.appearance.wallpaper_origin, appearance::WallpaperKind::Personal);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    let before = d.home.store().appearance_history().unwrap();
    let picture = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    assert!(!picture.keeps_photo);
    assert_ne!(d.snapshot()["wallpaper"], photo);
    let canceled = appearance::cancel_trial(
        &paths,
        &appearance::ThemeCancelArgs {
            trial_id: picture.trial_id,
        },
    )
    .unwrap();
    assert_eq!(canceled.revision, 2);
    worker.join().unwrap();
    assert_eq!(d.home.store().appearance_history().unwrap(), before);
    assert_eq!(d.snapshot()["wallpaper"], photo);
    assert_eq!(appearance::get(&paths).unwrap(), applied.appearance);
}

#[test]
fn implicit_apply_keeps_the_preview_and_a_different_choice_resolves_fresh() {
    let d = Desktop::new();
    let _watch = d.watch();
    let (paths, worker) = d.endpoint(4);
    let trial = appearance::preview_theme(&paths, &selection(Some("west.png"))).unwrap();
    let shown = d.snapshot()["wallpaper"].clone();
    let mut args = keep(&trial);
    args.trial_id = None;
    let applied = appearance::apply_named_theme(&paths, &args).unwrap();
    assert_eq!(applied.appearance.selected_background.as_deref(), Some("west.png"));
    assert_eq!(d.snapshot()["wallpaper"], shown);
    appearance::preview_theme(&paths, &selection(Some("east.png"))).unwrap();
    let other = d.snapshot()["wallpaper"].clone();
    args.background = Some("west.png".into());
    let replaced = appearance::apply_named_theme(&paths, &args).unwrap();
    worker.join().unwrap();
    assert_eq!(replaced.appearance.revision, 2);
    assert_eq!(replaced.appearance.selected_background.as_deref(), Some("west.png"));
    assert_ne!(d.snapshot()["wallpaper"], other);
    assert!(d.snapshot()["trial_sequence"].is_null());
}

#[test]
fn recovery_refusal_names_the_revision_visible_before_a_later_save() {
    let d = Desktop::new();
    let paths = d.paths();
    appearance::reset(&paths).unwrap();
    let store = d.home.store();
    let lock = store.lock_appearance().unwrap();
    let refusal = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(refusal["ok"], false);
    assert_eq!(refusal["error"]["revision"], 1);
    assert!(
        refusal["error"]["message"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert!(!refusal.to_string().contains(d.home.path().to_str().unwrap()));
    drop(lock);
    assert_eq!(appearance::reset(&paths).unwrap().appearance.revision, 2);
}

#[test]
fn recovery_refusal_omits_a_boundary_it_cannot_verify() {
    let d = Desktop::new();
    appearance::reset(&d.paths()).unwrap();
    let active = d.home.store().active_path();
    std::fs::write(&active, b"invalid").unwrap();
    let refusal = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(refusal["ok"], false);
    assert!(refusal["error"]["message"].is_string());
    assert!(refusal["error"]["revision"].is_null());
    assert_eq!(std::fs::read(active).unwrap(), b"invalid");
}

#[test]
fn recovery_refresh_reports_the_saved_revision_even_when_the_lock_state_is_unchanged() {
    let d = Desktop::new();
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    let mut watch = d.watch();
    write_json_line(watch.get_mut(), &TrialLock { locked: false }).unwrap();
    let update = next(&mut watch);
    assert_eq!(update["sequence"], 3);
    assert_eq!(update["revision"], 1);
}

#[test]
fn a_stale_follow_cannot_release_a_pin_on_a_personal_copy_of_the_same_design() {
    let d = Desktop::new();
    let paths = d.paths();
    let (base, _) = appearance::load_for_edit(&paths).unwrap();
    appearance::set_personal_wallpaper(&paths, &base, 1, 1, &[13, 45, 67, 255]).unwrap();
    let shown = d.snapshot();
    let theme = crowbar_theme::builtin::nullkeel_dark();
    let folder = d.home.store().user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(folder.join("backgrounds")).unwrap();
    std::fs::copy(
        d.home.path().join("east.png"),
        folder.join("backgrounds/signal-feather.png"),
    )
    .unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    let changed = appearance::apply_theme_result(&paths, &theme.id, None)
        .unwrap()
        .appearance;
    assert!(changed.personal_theme && changed.wallpaper_pinned);
    let fresh = d.snapshot();
    assert_ne!(shown["revision"], fresh["revision"]);
    assert_eq!(shown["active"]["theme_id"], fresh["active"]["theme_id"]);
    assert_eq!(shown["wallpaper"], fresh["wallpaper"]);
    let follow = |seen: &Value| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"follow_theme_wallpaper",
            "id":seen["active"]["theme_id"],
            "appearance_revision":seen["revision"],
            "wallpaper_revision":seen["wallpaper"]["revision"]
        })))
    };
    assert_eq!(follow(&shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), changed);
    assert_eq!(follow(&fresh)["revision"], changed.revision + 1);
    let saved = appearance::get(&paths).unwrap();
    assert!(saved.personal_theme && !saved.wallpaper_pinned);
}

#[test]
fn a_stale_switcher_cannot_replace_a_new_pin_or_release_another_picture() {
    let d = Desktop::new();
    let paths = d.paths();
    let choose = |name: &str| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"set_background","id":"harbor","background":name
        })))
    };
    let follow = |id: &str, appearance_revision: u64, revision: &str| {
        next(&mut d.shell_line(serde_json::json!({
            "op":"follow_theme_wallpaper","id":id,"appearance_revision":appearance_revision,"wallpaper_revision":revision
        })))
    };
    let pin = |red| {
        let (expected, _) = appearance::load_for_edit(&paths).unwrap();
        appearance::set_personal_wallpaper(&paths, &expected, 1, 1, &[red, 21, 73, 255]).unwrap();
        appearance::get(&paths).unwrap()
    };
    appearance::apply_theme_result(&paths, "harbor", Some("west.png")).unwrap();
    let first = pin(23);
    assert_eq!(choose("east.png")["ok"], false);
    assert_eq!(next(&mut d.shell(Request::CycleBackground {}))["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), first);
    let second = pin(28);
    assert_eq!(
        follow("harbor", second.revision, first.wallpaper_revision.as_deref().unwrap())["ok"],
        false
    );
    let shown = second.wallpaper_revision.as_deref().unwrap();
    assert_eq!(follow("nord", second.revision, shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), second);
    assert_eq!(
        follow("harbor", second.revision, shown)["revision"],
        second.revision + 1
    );
    let restored = appearance::get(&paths).unwrap();
    assert_eq!(restored.selected_background.as_deref(), Some("west.png"));
    assert!(!restored.wallpaper_pinned);
    assert_eq!(follow("harbor", second.revision, shown)["ok"], false);
    assert_eq!(appearance::get(&paths).unwrap(), restored);
    assert_eq!(choose("east.png")["revision"], restored.revision + 1);
}

#[test]
fn recovery_rechecks_the_design_before_a_named_shell_background_edit() {
    let d = Desktop::new();
    let store = d.home.store();
    let choose = || {
        next(&mut d.shell_line(serde_json::json!({
            "op":"set_background","id":"nullkeel-dark","background":"nightwatch.png"
        })))
    };
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    assert_eq!(choose()["revision"], 2);
    assert_eq!(d.snapshot()["active"]["background"], "nightwatch.png");
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 3);
    assert_eq!(d.snapshot()["active_in_catalog"], true);
    let theme = crowbar_theme::builtin::nullkeel_dark();
    let folder = store.user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert!(!store.get_theme(&theme.id).unwrap().builtin);
    assert_eq!(d.snapshot()["active_in_catalog"], false);
    assert_eq!(choose()["ok"], false);
    assert_eq!(d.snapshot()["revision"], 3);
    assert_eq!(d.snapshot()["active"]["background"], "signal-feather.png");
    assert!(!appearance::get(&d.paths()).unwrap().personal_theme);
    appearance::apply_theme_result(&d.paths(), "harbor", None).unwrap();
    let foreign = next(&mut d.shell_line(serde_json::json!({
        "op":"set_background","id":"nullkeel-dark","background":"west.png"
    })));
    assert_eq!(foreign["ok"], false);
    assert_eq!(d.snapshot()["revision"], 4);
}

#[test]
fn recovery_allows_a_new_wallpaper_from_the_shell() {
    let d = Desktop::new();
    assert_eq!(next(&mut d.shell(Request::ResetAppearance {}))["revision"], 1);
    let reply = next(&mut d.shell(Request::CycleBackground {}));
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["revision"], 2);
    let shown = d.snapshot();
    assert_eq!(shown["revision"], 2);
    assert_eq!(shown["active"]["background"], "nightwatch.png");
    assert!(shown["wallpaper"].is_object());
    assert!(appearance::get(&d.paths()).unwrap().automation_paused);
}

#[test]
fn recovery_marks_the_embedded_background_even_when_a_personal_theme_shadows_dark() {
    let d = Desktop::new();
    let store = d.home.store();
    let mut theme = crowbar_theme::builtin::nullkeel_dark();
    theme.name = "Midnight".into();
    let folder = store.user_themes_dir().join(&theme.id);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("theme.json"), serde_json::to_vec(&theme).unwrap()).unwrap();
    assert_eq!(store.get_theme(&theme.id).unwrap().name, "Midnight");
    let receipt = next(&mut d.shell(Request::ResetAppearance {}));
    assert_eq!(receipt["ok"], true);
    let saved = appearance::get(&d.paths()).unwrap();
    let snapshot = d.snapshot();
    assert_eq!(snapshot["active"]["theme_name"], "Nullkeel Dark");
    assert_eq!(snapshot["active_in_catalog"], false);
    assert_eq!(saved.selected_background.as_deref(), Some("signal-feather.png"));
    assert_eq!(
        snapshot["shipped_backgrounds"],
        serde_json::json!(["signal-feather.png"])
    );
}

#[test]
fn both_recovery_paths_discard_a_connected_preview_and_disable_its_receipt() {
    for from_shell in [false, true] {
        let d = Desktop::new();
        let mut watch = d.watch();
        let mut native = d.person(PersonRequest::WatchThemeTrial {});
        assert!(next(&mut native)["active"].is_null());
        let mut owner = d.person(PersonRequest::ThemeTrial { command: preview(true) });
        let opened = next(&mut owner);
        let id = opened["trial_id"].as_str().unwrap();
        assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
        assert_eq!(next(&mut watch)["revision"], 0);
        let revision = d.snapshot()["wallpaper"]["revision"].as_str().unwrap().to_owned();
        if from_shell {
            let request = Request::ResetAppearance {};
            let receipt = next(&mut d.shell(request));
            assert_eq!(receipt["ok"], true, "{receipt}");
            assert_eq!(receipt["revision"], 1);
            assert_eq!(receipt["theme_id"], "nullkeel-dark");
            assert!(!receipt.to_string().contains(d.home.path().to_str().unwrap()));
        } else {
            appearance::reset(&d.paths()).unwrap();
            appearance::set(
                &d.paths(),
                &AppearanceSetArgs {
                    reduced_motion: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        assert!(next(&mut native)["active"].is_null());
        let snapshot = d.snapshot();
        assert!(snapshot.get("trial_sequence").is_none());
        assert_eq!(snapshot["active"]["theme_id"], "nullkeel-dark");
        assert!(snapshot["wallpaper"].is_null());
        assert_eq!(next(&mut d.shell(Request::WallpaperPixels { revision }))["ok"], false);
        assert_eq!(
            d.command(TrialCommand::Apply {
                id: "harbor".into(),
                background: None,
                trial_id: Some(id.to_owned())
            })["ok"],
            false
        );
        let saved = appearance::get(&d.paths()).unwrap();
        assert!(saved.automation_paused);
        assert_eq!(saved.revision, if from_shell { 1 } else { 2 });
        let fresh = d.command(preview(false));
        assert_eq!(fresh["base_revision"], saved.revision);
        assert_eq!(next(&mut native)["active"]["theme_id"], "harbor");
    }
}

#[test]
fn a_locked_accent_reaches_the_switcher_trial_clients_and_saved_app_files() {
    use serde_json::json;
    let d = Desktop::new();
    let paths = d.paths();
    let saved = appearance::set(
        &paths,
        &AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#ff8c42".parse().unwrap())),
            lock_accent: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let guide = next(&mut d.shell(Request::BrowseThemes {}));
    assert_eq!(guide["revision"], saved.revision);
    let harbor = guide["choices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "harbor")
        .unwrap();
    assert_eq!(harbor["accent"], json!({"rgb":[255, 140, 66],"locked":true}));
    let before = d.home.store().get_theme("harbor").unwrap();
    assert_eq!(
        harbor["design"],
        json!(appearance::catalog_fingerprint(&before).unwrap())
    );
    let _watch = d.watch();
    let mut native = d.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let trial = d.command(preview(false));
    let shell = d.snapshot();
    let palette = next(&mut native);
    assert_eq!(shell["active"]["colors"]["accent"], "#ff9149");
    assert_eq!(shell["active"]["colors"], palette["active"]["colors"]);
    assert_eq!(appearance::get(&paths).unwrap(), saved);
    let applied = d.command(TrialCommand::Apply {
        id: "harbor".into(),
        background: None,
        trial_id: Some(trial["trial_id"].as_str().unwrap().into()),
    });
    assert_eq!(applied["ok"], true, "{applied}");
    assert_eq!(applied["appearance"]["accent"]["value"], "#ff9149");
    assert_eq!(applied["appearance"]["accent"]["choice"], "#ff8c42");
    assert_eq!(applied["appearance"]["accent"]["choice_source"], "locked");
    let store = d.home.store();
    assert_eq!(store.get_theme("harbor").unwrap(), before);
    assert_eq!(d.snapshot()["active"]["colors"], shell["active"]["colors"]);
    assert_eq!(store.appearance_history().unwrap().len(), 2);
    let ghostty = std::fs::read_to_string(d.home.folder().join("ghostty.conf")).unwrap();
    assert!(ghostty.contains("#ff9149"));
    for gtk in ["gtk-3.0", "gtk-4.0"] {
        let css = std::fs::read_to_string(store.xdg_config_dir().join(gtk).join("colors.css")).unwrap();
        assert!(css.contains("accent_bg_color #ff9149"));
    }
}

#[test]
fn a_private_trial_can_be_canceled_but_never_kept_as_a_same_named_theme() {
    use appearance::drafts::{Draft, PictureUse, save_as_theme, save_draft, summaries};

    let desktop = Desktop::new();
    let paths = desktop.paths();
    let mut draft = Draft::blank();
    draft.name = "Seabird".into();
    draft
        .picture(&desktop.home.path().join("west.png"), PictureUse::Add)
        .unwrap();
    let draft = save_draft(&paths, &draft).unwrap();
    save_as_theme(&paths, &draft, &draft.name).unwrap();
    let review = draft.saved().unwrap().review(crowbar_theme::Appearance::Light).unwrap();
    let command = TrialCommand::PreviewDraft {
        review: review.clone(),
        connected: false,
    };
    let before = appearance::apply_theme(&paths, "harbor", Some("east.png")).unwrap();
    let saved = appearance::get(&paths).unwrap();
    let history = desktop.home.store().appearance_history().unwrap();
    let drafts = summaries(&paths).unwrap();
    assert_eq!(desktop.command(command.clone())["ok"], false);
    let mut watch = desktop.watch();
    let mut native = desktop.person(PersonRequest::WatchThemeTrial {});
    assert!(next(&mut native)["active"].is_null());
    let opened = desktop.command(command);
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(opened["base_revision"], saved.revision);
    assert_eq!(opened["draft"], serde_json::to_value(&review.choice).unwrap());
    assert_eq!(opened["theme_id"], review.preview_id());
    let token = opened["trial_id"].as_str().unwrap();
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    let snapshot = desktop.snapshot();
    assert_eq!(snapshot["active"]["theme_id"], review.preview_id());
    assert_eq!(snapshot["active"]["appearance"], "light");
    assert_eq!(snapshot["active_in_catalog"], false);
    assert_eq!(next(&mut native)["active"]["appearance"], "light");
    assert!(!snapshot["active"].to_string().contains("west.png"));
    assert!(!snapshot["active"].to_string().contains("seabird"));
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        next(&mut desktop.shell(Request::WallpaperPixels {
            revision: revision.clone()
        }))["ok"],
        true
    );
    for id in [review.preview_id(), "seabird".into()] {
        for trial_id in [Some(token.to_owned()), None] {
            assert_eq!(
                desktop.command(TrialCommand::Apply {
                    id: id.clone(),
                    background: None,
                    trial_id
                })["ok"],
                false
            );
        }
    }
    let mut stale = review;
    stale.fingerprint[5] ^= 0x80;
    let refused = desktop.command(TrialCommand::PreviewDraft {
        review: stale,
        connected: false,
    });
    assert_eq!(refused["ok"], false);
    assert_eq!(desktop.command(TrialCommand::Current {})["trial"]["trial_id"], token);
    let canceled = desktop.command(TrialCommand::Cancel {
        trial_id: token.to_owned(),
    });
    assert_eq!(canceled["revision"], saved.revision);
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(desktop.snapshot()["active"]["theme_id"], before.theme_id);
    assert_eq!(
        next(&mut desktop.shell(Request::WallpaperPixels { revision }))["ok"],
        false
    );
    assert_eq!(appearance::get(&paths).unwrap(), saved);
    assert_eq!(desktop.home.store().appearance_history().unwrap(), history);
    assert_eq!(summaries(&paths).unwrap(), drafts);
}

#[test]
fn a_connected_simulator_follows_locks_and_releases_the_preview_on_drop_or_lock() {
    use appearance::drafts::{Draft, save_draft};
    use std::sync::mpsc;

    let d = Desktop::new();
    let mut watch = d.watch();
    let (paths, worker) = d.endpoint(2);
    let mut design = Draft::blank();
    design.name = "Beacon".into();
    let saved = save_draft(&paths, &design).unwrap();
    let row = saved.saved().unwrap();
    let before = appearance::set(
        &paths,
        &AppearanceSetArgs {
            accent: Some(appearance::AccentEdit::Set("#ff8c42".parse().unwrap())),
            lock_accent: Some(true),
            high_contrast: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let history = d.home.store().appearance_history().unwrap();
    for lock in [false, true] {
        let (tx, rx) = mpsc::channel();
        let connection = appearance::connect_draft_trial(&paths, row, crowbar_theme::Appearance::Light).unwrap();
        assert!(d.snapshot()["trial_sequence"].is_null());
        let owner = connection.watch(move |state| tx.send(state).unwrap()).unwrap();
        let info = rx.recv_timeout(Duration::from_secs(4)).unwrap().unwrap().unwrap();
        assert_eq!(info.draft.unwrap().id, "beacon");
        assert_eq!(info.base_revision, before.revision);
        let shown = d.snapshot();
        assert_eq!(shown["active"]["contrast"], "high");
        assert_eq!(shown["active"]["colors"]["canvas"], "#ffffff");
        assert_eq!(shown["trial_sequence"], info.sequence);
        if lock {
            write_json_line(watch.get_mut(), &TrialLock { locked: true }).unwrap();
            assert!(rx.recv_timeout(Duration::from_secs(4)).unwrap().unwrap().is_none());
            drop(owner);
        } else {
            drop(owner);
            assert!(rx.recv_timeout(Duration::from_secs(4)).unwrap().unwrap().is_none());
            while !d.snapshot()["trial_sequence"].is_null() {
                let _ = next(&mut watch);
            }
        }
        assert!(d.snapshot()["trial_sequence"].is_null());
        assert_eq!(d.home.store().appearance_history().unwrap(), history);
        assert_eq!(appearance::get(&paths).unwrap(), before);
    }
    worker.join().unwrap();
}
