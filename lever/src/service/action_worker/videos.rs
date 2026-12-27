//! The files behind the videos a reply embeds, and the still each one gets.
//! One thread looks for the files. Another has Viewer make the stills, one
//! video at a time. The event loop never waits on either.

use super::viewed::{Opening, Sight};
use crate::attachments::{StillPicture, VideoFile, ViewedPicture, still_picture};
use crate::fulcrum::decode_base64;
use crate::image_gen::validate::{VerifiedImageFormat, decode_picture};
use crate::sys;
use crowbar_protocol::lever::{GeneratedImageLaunchStatus as Status, VIDEO_STILL_MAX_EDGE};
use crowbar_protocol::video_embed::is_picture;
use crowbar_protocol::viewer::{
    HEADLESS, MAX_STILLS_REPLY, Read, Report, STILLS_LIMIT, Still, StillsArgs, VIEWER_PROGRAM, is_video,
};
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::io::{Read as _, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MAX_WAITING_VIDEOS: usize = 64;
/// How many stills Viewer is asked for. The middle one is kept, since a video
/// often begins and ends with an empty picture.
const STILLS: u8 = 3;
/// How long Lever waits at its end for Viewer to be gone.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
const VIEWER_WAIT: Duration = STILLS_LIMIT.saturating_add(Duration::from_secs(2));

/// Which video of a thread's something is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::service) struct VideoPlace {
    pub(in crate::service) thread: String,
    pub(in crate::service) turn: u64,
    pub(in crate::service) id: String,
}

pub(in crate::service) struct VideoJob {
    pub(in crate::service) place: VideoPlace,
    pub(in crate::service) path: PathBuf,
    pub(in crate::service) sight: Sight,
    /// Whether to have a still made once the file is found.
    pub(in crate::service) still: bool,
}

/// What became of looking for a video's file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Located {
    Found(VideoFile),
    /// There is no such file, or none that can be opened.
    Unread,
    /// It is a file Lever takes nothing from, or no video by its real name.
    Refused,
}

pub(in crate::service) enum VideoNews {
    Found(VideoFile),
    Still(StillPicture),
    Picture(Option<(ViewedPicture, [u8; 32])>),
}

struct Told {
    place: VideoPlace,
    news: Option<VideoNews>,
    last: bool,
}

struct StillJob {
    place: VideoPlace,
    file: VideoFile,
    sight: Sight,
    cancelled: UnixStream,
}

struct Waiting {
    place: VideoPlace,
    picture: bool,
    /// Kept open for as long as the still is wanted.
    wanted: Option<UnixStream>,
}

struct Worker {
    jobs: mpsc::Sender<(VideoJob, Option<UnixStream>)>,
    told: mpsc::Receiver<Told>,
}

/// The videos whose files and stills are on their way.
pub(in crate::service) struct Videos {
    wake: Option<UnixStream>,
    worker: Option<Worker>,
    waiting: Vec<Waiting>,
    unavailable: Vec<VideoPlace>,
    viewer: Viewer,
}

/// How Viewer is started.
#[derive(Clone)]
struct Viewer {
    search: Option<PathBuf>,
    wait: Duration,
}

impl Videos {
    pub(super) fn waking(wake: Option<UnixStream>) -> Self {
        Self {
            wake,
            worker: None,
            waiting: Vec::new(),
            unavailable: Vec::new(),
            viewer: Viewer {
                search: None,
                wait: VIEWER_WAIT,
            },
        }
    }

    /// Has Viewer found in `folder` and stopped after `wait`.
    #[cfg(any(test, feature = "test-support"))]
    pub(in crate::service) fn set_viewer(&mut self, folder: PathBuf, wait: Duration) {
        self.viewer = Viewer {
            search: Some(folder),
            wait,
        };
        self.worker = None;
    }

