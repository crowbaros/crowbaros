// SPDX-License-Identifier: MIT
use crate::{
    media_worker::Source,
    mpv_ffi::{Player, State},
};
use async_channel::{Receiver, Sender, bounded};
use crowbar_actions::ffmpeg::trim::Frame;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub(crate) enum Control {
    Pause(bool),
    Seek(u64),
    Relative(i64),
    FrameStep(bool),
    SetVolume(f64),
    SetMute(bool),
    SetSpeed(f64),
    SetLoop(bool),
    AudioTrack(Option<u32>),
    SubtitleTrack(Option<u32>),
    AddSubtitle(crate::playback_state::SubtitleFile),
    Jump {
        ms: u64,
        serial: u64,
    },
    /// Shows one frame.
    Show(Frame),
    /// Ends playback before the frame at a time in microseconds, or with the file.
    EndBefore(Option<u64>),
}

impl Control {
    pub(crate) fn supersedes_jump(&self) -> bool {
        matches!(
            self,
            Self::Seek(_)
                | Self::Relative(_)
                | Self::FrameStep(_)
                | Self::Jump { .. }
                | Self::Show(..)
                | Self::Pause(false)
        )
    }
}

/// Commands on their way to the player. What makes an earlier one pointless takes its
/// place, so that where playback is to be, whether it plays and where it ends always
/// arrive, however long the player is held up. Of the others a few can wait.
#[derive(Default)]
struct Commands(Mutex<VecDeque<Control>>);

impl Commands {
    const WAITING: usize = 16;

    fn push(&self, command: Control) -> Result<(), String> {
        let places = |command: &Control| {
            matches!(
                command,
                Control::Seek(_) | Control::Show(..) | Control::Relative(_) | Control::FrameStep(_)
            )
        };
        let mut waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let always = match command {
            Control::Seek(_) | Control::Show(..) => {
                waiting.retain(|earlier| !places(earlier));
                true
            }
            Control::Pause(_) | Control::SetLoop(_) | Control::EndBefore(_) => {
                let kind = std::mem::discriminant(&command);
                waiting.retain(|earlier| std::mem::discriminant(earlier) != kind);
                true
            }
            _ => false,
        };
        if !always && waiting.len() >= Self::WAITING {
            return Err("Playback is busy. Try again.".into());
        }
        waiting.push_back(command);
        Ok(())
    }

    fn next(&self) -> Option<Control> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).pop_front()
    }
}

pub(crate) struct Update {
    pub(crate) source: Arc<Source>,
    pub(crate) state: State,
    pub(crate) completed_jump: u64,
    pub(crate) image: Option<Arc<gpui::RenderImage>>,
}

impl Update {
    fn reached(&self, before: u64, target: u64) -> bool {
        self.state.paused
            && self.state.restarts != before
            && self
                .state
                .position
                .and_then(crate::media_worker::milliseconds)
                .is_some_and(|at| at.abs_diff(target) <= self.source.info.seek_tolerance_ms())
    }

    fn new(
        source: Arc<Source>,
        mut state: State,
        image: Option<Arc<gpui::RenderImage>>,
        completed_jump: u64,
        end: Option<u64>,
    ) -> Self {
        let end = end
            .map(|micros| micros as f64 / 1_000_000.)
            .or_else(|| source.info.duration().map(|ms| ms as f64 / 1000.));
        if state.ended && end.is_some() {
            state.position = end;
        }
        Self {
            source,
            state,
            image,
            completed_jump,
        }
    }
}

pub(crate) type Updates = Receiver<Result<Update, String>>;
type ResultChannel<T> = Sender<Result<T, String>>;
type Strip = Vec<(u64, image::RgbaImage)>;
type Captured = Result<Vec<u8>, String>;

struct Capture {
    at: f64,
    deadline: Option<Instant>,
    reply: std::sync::mpsc::SyncSender<Captured>,
}

#[derive(Clone)]
pub(crate) struct Frames {
    captures: Sender<Capture>,
    previews: Sender<ResultChannel<Strip>>,
}

