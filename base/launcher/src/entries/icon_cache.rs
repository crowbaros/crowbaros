use super::{Owner, Places};
use crowbar_actions::apps::{IconFolders, MAX_PNG_ICON_BYTES, MAX_SVG_ICON_BYTES};
use std::collections::HashMap;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long one reply waits for icons to be drawn, in all. An icon not drawn
/// by then is left out, and drawn for a later reply.
pub(super) const DRAW_BUDGET: Duration = Duration::from_millis(300);
/// How many icons may still be drawing after the replies that asked for them
/// stopped waiting. Past it, no more are started until one ends.
const MAX_LATE: usize = 4;
/// How many icon files, and how many names in no icon folder, are
/// remembered before the memory of them is cleared.
const MAX_REMEMBERED: usize = 1024;

/// Icons still drawing, on threads of their own, after the replies that
/// asked for them stopped waiting.
pub(super) static LATE: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
thread_local! {
    /// How many icon files this thread has tried to open.
    pub(super) static PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Icon files drawing, drawn, or found not to draw, by the file and its
/// version.
pub(super) static DRAWN: Mutex<Option<HashMap<PathBuf, (Stamp, Known)>>> = Mutex::new(None);
/// Icon names in none of the icon folders, with the folders' version then.
static MISSING: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// What identifies one version of a file, so an icon is drawn again only
/// when its file changes.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    length: u64,
}

impl Stamp {
    fn of(info: &std::fs::Metadata) -> Self {
        Self {
            device: info.dev(),
            inode: info.ino(),
            modified: (info.mtime(), info.mtime_nsec()),
            changed: (info.ctime(), info.ctime_nsec()),
            length: info.len(),
        }
    }
}

/// What is known of one version of an icon file.
#[derive(Clone)]
pub(super) enum Known {
    /// A drawing of it runs on a thread of its own, which records what it
    /// drew when it ends.
    Drawing,
    /// Its pixels, or nothing if it cannot be drawn, or took longer to draw
    /// than one reply waits in all.
    Drawn(Option<Vec<u8>>),
}

fn evict_if_full(memory: &mut HashMap<PathBuf, (Stamp, Known)>) {
    if memory.len() >= MAX_REMEMBERED {
        memory.retain(|_, (_, entry)| matches!(entry, Known::Drawing));
        if memory.len() >= MAX_REMEMBERED {
            memory.clear();
        }
    }
}

/// Records what is known of a version of an icon file, unless a newer
/// version of it is known already.
fn record(key: PathBuf, stamp: Stamp, known: Known) {
    if let Ok(mut memory) = DRAWN.lock() {
        let memory = memory.get_or_insert_default();
        if memory.get(&key).is_some_and(|(seen, _)| *seen != stamp) && matches!(known, Known::Drawn(_)) {
            return;
        }
        evict_if_full(memory);
        memory.insert(key, (stamp, known));
    }
}

fn remove_drawing(key: &Path, stamp: Stamp) {
    if let Ok(mut memory) = DRAWN.lock()
        && let Some(memory) = memory.as_mut()
        && matches!(memory.get(key), Some((seen, Known::Drawing)) if *seen == stamp)
    {
        memory.remove(key);
    }
}

