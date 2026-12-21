// SPDX-License-Identifier: MIT

use crate::{
    person_state::{read_appearance, theme_store},
    sys::Account,
    trials::{Trials, Wake},
};
use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{AppearanceChanged, Reply, TrialLock};
use crowbar_theme::ThemeWatcher;
use std::{io::Read, os::unix::net::UnixStream};

struct AppearanceWatch(ThemeWatcher);

impl SnapshotWatcher for AppearanceWatch {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.0
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        Some(())
    }
}

pub(super) fn serve(
    person: &Account,
    stream: UnixStream,
    trials: &Trials,
    buffered: &[u8],
    follow: &dyn Fn(&crowbar_theme::store::SavedAppearance),
) {
    let store = theme_store(&person.dir);
    let Ok(listener) = trials.listen() else { return };
    let signal = listener.signal.clone();
    let watch = ThemeWatcher::with_catalog(store.clone()).and_then(|source| {
        AppearanceWatch(source).watch_in_thread(
            "appearance-changes",
            move |()| !matches!(signal.send(&[1]), Err(error) if error.kind() != std::io::ErrorKind::WouldBlock),
        )
    });
    let Ok(_watch) = watch else {
        let _ = write_json_line(
            &mut &stream,
            &Reply::<AppearanceChanged>::refused("Cannot watch the saved appearance."),
        );
        return;
    };
    let mut reader = std::io::BufReader::new(buffered.chain(&stream));
    let mut queued = !buffered.is_empty();
    for sequence in 1..=u64::MAX {
        let saved = read_appearance(&store, person.uid).ok();
        let revision = saved.as_ref().map(|saved| {
            trials.observe_saved(saved);
            saved.revision()
        });
        if write_json_line(&mut &stream, &Reply::Accepted(AppearanceChanged { sequence, revision })).is_err() {
            return;
        }
        if let Some(saved) = &saved {
            follow(saved);
        }
        if !queued && reader.buffer().is_empty() {
            match listener.wait(&stream, trials.deadline()) {
                Ok(Wake::Change) => continue,
                Ok(Wake::Peer) => {}
                Err(_) => return,
            }
        }
        queued = false;
        let Ok(line) = crowbar_ipc::line::read_buffered_request_line(&mut reader, 128) else {
            return;
        };
        let Ok(lock) = serde_json::from_slice::<TrialLock>(&line) else {
            return;
        };
        trials.set_locked(lock.locked);
    }
}
