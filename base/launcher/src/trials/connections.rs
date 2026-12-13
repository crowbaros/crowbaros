// SPDX-License-Identifier: MIT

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

impl Desktop {
    fn new() -> Self {
        let home = Home::new();
        let account = Account {
            name: "alex".into(),
            uid: crate::sys::uid(),
            gid: 0,
            dir: home.path().into(),
            shell: "/bin/sh".into(),
        };
        let writes = Arc::new(WriteLocks::default());
        let shell = Arc::new(ShellServer {
            person: account.clone(),
            shell_uid: account.uid,
            backlight_root: home.path().into(),
            picker_busy: AtomicBool::new(false),
            appearance_watch: InFlight::new(1),
            writes: Arc::clone(&writes),
            in_flight: InFlight::new(16),
        });
        let person = Arc::new(PersonServer {
            person: account,
            writes,
            in_flight: InFlight::new(16),
        });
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
        let (mut client, server) = pair();
        let shell = self.shell.clone();
        std::thread::spawn(move || shell.serve_shell_connection(server, Path::new("/no-picker"), &mut SystemRunner));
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
    assert_eq!(snapshot["active"]["background"], "west.png");
    assert_eq!(
        snapshot["wallpaper"]["revision"],
        snapshot["active"]["background_revision"]
    );
    assert!(!snapshot.to_string().contains(id));
    assert!(!snapshot.to_string().contains(d.home.path().to_str().unwrap()));
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let image = next(&mut d.shell(Request::WallpaperData {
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
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    assert_eq!(d.snapshot()["active"]["theme_id"], "harbor");
    let canceled = d.command(TrialCommand::Cancel {
        trial_id: id.to_owned(),
    });
    assert_eq!(canceled["revision"], saved.revision);
    assert!(next(&mut native)["active"].is_null());
    assert_eq!(next(&mut watch)["revision"], saved.revision);
    let after = d.snapshot();
    assert_eq!(after["active"]["theme_id"], saved.theme_id);
    assert_eq!(after["preferences"]["reduced_motion"], false);
    assert_eq!(next(&mut d.shell(Request::WallpaperData { revision }))["ok"], false);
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
fn applying_a_trial_publishes_the_transferred_pixels_once_and_rejects_replay() {
    let d = Desktop::new();
    let _watch = d.watch();
    let receipt = d.command(preview(false));
    let id = receipt["trial_id"].as_str().unwrap().to_owned();
    let snapshot = d.snapshot();
    let revision = snapshot["wallpaper"]["revision"].as_str().unwrap().to_owned();
    let before = next(&mut d.shell(Request::WallpaperData {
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
    assert_eq!(next(&mut d.shell(Request::WallpaperData { revision })), before);
    assert!(d.home.folder().join("ghostty.conf").is_file());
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
