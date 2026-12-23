//! The pictures the Agent looked at, from the harness's report to the PNGs
//! Lever keeps. Files are read and pictures decoded on one thread, which the
//! event loop never waits on.

use crate::attachments::{PictureFile, ViewedPicture, sanitize_label, viewed_pngs};
use crate::fulcrum::{decode_base64, is_input_tool_title, share_tool_kind};
use crate::harness::{MAX_IMAGES_IN_ACT, ViewedImage};
use crate::image_gen::validate::{decode_picture, sniff_image_format};
use crate::mcp::{image_tool_act, private_tool_detail};
use crate::store::ActPlace;
use crowbar_fs::open_regular_nonblock;
use crowbar_protocol::lever::MAX_OUTPUT_IMAGE_BYTES;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, VecDeque};
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

const MAX_WAITING_PICTURES: usize = 256;
const MAX_WAITING_BYTES: usize = 64 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = MAX_OUTPUT_IMAGE_BYTES as u64;
/// The longest path a program can open.
const MAX_PATH_BYTES: usize = 4096;
const MAX_BASE64_BYTES: usize = MAX_OUTPUT_IMAGE_BYTES.div_ceil(3) * 4;

/// A harness's call, by the harness's own IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::service) struct ViewedCall {
    pub(in crate::service) thread: String,
    pub(in crate::service) subagent: Option<String>,
    pub(in crate::service) call: String,
}

/// What Lever may look at for an act.
#[derive(Clone, Debug, Default)]
pub(in crate::service) struct Sight {
    /// The folders no picture is taken from, by any path to a file in them.
    pub(in crate::service) refused: Vec<PathBuf>,
    /// The thread's folder, where a path that names no other starts.
    pub(in crate::service) folder: Option<PathBuf>,
    /// The only folder whose files are the ones the harness sees, when it
    /// runs where the rest of the person's files are hidden.
    pub(in crate::service) only_beneath: Option<PathBuf>,
    /// The turn was shown a shared picture, so bytes said to come from a file
    /// count only when that file can be checked.
    pub(in crate::service) shown_a_share: bool,
}

pub(in crate::service) struct ViewedJob {
    pub(in crate::service) call: ViewedCall,
    pub(in crate::service) act: ActPlace,
    pub(in crate::service) images: Vec<ViewedImage>,
    pub(in crate::service) sight: Sight,
}

/// A picture ready to keep, with its place in the act and the digest of each
/// content it was made or checked from.
pub(in crate::service) struct Seen {
    pub(in crate::service) position: usize,
    pub(in crate::service) picture: ViewedPicture,
    pub(in crate::service) digests: Vec<[u8; 32]>,
}

pub(in crate::service) struct Looked {
    pub(in crate::service) call: ViewedCall,
    pub(in crate::service) act: ActPlace,
    pub(in crate::service) seen: Vec<Seen>,
    /// A picture was refused, and not only unreadable.
    pub(in crate::service) refused: bool,
    load: Load,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Load {
    pictures: usize,
    bytes: usize,
}

fn path_bytes(image: &ViewedImage) -> usize {
    image.path.as_ref().map_or(0, |path| path.as_os_str().len())
}

fn data_bytes(image: &ViewedImage) -> usize {
    image.data_base64.as_ref().map_or(0, String::len)
}

impl Load {
    fn of(images: &[ViewedImage]) -> Self {
        Self {
            pictures: images.len(),
            bytes: images.iter().map(|image| path_bytes(image) + data_bytes(image)).sum(),
        }
    }

    const fn and(self, other: Self) -> Self {
        Self {
            pictures: self.pictures + other.pictures,
            bytes: self.bytes + other.bytes,
        }
    }

    const fn without(self, other: Self) -> Self {
        Self {
            pictures: self.pictures.saturating_sub(other.pictures),
            bytes: self.bytes.saturating_sub(other.bytes),
        }
    }

    const fn fits(self) -> bool {
        self.pictures <= MAX_WAITING_PICTURES && self.bytes <= MAX_WAITING_BYTES
    }
}

struct Worker {
    jobs: mpsc::Sender<ViewedJob>,
    looked: mpsc::Receiver<Looked>,
}

/// The pictures of the acts under way, and the thread that looks at those of
/// the acts that are done.
pub(in crate::service) struct Viewed {
    wake: Option<UnixStream>,
    held: Vec<(ViewedCall, Vec<ViewedImage>)>,
    worker: Option<Worker>,
    with_worker: Load,
    /// The calls the worker still has, in the order it answers, and whether
    /// each has been taken back since.
    outstanding: VecDeque<(ViewedCall, bool)>,
}

impl Viewed {
    pub(super) fn waking(wake: Option<UnixStream>) -> Self {
        Self {
            wake,
            held: Vec::new(),
            worker: None,
            with_worker: Load::default(),
            outstanding: VecDeque::new(),
        }
    }

