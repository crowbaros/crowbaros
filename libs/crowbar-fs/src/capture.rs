// SPDX-License-Identifier: MIT
//! Save captures of the screen in the person's folders: whole or not at all, and
//! never over a file that is already there.
use rustix::fs::{FlockOperation, OFlags, flock};
use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// The largest PNG [`save_screenshot`] accepts. It does not bound a [`Draft`].
pub const MAX_SCREENSHOT_BYTES: u64 = 512 << 20;

const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";
const NAMES_PER_STAMP: usize = 1000;
const COPY_MARK: &str = "-copy";

/// What was captured, which decides its folder and its file names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Screenshot,
    Recording,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Self::Screenshot => "screenshot",
            Self::Recording => "recording",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Screenshot => "png",
            Self::Recording => "mp4",
        }
    }

    /// The folder under the person's home directory that holds captures of this kind.
    pub fn dir(self, home: &Path) -> PathBuf {
        home.join(match self {
            Self::Screenshot => "Pictures/Screenshots",
            Self::Recording => "Videos/Recordings",
        })
    }

    fn filename(self, stamp: &str, n: usize) -> String {
        let (noun, extension) = (self.noun(), self.extension());
        if n == 0 {
            format!("{noun}-{stamp}.{extension}")
        } else {
            format!("{noun}-{stamp}-{n}.{extension}")
        }
    }

    /// Whether `name` has the form of a published capture of this kind:
    /// `<kind>-YYYYMMDD-HHMMSS.<extension>`, with an optional suffix of one to
    /// three digits after the time.
    pub fn valid_filename(self, name: &str) -> bool {
        let Some(stem) = name
            .strip_prefix(self.noun())
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.strip_suffix(self.extension()))
            .and_then(|rest| rest.strip_suffix('.'))
        else {
            return false;
        };
        if let Some((stamp, suffix)) = stem.rsplit_once('-')
            && valid_stamp(stamp)
        {
            return !suffix.is_empty() && suffix.len() <= 3 && suffix.bytes().all(|b| b.is_ascii_digit());
        }
        valid_stamp(stem)
    }

    /// Start a capture taken at `stamp` (`YYYYMMDD-HHMMSS`) in this kind's folder
    /// under `home`, making the folder if it is missing. A malformed stamp is
    /// refused before anything is created.
    pub fn draft(self, home: &Path, stamp: &str) -> io::Result<Draft> {
        if !valid_stamp(stamp) {
            return Err(io::Error::other(format!("Invalid {} timestamp", self.noun())));
        }
        let dir = self.dir(home);
        crate::ensure_dir(&dir, 0o700)?;
        Draft::create(self, dir, stamp, "")
    }

    /// The name a capture taken at `stamp` gets where nothing has it yet.
    pub fn name_at(self, stamp: &str) -> String {
        self.filename(stamp, 0)
    }

    /// Whether a draft in `dir` is to get this name, or one after it.
    pub fn has_draft_for(self, dir: &Path, name: &str) -> bool {
        let names = fs::read_dir(dir).into_iter().flatten().flatten();
        names
            .filter_map(|entry| entry.file_name().into_string().ok())
            .any(|draft| {
                self.draft_stamp(&draft)
                    .is_some_and(|(stamp, _)| self.name_at(stamp) == name)
            })
    }

    /// Start a capture in `dir`, which is there already, instead of this kind's
    /// own folder.
    pub fn draft_in(self, dir: &Path, stamp: &str) -> io::Result<Draft> {
        if !valid_stamp(stamp) {
            return Err(io::Error::other(format!("Invalid {} timestamp", self.noun())));
        }
        Draft::create(self, dir.to_owned(), stamp, "")
    }

    /// The drafts of this kind under `home` that no [`Draft`] removed, oldest
    /// first, as a program that was killed leaves them. A copy left by
    /// [`Draft::copy`] is removed instead, because the draft it was made from
    /// is there and whole. Call it before this process makes a draft.
    pub fn abandoned(self, home: &Path) -> io::Result<Vec<Abandoned>> {
        self.abandoned_in(&self.dir(home))
    }

    /// The same of the drafts in `dir`.
    pub fn abandoned_in(self, dir: &Path) -> io::Result<Vec<Abandoned>> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some((stamp, copy)) = name.to_str().and_then(|name| self.draft_stamp(name)) else {
                continue;
            };
            if !entry.file_type()?.is_file() {
                continue;
            }
            if copy {
                let _ = fs::remove_file(entry.path());
            } else {
                found.push(Abandoned {
                    kind: self,
                    dir: dir.to_owned(),
                    stamp: stamp.to_owned(),
                    temp: entry.path(),
                });
            }
        }
        found.sort_by(|a, b| (&a.stamp, &a.temp).cmp(&(&b.stamp, &b.temp)));
        Ok(found)
    }

    /// The stamp in a draft's own name, and whether it is a copy's.
    fn draft_stamp(self, name: &str) -> Option<(&str, bool)> {
        let (head, rest) = name
            .strip_prefix('.')?
            .strip_prefix(self.noun())?
            .strip_prefix('-')?
            .strip_suffix(".tmp")?
            .split_once('.')?;
        let numbers = rest
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        let (stamp, copy) = head
            .strip_suffix(COPY_MARK)
            .map_or((head, false), |stamp| (stamp, true));
        (numbers && valid_stamp(stamp)).then_some((stamp, copy))
    }
}

