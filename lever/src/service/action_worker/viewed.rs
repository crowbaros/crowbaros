//! The pictures the Agent looked at, from the harness's report to the PNGs
//! Lever keeps. Files are read and pictures decoded on one thread, which the
//! event loop never waits on.

use crate::attachments::{PictureFile, ViewedPicture, sanitize_label, viewed_pngs};
use crate::fulcrum::{decode_base64, is_input_tool_title, share_tool_kind};
use crate::harness::{MAX_IMAGES_IN_ACT, ViewedImage};
use crate::image_gen::validate::{decode_picture, sniff_image_format};
use crate::mcp::{image_tool_act, private_tool_detail};
use crate::service::share_audit_state::CaptureId;
use crate::store::ActPlace;
use crowbar_fs::open_regular_nonblock;
use crowbar_protocol::lever::MAX_OUTPUT_IMAGE_BYTES;
use crowbar_protocol::video_embed::is_picture;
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

/// The turn a window was captured in, and the subagent that asked, by
/// Lever's ID, when Lever knows it was one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::service) struct CapturePlace {
    pub(in crate::service) thread: String,
    pub(in crate::service) turn: u64,
    pub(in crate::service) subagent: Option<String>,
}

impl CapturePlace {
    /// Whether an act may show a capture from here. An act of a subagent may
    /// also show one Lever took for the turn's own, when the act's output
    /// names it: not every harness says which of its agents calls a tool.
    fn may_go_to(&self, act: &ActPlace, named: bool) -> bool {
        self.turn == act.turn && (self.subagent == act.subagent || (named && self.subagent.is_none()))
    }
}

struct Capture {
    id: CaptureId,
    place: CapturePlace,
    image: ViewedImage,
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
    pub(in crate::service) thread: String,
    /// The call whose pictures the harness reported, and none for pictures
    /// Lever captured.
    pub(in crate::service) reported: Option<ViewedCall>,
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
    pub(in crate::service) thread: String,
    pub(in crate::service) reported: Option<ViewedCall>,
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

