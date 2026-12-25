// SPDX-License-Identifier: MIT
//! What the shell asks of a saved recording, which only the person's account
//! can read. The shell names a file of the person's recordings folder and
//! never a path.

use crate::app;
use crate::sys::Account;
use crowbar_fs::{FileTarget, capture::Kind, trash};
use crowbar_protocol::launcher::{RecordingFound, RecordingRead};
use crowbar_protocol::viewer::{Stills, StillsArgs, VIEWER_PROGRAM};
use std::io;
use std::path::{Path, PathBuf};

fn path(person: &Account, name: &str) -> Result<PathBuf, String> {
    if !Kind::Recording.valid_filename(name) {
        return Err("Invalid recording name".into());
    }
    Ok(Kind::Recording.dir(&person.dir).join(name))
}

/// The recording, or `None` when it is no longer in its folder.
fn recording(person: &Account, name: &str) -> Result<Option<FileTarget>, String> {
    let path = path(person, name)?;
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        _ => {}
    }
    let recording = FileTarget::inspect(&path).map_err(|error| error.to_string())?;
    Ok(Some(recording).filter(FileTarget::exists))
}

pub(super) fn find(person: &Account, name: &str) -> Result<RecordingFound, String> {
    let missing = recording(person, name)?.is_none();
    Ok(RecordingFound { missing })
}

/// Has Viewer read the recording, which runs `ffmpeg` under its limits. A file
/// that is there and cannot be read has no stills.
pub(super) fn stills(person: &Account, name: &str, count: u8, edge: u32) -> Result<RecordingRead, String> {
    let Some(recording) = recording(person, name)? else {
        return Ok(RecordingRead {
            missing: true,
            stills: Stills::default(),
        });
    };
    let path = recording.path().to_str().ok_or("Invalid recording name")?.to_owned();
    let viewer = app::app_command(VIEWER_PROGRAM, person, &app::system_locale(Path::new(app::LOCALE)));
    crowbar_actions::viewer::stills(viewer, StillsArgs { path, count, edge })
        .map(|stills| RecordingRead { missing: false, stills })
        .or_else(|error| {
            eprintln!("crowbar-launcher: a recording without stills: {}", error.message);
            Ok(RecordingRead {
                missing: find(person, name)?.missing,
                stills: Stills::default(),
            })
        })
}

/// Opens the recording in Viewer with Trim on, and does not wait for the window to close.
pub(super) fn trim(person: &Account, name: &str) -> Result<(), String> {
    let recording = recording(person, name)?.ok_or("The recording is no longer there")?;
    let viewer = app::app_command(VIEWER_PROGRAM, person, &app::system_locale(Path::new(app::LOCALE)));
    crowbar_actions::viewer::trim(viewer, recording.path()).map_err(|error| error.message)
}