/// A draft whose program may be gone, found by [`Kind::abandoned`].
#[derive(Debug)]
pub struct Abandoned {
    kind: Kind,
    dir: PathBuf,
    stamp: String,
    temp: PathBuf,
}

/// What became of an [`Abandoned`] draft.
#[derive(Debug)]
pub enum Claim {
    /// It is the caller's to publish or drop. Writing adds to its end.
    Draft(Draft),
    /// A process still has it open to write.
    Busy,
    /// It is gone, or already has its name.
    Gone,
}

impl Abandoned {
    /// Take the draft over, unless a process still holds [`Draft::file`].
    pub fn claim(&self) -> io::Result<Claim> {
        let mut file = match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(&self.temp)
        {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Claim::Gone),
            Err(err) => return Err(err),
        };
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(rustix::io::Errno::WOULDBLOCK) => return Ok(Claim::Busy),
            Err(err) => return Err(err.into()),
        }
        let held = file.metadata()?;
        let named = match fs::symlink_metadata(&self.temp) {
            Ok(named) => named,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Claim::Gone),
            Err(err) => return Err(err),
        };
        if !held.is_file() || (held.dev(), held.ino()) != (named.dev(), named.ino()) {
            return Ok(Claim::Gone);
        }
        if held.nlink() > 1 {
            fs::remove_file(&self.temp)?;
            return Ok(Claim::Gone);
        }
        file.seek(SeekFrom::End(0))?;
        Ok(Claim::Draft(Draft {
            kind: self.kind,
            dir: self.dir.clone(),
            stamp: self.stamp.clone(),
            temp: self.temp.clone(),
            file,
            left: false,
        }))
    }
}

fn valid_stamp(stamp: &str) -> bool {
    stamp.len() == 15
        && stamp
            .bytes()
            .enumerate()
            .all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() })
}

/// A capture being written to a private temporary file in its kind's folder.
///
/// It appears under its own name only through [`Draft::publish`]. Dropping it,
/// published or not, removes the temporary file, and [`Draft::leave`] is what
/// keeps an unpublished one. A recording's is kept too when a panic drops it.
/// A capture that has its name is saved even when that removal fails.
///
/// The file stays locked while this or any descriptor made from
/// [`Draft::file`] is open, in this process or a child, so
/// [`Abandoned::claim`] never takes a draft that is still written.
#[derive(Debug)]
pub struct Draft {
    kind: Kind,
    dir: PathBuf,
    stamp: String,
    temp: PathBuf,
    file: File,
    left: bool,
}

/// A draft that could not be given its name, and why. Dropping it removes the
/// draft, as does turning it into the error alone.
#[derive(Debug)]
pub struct Unpublished {
    pub draft: Draft,
    pub error: io::Error,
}

impl fmt::Display for Unpublished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for Unpublished {}

impl From<Unpublished> for io::Error {
    fn from(unpublished: Unpublished) -> Self {
        unpublished.error
    }
}