    fn of_all<'a>(waiting: impl IntoIterator<Item = &'a [ViewedImage]>) -> Self {
        waiting
            .into_iter()
            .fold(Self::default(), |load, images| load.and(Self::of(images)))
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

/// The pictures of the acts under way, the captures that wait for the act
/// that shows them, and the thread that looks at those of the acts that are
/// done.
pub(in crate::service) struct Viewed {
    wake: Option<UnixStream>,
    held: Vec<(ViewedCall, Vec<ViewedImage>)>,
    captures: Vec<Capture>,
    captured: u64,
    worker: Option<Worker>,
    with_worker: Load,
    /// The reported calls the worker still has, in the order it answers, none
    /// for a capture, and whether each has been taken back since.
    outstanding: VecDeque<(Option<ViewedCall>, bool)>,
}

impl Viewed {
    pub(super) fn waking(wake: Option<UnixStream>) -> Self {
        Self {
            wake,
            held: Vec::new(),
            captures: Vec::new(),
            captured: 0,
            worker: None,
            with_worker: Load::default(),
            outstanding: VecDeque::new(),
        }
    }

    /// Takes back what a call reported and the worker still looks at.
    pub(in crate::service) fn withdraw(&mut self, call: &ViewedCall) {
        for (outstanding, withdrawn) in &mut self.outstanding {
            *withdrawn |= outstanding.as_ref() == Some(call);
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
        while !Load::of_all(self.held.iter().map(|(_, images)| images.as_slice())).fits() {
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

    /// Holds a picture of a window the thread opened until an act shows it.
    /// The oldest held make room.
    pub(in crate::service) fn hold_capture(&mut self, place: CapturePlace, data_base64: String) -> CaptureId {
        self.captured += 1;
        let id = CaptureId(self.captured);
        let image = ViewedImage {
            path: None,
            data_base64: Some(data_base64),
        };
        self.captures.push(Capture { id, place, image });
        while !Load::of_all(self.captures.iter().map(|held| std::slice::from_ref(&held.image))).fits() {
            self.captures.remove(0);
        }
        id
    }

    /// Takes a held capture for an act of the turn, and of the agent, it was
    /// made for. `named` says that the act's own output tells of it.
    pub(in crate::service) fn take_capture(
        &mut self,
        id: CaptureId,
        act: &ActPlace,
        named: bool,
    ) -> Option<ViewedImage> {
        let at = self
            .captures
            .iter()
            .position(|held| held.id == id && held.place.may_go_to(act, named))?;
        Some(self.captures.remove(at).image)
    }

    /// The places of a thread's held captures, each once.
    pub(in crate::service) fn capture_places(&self, thread: &str) -> Vec<CapturePlace> {
        let mut places: Vec<CapturePlace> = Vec::new();
        for held in &self.captures {
            if held.place.thread == thread && !places.contains(&held.place) {
                places.push(held.place.clone());
            }
        }
        places
    }

    /// Takes every capture held for a place, the oldest first.
    pub(in crate::service) fn take_captures(&mut self, place: &CapturePlace) -> Vec<ViewedImage> {
        self.captures
            .extract_if(.., |held| &held.place == place)
            .map(|held| held.image)
            .collect()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn waiting_captures(&self) -> usize {
        self.captures.len()
    }

    /// Forgets the pictures of a thread that no act has.
    pub(in crate::service) fn forget_thread(&mut self, thread: &str) {
        self.drop_held(thread);
        self.captures.retain(|held| held.place.thread != thread);
    }

    /// The threads whose pictures the worker still has.
    pub(in crate::service) fn threads(&self) -> impl Iterator<Item = &String> {
        self.outstanding
            .iter()
            .filter_map(|(call, _)| call.as_ref().map(|call| &call.thread))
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
        let reported = job.reported.clone();
        if worker.jobs.send(job).is_ok() {
            self.with_worker = load;
            self.outstanding.push_back((reported, false));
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
        thread,
        reported,
        act,
        images,
        sight,
    } = job;
    let load = Load::of(&images);
    let sight = sight.resolved();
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
        thread,
        reported,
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

/// Gives captures that no act took, the oldest first, to the newest acts of
/// the same place, given the newest first. The captures keep their order over
/// the acts. With more captures than acts the oldest act has the rest, less
/// what is over the most an act may show.
pub(in crate::service) fn share_out<A>(
    mut newest_first: Vec<A>,
    mut captures: Vec<ViewedImage>,
) -> Vec<(A, Vec<ViewedImage>)> {
    newest_first.truncate(captures.len());
    let acts = newest_first.into_iter().rev();
    let one_each = captures.split_off((captures.len() + 1).saturating_sub(acts.len()).min(captures.len()));
    captures.drain(..captures.len().saturating_sub(MAX_IMAGES_IN_ACT));
    acts.zip(std::iter::once(captures).chain(one_each.into_iter().map(|image| vec![image])))
        .collect()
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
    let picture = decoded_picture(&bytes, digest, name, original)?;
    Ok((picture, digests))
}

fn decoded_picture(
    bytes: &[u8],
    digest: [u8; 32],
    name: Option<String>,
    original: Option<PictureFile>,
) -> Result<ViewedPicture, NotSeen> {
    let format = sniff_image_format(bytes).ok_or(NotSeen::Unreadable)?;
    let decoded = decode_picture(bytes, format, "This picture").map_err(|_| NotSeen::Unreadable)?;
    let (thumbnail, copy) = viewed_pngs(decoded.image, decoded.orientation).map_err(|_| NotSeen::Unreadable)?;
    Ok(ViewedPicture {
        sha256: hex(&digest),
        width: decoded.width,
        height: decoded.height,
        thumbnail,
        copy,
        name,
        original,
    })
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

/// What came of opening a path.
pub(super) enum Opening {
    Refused,
    Unread,
    Opened { path: PathBuf, file: File },
}

impl Sight {
    /// With its folders by their real paths too.
    pub(super) fn resolved(self) -> Self {
        Self {
            refused: self
                .refused
                .into_iter()
                .flat_map(|folder| [folder.canonicalize().ok(), Some(folder)])
                .flatten()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            only_beneath: self.only_beneath.map(|folder| folder.canonicalize().unwrap_or(folder)),
            ..self
        }
    }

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

    /// Opens a regular file by its real path, unless it is in a folder nothing
    /// is taken from.
    pub(super) fn open(&self, path: &Path, max_bytes: Option<u64>) -> Opening {
        if !path.is_absolute() {
            return Opening::Unread;
        }
        match open_regular_nonblock(path, max_bytes) {
            Ok((file, _)) => self.check_opened(path, file),
            Err(_) => self.unread(path),
        }
    }

    fn unread(&self, path: &Path) -> Opening {
        if self.refuses(&led_to(path)) {
            Opening::Refused
        } else {
            Opening::Unread
        }
    }

    pub(super) fn check_opened(&self, path: &Path, file: File) -> Opening {
        let Ok(opened) = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())) else {
            return self.unread(path);
        };
        if self.refuses(path) || self.refuses(&opened) || self.is_linked_from_refused(&file) {
            return Opening::Refused;
        }
        if self
            .only_beneath
            .as_ref()
            .is_some_and(|folder| !opened.starts_with(folder))
        {
            return Opening::Unread;
        }
        Opening::Opened { path: opened, file }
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
        let (opened, file) = match self.open(path, Some(MAX_FILE_BYTES)) {
            Opening::Refused => return FileSeen::Refused,
            Opening::Unread => return FileSeen::Unread,
            Opening::Opened { path, file } => (path, file),
        };
        match read_bytes(file) {
            Some(bytes) => FileSeen::Read { path: opened, bytes },
            None => FileSeen::Unread,
        }
    }

    pub(super) fn reply_picture(&self, path: &Path) -> Option<(ViewedPicture, [u8; 32])> {
        let Opening::Opened { path: real, file } = self.open(path, Some(MAX_FILE_BYTES)) else {
            return None;
        };
        let real = real.into_os_string().into_string().ok()?;
        if !is_picture(&real) {
            return None;
        }
        let bytes = read_bytes(file)?;
        let digest = Sha256::digest(&bytes).into();
        let original = PictureFile {
            path: real,
            sha256: hex(&digest),
            bytes: bytes.len() as u64,
        };
        let name = path
            .file_name()
            .and_then(|name| sanitize_label(Some(&name.to_string_lossy())));
        let picture = decoded_picture(&bytes, digest, name, Some(original)).ok()?;
        Some((picture, digest))
    }
}

fn read_bytes(file: File) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_FILE_BYTES).then_some(bytes)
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
                let load = Load::of_all(viewed.held.iter().map(|(_, images)| images.as_slice()));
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

    fn act_of(turn: u64, subagent: Option<&str>) -> ActPlace {
        ActPlace {
            id: "act".into(),
            turn,
            subagent: subagent.map(str::to_owned),
            kind: "other".into(),
            title: "capture_window".into(),
            state: crowbar_protocol::lever::ActState::Done,
        }
    }

    #[test]
    fn a_capture_goes_only_to_an_act_of_its_own_turn_and_agent() {
        let agents = [None, Some("one"), Some("two")];
        for from in agents {
            for to in agents {
                for (turn, named) in [(1, false), (1, true), (2, false), (2, true)] {
                    let mut viewed = Viewed::waking(None);
                    let place = CapturePlace {
                        thread: "thread".into(),
                        turn: 1,
                        subagent: from.map(str::to_owned),
                    };
                    let id = viewed.hold_capture(place.clone(), "AAAA".into());
                    let other = viewed.hold_capture(place, "BBBB".into());
                    let may = turn == 1 && (from == to || (from.is_none() && named));
                    let taken = viewed.take_capture(id, &act_of(turn, to), named);
                    assert_eq!(taken.is_some(), may, "{from:?} {to:?} {turn} {named}");
                    assert_eq!(viewed.captures.len(), 2 - usize::from(may));
                    assert!(viewed.captures.iter().any(|held| held.id == other));
                    viewed.forget_thread("another");
                    assert!(!viewed.captures.is_empty());
                    viewed.forget_thread("thread");
                    assert!(viewed.captures.is_empty());
                }
            }
        }
    }

    #[test]
    fn captures_that_wait_stay_within_the_limits_and_the_oldest_makes_room() {
        for (bytes, most) in [(1, MAX_WAITING_PICTURES), (5 * 1024 * 1024, 12)] {
            let mut viewed = Viewed::waking(None);
            let ids: Vec<_> = (0..MAX_WAITING_PICTURES + 8)
                .map(|at| {
                    let place = CapturePlace {
                        thread: format!("thread-{}", at % 3),
                        turn: 1,
                        subagent: None,
                    };
                    viewed.hold_capture(place, "A".repeat(bytes))
                })
                .collect();
            let held: Vec<_> = viewed.captures.iter().map(|held| held.id).collect();
            assert_eq!(held, ids[ids.len() - most..]);
        }
    }

    #[test]
    fn every_capture_left_over_goes_to_one_act_and_every_act_chosen_has_one() {
        let image = |at: usize| ViewedImage {
            path: None,
            data_base64: Some(at.to_string()),
        };
        for captures in 0..24 {
            for acts in 0..6 {
                let newest_first: Vec<usize> = (0..acts).rev().collect();
                let shared = share_out(newest_first, (0..captures).map(image).collect());

                let chosen: Vec<usize> = shared.iter().map(|(act, _)| *act).collect();
                assert_eq!(chosen, (acts.saturating_sub(captures)..acts).collect::<Vec<_>>());

                assert!(
                    shared
                        .iter()
                        .all(|(_, images)| (1..=MAX_IMAGES_IN_ACT).contains(&images.len()))
                );
                assert!(shared.iter().skip(1).all(|(_, images)| images.len() == 1));
                let given: Vec<_> = shared.into_iter().flat_map(|(_, images)| images).collect();
                let most = chosen.len().saturating_sub(1) + MAX_IMAGES_IN_ACT;
                let first = if acts == 0 {
                    captures
                } else {
                    captures.saturating_sub(most)
                };
                assert_eq!(given, (first..captures).map(image).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn a_reply_picture_must_be_a_bounded_picture_by_its_opened_name_and_contents() {
        let root = std::env::temp_dir().join(format!("crowbar-reply-{}", crate::sys::random_hex(6)));
        let private = root.join("private");
        std::fs::create_dir_all(&private).unwrap();
        let sight = Sight {
            refused: vec![private.clone()],
            only_beneath: Some(root.clone()),
            ..Sight::default()
        }
        .resolved();
        let bytes = png(9);
        let file = root.join("chart.png");
        let link = root.join("alias.png");
        std::fs::write(&file, &bytes).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let (picture, digest) = sight.reply_picture(&link).unwrap();
        assert_eq!(picture.width, 9);
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&bytes)));
        assert_eq!(
            picture.original.unwrap().path,
            file.canonicalize().unwrap().to_str().unwrap()
        );
        let hidden = private.join("hidden.png");
        std::fs::hard_link(&file, &hidden).unwrap();
        assert!(sight.reply_picture(&link).is_none());
        std::fs::remove_file(&hidden).unwrap();
        let other = root.join("other.txt");
        std::fs::rename(&file, &other).unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        assert!(sight.reply_picture(&link).is_none());
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, b"damaged").unwrap();
        assert!(sight.reply_picture(&link).is_none());
        std::fs::write(&file, &bytes).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(sight.reply_picture(&link).is_none());
        std::fs::remove_dir_all(root).unwrap();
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
                thread: call(1).thread,
                reported: Some(call(1)),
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