struct LateSlot(&'static AtomicUsize);

impl LateSlot {
    fn try_acquire(late: &'static AtomicUsize) -> Option<Self> {
        let mut current = late.load(Ordering::Acquire);
        loop {
            if current >= MAX_LATE {
                return None;
            }
            match late.compare_exchange_weak(current, current + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Self(late)),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for LateSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct DrawJob {
    key: PathBuf,
    stamp: Stamp,
    file: File,
    owner: Owner,
    svg: bool,
    left: Duration,
    slot: LateSlot,
}

enum Claim {
    Hit(Option<Vec<u8>>),
    Deferred,
    Start { left: Duration, slot: LateSlot },
}

/// Remembers, keeping the memory bounded.
fn remember<K: Eq + Hash, V>(memory: &Mutex<Option<HashMap<K, V>>>, key: K, value: V) {
    if let Ok(mut memory) = memory.lock() {
        let memory = memory.get_or_insert_default();
        if memory.len() >= MAX_REMEMBERED {
            memory.clear();
        }
        memory.insert(key, value);
    }
}

/// A version of the icon folders as a whole: it changes whenever a file is
/// added to or removed from any folder an icon name is looked for in.
fn folders_version(places: &Places) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for folder in places.icons.searched() {
        folder.hash(&mut hasher);
        match std::fs::symlink_metadata(&folder) {
            Ok(info) => (
                info.ino(),
                info.mtime(),
                info.mtime_nsec(),
                info.ctime(),
                info.ctime_nsec(),
            )
                .hash(&mut hasher),
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// How a drawing went, as far as one reply waited for it.
enum Drawing {
    /// It finished: the pixels, or nothing if the file cannot be drawn.
    Done(Option<Vec<u8>>),
    /// It goes on past the reply's time for drawing, and records what it
    /// draws for a later reply.
    Late,
    /// It was not started: the reply's time is spent, or too many drawings
    /// that ran late have not yet ended.
    NotStarted,
}

/// One reply's icon lookups: how many it may make, and until when it waits
/// for drawings.
pub(super) struct Lookup<'a> {
    places: &'a Places,
    version: u64,
    deadline: Instant,
    lookups: usize,
    pub(super) deferred: usize,
}

impl<'a> Lookup<'a> {
    pub(super) fn new(places: &'a Places, max_lookups: usize) -> Self {
        Self {
            places,
            version: folders_version(places),
            deadline: Instant::now() + places.draw_budget,
            lookups: max_lookups,
            deferred: 0,
        }
    }

    /// The icon `Icon=` names, drawn into a square `ICON_EDGE` pixels on a
    /// side, as straight RGBA, from the first file that is there and can be
    /// drawn. In the system's folders, which only root may change, a link is
    /// followed to a file of root's. Elsewhere only a link to a file in the same
    /// folder is followed, and the file must be the system's or the person's alone.
    pub(super) fn icon(&mut self, value: &str) -> Option<Vec<u8>> {
        let named = !value.starts_with('/');
        if named && MISSING.lock().ok()?.get_or_insert_default().get(value) == Some(&self.version) {
            return None;
        }
        if self.lookups == 0 {
            return None;
        }
        self.lookups -= 1;
        let (found, pixels) = self.first_drawn(self.places.icons.candidates(value));
        if named && !found {
            remember(&MISSING, value.to_string(), self.version);
        }
        pixels
    }

    pub(super) fn file(&mut self, path: &Path) -> Option<Vec<u8>> {
        let (folder, name) = path.parent().zip(path.file_name())?;
        self.lookups = self.lookups.checked_sub(1)?;
        self.first_drawn(vec![(folder.to_path_buf(), name.into(), true)]).1
    }

    fn first_drawn(&mut self, candidates: Vec<(PathBuf, PathBuf, bool)>) -> (bool, Option<Vec<u8>>) {
        let mut found = false;
        for (folder, relative, system) in candidates {
            #[cfg(test)]
            PROBES.with(|probes| probes.set(probes.get() + 1));
            let Ok((file, info)) = IconFolders::open(&folder, &relative, system, None) else {
                continue;
            };
            found = true;
            let stamp = Stamp::of(&info);
            let key = folder.join(&relative);
            let Some(claim) = self.claim_draw(&key, stamp) else {
                return (true, None);
            };
            let (left, slot) = match claim {
                Claim::Hit(Some(pixels)) => return (true, Some(pixels)),
                Claim::Hit(None) => continue,
                Claim::Deferred => {
                    self.deferred += 1;
                    return (true, None);
                }
                Claim::Start { left, slot } => (left, slot),
            };
            let svg = relative.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
            let owner = if system { Owner::System } else { Owner::Either };
            let job = DrawJob {
                key,
                stamp,
                file,
                owner,
                svg,
                left,
                slot,
            };
            match self.draw(job) {
                Drawing::Done(Some(pixels)) => return (true, Some(pixels)),
                Drawing::Done(None) => {}
                Drawing::Late | Drawing::NotStarted => {
                    self.deferred += 1;
                    return (true, None);
                }
            }
        }
        (found, None)
    }

    fn claim_draw(&self, key: &Path, stamp: Stamp) -> Option<Claim> {
        let mut memory = DRAWN.lock().ok()?;
        let memory = memory.get_or_insert_default();
        match memory.get(key) {
            Some((seen, Known::Drawn(pixels))) if *seen == stamp => return Some(Claim::Hit(pixels.clone())),
            Some((seen, Known::Drawing)) if *seen == stamp => return Some(Claim::Deferred),
            _ => {}
        }
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Some(Claim::Deferred);
        }
        let Some(slot) = LateSlot::try_acquire(self.places.late) else {
            return Some(Claim::Deferred);
        };
        evict_if_full(memory);
        memory.insert(key.to_path_buf(), (stamp, Known::Drawing));
        Some(Claim::Start { left, slot })
    }

    /// Reads the file and draws it on a thread of its own, and waits for it
    /// only as long as the reply's time for drawing lasts, so a read that
    /// stalls costs that thread and not the launcher service. The thread
    /// records what it drew for this version of the file, however long it
    /// takes: pixels, or nothing if the file cannot be read or drawn, took
    /// longer than one reply waits in all, or the thread ended in a panic.
    fn draw(&mut self, job: DrawJob) -> Drawing {
        struct Ends {
            _slot: LateSlot,
            key: PathBuf,
            stamp: Stamp,
            started: bool,
            recorded: bool,
        }
        impl Drop for Ends {
            fn drop(&mut self) {
                if !self.recorded {
                    if self.started {
                        record(std::mem::take(&mut self.key), self.stamp, Known::Drawn(None));
                    } else {
                        remove_drawing(&self.key, self.stamp);
                    }
                }
            }
        }
        let DrawJob {
            key,
            stamp,
            file,
            owner,
            svg,
            left,
            slot,
        } = job;
        let mut ends = Ends {
            _slot: slot,
            key,
            stamp,
            started: false,
            recorded: false,
        };
        let (tx, rx) = mpsc::channel();
        let (read, draw, owners) = (self.places.read, self.places.draw, self.places.owners());
        let budget = self.places.draw_budget;
        let max = if svg { MAX_SVG_ICON_BYTES } else { MAX_PNG_ICON_BYTES };
        let started = std::thread::Builder::new().name("icon".into()).spawn(move || {
            ends.started = true;
            let began = Instant::now();
            let drawn = read(file, owners, owner, max)
                .ok()
                .and_then(|bytes| draw(&bytes, svg))
                .filter(|_| began.elapsed() <= budget);
            record(ends.key.clone(), stamp, Known::Drawn(drawn.clone()));
            ends.recorded = true;
            drop(ends);
            let _ = tx.send(drawn);
        });
        if started.is_err() {
            return Drawing::NotStarted;
        }
        match rx.recv_timeout(left) {
            Ok(drawn) => Drawing::Done(drawn),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.deadline = Instant::now();
                Drawing::Late
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Drawing::Done(None),
        }
    }
}
