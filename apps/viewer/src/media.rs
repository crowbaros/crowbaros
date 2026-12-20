// SPDX-License-Identifier: MIT
use crate::{
    media_worker::Source,
    mpv_ffi::{Player, State},
};
use async_channel::{Receiver, Sender, bounded};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) enum Control {
    Pause(bool),
    Seek(u64),
}

pub(crate) struct Update {
    pub(crate) source: Arc<Source>,
    pub(crate) state: State,
    pub(crate) image: Option<Arc<gpui::RenderImage>>,
}

impl Update {
    fn new(source: Arc<Source>, mut state: State, image: Option<Arc<gpui::RenderImage>>) -> Self {
        if state.ended
            && let Some(end) = source.info.duration()
        {
            state.position = Some(end as f64 / 1000.);
        }
        Self { source, state, image }
    }
}

pub(crate) type Updates = Receiver<Result<Update, String>>;
type ResultChannel<T> = Sender<Result<T, String>>;
type Strip = Vec<(u64, image::RgbaImage)>;

enum Work {
    Capture(f64, ResultChannel<Vec<u8>>),
    Preview(ResultChannel<Strip>),
}

#[derive(Clone)]
pub(crate) struct Frames(Sender<Work>);

impl Frames {
    pub(crate) fn capture(&self, at: f64) -> Result<Receiver<Result<Vec<u8>, String>>, String> {
        let (tx, rx) = bounded(1);
        self.0
            .try_send(Work::Capture(at, tx))
            .map_err(|_| "Frame reader unavailable. Try again.")?;
        Ok(rx)
    }

    pub(crate) fn preview(&self) -> Result<Receiver<Result<Strip, String>>, String> {
        let (tx, rx) = bounded(1);
        self.0
            .try_send(Work::Preview(tx))
            .map_err(|_| "Preview reader unavailable. Try again.")?;
        Ok(rx)
    }
}

pub(crate) struct Playback {
    control: Sender<Control>,
    pub(crate) frames: Frames,
    cancel: Arc<AtomicBool>,
    owner: Option<JoinHandle<()>>,
}

impl Playback {
    pub(crate) fn start(path: PathBuf) -> Result<(Self, Updates), String> {
        let (control, commands) = bounded(16);
        let (jobs, requests) = bounded(2);
        let (tx, rx) = bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let owner = thread::Builder::new()
            .name("viewer-playback".into())
            .spawn(move || {
                let result = run(&path, commands, requests, &tx, &stopped);
                if let Err(error) = result {
                    let _ = tx.force_send(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok((
            Self {
                control,
                frames: Frames(jobs),
                cancel,
                owner: Some(owner),
            },
            rx,
        ))
    }

    pub(crate) fn send(&self, command: Control) -> Result<(), String> {
        self.control
            .try_send(command)
            .map_err(|_| "Playback is busy. Try again.")?;
        if let Some(owner) = &self.owner {
            owner.thread().unpark();
        }
        Ok(())
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.frames.0.close();
        if let Some(owner) = self.owner.take() {
            owner.thread().unpark();
            let _ = owner.join();
        }
    }
}

fn run(
    path: &Path,
    commands: Receiver<Control>,
    requests: Receiver<Work>,
    tx: &ResultChannel<Update>,
    stopped: &AtomicBool,
) -> Result<(), String> {
    let source = Arc::new(Source::open(path, stopped)?);
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let player = Player::open(&source)?;
    thread::scope(|scope| {
        let reader = requests.clone();
        let input = source.clone();
        thread::Builder::new()
            .name("viewer-frames".into())
            .spawn_scoped(scope, move || {
                while let Ok(job) = reader.recv_blocking() {
                    if stopped.load(Ordering::Acquire) {
                        break;
                    }
                    match job {
                        Work::Capture(at, reply) => {
                            let _ = reply.try_send(input.frame(at, stopped));
                        }
                        Work::Preview(reply) => {
                            let _ = reply.try_send(input.strip(stopped));
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let result = play(player, &source, commands, tx, stopped);
        stopped.store(true, Ordering::Release);
        requests.close();
        result
    })
}

fn play(
    player: Player,
    source: &Arc<Source>,
    commands: Receiver<Control>,
    tx: &ResultChannel<Update>,
    stopped: &AtomicBool,
) -> Result<(), String> {
    let mut state = State {
        paused: true,
        ..Default::default()
    };
    let mut image = None;
    let deadline = Instant::now() + Duration::from_secs(12);
    while !stopped.load(Ordering::Acquire) {
        while let Ok(cmd) = commands.try_recv() {
            match cmd {
                Control::Pause(paused) => player.pause(paused)?,
                Control::Seek(ms) => player.seek(ms)?,
            }
        }
        let previous = state;
        player.events(&mut state)?;
        let frame = player.render()?;
        let changed = frame.is_some() || previous != state;
        if let Some(frame) = frame {
            image = crowbar_ui::render_image_from_rgba(frame.width(), frame.height(), frame.into_raw());
            player.events(&mut state)?;
        }
        if state.ready && state.position.is_some() && (source.info.video().is_none() || image.is_some()) {
            if changed
                && tx
                    .force_send(Ok(Update::new(source.clone(), state, image.clone())))
                    .is_err()
            {
                break;
            }
            thread::park();
        } else {
            if Instant::now() >= deadline {
                return Err("Could not start playback.".into());
            }
            thread::park_timeout(Duration::from_millis(50));
        }
    }
    Ok(())
}

pub(crate) fn is_media(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "3gp"
            | "aac"
            | "avi"
            | "flac"
            | "m4a"
            | "m4v"
            | "mka"
            | "mkv"
            | "mov"
            | "mp3"
            | "mp4"
            | "mpeg"
            | "mpg"
            | "m2ts"
            | "mts"
            | "oga"
            | "ogg"
            | "ogv"
            | "opus"
            | "ts"
            | "wav"
            | "webm"
            | "weba"
            | "wmv"
            | "wma"
            | "aif"
    )
}

#[cfg(test)]
pub(crate) mod tests;