impl Draft {
    fn create(kind: Kind, dir: PathBuf, stamp: &str, mark: &str) -> io::Result<Self> {
        let (temp, file) = crate::create_private_temp(&dir, &format!("{}-{stamp}{mark}", kind.noun()), 0o600)?;
        let draft = Self {
            kind,
            dir,
            stamp: stamp.to_owned(),
            temp,
            file,
            left: false,
        };
        flock(&draft.file, FlockOperation::NonBlockingLockExclusive)?;
        Ok(draft)
    }

    /// The open file, to hand a program that writes the capture itself.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The draft opened again, to read from its start.
    pub fn reader(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(OFlags::NOFOLLOW.bits() as i32)
            .open(&self.temp)
    }

    /// An empty draft of the same capture, to write in another form and publish
    /// in place of this one.
    pub fn copy(&self) -> io::Result<Self> {
        Self::create(self.kind, self.dir.clone(), &self.stamp, COPY_MARK)
    }

    /// The folder the capture is published in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Leave the temporary file for a later [`Kind::abandoned`] to find.
    pub fn leave(mut self) {
        self.left = true;
    }

    /// Sync what was written and give it the first free name for its time, which
    /// is returned. An entry that already has a name keeps it. On an error nothing
    /// is published, and the draft is given back.
    pub fn publish(self) -> Result<String, Unpublished> {
        self.link().map_err(|error| Unpublished { draft: self, error })
    }