    /// Takes back what a call reported and the worker still looks at.
    pub(in crate::service) fn withdraw(&mut self, call: &ViewedCall) {
        for (outstanding, withdrawn) in &mut self.outstanding {
            *withdrawn |= outstanding == call;
        }
    }

    /// Holds the pictures a call reported until its act is done, in place of
    /// any it reported before. The oldest held make room.
    pub(in crate::service) fn hold(&mut self, call: ViewedCall, mut images: Vec<ViewedImage>) {
        self.take_held(&call);
        images.truncate(MAX_IMAGES_IN_ACT);
        images.retain(|image| {
            (image.path.is_some() || image.data_base64.is_some())
                && path_bytes(image) <= MAX_PATH_BYTES
                && data_bytes(image) <= MAX_BASE64_BYTES
        });
        if images.is_empty() {
            return;
        }
        self.held.push((call, images));
        while !self
            .held
            .iter()
            .fold(Load::default(), |load, (_, images)| load.and(Load::of(images)))
            .fits()
        {
            self.held.remove(0);
        }
    }

    pub(in crate::service) fn take_held(&mut self, call: &ViewedCall) -> Option<Vec<ViewedImage>> {
        let at = self.held.iter().position(|(held, _)| held == call)?;
        Some(self.held.remove(at).1)
    }

    /// The calls of a thread whose pictures are held.
    pub(in crate::service) fn held_calls(&self, thread: &str) -> Vec<ViewedCall> {
        self.held
            .iter()
            .filter(|(call, _)| call.thread == thread)
            .map(|(call, _)| call.clone())
            .collect()
    }

    /// Drops what the turn's own acts held. A subagent can outlast the turn.
    pub(in crate::service) fn turn_ended(&mut self, thread: &str) {
        self.held
            .retain(|(call, _)| call.thread != thread || call.subagent.is_some());
    }

    pub(in crate::service) fn drop_held(&mut self, thread: &str) {
        self.held.retain(|(call, _)| call.thread != thread);
    }

    /// Has the worker look at an act's pictures. When too much waits already
    /// the act keeps its text alone.
    pub(in crate::service) fn look_at(&mut self, job: ViewedJob) {
        let load = self.with_worker.and(Load::of(&job.images));
        if !load.fits() {
            return;
        }
        if self.worker.is_none() {
            self.worker = self
                .wake
                .as_ref()
                .and_then(|wake| wake.try_clone().ok())
                .and_then(Worker::start);
        }
        let Some(worker) = &self.worker else {
            return;
        };
        let call = job.call.clone();
        if worker.jobs.send(job).is_ok() {
            self.with_worker = load;
            self.outstanding.push_back((call, false));
        } else {
            self.forget_worker();
        }
    }