struct Readers {
    captures: Receiver<Capture>,
    previews: Receiver<ResultChannel<Strip>>,
}

impl Frames {
    fn new() -> (Self, Readers) {
        let (captures, images) = bounded(1);
        let (previews, strips) = bounded(1);
        (
            Self { captures, previews },
            Readers {
                captures: images,
                previews: strips,
            },
        )
    }

    pub(crate) fn capture(
        &self,
        at: f64,
        deadline: Option<Instant>,
    ) -> Result<std::sync::mpsc::Receiver<Captured>, String> {
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        self.captures
            .try_send(Capture { at, deadline, reply })
            .map_err(|error| match error {
                async_channel::TrySendError::Closed(_) => "The video closed.",
                async_channel::TrySendError::Full(_) => "Frame reader unavailable. Try again.",
            })?;
        Ok(rx)
    }

    pub(crate) fn preview(&self) -> Result<Receiver<Result<Strip, String>>, String> {
        let (tx, rx) = bounded(1);
        self.previews
            .try_send(tx)
            .map_err(|_| "Preview reader unavailable. Try again.")?;
        Ok(rx)
    }
}

impl Readers {
    fn capture(&self, source: &Source, stopped: &AtomicBool) {
        while let Ok(request) = self.captures.recv_blocking() {
            if stopped.load(Ordering::Acquire) {
                continue;
            }
            let result = match request.deadline {
                Some(end) => source.still(request.at, crowbar_ui::quote::MAX_EDGE, end, stopped),
                None => source.frame(request.at, stopped),
            };
            let _ = request.reply.try_send(result);
        }
    }

    fn preview(&self, source: &Source, stopped: &AtomicBool) {
        while let Ok(reply) = self.previews.recv_blocking() {
            if stopped.load(Ordering::Acquire) {
                continue;
            }
            let _ = reply.try_send(source.strip(stopped));
        }
    }
}

pub(crate) struct Playback {
    commands: Arc<Commands>,
    pub(crate) frames: Frames,
    cancel: Arc<AtomicBool>,
    owner: Option<JoinHandle<()>>,
}