pub(super) fn move_to_trash(person: &Account, name: &str) -> Result<(), String> {
    let recording = recording(person, name)?.ok_or("The recording is no longer there")?;
    trash::move_file_to_trash_in(&recording, &trash::home_trash(&person.dir)).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::viewer::Still;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use tempfile::TempDir;

    const NAME: &str = "recording-20261221-120000.mp4";

    fn person() -> (TempDir, Account) {
        let home = tempfile::tempdir().unwrap();
        let person = Account {
            name: "alex".into(),
            uid: crate::sys::uid(),
            gid: 0,
            dir: home.path().into(),
            shell: "/bin/sh".into(),
        };
        (home, person)
    }

    fn footage(person: &Account) -> PathBuf {
        let path = path(person, NAME).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"footage").unwrap();
        path
    }

    /// Puts a program in Viewer's place that keeps what it was asked and prints `reply`.
    fn viewer(person: &Account, reply: &str) {
        let programs = person.dir.join(".local/bin");
        fs::create_dir_all(&programs).unwrap();
        let program = programs.join(VIEWER_PROGRAM);
        let script = format!(
            "#!/bin/sh\necho \"$@\" > \"$HOME/arguments\"\ncat > \"$HOME/asked\"\ncat <<'REPLY'\n{reply}\nREPLY\n"
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn viewer_reads_the_named_recording_as_the_person_and_its_answer_is_passed_on() {
        let (_home, person) = person();
        let path = footage(&person);
        viewer(
            &person,
            r#"{"Ok":{"kind":"stills","duration_ms":4200,"stills":[{"at_ms":0,"png_base64":"AAAA"}]}}"#,
        );
        let RecordingRead { missing, stills: found } = stills(&person, NAME, 4, 1920).unwrap();
        assert!(!missing);
        assert_eq!(found.duration_ms, Some(4200));
        assert_eq!(
            found.stills,
            [Still {
                at_ms: 0,
                png_base64: "AAAA".into()
            }]
        );
        let asked: serde_json::Value = serde_json::from_slice(&fs::read(person.dir.join("asked")).unwrap()).unwrap();
        assert_eq!(
            asked,
            serde_json::json!({"stills": {"path": path, "count": 4, "edge": 1920}})
        );
        assert_eq!(
            fs::read_to_string(person.dir.join("arguments")).unwrap(),
            "--headless\n"
        );
    }

    #[test]
    fn a_recording_viewer_cannot_read_has_no_stills_and_one_that_is_gone_is_said_to_be_missing() {
        let (_home, person) = person();
        let path = footage(&person);
        let read = |missing| RecordingRead {
            missing,
            stills: Stills::default(),
        };
        for reply in [
            r#"{"Ok":{"kind":"search","matches":[]}}"#,
            r#"{"Err":{"kind":"invalid-input","message":"No playable audio or video."}}"#,
            "nonsense",
        ] {
            viewer(&person, reply);
            assert_eq!(stills(&person, NAME, 1, 240), Ok(read(false)), "{reply}");
        }
        assert_eq!(find(&person, NAME), Ok(RecordingFound { missing: false }));
        fs::remove_file(person.dir.join("asked")).unwrap();
        fs::remove_file(&path).unwrap();
        for folder_goes_too in [false, true] {
            if folder_goes_too {
                fs::remove_dir(path.parent().unwrap()).unwrap();
            }
            assert_eq!(find(&person, NAME), Ok(RecordingFound { missing: true }));
            assert_eq!(stills(&person, NAME, 1, 240), Ok(read(true)));
        }
        assert!(
            !person.dir.join("asked").exists(),
            "Viewer is not started for a file that is gone"
        );
    }

    #[test]
    fn a_recording_that_goes_before_viewer_opens_it_is_missing() {
        let (_home, person) = person();
        let path = footage(&person);
        viewer(&person, "nonsense");
        let program = person.dir.join(".local/bin").join(VIEWER_PROGRAM);
        let script = fs::read_to_string(&program).unwrap();
        fs::write(&program, format!("{script}rm '{}'\n", path.display())).unwrap();
        assert!(stills(&person, NAME, 1, 240).unwrap().missing);
        assert!(!path.exists());
    }

    #[test]
    fn viewer_opens_the_recording_to_trim_and_stays_open_after_the_answer() {
        use std::time::{Duration, Instant};
        let (_home, person) = person();
        let path = footage(&person);
        viewer(&person, "");
        let program = person.dir.join(".local/bin").join(VIEWER_PROGRAM);
        let noted = person.dir.join("noted");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" $$ > '{0}.new'; mv '{0}.new' '{0}'; exec sleep 30\n",
            noted.display()
        );
        fs::write(&program, script).unwrap();
        let began = Instant::now();
        trim(&person, NAME).unwrap();
        assert!(
            began.elapsed() < Duration::from_secs(20),
            "it does not wait for the window"
        );
        let until = Instant::now() + Duration::from_secs(20);
        while !noted.exists() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        let noted = fs::read_to_string(noted).unwrap();
        let [option, file, pid] = noted.lines().collect::<Vec<_>>()[..] else {
            panic!("{noted}")
        };
        assert_eq!(
            (option, Path::new(file)),
            ("--trim", path.canonicalize().unwrap().as_path())
        );
        assert!(Path::new("/proc").join(pid).exists(), "Viewer runs on");
        std::process::Command::new("kill").arg(pid).status().unwrap();

        fs::write(person.dir.join("notes.mp4"), b"notes").unwrap();
        for name in ["../../notes.mp4", "notes.mp4", "", "screenshot-20261221-120000.png"] {
            assert!(trim(&person, name).is_err(), "{name}");
        }
        fs::remove_file(&path).unwrap();
        assert!(trim(&person, NAME).is_err());
        symlink(person.dir.join("notes.mp4"), &path).unwrap();
        assert!(trim(&person, NAME).is_err());
    }

    #[test]
    fn a_recording_goes_to_the_persons_trash_and_can_come_back() {
        let (_home, person) = person();
        let path = footage(&person);
        move_to_trash(&person, NAME).unwrap();
        assert!(!path.exists());
        let trashed = person.dir.join(".local/share/Trash/files").join(NAME);
        assert_eq!(fs::read(&trashed).unwrap(), b"footage");
        assert!(move_to_trash(&person, NAME).is_err());
        trash::restore_from_trash_in(&trashed, &trash::home_trash(&person.dir)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"footage");
    }

    #[test]
    fn only_a_recording_in_its_folder_is_read_or_removed() {
        let (_home, person) = person();
        let path = footage(&person);
        viewer(&person, r#"{"Ok":{"kind":"stills","stills":[]}}"#);
        let notes = person.dir.join("notes.mp4");
        fs::write(&notes, b"notes").unwrap();
        for name in ["../../notes.mp4", "notes.mp4", "", "screenshot-20261221-120000.png"] {
            assert!(stills(&person, name, 1, 240).is_err(), "{name}");
            assert!(find(&person, name).is_err(), "{name}");
            assert!(move_to_trash(&person, name).is_err(), "{name}");
        }
        assert!(!person.dir.join("asked").exists());
        fs::remove_file(&path).unwrap();
        symlink(&notes, &path).unwrap();
        assert!(move_to_trash(&person, NAME).is_err());
        assert!(notes.exists());
    }
}