    pub(in crate::service) fn take_looked_at(&mut self) -> Vec<Looked> {
        let mut done = Vec::new();
        while let Some(worker) = &self.worker {
            match worker.looked.try_recv() {
                Ok(mut looked) => {
                    self.with_worker = self.with_worker.without(looked.load);
                    if self.outstanding.pop_front().is_some_and(|(_, withdrawn)| withdrawn) {
                        looked.seen.clear();
                        looked.refused = true;
                    }
                    done.push(looked);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.forget_worker(),
            }
        }
        done
    }

    fn forget_worker(&mut self) {
        self.worker = None;
        self.with_worker = Load::default();
        self.outstanding.clear();
    }
}

impl Worker {
    fn start(mut wake: UnixStream) -> Option<Self> {
        let (jobs, waiting) = mpsc::channel::<ViewedJob>();
        let (done, looked) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("viewed-pictures".into())
            .spawn(move || {
                for job in waiting {
                    if done.send(look(job)).is_err() {
                        return;
                    }
                    let _ = wake.write_all(&[1]);
                }
            })
            .ok()?;
        Some(Self { jobs, looked })
    }
}

fn look(job: ViewedJob) -> Looked {
    let ViewedJob {
        call,
        act,
        images,
        sight,
    } = job;
    let load = Load::of(&images);
    let sight = Sight {
        refused: sight
            .refused
            .into_iter()
            .flat_map(|folder| [folder.canonicalize().ok(), Some(folder)])
            .flatten()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        only_beneath: sight.only_beneath.map(|folder| folder.canonicalize().unwrap_or(folder)),
        ..sight
    };
    let mut seen = Vec::new();
    let mut refused = false;
    for (position, image) in images.into_iter().enumerate() {
        match look_at(image, &sight) {
            Ok((picture, digests)) => seen.push(Seen {
                position,
                picture,
                digests,
            }),
            Err(NotSeen::Refused) => refused = true,
            Err(NotSeen::Unreadable) => {}
        }
    }
    Looked {
        call,
        act,
        seen,
        refused,
        load,
    }
}

enum NotSeen {
    Refused,
    Unreadable,
}

enum FileSeen {
    Refused,
    Unread,
    /// What the file a relative path may mean holds. It can only refuse.
    Maybe(Vec<u8>),
    Read {
        path: PathBuf,
        bytes: Vec<u8>,
    },
}

fn look_at(image: ViewedImage, sight: &Sight) -> Result<(ViewedPicture, Vec<[u8; 32]>), NotSeen> {
    let ViewedImage { path, data_base64 } = image;
    let returned = match data_base64 {
        Some(data) => Some(
            decode_base64(&data)
                .filter(|bytes| bytes.len() <= MAX_OUTPUT_IMAGE_BYTES)
                .ok_or(NotSeen::Unreadable)?,
        ),
        None => None,
    };
    let name = path
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| sanitize_label(Some(&name.to_string_lossy())));
    let mut digests = Vec::new();
    let file = match path.map(|path| sight.read(&path)) {
        Some(FileSeen::Refused) => return Err(NotSeen::Refused),
        Some(FileSeen::Unread | FileSeen::Maybe(_)) if sight.shown_a_share => return Err(NotSeen::Refused),
        Some(FileSeen::Maybe(bytes)) => {
            digests.push(Sha256::digest(&bytes).into());
            None
        }
        Some(FileSeen::Read { path, bytes }) => Some((path, bytes)),
        Some(FileSeen::Unread) | None => None,
    };
    let (original, file) = match file {
        Some((path, bytes)) => {
            let digest = <[u8; 32]>::from(Sha256::digest(&bytes));
            let original = sniff_image_format(&bytes)
                .and_then(|_| path.into_os_string().into_string().ok())
                .map(|path| PictureFile {
                    path,
                    sha256: hex(&digest),
                    bytes: bytes.len() as u64,
                });
            (original, Some((digest, bytes)))
        }
        None => (None, None),
    };
    digests.extend(file.iter().map(|(digest, _)| *digest));
    let bytes = returned.or(file.map(|(_, bytes)| bytes)).ok_or(NotSeen::Unreadable)?;
    let digest = Sha256::digest(&bytes).into();
    digests.push(digest);
    let format = sniff_image_format(&bytes).ok_or(NotSeen::Unreadable)?;
    let decoded = decode_picture(&bytes, format, "This picture").map_err(|_| NotSeen::Unreadable)?;
    let (thumbnail, copy) = viewed_pngs(decoded.image, decoded.orientation).map_err(|_| NotSeen::Unreadable)?;
    let picture = ViewedPicture {
        sha256: hex(&digest),
        width: decoded.width,
        height: decoded.height,
        thumbnail,
        copy,
        name,
        original,
    };
    Ok((picture, digests))
}

/// Whether an act is one of Lever's own tools, whose pictures are shares or
/// are shown on an act of Lever's.
pub(in crate::service) fn is_own_tool(kind: &str, title: &str) -> bool {
    share_tool_kind(title).is_some()
        || is_input_tool_title(title)
        || image_tool_act(kind, title)
        || private_tool_detail(kind, title)
}

/// Whether an act runs code, which can return a picture it got from another
/// tool.
pub(in crate::service) fn runs_code(kind: &str, title: &str) -> bool {
    let title = title.trim().to_ascii_lowercase();
    let tool = title.strip_prefix("run ").unwrap_or(&title);
    matches!(kind, "command" | "execute") || matches!(tool, "execute" | "exec")
}

fn hex(digest: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    digest.iter().fold(String::with_capacity(64), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Where a path leads, through links whose file is gone too.
fn led_to(path: &Path) -> PathBuf {
    const MAX_LINKS: usize = 40;
    let mut path = path.to_owned();
    for _ in 0..MAX_LINKS {
        if let Ok(real) = path.canonicalize() {
            return real;
        }
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            let folder = dir.canonicalize().unwrap_or_else(|_| led_to_folder(dir));
            path = folder.join(name);
        }
        let Ok(target) = path.read_link() else { break };
        path = path.parent().map_or_else(|| target.clone(), |dir| dir.join(&target));
    }
    path
}

fn led_to_folder(folder: &Path) -> PathBuf {
    folder
        .ancestors()
        .find_map(|there| Some((there.canonicalize().ok()?, folder.strip_prefix(there).ok()?)))
        .map_or_else(|| folder.to_owned(), |(real, gone)| real.join(gone))
}

impl Sight {
    fn refuses(&self, path: &Path) -> bool {
        self.refused.iter().any(|folder| path.starts_with(folder))
    }

    /// A harness may have moved from the thread's folder, so a relative path
    /// never says which file it opened. It can only say which it may be.
    fn refuses_relative(&self, path: &Path) -> bool {
        self.folder
            .as_ref()
            .filter(|folder| folder.is_absolute())
            .is_some_and(|folder| self.refuses(&led_to(&folder.join(path))))
            || path
                .file_name()
                .is_some_and(|name| self.refused.iter().any(|folder| folder.join(name).exists()))
    }

    /// Whether a file with another name has it in a refused folder.
    fn is_linked_from_refused(&self, file: &File) -> bool {
        file.metadata()
            .is_ok_and(|file| file.nlink() > 1 && self.refused.iter().any(|folder| holds(folder, &file)))
    }

    fn read(&self, path: &Path) -> FileSeen {
        if !path.is_absolute() {
            if self.refuses_relative(path) {
                return FileSeen::Refused;
            }
            return match self
                .folder
                .as_ref()
                .filter(|folder| folder.is_absolute())
                .map(|folder| self.read(&folder.join(path)))
            {
                Some(FileSeen::Read { bytes, .. }) => FileSeen::Maybe(bytes),
                Some(FileSeen::Refused) => FileSeen::Refused,
                _ => FileSeen::Unread,
            };
        }
        let Some((opened, file)) = open(path) else {
            return if self.refuses(&led_to(path)) {
                FileSeen::Refused
            } else {
                FileSeen::Unread
            };
        };
        if self.refuses(&opened) || self.is_linked_from_refused(&file) {
            return FileSeen::Refused;
        }
        if self
            .only_beneath
            .as_ref()
            .is_some_and(|folder| !opened.starts_with(folder))
        {
            return FileSeen::Unread;
        }
        let mut bytes = Vec::new();
        match file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes) {
            Ok(_) if bytes.len() as u64 <= MAX_FILE_BYTES => FileSeen::Read { path: opened, bytes },
            _ => FileSeen::Unread,
        }
    }
}

/// Whether a folder of Lever's, or one inside it, has `file` under any name.
fn holds(folder: &Path, file: &Metadata) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.metadata().is_ok_and(|there| {
                (there.dev(), there.ino()) == (file.dev(), file.ino()) || there.is_dir() && holds(&entry.path(), file)
            })
        })
    })
}

