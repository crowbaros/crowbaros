// SPDX-License-Identifier: MIT

use crate::{
    person_state::{read_appearance, theme_store},
    sys::Account,
    trials::{Trials, Wake},
};
use crowbar_actions::{apps::PERSONAL_ICONS, watch::DirFileWatcher};
use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, WatchHandle};
use crowbar_ipc::line::write_json_line;
use crowbar_protocol::launcher::{AppearanceChanged, Reply, TrialLock};
use crowbar_theme::{ThemeWatcher, fontconfig::FontFolders};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    os::unix::{
        fs::DirEntryExt,
        net::{UnixDatagram, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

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

const MOST_PACKS: usize = 1024;

struct PackWatch {
    files: DirFileWatcher,
    folder: PathBuf,
    version: Arc<AtomicU64>,
}

impl PackWatch {
    fn start(home: &Path, signal: Arc<UnixDatagram>) -> Numbered {
        let folder = home.join(PERSONAL_ICONS);
        let version = Arc::<AtomicU64>::default();
        let handle = DirFileWatcher::new(folder.clone(), Vec::new()).and_then(|files| {
            version.store(packs_version(&folder), Ordering::Release);
            let watch = Self {
                files,
                folder,
                version: version.clone(),
            };
            watch.watch_in_thread("icon-pack-changes", move |()| signals(&signal))
        });
        let handle = handle.inspect_err(|error| eprintln!("Cannot watch the icon packs: {error}"));
        (version, handle.ok())
    }
}

impl SnapshotWatcher for PackWatch {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.files
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        let version = packs_version(&self.folder);
        (self.version.swap(version, Ordering::AcqRel) != version).then_some(())
    }
}

fn packs_version(folder: &Path) -> u64 {
    let mut packs: Vec<_> = folder
        .read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .take(MOST_PACKS)
        .map(|entry| (entry.file_name(), entry.ino()))
        .filter(|(name, _)| !name.as_encoded_bytes().starts_with(b"."))
        .collect();
    if packs.is_empty() {
        return 0;
    }
    packs.sort_unstable();
    let mut hasher = DefaultHasher::new();
    packs.hash(&mut hasher);
    hasher.finish()
}

type Numbered = (Arc<AtomicU64>, Option<WatchHandle>);

fn follow_fonts(home: &Path, signal: Arc<UnixDatagram>) -> Numbered {
    let version = Arc::<AtomicU64>::default();
    let handle = FontFolders::for_person(home).and_then(|folders| {
        version.store(folders.version(), Ordering::Release);
        let latest = version.clone();
        folders.watch_in_thread("font-changes", move |version| {
            latest.store(version, Ordering::Release);
            signals(&signal)
        })
    });
    let handle = handle.inspect_err(|error| eprintln!("Cannot watch the fonts: {error}"));
    (version, handle.ok())
}

fn signals(signal: &UnixDatagram) -> bool {
    !matches!(signal.send(&[1]), Err(error) if error.kind() != std::io::ErrorKind::WouldBlock)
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
    let watch = ThemeWatcher::with_catalog(store.clone())
        .and_then(|source| AppearanceWatch(source).watch_in_thread("appearance-changes", move |()| signals(&signal)));
    let Ok(_watch) = watch else {
        let _ = write_json_line(
            &mut &stream,
            &Reply::<AppearanceChanged>::refused("Cannot watch the saved appearance."),
        );
        return;
    };
    let (icon_packs, _packs) = PackWatch::start(&person.dir, listener.signal.clone());
    let (fonts, _fonts) = follow_fonts(&person.dir, listener.signal.clone());
    let mut reader = std::io::BufReader::new(buffered.chain(&stream));
    let mut queued = !buffered.is_empty();
    for sequence in 1..=u64::MAX {
        let saved = read_appearance(&store, person.uid).ok();
        let revision = saved.as_ref().map(|saved| {
            trials.observe_saved(saved);
            saved.revision()
        });
        let changed = AppearanceChanged {
            sequence,
            revision,
            icon_packs: icon_packs.load(Ordering::Acquire),
            fonts: fonts.load(Ordering::Acquire),
        };
        if write_json_line(&mut &stream, &Reply::Accepted(changed)).is_err() {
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