    /// Looks for a video's file and then has its still made. When too much
    /// waits already the drawer keeps the video's name alone.
    pub(in crate::service) fn look_at(&mut self, job: VideoJob) {
        let picture = job.path.to_str().is_some_and(is_picture);
        if self.waiting.len() >= MAX_WAITING_VIDEOS || (picture && !job.still) {
            if picture {
                self.unavailable.push(job.place);
            }
            return;
        }
        if self.worker.is_none() {
            self.worker = self
                .wake
                .as_ref()
                .and_then(|wake| wake.try_clone().ok())
                .and_then(|wake| Worker::start(wake, self.viewer.clone()));
        }
        let (wanted, cancelled) = job.still.then(|| UnixStream::pair().ok()).flatten().unzip();
        let place = job.place.clone();
        if let Some(worker) = &self.worker {
            if worker.jobs.send((job, cancelled)).is_ok() {
                self.waiting.push(Waiting { place, wanted, picture });
                return;
            }
            self.forget_worker();
        }
        if picture {
            self.unavailable.push(place);
        }
    }

    /// Ends the stills being made or waiting for a thread, or for one of its
    /// turns. Their files are still looked for.
    pub(in crate::service) fn cancel(&mut self, thread: &str, turn: Option<u64>) {
        for entry in &mut self.waiting {
            if entry.place.thread == thread && turn.is_none_or(|turn| entry.place.turn == turn) {
                entry.wanted = None;
            }
        }
    }

    /// The threads whose videos are looked for or have a still made.
    pub(in crate::service) fn threads(&self) -> impl Iterator<Item = &String> {
        self.waiting.iter().map(|entry| &entry.place.thread)
    }

    /// Ends every still being made or waiting, as Stop all does.
    pub(in crate::service) fn cancel_all(&mut self) {
        for entry in &mut self.waiting {
            entry.wanted = None;
        }
    }

    /// Ends the worker and waits a moment for it to have ended Viewer with all
    /// that it started.
    pub(in crate::service) fn shutdown(&mut self) {
        self.waiting.clear();
        let Some(Worker { jobs, told }) = self.worker.take() else {
            return;
        };
        drop(jobs);
        let deadline = Instant::now() + SHUTDOWN_WAIT;
        while told
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
        {}
    }

    pub(in crate::service) fn take_news(&mut self) -> Vec<(VideoPlace, VideoNews)> {
        let mut heard = Vec::new();
        while let Some(worker) = &self.worker {
            let Told { place, news, last } = match worker.told.try_recv() {
                Ok(told) => told,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.forget_worker();
                    break;
                }
            };
            let entry = self.waiting.iter().position(|entry| entry.place == place);
            let wanted = entry.is_some_and(|at| self.waiting[at].wanted.is_some());
            if last && let Some(at) = entry {
                self.waiting.remove(at);
            }
            match news {
                Some(VideoNews::Picture(_)) if !wanted => self.unavailable.push(place),
                Some(VideoNews::Still(_)) if !wanted => {}
                Some(news) => heard.push((place, news)),
                None => {}
            }
        }
        heard.extend(
            self.unavailable
                .drain(..)
                .map(|place| (place, VideoNews::Picture(None))),
        );
        heard
    }

    fn forget_worker(&mut self) {
        self.worker = None;
        self.unavailable.extend(
            self.waiting
                .drain(..)
                .filter(|entry| entry.picture)
                .map(|entry| entry.place),
        );
    }
}