    fn link(&self) -> io::Result<String> {
        self.file.sync_all()?;
        for n in 0..NAMES_PER_STAMP {
            let name = self.kind.filename(&self.stamp, n);
            let dest = self.dir.join(&name);
            match fs::hard_link(&self.temp, &dest) {
                Ok(()) => {
                    let _ = crate::sync_parent_dir(&dest);
                    return Ok(name);
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
            }
        }
        Err(io::Error::other(format!(
            "Too many {}s in one second",
            self.kind.noun()
        )))
    }
}

impl Write for Draft {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let lost_in_a_panic = self.kind == Kind::Recording && std::thread::panicking();
        if !self.left && !lost_in_a_panic {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Save the PNG of exactly `len` bytes that `input` starts with, and return its name.
///
/// The stamp, the length and the PNG signature are checked before the folder is
/// made. An `input` that ends early publishes nothing.
pub fn save_screenshot(home: &Path, stamp: &str, len: u64, input: &mut impl Read) -> io::Result<String> {
    let signature_len = PNG_SIGNATURE.len() as u64;
    if !valid_stamp(stamp) || !(signature_len..=MAX_SCREENSHOT_BYTES).contains(&len) {
        return Err(io::Error::other("Invalid screenshot timestamp or length"));
    }
    let mut signature = [0; PNG_SIGNATURE.len()];
    input.read_exact(&mut signature)?;
    if signature != PNG_SIGNATURE {
        return Err(io::Error::other("Expected PNG data"));
    }
    let mut draft = Kind::Screenshot.draft(home, stamp)?;
    draft.write_all(&signature)?;
    let rest = len - signature_len;
    if io::copy(&mut input.take(rest), &mut draft)? != rest {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Incomplete screenshot"));
    }
    Ok(draft.publish()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*, sample::Index};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::time::{Duration, Instant};

    const STAMP: &str = "20261204-203040";
    const KINDS: [Kind; 2] = [Kind::Screenshot, Kind::Recording];

    #[test]
    fn a_draft_is_known_by_the_name_it_is_to_get_until_it_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let (stamp, other) = ("20261222-120000", "20261222-120001");
        let name = Kind::Recording.name_at(stamp);
        let has = |name: &str| Kind::Recording.has_draft_for(dir.path(), name);
        assert!(!has(&name));
        let draft = Kind::Recording.draft_in(dir.path(), stamp).unwrap();
        assert!(has(&name) && !has(&Kind::Recording.name_at(other)));
        let copy = draft.copy().unwrap();
        drop(draft);
        assert!(has(&name), "a copy is a draft of it too");
        assert_eq!(copy.publish().unwrap(), name);
        assert!(!has(&name));
        assert!(!Kind::Recording.has_draft_for(&dir.path().join("gone"), &name));
    }

    #[derive(Clone, Debug)]
    enum Taken {
        File(Vec<u8>),
        Directory,
        Symlink,
        DanglingSymlink,
    }

    impl Taken {
        fn place(&self, path: &Path, home: &Path) {
            match self {
                Self::File(bytes) => fs::write(path, bytes).unwrap(),
                Self::Directory => {
                    fs::create_dir(path).unwrap();
                    fs::write(path.join("inside"), b"kept").unwrap();
                }
                Self::Symlink => symlink(home.join("target"), path).unwrap(),
                Self::DanglingSymlink => symlink(home.join("missing"), path).unwrap(),
            }
        }

        fn is_kept(&self, path: &Path, home: &Path) -> bool {
            match self {
                Self::File(bytes) => fs::symlink_metadata(path).unwrap().is_file() && fs::read(path).unwrap() == *bytes,
                Self::Directory => fs::read(path.join("inside")).unwrap() == b"kept",
                Self::Symlink => {
                    fs::read_link(path).unwrap() == home.join("target")
                        && fs::read(home.join("target")).unwrap() == b"target"
                }
                Self::DanglingSymlink => {
                    fs::read_link(path).unwrap() == home.join("missing") && !home.join("missing").exists()
                }
            }
        }
    }

    fn kinds() -> impl Strategy<Value = Kind> {
        prop_oneof![Just(Kind::Screenshot), Just(Kind::Recording)]
    }

    fn other(kind: Kind) -> Kind {
        match kind {
            Kind::Screenshot => Kind::Recording,
            Kind::Recording => Kind::Screenshot,
        }
    }

    fn stamps() -> impl Strategy<Value = String> {
        (0..100_000_000_u32, 0..1_000_000_u32).prop_map(|(date, time)| format!("{date:08}-{time:06}"))
    }

    fn chunks() -> impl Strategy<Value = Vec<Vec<u8>>> {
        vec(vec(any::<u8>(), 0..600), 0..6)
    }

    fn taken() -> impl Strategy<Value = Vec<Option<Taken>>> {
        let entry = prop_oneof![
            vec(any::<u8>(), 0..40).prop_map(Taken::File),
            Just(Taken::Directory),
            Just(Taken::Symlink),
            Just(Taken::DanglingSymlink),
        ];
        vec(prop::option::weighted(0.8, entry), 0..12)
    }

    /// Leaves a draft as a killed program does: on disk, and open nowhere.
    fn abandon(draft: Draft) -> PathBuf {
        let temp = draft.temp.clone();
        draft.leave();
        temp
    }

    /// Claims a draft no holder keeps. Another test's child shares every open
    /// file of this process until it runs its program, so a claim can find the
    /// draft busy for a moment.
    fn claimed(abandoned: &Abandoned) -> Draft {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match abandoned.claim().unwrap() {
                Claim::Draft(draft) => return draft,
                Claim::Busy if Instant::now() < until => std::thread::sleep(Duration::from_millis(1)),
                other => panic!("{abandoned:?} was not free: {other:?}"),
            }
        }
    }

    fn png(body: &[u8]) -> Vec<u8> {
        [&PNG_SIGNATURE, body].concat()
    }