fn open(path: &Path) -> Option<(PathBuf, File)> {
    let (file, _) = open_regular_nonblock(path, Some(MAX_FILE_BYTES)).ok()?;
    let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    Some((opened, file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::encode_base64;
    use std::io::Cursor;

    fn png(edge: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(edge, edge)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn call(n: usize) -> ViewedCall {
        ViewedCall {
            thread: format!("thread-{}", n % 3),
            subagent: (n % 2 == 1).then(|| "helper".into()),
            call: format!("call-{n}"),
        }
    }

    fn data(bytes: usize) -> ViewedImage {
        ViewedImage {
            path: None,
            data_base64: Some("A".repeat(bytes)),
        }
    }

    #[test]
    fn what_is_held_stays_within_its_limits_and_the_oldest_makes_room() {
        for bytes in [1, 5 * 1024 * 1024] {
            let mut viewed = Viewed::waking(None);
            for n in 0..40 {
                viewed.hold(call(n), vec![data(bytes); MAX_IMAGES_IN_ACT + 4]);
                let load = viewed
                    .held
                    .iter()
                    .fold(Load::default(), |load, (_, images)| load.and(Load::of(images)));
                assert!(load.fits(), "{load:?}");
                assert!(viewed.held.iter().all(|(_, images)| images.len() == MAX_IMAGES_IN_ACT));
                let held: Vec<_> = viewed.held.iter().map(|(call, _)| call.clone()).collect();
                let newest: Vec<_> = (n + 1 - held.len()..=n).map(call).collect();
                assert_eq!(held, newest);
            }
        }
        let mut viewed = Viewed::waking(None);
        viewed.hold(call(1), vec![data(1)]);
        viewed.hold(call(2), vec![data(2)]);
        viewed.hold(call(1), vec![data(3)]);
        assert_eq!(viewed.take_held(&call(1)), Some(vec![data(3)]));
        viewed.hold(call(2), Vec::new());
        assert!(viewed.held.is_empty());
        viewed.hold(call(3), vec![data(MAX_BASE64_BYTES + 1), data(4)]);
        assert_eq!(viewed.take_held(&call(3)), Some(vec![data(4)]));
        let named = |bytes: usize| ViewedImage {
            path: Some("a".repeat(bytes).into()),
            ..data(4)
        };
        assert_eq!(Load::of(&[named(30)]), Load { pictures: 1, bytes: 34 });
        viewed.hold(call(4), vec![named(MAX_PATH_BYTES + 1), named(MAX_PATH_BYTES)]);
        assert_eq!(viewed.take_held(&call(4)), Some(vec![named(MAX_PATH_BYTES)]));
    }

    #[test]
    fn a_harness_that_sees_one_folder_is_not_taken_to_mean_a_file_outside_it() {
        let root = std::env::temp_dir().join(format!("crowbar-lever-sight-{}", crate::sys::random_hex(6)));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (inside, outside, link) = (
            project.join("inside.png"),
            root.join("outside.png"),
            project.join("link.png"),
        );
        std::fs::write(&inside, png(8)).unwrap();
        std::fs::write(&outside, png(9)).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let look = |path: &Path, returned: Option<&[u8]>, only_beneath: Option<PathBuf>, shown_a_share| {
            let act = ActPlace {
                id: "act".into(),
                turn: 1,
                subagent: None,
                kind: "read".into(),
                title: "Read".into(),
                state: crowbar_protocol::lever::ActState::Done,
            };
            let sight = Sight {
                folder: None,
                refused: Vec::new(),
                only_beneath,
                shown_a_share,
            };
            let images = vec![ViewedImage {
                path: Some(path.to_owned()),
                data_base64: returned.map(encode_base64),
            }];
            look(ViewedJob {
                call: call(1),
                act,
                images,
                sight,
            })
            .seen
            .pop()
            .map(|seen| {
                (
                    seen.picture.width,
                    seen.picture.name.unwrap(),
                    seen.picture.original.is_some(),
                )
            })
        };
        let returned = png(10);
        let only = Some(project.clone());
        assert_eq!(
            look(&inside, None, only.clone(), false),
            Some((8, "inside.png".into(), true))
        );
        for path in [&outside, &link] {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            assert_eq!(look(path, None, only.clone(), false), None);
            assert_eq!(
                look(path, Some(&returned), only.clone(), false),
                Some((10, name.clone(), false))
            );
            assert_eq!(look(path, Some(&returned), only.clone(), true), None);
            assert_eq!(look(path, Some(&returned), None, true), Some((10, name, true)));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn levers_own_tools_are_known_by_name() {
        for title in [
            "capture_window",
            "Run crowbar_capture_window",
            "Run crowbar_click",
            "crowbar_capture_display",
            "mcp__crowbar__zoom",
            "read_clipboard",
            "crowbar_click",
            "mcp__crowbar__type",
            "crowbar_generate_image",
            "crowbar_request_secret",
        ] {
            assert!(is_own_tool("other", title), "{title}");
        }
        for title in ["Read", "View image", "browser_screenshot", "click"] {
            assert!(!is_own_tool("read", title), "{title}");
        }
    }

    #[test]
    fn what_runs_code_is_known_by_kind_or_name() {
        for (kind, title) in [
            ("command", "ls"),
            ("execute", "Anything"),
            ("other", "execute"),
            ("other", " Run Execute "),
            ("other", "exec"),
        ] {
            assert!(runs_code(kind, title), "{kind} {title}");
        }
        for (kind, title) in [
            ("read", "Read"),
            ("other", "browser_screenshot"),
            ("other", "execute_query"),
        ] {
            assert!(!runs_code(kind, title), "{kind} {title}");
        }
    }
}