impl Worker {
    fn start(wake: UnixStream, viewer: Viewer) -> Option<Self> {
        let (jobs, looking) = mpsc::channel::<(VideoJob, Option<UnixStream>)>();
        let (stills, making) = mpsc::channel::<StillJob>();
        let (tell, told) = mpsc::channel();
        let (tell_still, wake_still) = (tell.clone(), wake.try_clone().ok()?);
        std::thread::Builder::new()
            .name("video-files".into())
            .spawn(move || {
                for (job, cancelled) in looking {
                    let VideoJob { place, path, sight, .. } = job;
                    let sight = sight.resolved();
                    if path.to_str().is_some_and(is_picture) {
                        let picture = cancelled
                            .filter(|stream| !is_over(stream))
                            .and_then(|_| sight.reply_picture(&path));
                        let news = Some(VideoNews::Picture(picture));
                        if !report(
                            &tell,
                            &wake,
                            Told {
                                place,
                                news,
                                last: true,
                            },
                        ) {
                            return;
                        }
                        continue;
                    }
                    let located = locate(&path, &sight);
                    let next = match (&located, cancelled) {
                        (Located::Found(file), Some(cancelled)) => Some(StillJob {
                            place: place.clone(),
                            file: file.clone(),
                            sight,
                            cancelled,
                        }),
                        _ => None,
                    };
                    let news = match located {
                        Located::Found(file) => Some(VideoNews::Found(file)),
                        Located::Unread | Located::Refused => None,
                    };
                    let last = next.is_none();
                    if !report(&tell, &wake, Told { place, news, last }) {
                        return;
                    }
                    if next.is_some_and(|job| stills.send(job).is_err()) {
                        return;
                    }
                }
            })
            .ok()?;
        std::thread::Builder::new()
            .name("video-stills".into())
            .spawn(move || {
                for job in making {
                    let StillJob {
                        place,
                        file,
                        sight,
                        cancelled,
                    } = job;
                    let news = (!is_over(&cancelled) && may_open(&file, &sight))
                        .then(|| viewer.still(file.path, &cancelled))
                        .flatten()
                        .map(VideoNews::Still);
                    if !report(
                        &tell_still,
                        &wake_still,
                        Told {
                            place,
                            news,
                            last: true,
                        },
                    ) {
                        return;
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, told })
    }
}

/// Whether nobody wants a still any more: the other end is gone.
fn is_over(mut cancelled: &UnixStream) -> bool {
    cancelled.set_nonblocking(true).is_err() || matches!(cancelled.read(&mut [0]), Ok(0))
}

fn report(tell: &mpsc::Sender<Told>, mut wake: &UnixStream, told: Told) -> bool {
    let heard = tell.send(told).is_ok();
    let _ = wake.write_all(&[1]);
    heard
}

/// Finds the video a path leads to, without reading it.
pub(super) fn locate(path: &Path, sight: &Sight) -> Located {
    let (opened, file) = match sight.open(path, None) {
        Opening::Refused => return Located::Refused,
        Opening::Unread => return Located::Unread,
        Opening::Opened { path, file } => (path, file),
    };
    let Ok(stat) = file.metadata() else {
        return Located::Unread;
    };
    if !is_video(&opened) {
        return Located::Refused;
    }
    match opened.into_os_string().into_string() {
        Ok(path) => Located::Found(VideoFile {
            path,
            identity: VideoFile::identity_of(&stat),
        }),
        Err(_) => Located::Refused,
    }
}

/// Whether a video found before is still the same file and in no folder of
/// Lever's, by any name.
pub(super) fn may_open(video: &VideoFile, sight: &Sight) -> bool {
    matches!(locate(Path::new(&video.path), sight), Located::Found(now) if now.identity == video.identity)
}

/// The file to open for a video whose reply named one Lever could not open
/// then.
pub(super) fn locate_again(path: &Path, sight: &Sight) -> Result<VideoFile, Status> {
    match locate(path, sight) {
        Located::Found(file) => Ok(file),
        Located::Refused => Err(Status::Unavailable),
        Located::Unread if path.try_exists().is_ok_and(|there| !there) => Err(Status::Missing),
        Located::Unread => Err(Status::Unavailable),
    }
}

/// Viewer's answer, whose error Lever has no use for.
#[derive(Deserialize)]
enum Answer {
    Ok(Report),
    Err(IgnoredAny),
}

impl Viewer {
    fn still(&self, path: String, cancelled: &UnixStream) -> Option<StillPicture> {
        let request = serde_json::to_vec(&Read::Stills(StillsArgs {
            path,
            count: STILLS,
            edge: VIDEO_STILL_MAX_EDGE,
        }))
        .ok()?;
        let mut command = Command::new(VIEWER_PROGRAM);
        command.arg(HEADLESS).env_remove(sys::ENV_WAYLAND_DISPLAY);
        if let Some(folder) = &self.search {
            command.env("PATH", format!("{}:/usr/bin:/bin", folder.display()));
        }
        let output = sys::bounded_exchange_until(
            command,
            Some(&request),
            self.wait,
            MAX_STILLS_REPLY,
            Some(cancelled.as_fd()),
        )
        .ok()
        .filter(|output| output.success)?;
        match serde_json::from_slice(&output.stdout).ok()? {
            Answer::Ok(Report::Stills(found)) => middle_first(found.stills).iter().find_map(kept),
            Answer::Ok(_) | Answer::Err(_) => None,
        }
    }
}

fn middle_first(mut stills: Vec<Still>) -> Vec<Still> {
    let middle = stills.len() / 2;
    if let Some(through) = stills.get_mut(..=middle) {
        through.rotate_right(1);
    }
    stills
}

fn kept(still: &Still) -> Option<StillPicture> {
    let png = decode_base64(&still.png_base64)?;
    let decoded = decode_picture(&png, VerifiedImageFormat::Png, "This still").ok()?;
    still_picture(&decoded.image).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_still_comes_first_and_none_is_lost() {
        for count in 0..=4 {
            let at = |stills: &[Still]| stills.iter().map(|still| still.at_ms).collect::<Vec<_>>();
            let stills: Vec<_> = (0..count)
                .map(|at_ms| Still {
                    at_ms,
                    png_base64: String::new(),
                })
                .collect();
            let mut ordered = at(&middle_first(stills.clone()));
            assert_eq!(ordered.first(), (count > 0).then_some(&(count / 2)));
            ordered.sort_unstable();
            assert_eq!(ordered, at(&stills));
        }
    }

    #[test]
    fn every_refused_or_cancelled_picture_gets_one_final_answer() {
        let job = |turn| VideoJob {
            place: VideoPlace {
                thread: "thread".into(),
                turn,
                id: format!("picture-{turn}"),
            },
            path: PathBuf::from("/nonexistent/demo.png"),
            sight: Sight::default(),
            still: true,
        };
        let (wake, _heard) = UnixStream::pair().unwrap();
        for mut videos in [Videos::waking(None), Videos::waking(Some(wake))] {
            let count = MAX_WAITING_VIDEOS as u64 + 2;
            for turn in 0..count {
                videos.look_at(job(turn));
            }
            videos.cancel_all();
            let mut finished = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                for (place, news) in videos.take_news() {
                    assert!(matches!(news, VideoNews::Picture(None)));
                    finished.push(place.turn);
                }
                if videos.waiting.is_empty() {
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
            finished.sort_unstable();
            assert_eq!(finished, (0..count).collect::<Vec<_>>());
        }
    }

    #[test]
    fn no_more_videos_wait_than_the_limit_and_a_cancelled_one_still_has_its_place() {
        let (wake, _heard) = UnixStream::pair().unwrap();
        let mut videos = Videos::waking(Some(wake));
        videos.set_viewer(PathBuf::from("/nonexistent"), Duration::from_secs(1));
        for n in 0..MAX_WAITING_VIDEOS as u64 + 5 {
            videos.look_at(VideoJob {
                place: VideoPlace {
                    thread: format!("thread-{}", n % 2),
                    turn: n % 3,
                    id: format!("video-{n}"),
                },
                path: PathBuf::from("/nonexistent/demo.mp4"),
                sight: Sight::default(),
                still: true,
            });
        }
        assert_eq!(videos.waiting.len(), MAX_WAITING_VIDEOS);
        let wanted = |videos: &Videos, thread: &str, turn| {
            videos
                .waiting
                .iter()
                .filter(|entry| entry.place.thread == thread && entry.place.turn == turn && entry.wanted.is_some())
                .count()
        };
        videos.cancel("thread-0", Some(1));
        assert_eq!(wanted(&videos, "thread-0", 1), 0);
        assert!(wanted(&videos, "thread-0", 2) > 0 && wanted(&videos, "thread-1", 1) > 0);
        videos.cancel("thread-1", None);
        assert_eq!((0..3).map(|turn| wanted(&videos, "thread-1", turn)).sum::<usize>(), 0);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !videos.waiting.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            assert!(videos.take_news().is_empty());
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