    fn entries(dir: &Path) -> usize {
        fs::read_dir(dir).unwrap().count()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn a_dropped_draft_leaves_nothing(kind in kinds(), stamp in stamps(), chunks in chunks()) {
            let home = tempfile::tempdir().unwrap();
            let mut draft = kind.draft(home.path(), &stamp).unwrap();
            for chunk in &chunks {
                draft.write_all(chunk).unwrap();
            }
            let published = fs::read_dir(kind.dir(home.path()))
                .unwrap()
                .filter(|entry| kind.valid_filename(entry.as_ref().unwrap().file_name().to_str().unwrap()))
                .count();
            prop_assert_eq!(published, 0);
            drop(draft);
            prop_assert_eq!(entries(&kind.dir(home.path())), 0);
        }

        #[test]
        fn a_truncated_screenshot_leaves_nothing(
            stamp in stamps(), body in vec(any::<u8>(), 0..2000), cut in any::<Index>(),
        ) {
            let home = tempfile::tempdir().unwrap();
            let bytes = png(&body);
            let cut = cut.index(bytes.len());
            let error = save_screenshot(home.path(), &stamp, bytes.len() as u64, &mut &bytes[..cut]).unwrap_err();
            prop_assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
            let dir = Kind::Screenshot.dir(home.path());
            prop_assert_eq!(dir.exists(), cut >= PNG_SIGNATURE.len());
            prop_assert!(!dir.exists() || entries(&dir) == 0);
        }

        #[test]
        fn publishing_takes_the_first_free_name_and_keeps_every_earlier_entry(
            kind in kinds(), stamp in stamps(), taken in taken(), bytes in vec(any::<u8>(), 0..600),
        ) {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            fs::write(home.join("target"), b"target").unwrap();
            let dir = kind.dir(home);
            fs::create_dir_all(&dir).unwrap();
            let placed: Vec<_> = taken
                .iter()
                .enumerate()
                .filter_map(|(n, entry)| Some((dir.join(kind.filename(&stamp, n)), entry.as_ref()?)))
                .collect();
            for (path, entry) in &placed {
                entry.place(path, home);
            }
            let free = taken.iter().position(Option::is_none).unwrap_or(taken.len());

            let mut draft = kind.draft(home, &stamp).unwrap();
            draft.write_all(&bytes).unwrap();
            let name = draft.publish().unwrap();

            prop_assert_eq!(&name, &kind.filename(&stamp, free));
            prop_assert!(kind.valid_filename(&name));
            prop_assert_eq!(fs::read(dir.join(&name)).unwrap(), bytes);
            for (path, entry) in &placed {
                prop_assert!(entry.is_kept(path, home), "{} changed", path.display());
            }
            prop_assert_eq!(entries(&dir), placed.len() + 1);
        }

        #[test]
        fn a_published_capture_is_private_and_holds_what_was_written(
            kind in kinds(), stamp in stamps(), chunks in chunks(),
        ) {
            let home = tempfile::tempdir().unwrap();
            let mut draft = kind.draft(home.path(), &stamp).unwrap();
            for chunk in &chunks {
                draft.write_all(chunk).unwrap();
            }
            let name = draft.publish().unwrap();
            let dir = kind.dir(home.path());
            prop_assert!(kind.valid_filename(&name));
            prop_assert!(!other(kind).valid_filename(&name));
            prop_assert_eq!(fs::read(dir.join(&name)).unwrap(), chunks.concat());
            prop_assert_eq!(mode(&dir.join(&name)), 0o600);
            prop_assert_eq!(mode(&dir), 0o700);
            prop_assert_eq!(entries(&dir), 1);
        }

        #[test]
        fn every_abandoned_draft_is_found_and_publishes_what_it_held(
            kind in kinds(), drafts in vec((stamps(), vec(any::<u8>(), 0..300), any::<bool>()), 0..6),
        ) {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let dir = kind.dir(home);
            let mut expected = Vec::new();
            let mut kept = 0;
            for (stamp, bytes, copied) in &drafts {
                let mut draft = kind.draft(home, stamp).unwrap();
                draft.write_all(bytes).unwrap();
                if *copied {
                    abandon(draft.copy().unwrap());
                }
                abandon(draft);
                abandon(other(kind).draft(home, stamp).unwrap());
                expected.push((stamp.clone(), bytes.clone()));
            }
            for name in [".recording.1.2.3.tmp", ".screenshot-20261204-203040.tmp", "notes.txt"] {
                if !drafts.is_empty() {
                    fs::write(dir.join(name), b"kept").unwrap();
                    kept += 1;
                }
            }
            let mut found = Vec::new();
            for abandoned in kind.abandoned(home).unwrap() {
                let draft = claimed(&abandoned);
                let mut bytes = Vec::new();
                draft.reader().unwrap().read_to_end(&mut bytes).unwrap();
                let name = draft.publish().unwrap();
                prop_assert!(name.contains(&abandoned.stamp));
                prop_assert_eq!(&fs::read(dir.join(name)).unwrap(), &bytes);
                found.push((abandoned.stamp, bytes));
            }
            found.sort();
            expected.sort();
            prop_assert_eq!(found, expected);
            prop_assert!(kind.abandoned(home).unwrap().is_empty());
            if !drafts.is_empty() {
                prop_assert_eq!(entries(&dir), drafts.len() + kept);
            }
        }

        #[test]
        fn a_draft_is_busy_until_every_holder_of_its_file_is_gone(
            kind in kinds(), stamp in stamps(), holders in 1..4_usize, more in vec(any::<u8>(), 1..40),
        ) {
            let home = tempfile::tempdir().unwrap();
            let mut draft = kind.draft(home.path(), &stamp).unwrap();
            draft.write_all(b"first").unwrap();
            let mut files: Vec<_> = (0..holders).map(|_| draft.file().try_clone().unwrap()).collect();
            abandon(draft);
            let abandoned = kind.abandoned(home.path()).unwrap().remove(0);
            while let Some(file) = files.pop() {
                prop_assert!(matches!(abandoned.claim().unwrap(), Claim::Busy));
                drop(file);
            }
            let mut draft = claimed(&abandoned);
            draft.write_all(&more).unwrap();
            let name = draft.publish().unwrap();
            prop_assert_eq!(
                fs::read(kind.dir(home.path()).join(name)).unwrap(),
                [b"first", &more[..]].concat()
            );
            prop_assert!(matches!(abandoned.claim().unwrap(), Claim::Gone));
        }

        #[test]
        fn a_saved_screenshot_is_exactly_the_announced_bytes(
            stamp in stamps(), body in vec(any::<u8>(), 0..2000), after in vec(any::<u8>(), 0..40),
        ) {
            let home = tempfile::tempdir().unwrap();
            let bytes = png(&body);
            let sent = [&bytes[..], &after].concat();
            let mut input = &sent[..];
            let name = save_screenshot(home.path(), &stamp, bytes.len() as u64, &mut input).unwrap();
            prop_assert_eq!(fs::read(Kind::Screenshot.dir(home.path()).join(name)).unwrap(), bytes);
            prop_assert_eq!(input, &after[..]);
        }
    }