impl Playback {
    pub(crate) fn start(path: PathBuf, muted: bool) -> Result<(Self, Updates), String> {
        let commands = Arc::<Commands>::default();
        let waiting = commands.clone();
        let (frames, requests) = Frames::new();
        let (tx, rx) = bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let owner = thread::Builder::new()
            .name("viewer-playback".into())
            .spawn(move || {
                let result = run(&path, muted, &waiting, requests, &tx, &stopped);
                if let Err(error) = result {
                    let _ = tx.force_send(Err(error));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok((
            Self {
                commands,
                frames,
                cancel,
                owner: Some(owner),
            },
            rx,
        ))
    }

    pub(crate) fn send(&self, command: Control) -> Result<(), String> {
        self.commands.push(command)?;
        if let Some(owner) = &self.owner {
            owner.thread().unpark();
        }
        Ok(())
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.frames.captures.close();
        self.frames.previews.close();
        if let Some(owner) = self.owner.take() {
            owner.thread().unpark();
            let _ = owner.join();
        }
    }
}

fn run(
    path: &Path,
    muted: bool,
    commands: &Commands,
    requests: Readers,
    tx: &ResultChannel<Update>,
    stopped: &AtomicBool,
) -> Result<(), String> {
    let source = Arc::new(Source::open(path, stopped)?);
    if stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let player = Player::open(&source, muted)?;
    thread::scope(|scope| {
        thread::Builder::new()
            .name("viewer-frames".into())
            .spawn_scoped(scope, || requests.capture(&source, stopped))
            .map_err(|e| e.to_string())?;
        let result = thread::Builder::new()
            .name("viewer-previews".into())
            .spawn_scoped(scope, || requests.preview(&source, stopped))
            .map_err(|e| e.to_string())
            .and_then(|_| play(player, &source, commands, tx, stopped));
        stopped.store(true, Ordering::Release);
        requests.captures.close();
        requests.previews.close();
        result
    })
}

fn play(
    mut player: Player,
    source: &Arc<Source>,
    commands: &Commands,
    tx: &ResultChannel<Update>,
    stopped: &AtomicBool,
) -> Result<(), String> {
    let mut state = State {
        paused: true,
        volume: 100.,
        speed: 1.,
        ..Default::default()
    };
    let mut image = None;
    let mut seek = None;
    let mut deferred = None;
    let mut pending_jump = None;
    let mut completed_jump = 0;
    let mut end = None;
    let mut deadline = Some(Instant::now() + Duration::from_secs(12));
    while !stopped.load(Ordering::Acquire) {
        let previous = state;
        player.events(&mut state)?;
        while let Some(cmd) = deferred.take().or_else(|| commands.next()) {
            if cmd.supersedes_jump() {
                pending_jump = None;
            }
            if matches!(cmd, Control::FrameStep(_))
                && seek.is_some_and(|(before, until)| before == state.restarts && Instant::now() < until)
            {
                deferred = Some(cmd);
                break;
            }
            if matches!(
                cmd,
                Control::Seek(_) | Control::Relative(_) | Control::Jump { .. } | Control::Show(..)
            ) {
                seek = Some((state.restarts, Instant::now() + Duration::from_secs(2)));
            }
            match cmd {
                Control::Pause(paused) => player.pause(paused)?,
                Control::Seek(ms) => player.seek(ms)?,
                Control::Relative(ms) => player.seek_relative(ms)?,
                Control::Show(frame) => player.show(frame, source.info.is_entered_late())?,
                Control::EndBefore(micros) => {
                    player.end_before(micros)?;
                    end = micros;
                }
                Control::FrameStep(forward) => player.frame_step(forward)?,
                Control::SetVolume(value) => player.volume(value, &state)?,
                Control::SetMute(muted) => player.mute(muted)?,
                Control::SetSpeed(value) => player.speed(value)?,
                Control::SetLoop(enabled) => player.loop_file(enabled)?,
                Control::AudioTrack(track) => player.select_audio(track)?,
                Control::SubtitleTrack(track) => player.select_subtitle(track)?,
                Control::AddSubtitle(subtitle) if !subtitle.is_regular_and_bounded() => {
                    state.subtitle_failures = state.subtitle_failures.wrapping_add(1);
                }
                Control::AddSubtitle(subtitle) => player.add_subtitle(subtitle.file, subtitle.demuxer)?,
                Control::Jump { ms, serial } => {
                    player.pause(true)?;
                    player.seek(ms)?;
                    pending_jump = Some((serial, state.restarts, ms));
                }
            }
        }
        player.events(&mut state)?;
        let frame = player.render()?;
        let changed = frame.is_some() || previous != state;
        if let Some(frame) = frame {
            image = crowbar_ui::render_image_from_rgba(frame.width(), frame.height(), frame.into_raw());
            player.events(&mut state)?;
        }
        if state.ready && state.position.is_some() && (source.info.video().is_none() || image.is_some()) {
            deadline = None;
            if changed {
                let mut update = Update::new(source.clone(), state, image.clone(), completed_jump, end);
                if let Some((serial, before, target)) = pending_jump
                    && update.reached(before, target)
                {
                    pending_jump = None;
                    completed_jump = serial;
                    update.completed_jump = serial;
                }
                if tx.force_send(Ok(update)).is_err() {
                    break;
                }
            }
            if let Some((before, until)) = seek
                && deferred.is_some()
            {
                if before == state.restarts {
                    thread::park_timeout(until.saturating_duration_since(Instant::now()));
                }
            } else {
                thread::park();
            }
        } else {
            if deadline.is_some_and(|end| Instant::now() >= end) {
                return Err("Could not start playback.".into());
            }
            thread::park_timeout(Duration::from_millis(50));
        }
    }
    Ok(())
}

pub(crate) fn is_media(path: &Path) -> bool {
    use crate::file_kind::{Kind, kind};
    matches!(kind(path), Kind::Video | Kind::Audio)
}

#[cfg(test)]
pub(crate) mod tests;