    #[test]
    fn each_kind_has_its_folder_and_names() {
        for (kind, folder, first, second) in [
            (
                Kind::Screenshot,
                "Pictures/Screenshots",
                "screenshot-20261204-203040.png",
                "screenshot-20261204-203040-1.png",
            ),
            (
                Kind::Recording,
                "Videos/Recordings",
                "recording-20261204-203040.mp4",
                "recording-20261204-203040-1.mp4",
            ),
        ] {
            let home = tempfile::tempdir().unwrap();
            for name in [first, second] {
                assert_eq!(kind.draft(home.path(), STAMP).unwrap().publish().unwrap(), name);
                assert!(home.path().join(folder).join(name).is_file());
            }
        }
    }

    #[test]
    fn a_draft_that_already_has_its_name_is_not_published_twice() {
        let home = tempfile::tempdir().unwrap();
        let mut draft = Kind::Recording.draft(home.path(), STAMP).unwrap();
        draft.write_all(b"whole").unwrap();
        let temp = draft.temp.clone();
        let name = draft.publish().unwrap();
        let dir = Kind::Recording.dir(home.path());
        fs::hard_link(dir.join(&name), &temp).unwrap();
        let abandoned = Kind::Recording.abandoned(home.path()).unwrap().remove(0);
        assert!(matches!(abandoned.claim().unwrap(), Claim::Gone));
        assert_eq!(fs::read(dir.join(name)).unwrap(), b"whole");
        assert_eq!(entries(&dir), 1);
    }

    #[test]
    fn a_link_with_a_drafts_name_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let temp = abandon(Kind::Recording.draft(home.path(), STAMP).unwrap());
        let abandoned = Kind::Recording.abandoned(home.path()).unwrap().remove(0);
        let target = home.path().join("target");
        fs::write(&target, b"target").unwrap();
        fs::remove_file(&temp).unwrap();
        symlink(&target, &temp).unwrap();
        assert!(abandoned.claim().is_err());
        assert!(Kind::Recording.abandoned(home.path()).unwrap().is_empty());
        assert_eq!(fs::read(target).unwrap(), b"target");
    }

    #[test]
    fn malformed_names_are_refused() {
        for kind in KINDS {
            let (noun, extension) = (kind.noun(), kind.extension());
            assert!(kind.valid_filename(&format!("{noun}-{STAMP}-999.{extension}")));
            for name in [
                String::new(),
                format!("../{noun}-{STAMP}.{extension}"),
                format!("{noun}-{STAMP}/../x.{extension}"),
                format!("{noun}-{STAMP}.gif"),
                format!("{noun}-{STAMP}{extension}"),
                format!("{noun}{STAMP}.{extension}"),
                format!("{noun}-{STAMP}-.{extension}"),
                format!("{noun}-{STAMP}-1000.{extension}"),
                format!("{noun}-{STAMP}-1-1.{extension}"),
                format!("{noun}-2026-1204203040.{extension}"),
            ] {
                assert!(!kind.valid_filename(&name), "{name}");
            }
        }
    }

    #[test]
    fn a_malformed_stamp_creates_nothing() {
        let home = tempfile::tempdir().unwrap();
        for stamp in ["", "20261204", "20261204_203040", "20261204-20304x", "../261204-203040"] {
            for kind in KINDS {
                let error = kind.draft(home.path(), stamp).unwrap_err();
                assert_eq!(error.to_string(), format!("Invalid {} timestamp", kind.noun()));
            }
            let error = save_screenshot(home.path(), stamp, 8, &mut &PNG_SIGNATURE[..]).unwrap_err();
            assert_eq!(error.to_string(), "Invalid screenshot timestamp or length");
        }
        assert_eq!(entries(home.path()), 0);
    }

    #[test]
    fn a_refused_screenshot_creates_nothing() {
        let home = tempfile::tempdir().unwrap();
        for len in [0, 7, MAX_SCREENSHOT_BYTES + 1] {
            let mut input = &PNG_SIGNATURE[..];
            let error = save_screenshot(home.path(), STAMP, len, &mut input).unwrap_err();
            assert_eq!(error.to_string(), "Invalid screenshot timestamp or length");
            assert_eq!(input, PNG_SIGNATURE);
        }
        let error = save_screenshot(home.path(), STAMP, 12, &mut &b"not a PNG..."[..]).unwrap_err();
        assert_eq!(error.to_string(), "Expected PNG data");
        assert_eq!(entries(home.path()), 0);
    }

    #[test]
    fn a_second_with_no_free_name_publishes_nothing() {
        for (kind, message) in [
            (Kind::Screenshot, "Too many screenshots in one second"),
            (Kind::Recording, "Too many recordings in one second"),
        ] {
            let home = tempfile::tempdir().unwrap();
            let dir = kind.dir(home.path());
            fs::create_dir_all(&dir).unwrap();
            for n in 0..NAMES_PER_STAMP {
                fs::write(dir.join(kind.filename(STAMP, n)), b"").unwrap();
            }
            let mut draft = kind.draft(home.path(), STAMP).unwrap();
            draft.write_all(b"whole").unwrap();
            let unpublished = draft.publish().unwrap_err();
            assert_eq!(unpublished.to_string(), message);
            assert_eq!(entries(&dir), NAMES_PER_STAMP + 1);
            unpublished.draft.leave();
            let free = dir.join(kind.filename(STAMP, 7));
            fs::remove_file(&free).unwrap();
            let name = claimed(&kind.abandoned(home.path()).unwrap()[0]).publish().unwrap();
            assert_eq!(dir.join(name), free);
            assert_eq!(fs::read(free).unwrap(), b"whole");
            assert_eq!(entries(&dir), NAMES_PER_STAMP);
        }
    }

    #[test]
    fn a_panic_leaves_a_recording_to_be_found_and_no_screenshot() {
        for (kind, found) in [(Kind::Recording, 1), (Kind::Screenshot, 0)] {
            let home = tempfile::tempdir().unwrap();
            let mut draft = kind.draft(home.path(), STAMP).unwrap();
            draft.write_all(b"footage").unwrap();
            std::thread::spawn(move || {
                let _draft = draft;
                panic!("the recording thread fails");
            })
            .join()
            .unwrap_err();
            assert_eq!(kind.abandoned(home.path()).unwrap().len(), found, "{kind:?}");
            assert_eq!(fs::read_dir(kind.dir(home.path())).unwrap().count(), found, "{kind:?}");
        }
    }
}
