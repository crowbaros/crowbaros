// SPDX-License-Identifier: MIT
use crate::{
    app::Document,
    media::{Control, Frames, Playback, Update},
    media_desktop::{DesktopCommand, MediaActivity},
    media_worker::{decode, milliseconds},
    playback_state::{self, PlaybackState, Preferences, SubtitleFile},
    *,
};
use crowbar_actions::{
    ActionError, appearance::WallpaperTarget, ffmpeg::trim::Frame as VideoFrame, viewer::JumpRequest,
};
use crowbar_ui::quote::{self, QuoteRequest};
use std::fmt::Write;

pub(crate) const CONTROLS_HEIGHT: f32 = 44.;
pub(crate) const TIMELINE_HEIGHT: f32 = 12.;

pub(crate) struct Media {
    activity: MediaActivity,
    playback: Playback,
    latest: Update,
    jump_serial: u64,
    pending_jump: Option<JumpRequest>,
    strip: Option<Vec<(u64, Arc<RenderImage>)>>,
    state_store: playback_state::Writer,
    sibling_subtitles: Vec<SubtitleFile>,
    last_saved: u64,
    pending_resume: Option<u64>,
    restoring_volume: bool,
    stopped: bool,
    loop_enabled: bool,
    preferences: Preferences,
    subtitle_index: usize,
    audio_index: usize,
    title: String,
    kept: Option<(VideoFrame, VideoFrame)>,
    /// Whether the recording looped before only a part of it was kept.
    looped: bool,
    /// Whether a step back was taken since the last command that named a place.
    stepped_back: bool,
    /// The place that was last asked for, in milliseconds, and how often the player had
    /// found one before, until playback goes on from it.
    asked: Option<(u64, u64)>,
}

pub(crate) struct Frame {
    at: f64,
    reader: Frames,
}

impl Frame {
    fn png(self) -> Result<Vec<u8>, String> {
        self.reader
            .capture(self.at, None)?
            .recv()
            .map_err(|_| "The video closed.")?
    }

    pub(crate) fn quote_pixels(self) -> Result<image::RgbaImage, String> {
        use std::{
            sync::mpsc::RecvTimeoutError,
            time::{Duration, Instant},
        };
        let end = Instant::now() + Duration::from_secs(4);
        let capture = self.reader.capture(self.at, Some(end))?;
        let png = capture
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => "Could not capture the frame in time.",
                RecvTimeoutError::Disconnected => "The video closed.",
            })??;
        decode(&png)
    }

    pub(crate) fn pixels(self) -> Result<image::RgbaImage, String> {
        decode(&self.png()?)
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        self.persist(true);
    }
}

impl Media {
    pub(crate) fn retire(mut self, retired: &mut Vec<Arc<RenderImage>>) {
        retired.extend(self.latest.image.take());
        retired.extend(self.strip.take().into_iter().flatten().map(|(_, image)| image));
    }

    pub(crate) fn frame(&self) -> Option<Frame> {
        self.latest.image.as_ref()?;
        Some(Frame {
            at: self.latest.state.position?,
            reader: self.playback.frames.clone(),
        })
    }

    pub(crate) fn jump(&mut self, seconds: f64, request: JumpRequest) {
        let Some(ms) =
            milliseconds(seconds).filter(|&ms| self.latest.source.info.duration().is_none_or(|end| ms <= end))
        else {
            request.finish(Err(ActionError::invalid_input(
                "The requested time is past the end of this file.",
            )));
            return;
        };
        let serial = self.jump_serial + 1;
        match self.control(Control::Jump { ms, serial }) {
            Ok(()) => {
                self.jump_serial = serial;
                self.pending_jump = Some(request);
            }
            Err(error) => request.finish(Err(ActionError::unavailable(error))),
        }
    }

    pub(crate) fn source(&self) -> &Arc<media_worker::Source> {
        &self.latest.source
    }

    pub(crate) fn state(&self) -> mpv_ffi::State {
        self.latest.state
    }

    pub(crate) fn image(&self) -> Option<Arc<RenderImage>> {
        self.latest.image.clone()
    }

    #[cfg(test)]
    pub(crate) fn loops(&self) -> bool {
        self.loop_enabled
    }

    /// Small pictures along the whole of the video, once they are made.
    pub(crate) fn strip(&self) -> &[(u64, Arc<RenderImage>)] {
        self.strip.as_deref().unwrap_or_default()
    }

    pub(crate) fn playback_label(&self) -> &'static str {
        if self.latest.state.ended {
            "Replay"
        } else if self.latest.state.paused {
            "Play"
        } else {
            "Pause"
        }
    }

    pub(crate) fn ended(&self) -> bool {
        self.latest.state.ended
    }

    pub(crate) fn advancing(&self) -> bool {
        !self.stopped && (self.ended() || !self.latest.state.paused)
    }

    pub(crate) fn position(&self) -> u64 {
        self.latest.state.position.and_then(milliseconds).unwrap_or_default()
    }

    fn duration(&self) -> u64 {
        self.latest.source.info.duration().unwrap_or_default()
    }

    fn resume(&mut self, position: u64) {
        self.pending_resume = Some(position);
        self.last_saved = position;
        let _ = self.playback.send(Control::Seek(position));
    }

    fn checkpoint(&self) -> u64 {
        if self.stopped || self.ended() {
            0
        } else {
            self.pending_resume.unwrap_or_else(|| self.position())
        }
    }

    fn sync_desktop(&mut self) {
        self.activity.update(
            &self.title,
            self.duration(),
            if self.stopped { 0 } else { self.position() },
            self.latest.state.paused,
            self.stopped || self.ended(),
            self.latest.state.volume,
        );
    }

    fn persist(&mut self, force: bool) {
        let position = self.checkpoint();
        if force || position.abs_diff(self.last_saved) >= 5_000 || self.ended() {
            self.state_store
                .save(self.duration(), position, self.preferences.clone());
            self.last_saved = position;
        }
    }

    fn volume_changed(&mut self, update: &Update) -> bool {
        let before = self.latest.state;
        let state = update.state;
        let output_changed = before.channel_volume.is_some() != state.channel_volume.is_some();
        if let Some(level) = self.preferences.volume
            && (self.restoring_volume || (output_changed && before.at_volume(level)))
        {
            self.restoring_volume = !state.at_volume(level);
            return false;
        }
        (before.volume - state.volume).abs() >= 0.01
    }

    fn handle_desktop_command(&mut self, command: DesktopCommand) -> Option<bool> {
        let control = match command {
            DesktopCommand::PlayPause | DesktopCommand::Play if self.ended() => {
                let _ = self.control(Control::Seek(0));
                Control::Pause(false)
            }
            DesktopCommand::PlayPause => Control::Pause(!self.stopped && !self.latest.state.paused),
            DesktopCommand::Play => Control::Pause(false),
            DesktopCommand::Pause => Control::Pause(true),
            DesktopCommand::Stop => {
                if self.control(Control::Pause(true)).is_ok() && self.control(Control::Seek(0)).is_ok() {
                    self.stopped = true;
                    self.sync_desktop();
                    self.persist(true);
                }
                return None;
            }
            DesktopCommand::SetPosition(position) => Control::Seek(position),
            DesktopCommand::Next => return Some(true),
            DesktopCommand::Previous => return Some(false),
            DesktopCommand::Seek(offset_us) => {
                let offset_ms = offset_us / 1000;
                let position = i64::try_from(self.position()).unwrap_or(i64::MAX);
                let duration = i64::try_from(self.duration().saturating_sub(1)).unwrap_or(i64::MAX);
                Control::Seek(position.saturating_add(offset_ms).clamp(0, duration.max(0)) as u64)
            }
            DesktopCommand::SetVolume(value) => Control::SetVolume(value),
        };
        let _ = self.control(control);
        None
    }

    /// Plays and shows only the frames from one to another, or all again.
    pub(crate) fn keep_to(&mut self, kept: Option<(VideoFrame, VideoFrame)>) {
        if self.kept == kept {
            return;
        }
        if self.kept.is_none() {
            self.looped = self.loop_enabled;
            let _ = self.control(Control::SetLoop(false));
        }
        self.kept = kept;
        let _ = self.playback.send(Control::EndWith(kept.map(|(_, last)| last)));
        if kept.is_none() {
            let _ = self.control(Control::SetLoop(self.looped));
        }
    }

    /// Shows one frame of what is kept, and pauses there.
    pub(crate) fn show(&mut self, frame: VideoFrame) {
        let _ = self.control(Control::Pause(true));
        let _ = self.control(Control::Show(frame));
    }

    /// Goes back to the first kept frame when steps taken in haste went before it.
    fn return_to_kept(&mut self) {
        if let Some((first, _)) = self.kept
            && self.stepped_back
            && self.latest.state.paused
            && self.position() + 1 < first.start / 1000
        {
            let _ = self.control(Control::Show(first));
        }
    }

    /// The command that does what `command` asks without leaving what is kept, or
    /// `None` when that is nothing.
    fn within_kept(&self, command: Control) -> Option<Control> {
        let Some((first, last)) = self.kept else {
            return Some(command);
        };
        let at = self.position();
        match command {
            Control::Seek(ms) => Some(within(ms, first, last)),
            Control::Relative(ms) => Some(within(at.saturating_add_signed(ms), first, last)),
            Control::FrameStep(true) if self.ended() => None,
            Control::FrameStep(false) if at <= first.start.div_ceil(1000) => None,
            Control::SetLoop(true) => None,
            other => Some(other),
        }
    }

    pub(crate) fn control(&mut self, command: Control) -> Result<(), String> {
        let Some(command) = self.within_kept(command) else {
            return Ok(());
        };
        if let (Some((first, last)), Control::Pause(false)) = (self.kept, &command)
            && let Some(restart) = before_playing(
                self.asked.map_or_else(|| self.position(), |(ms, _)| ms),
                self.asked.is_none() && self.ended(),
                first,
                last,
            )
        {
            self.playback.send(restart)?;
        }
        self.playback.send(command.clone())?;
        if command.supersedes_jump()
            && let Some(request) = self.pending_jump.take()
        {
            request.finish(Err(ActionError::conflict(
                "Another playback command interrupted the jump.",
            )));
        }
        match command {
            Control::SetLoop(enabled) => self.loop_enabled = enabled,
            Control::Pause(false) => {
                self.stopped = false;
                self.asked = None;
            }
            Control::Seek(_)
            | Control::Relative(_)
            | Control::FrameStep(_)
            | Control::Jump { .. }
            | Control::Show(..) => {
                self.stepped_back = match command {
                    Control::FrameStep(forward) => self.stepped_back || !forward,
                    _ => false,
                };
                self.asked = match command {
                    Control::Seek(ms) => Some(ms),
                    Control::Show(frame) => Some(frame.start / 1000),
                    _ => None,
                }
                .map(|ms| (ms, self.latest.state.restarts));
                self.stopped = false;
                self.pending_resume = None;
            }
            Control::SetVolume(volume) => {
                self.restoring_volume = false;
                self.preferences.volume = Some(volume);
            }
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn chapter(&self, forward: bool) -> Control {
        let position = self.position();
        let chapters = &self.latest.source.info.chapters;
        let target = if forward {
            chapters
                .iter()
                .find_map(|c| milliseconds(c.start_time.parse().ok()?).filter(|&start| start > position))
        } else {
            chapters
                .iter()
                .rev()
                .find_map(|c| milliseconds(c.start_time.parse().ok()?).filter(|&start| start + 500 < position))
        };
        Control::Seek(target.unwrap_or(if forward { self.duration().saturating_sub(1) } else { 0 }))
    }
    pub(crate) fn volume(&self, increase: bool) -> Control {
        let delta = if increase { 5. } else { -5. };
        Control::SetVolume((self.latest.state.volume + delta).clamp(0., 150.))
    }
    pub(crate) fn speed(&self, change: i8) -> Control {
        let value = match change {
            -1 => self.latest.state.speed / 1.25,
            1 => self.latest.state.speed * 1.25,
            _ => 1.,
        };
        Control::SetSpeed(value.clamp(0.25, 4.))
    }
    fn subtitles(&self) -> impl Iterator<Item = (Control, Option<&str>)> {
        self.latest
            .source
            .info
            .text_subtitles()
            .map(|(id, stream)| {
                (
                    Control::SubtitleTrack(Some(id)),
                    media_worker::Info::stream_language(stream),
                )
            })
            .chain(
                self.sibling_subtitles
                    .iter()
                    .map(|subtitle| (Control::AddSubtitle(subtitle.clone()), subtitle.language.as_deref())),
            )
    }

    fn choose_tracks(&mut self) {
        let info = &self.latest.source.info;
        self.audio_index = playback_state::choose_language(
            info.audio_tracks().map(media_worker::Info::stream_language),
            self.preferences.audio_language.as_deref(),
        )
        .unwrap_or_else(|| info.default_audio());
        if info.audio_tracks().nth(self.audio_index).is_some() {
            let _ = self
                .playback
                .send(Control::AudioTrack(Some(self.audio_index as u32 + 1)));
        }
        self.choose_subtitles(playback_state::desktop_language().as_deref());
    }

    fn choose_subtitles(&mut self, desktop: Option<&str>) {
        let audio = self
            .latest
            .source
            .info
            .audio_tracks()
            .nth(self.audio_index)
            .and_then(media_worker::Info::stream_language)
            .and_then(playback_state::language_code);
        let automatic = desktop.filter(|lang| audio.as_deref().is_some_and(|actual| actual != *lang));
        let wanted = [self.preferences.subtitle_language.as_deref(), automatic]
            .into_iter()
            .find_map(|language| playback_state::choose_language(self.subtitles().map(|(_, tag)| tag), language));
        let selection = wanted.and_then(|index| self.subtitles().nth(index).map(|(ctrl, _)| (index, ctrl)));
        if let Some((index, control)) = selection {
            let _ = self.playback.send(control);
            self.subtitle_index = index + 1;
        } else if self.subtitle_index != 0 {
            let _ = self.playback.send(Control::SubtitleTrack(None));
            self.subtitle_index = 0;
        }
    }

    pub(crate) fn subtitle_notice(&self) -> Option<&'static str> {
        self.latest
            .source
            .info
            .bitmap_subtitles()
            .then_some("Bitmap subtitles are not supported in Viewer.")
    }

    pub(crate) fn request(&self, path: Option<&Path>) -> Result<QuoteRequest, String> {
        let mut request = quote::document("com.crowbaros.Viewer", path, None, None)?;
        let QuoteRequest::Submit { metadata, .. } = &mut request;
        metadata.timestamp_ms = Some(self.position());
        Ok(request)
    }

    pub(crate) fn boundary(&self, last: bool) -> Option<Control> {
        Some(Control::Seek(if last {
            self.latest.source.info.duration()?.saturating_sub(1)
        } else {
            0
        }))
    }

    pub(crate) fn step(&self, forward: bool) -> Control {
        let end = self.latest.source.info.duration().unwrap_or(u64::MAX).saturating_sub(1);
        let at = self.position();
        Control::Seek(if forward {
            at.saturating_add(5000).min(end)
        } else {
            at.saturating_sub(5000)
        })
    }

    pub(crate) fn freeze(&self) -> Result<(), String> {
        self.playback.send(Control::Pause(true))
    }
}

/// Where playing goes first when it is at `ms`: to the first of two frames, unless it is
/// between them and has not come to the end.
fn before_playing(ms: u64, ended: bool, first: VideoFrame, last: VideoFrame) -> Option<Control> {
    (ended || ms < first.start / 1000 || ms >= last.start / 1000).then_some(Control::Show(first))
}

/// A seek to `ms` that stays between two frames. A player shows the first frame from a
/// little before the time it is given, so near an end it is given the frame there.
fn within(ms: u64, first: VideoFrame, last: VideoFrame) -> Control {
    const EARLY: u64 = 5_000;
    let at = ms.saturating_mul(1000);
    if at >= last.start {
        Control::Show(last)
    } else if at <= first.start.saturating_add(EARLY) {
        Control::Show(first)
    } else {
        Control::Seek(ms)
    }
}

fn listen(commands: async_channel::Receiver<DesktopCommand>, cx: &mut Context<Viewer>) {
    cx.spawn(async move |this, cx| {
        while let Ok(command) = commands.recv().await {
            let _ = this.update(cx, |view, cx| {
                if trim::holds(view) {
                    return;
                }
                if let Some(Document::Media(media)) = &mut view.document
                    && media.activity.commands.same_channel(&commands)
                    && let Some(forward) = media.handle_desktop_command(command)
                {
                    view.step_file(forward, cx);
                }
            });
        }
    })
    .detach();
}

pub(crate) fn open(
    view: &mut Viewer,
    path: PathBuf,
    autoplay: bool,
    start: Option<u64>,
    finish: impl FnOnce(&mut Viewer, Result<(), String>, &mut Context<Viewer>) + 'static,
    cx: &mut Context<Viewer>,
) {
    let muted = view.media_muted;
    let (player, updates) = match Playback::start(path.clone(), muted) {
        Ok(pair) => pair,
        Err(error) => {
            finish(view, Err(error), cx);
            return;
        }
    };
    view.opening_media = Some(player);
    view.busy = true;
    cx.spawn(async move |this, cx| {
        let first = updates.recv().await.unwrap_or_else(|_| Err("Playback stopped.".into()));
        let first = cx
            .background_executor()
            .spawn(async move {
                let update = first?;
                let state_store = PlaybackState::open(&path);
                let subtitles = playback_state::sibling_subtitles(&path);
                update
                    .source
                    .target
                    .verify()
                    .map_err(|_| "The media file changed while opening.".to_owned())?;
                Ok::<_, String>((update, path, state_store, subtitles))
            })
            .await;
        let Ok(Some(generation)) = this.update(cx, |view, cx| {
            view.busy = false;
            let playback = view.opening_media.take()?;
            cx.notify();
            let (latest, media_path, mut state_store, sibling_subtitles) = match first {
                Err(error) => {
                    finish(view, Err(error), cx);
                    return None;
                }
                Ok(update) => update,
            };
            if muted != view.media_muted
                && let Err(error) = playback.send(Control::SetMute(view.media_muted))
            {
                finish(view, Err(error), cx);
                return None;
            }
            if let Some(ms) = start {
                if latest.source.info.duration().is_some_and(|end| ms > end) {
                    finish(view, Err("The requested time is past the end of this file.".into()), cx);
                    return None;
                }
                if let Err(error) = playback.send(Control::Seek(ms)) {
                    finish(view, Err(error), cx);
                    return None;
                }
            }
            let previous_player = if let Some(Document::Media(current)) = &view.document {
                state_store.continuing(&current.state_store, current.checkpoint(), &current.preferences);
                Some(current.activity.clone())
            } else {
                None
            };
            let preferences = state_store.preferences().clone();
            view.replace_document(media_path.clone(), latest.source.target.clone());
            finish(view, Ok(()), cx);
            let resume = latest
                .source
                .info
                .duration()
                .and_then(|duration| state_store.resume_ms(duration));
            let title = media_path.file_name().and_then(|name| name.to_str()).unwrap_or("Media");
            let next = view.can_step_file(true);
            let previous = view.can_step_file(false);
            let activity = if let Some(mut activity) = previous_player {
                activity.change_track(next, previous);
                activity
            } else {
                let activity = MediaActivity::start(title, next, previous);
                listen(activity.commands.clone(), cx);
                activity
            };
            let mut media = Media {
                playback,
                latest,
                jump_serial: 0,
                pending_jump: None,
                strip: None,
                state_store: state_store.writer(),
                sibling_subtitles,
                last_saved: 0,
                pending_resume: start,
                restoring_volume: preferences.volume.is_some(),
                stopped: false,
                loop_enabled: false,
                preferences,
                subtitle_index: 0,
                audio_index: 0,
                title: title.to_owned(),
                activity,
                kept: None,
                looped: false,
                stepped_back: false,
                asked: None,
            };
            media.sync_desktop();
            if let Some(volume) = media.preferences.volume {
                let _ = media.playback.send(Control::SetVolume(volume));
            }
            if start.is_none()
                && let Some(position) = resume
            {
                media.resume(position);
            }
            media.choose_tracks();
            if autoplay {
                let _ = media.control(Control::Pause(false));
            }
            view.document = Some(Document::Media(Box::new(media)));
            view.inspector = false;
            if view.opening_trim {
                trim::begin(view, cx);
            }
            Some(view.generation)
        }) else {
            return;
        };
        loop {
            let result = updates.recv().await.unwrap_or_else(|_| Err("Playback stopped.".into()));
            if !this
                .update(cx, |view, cx| {
                    if view.generation != generation {
                        return false;
                    }
                    let Some(Document::Media(media)) = &mut view.document else {
                        return false;
                    };
                    cx.notify();
                    match result {
                        Ok(latest) => {
                            if let Some(old) = media.latest.image.take()
                                && !latest.image.as_ref().is_some_and(|image| Arc::ptr_eq(image, &old))
                            {
                                cx.drop_image(old, None);
                            }
                            let volume_changed = media.volume_changed(&latest);
                            let before = media.latest.state;
                            let state = latest.state;
                            media.latest = latest;
                            media.return_to_kept();
                            if (state.ended || !state.paused)
                                && media.asked.is_some_and(|(_, before)| before != state.restarts)
                            {
                                media.asked = None;
                            }
                            if media.pending_resume.is_some_and(|target| media.position() >= target) {
                                media.pending_resume = None;
                            }
                            media.sync_desktop();
                            if state.restarts != before.restarts {
                                media.activity.seeked();
                            }
                            media.persist(false);
                            if media.latest.completed_jump == media.jump_serial
                                && let Some(request) = media.pending_jump.take()
                            {
                                request.finish(Ok(()));
                            }
                            if state.subtitle_failures != before.subtitle_failures {
                                view.report("Could not load this subtitle file.", cx);
                            } else if before.muted != state.muted || volume_changed {
                                if state.muted {
                                    view.flash("Muted", cx);
                                } else {
                                    view.flash(format!("Volume {:.0}%", state.volume), cx);
                                }
                            } else if (before.speed - state.speed).abs() >= 0.001 {
                                view.flash(format!("Speed {:.2}×", state.speed), cx);
                            }
                            true
                        }
                        Err(error) => {
                            view.playback_failed(error, cx);
                            false
                        }
                    }
                })
                .unwrap_or(false)
            {
                break;
            }
        }
    })
    .detach();
}

pub(crate) fn control(view: &mut Viewer, command: Control, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &mut view.document
        && let Err(error) = media.control(command)
    {
        view.report(error, cx);
        cx.notify();
    }
}

pub(crate) fn seek_tenth(view: &mut Viewer, tenth: u8, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &view.document {
        control(view, Control::Seek(media.duration() * u64::from(tenth) / 10), cx);
    }
}

pub(crate) fn seek_relative(view: &mut Viewer, ms: i64, cx: &mut Context<Viewer>) {
    control(view, Control::Relative(ms), cx);
}

fn adjust(view: &mut Viewer, cx: &mut Context<Viewer>, command: impl FnOnce(&Media) -> Control) {
    if let Some(Document::Media(media)) = &view.document {
        let request = command(media);
        control(view, request, cx);
    }
}

pub(crate) fn frame(view: &mut Viewer, forward: bool, cx: &mut Context<Viewer>) {
    control(view, Control::FrameStep(forward), cx);
}

pub(crate) fn chapter(view: &mut Viewer, forward: bool, cx: &mut Context<Viewer>) {
    adjust(view, cx, |media| media.chapter(forward));
}

pub(crate) fn volume(view: &mut Viewer, increase: bool, cx: &mut Context<Viewer>) {
    adjust(view, cx, |media| media.volume(increase));
}

pub(crate) fn speed(view: &mut Viewer, change: i8, cx: &mut Context<Viewer>) {
    adjust(view, cx, |media| media.speed(change));
}

pub(crate) fn mute(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &mut view.document {
        let muted = !view.media_muted;
        match media.control(Control::SetMute(muted)) {
            Ok(()) => view.media_muted = muted,
            Err(error) => view.report(error, cx),
        }
    }
}

pub(crate) fn loop_playback(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &mut view.document {
        let enabled = !media.loop_enabled;
        let message = match media.control(Control::SetLoop(enabled)) {
            Ok(()) if enabled => "Looping enabled.".into(),
            Ok(()) => "Looping disabled.".into(),
            Err(error) => error,
        };
        view.report(message, cx);
        cx.notify();
    }
}
pub(crate) fn cycle_subtitle(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &mut view.document {
        if media.subtitles().next().is_none() {
            view.report("No subtitles available.", cx);
            cx.notify();
            return;
        }
        let next = media
            .subtitles()
            .nth(media.subtitle_index)
            .map(|(command, tag)| (command, tag.and_then(playback_state::language_code)));
        let (command, language, index) = match next {
            Some((command, language)) => (command, language, media.subtitle_index + 1),
            None => (Control::SubtitleTrack(None), None, 0),
        };
        let message = match media.control(command) {
            Ok(()) => {
                media.subtitle_index = index;
                media.preferences.subtitle_language = language;
                if index == 0 {
                    "Subtitles off.".into()
                } else {
                    format!(
                        "Subtitles {index} · {}",
                        media
                            .preferences
                            .subtitle_language
                            .as_deref()
                            .unwrap_or("Unknown language")
                    )
                }
            }
            Err(error) => error,
        };
        view.report(message, cx);
        cx.notify();
    }
}

pub(crate) fn cycle_audio(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &mut view.document {
        let count = media.latest.source.info.audio_tracks().count();
        if count < 2 {
            view.report("No other audio tracks.", cx);
            cx.notify();
            return;
        }
        let index = (media.audio_index + 1) % count;
        let message = match media.control(Control::AudioTrack(Some(index as u32 + 1))) {
            Ok(()) => {
                media.audio_index = index;
                media.preferences.audio_language = media
                    .latest
                    .source
                    .info
                    .audio_tracks()
                    .nth(index)
                    .and_then(media_worker::Info::stream_language)
                    .and_then(playback_state::language_code);
                media.choose_subtitles(playback_state::desktop_language().as_deref());
                format!(
                    "Audio {} · {}",
                    index + 1,
                    media
                        .preferences
                        .audio_language
                        .as_deref()
                        .unwrap_or("Unknown language")
                )
            }
            Err(error) => error,
        };
        view.report(message, cx);
        cx.notify();
    }
}

pub(crate) fn toggle(view: &mut Viewer, cx: &mut Context<Viewer>) {
    if let Some(Document::Media(media)) = &view.document {
        let state = media.latest.state;
        if state.ended {
            control(view, Control::Seek(0), cx);
        }
        control(view, Control::Pause(!state.paused && !state.ended), cx);
    }
}

pub(crate) fn capture(
    view: &mut Viewer,
    pin: Option<(WallpaperTarget, crowbar_theme::wallpaper::Status)>,
    cx: &mut Context<Viewer>,
) {
    if view.busy || view.prompt.is_some() {
        return;
    }
    let Some(Document::Media(media)) = &view.document else {
        return;
    };
    let Some(frame) = media.frame() else { return };
    view.busy = true;
    view.report("Capturing frame…", cx);
    cx.notify();
    let cancelled = view.output_job.token();
    let task = cx.background_executor().spawn(async move {
        if let Some((target, status)) = pin {
            let pixels = frame.pixels()?;
            wallpaper::change(target, status, Some(wallpaper::Photo::Frame(&pixels)), &cancelled)?;
            Ok::<_, String>(None)
        } else {
            frame.png().map(Some)
        }
    });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            s.busy = false;
            let message = match result {
                Ok(Some(bytes)) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes)));
                    "Frame copied.".into()
                }
                Ok(None) => match pin {
                    Some((WallpaperTarget::Lock, _)) => "Pinned to the lock screen.".into(),
                    _ => "Frame pinned across themes.".into(),
                },
                Err(error) => error,
            };
            s.report(message, cx);
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn previews(view: &mut Viewer, cx: &mut Context<Viewer>) {
    let Some(Document::Media(media)) = &mut view.document else {
        return;
    };
    if media.strip.is_some() || media.latest.image.is_none() {
        return;
    }
    let generation = view.generation;
    let pending = media.playback.frames.preview();
    media.strip = Some(Vec::new());
    cx.spawn(async move |this, cx| {
        let result = match pending {
            Ok(rx) => rx.recv().await.unwrap_or_else(|_| Err("Preview cancelled.".into())),
            Err(error) => Err(error),
        };
        let _ = this.update(cx, |s, cx| {
            if s.generation == generation
                && let Some(Document::Media(media)) = &mut s.document
            {
                match result {
                    Ok(frames) => {
                        media.strip = Some(
                            frames
                                .into_iter()
                                .filter_map(|(at, pixels)| {
                                    Some((
                                        at,
                                        crowbar_ui::render_image_from_rgba(
                                            pixels.width(),
                                            pixels.height(),
                                            pixels.into_raw(),
                                        )?,
                                    ))
                                })
                                .collect(),
                        );
                    }
                    Err(error) => {
                        media.strip = None;
                        s.report(error, cx);
                    }
                }
                cx.notify();
            }
        });
    })
    .detach();
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}:{:02}", ms / 3600000, ms / 60000 % 60, ms / 1000 % 60)
}

fn scrub_position(x: f32, width: f32, duration: u64) -> u64 {
    let ratio = (x / width.max(1.)).clamp(0., 1.);
    (duration as f64 * f64::from(ratio)).round() as u64
}

fn timeline_fraction(at: u64, duration: u64) -> f32 {
    at.min(duration) as f32 / duration.max(1) as f32
}

pub(crate) fn surface(view: &Viewer, media: &Media, w: &Window, cx: &mut Context<Viewer>) -> AnyElement {
    let p = view.palette;
    let info = &media.latest.source.info;
    let state = media.latest.state;
    let mut position = clock(media.position());
    if let Some(duration) = info.duration() {
        let _ = write!(position, " / {}", clock(duration));
    }
    let center = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|s, e: &MouseDownEvent, w, cx| {
                s.focus.focus(w, cx);
                if e.click_count == 2 {
                    s.toggle_fullscreen(w, cx);
                }
            }),
        )
        .on_mouse_down(MouseButton::Right, cx.listener(Viewer::shown_pointer))
        .child(if let Some(image) = &media.latest.image {
            img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            div()
                .font_weight(p.interface.emphasis())
                .text_size(p.interface.px(20.))
                .child("Audio")
                .into_any_element()
        });
    let duration = info.duration().unwrap_or_default();
    let progress = timeline_fraction(media.position(), duration);
    let preview = view.scrub_at.and_then(|at| {
        media
            .strip
            .as_ref()?
            .iter()
            .min_by_key(|(sample, _)| sample.abs_diff(at))
            .map(|(_, image)| image.clone())
    });
    let timeline_hover = view.timeline_hover;
    let bounds = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
    let paint = bounds.clone();
    let locate = move |x: Pixels| {
        let line = bounds.get()?;
        Some(scrub_position(
            f32::from(x - line.origin.x),
            f32::from(line.size.width),
            duration,
        ))
    };
    let click = locate.clone();
    let preview_progress = timeline_fraction(view.scrub_at.unwrap_or_default(), duration);
    let timeline = render::slider(
        div().id("timeline"),
        media.position() as f64,
        duration as f64,
        1000.,
        cx,
        |view, at, cx| control(view, Control::Seek(at.round() as u64), cx),
    )
    .track_focus(&view.slider_focus)
    .debug_selector(|| "Playback timeline".into())
    .relative()
    .aria_label("Playback position")
    .aria_keyshortcuts("F6 ArrowLeft ArrowRight Shift+ArrowLeft Shift+ArrowRight")
    .aria_value(clock(media.position()))
    .h(px(if timeline_hover { 32. } else { TIMELINE_HEIGHT }))
    .w_full()
    .bg(rgb(p.line))
    .child(
        canvas(move |b, _, _| paint.set(Some(b)), |_, (), _, _| ())
            .absolute()
            .inset_0(),
    )
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |viewer, event: &MouseDownEvent, w, cx| {
            if let Some(at) = click(event.position.x) {
                viewer.slider_focus.focus(w, cx);
                control(viewer, Control::Seek(at), cx);
                viewer.scrub_at = Some(at);
                cx.notify();
            }
        }),
    )
    .on_mouse_move(cx.listener(move |viewer, event: &MouseMoveEvent, _, cx| {
        viewer.timeline_hover = true;
        viewer.scrub_at = locate(event.position.x);
        previews(viewer, cx);
        cx.notify();
    }))
    .on_hover(cx.listener(|viewer, inside: &bool, _, cx| {
        if !*inside {
            viewer.timeline_hover = false;
            viewer.scrub_at = None;
            cx.notify();
        }
    }))
    .on_mouse_exit(cx.listener(|viewer, _, _, cx| {
        viewer.timeline_hover = false;
        viewer.scrub_at = None;
        cx.notify();
    }))
    .child(div().h_full().w(relative(progress)).bg(rgb(p.accent)))
    .children(info.chapters.iter().enumerate().filter_map(|(i, chapter)| {
        let at = milliseconds(chapter.start_time.parse().ok()?)?;
        let ratio = timeline_fraction(at, duration);
        Some(
            div()
                .id(("chapter", i))
                .debug_selector(move || format!("Chapter tick {i}"))
                .absolute()
                .top_0()
                .left(relative(ratio))
                .ml(px(-2. * ratio))
                .w(px(2.))
                .h_full()
                .bg(rgb(p.text)),
        )
    }))
    .when(view.slider_focus.is_focused(w), |timeline| {
        timeline.child(
            div()
                .absolute()
                .inset_0()
                .border_2()
                .border_dashed()
                .border_color(rgb(p.focus)),
        )
    })
    .when_some(preview, |timeline, image| {
        let clearance = if state.subtitle.is_some() {
            (0.15 * f32::from(w.viewport_size().height)).clamp(36., 180.)
        } else {
            36.
        };
        timeline.child(
            div()
                .absolute()
                .bottom(px(clearance))
                .left(relative(preview_progress))
                .ml(px(-144. * preview_progress))
                .w(px(144.))
                .min_h(px(112.))
                .flex()
                .flex_col()
                .items_center()
                .text_size(p.mono.px(12.))
                .bg(rgb(p.surface))
                .p(px(4.))
                .child(img(image).w_full().h(px(86.)).object_fit(ObjectFit::Contain))
                .child(clock(view.scrub_at.unwrap_or_default())),
        )
    });
    let controls = div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .w_full()
        .h(p.grow(CONTROLS_HEIGHT))
        .flex_shrink_0()
        .child(
            view.button("back-five", "Back 5 s", Previous, true, w)
                .aria_keyshortcuts("ArrowLeft"),
        )
        .child(
            view.button("play", media.playback_label(), TogglePlayback, true, w)
                .aria_keyshortcuts("Space"),
        )
        .child(
            view.button("ahead-five", "Forward 5 s", Next, true, w)
                .aria_keyshortcuts("ArrowRight"),
        )
        .child(
            div()
                .id("playback-time")
                .role(Role::Status)
                .aria_label(position.clone())
                .font(p.mono.font())
                .text_size(p.mono.px(12.))
                .child(position),
        )
        .child(
            view.button(
                "mute",
                if state.muted {
                    "Muted".to_owned()
                } else {
                    format!("{:.0}%", state.volume)
                },
                ToggleMute,
                true,
                w,
            )
            .aria_label(if state.muted {
                "Unmute".to_string()
            } else {
                format!("Mute · {:.0}%", state.volume)
            })
            .aria_keyshortcuts("M"),
        );
    let stage = div()
        .on_scroll(cx.listener(|viewer, event: &gpui::ScrollEvent, _, cx| {
            let delta = event.delta.pixel_delta(px(40.));
            let vertical = f32::from(delta.y);
            if vertical.abs() > f32::from(delta.x).abs()
                && let Some(Document::Media(media)) = &mut viewer.document
            {
                let value = media.latest.state.volume + f64::from(vertical.clamp(-40., 40.)) / 8.;
                control(viewer, Control::SetVolume(value.clamp(0., 150.)), cx);
                cx.stop_propagation();
            }
        }))
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(center)
        .when(view.layers().chrome_shown(), |stage| {
            stage.child(timeline).child(controls)
        });
    div()
        .key_context("ViewerMedia")
        .flex()
        .size_full()
        .child(stage)
        .when(view.inspector && view.layers().chrome_shown(), |row| {
            let mut panel = div()
                .id("media-tools")
                .w(px(264.))
                .h_full()
                .overflow_y_scroll()
                .flex_shrink_0()
                .bg(rgb(p.surface))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.));
            if media.latest.image.is_some() {
                panel = panel
                    .child(div().font_weight(p.interface.emphasis()).child("Frame tools"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(4.))
                            .child(
                                view.button("save-frame", "Save frame…", SaveCopy, !view.busy, w)
                                    .aria_keyshortcuts("Control+S"),
                            )
                            .child(
                                view.button("copy-frame", "Copy frame", CopyImage, !view.busy, w)
                                    .aria_keyshortcuts("Control+C"),
                            )
                            .children(wallpaper::pin_tools(view, w))
                            .child(
                                view.button(
                                    "frame-theme",
                                    "Create theme in Theme Studio",
                                    CreateTheme,
                                    !view.busy,
                                    w,
                                )
                                .aria_keyshortcuts("Control+Shift+P"),
                            )
                            .children(wallpaper::follow_tools(view, w)),
                    );
                if let Some(strip) = &media.strip {
                    panel = panel.children(strip.iter().enumerate().map(|(i, (at, image))| {
                        let time = *at;
                        crowbar_ui::button(
                            ("preview", i),
                            None,
                            clock(time),
                            p,
                            w,
                            crowbar_ui::ButtonVariant::Ghost,
                            true,
                        )
                        .aria_label(format!("Preview {} · {}", i + 1, clock(time)))
                        .h(px(60.))
                        .flex_shrink_0()
                        .gap(px(8.))
                        .child(img(image.clone()).w(px(88.)).h(px(56.)).object_fit(ObjectFit::Contain))
                        .on_click(cx.listener(move |view, _, _, cx| control(view, Control::Seek(time), cx)))
                    }));
                }
            }
            panel = panel
                .child(div().pt(px(8.)).font_weight(p.interface.emphasis()).child("Playback"))
                .child(div().child(format!("Speed {:.2}×", state.speed)))
                .child(
                    view.button(
                        "loop-playback",
                        if media.loop_enabled { "Stop looping" } else { "Loop" },
                        ToggleLoop,
                        true,
                        w,
                    )
                    .aria_keyshortcuts("R"),
                )
                .child(div().pt(px(8.)).font_weight(p.interface.emphasis()).child("Tracks"))
                .when(info.audio_tracks().count() > 1, |panel| {
                    panel.child(
                        view.button(
                            "audio-track",
                            format!("Audio track {}", media.audio_index + 1),
                            CycleAudio,
                            true,
                            w,
                        )
                        .aria_keyshortcuts("A"),
                    )
                })
                .when(media.subtitles().next().is_some(), |panel| {
                    let label = if media.subtitle_index == 0 {
                        "Subtitles off".to_owned()
                    } else {
                        format!("Subtitles {}", media.subtitle_index)
                    };
                    panel.child(
                        view.button("subtitle-track", label, CycleSubtitle, true, w)
                            .aria_keyshortcuts("C"),
                    )
                })
                .when_some(media.subtitle_notice(), |panel, notice| {
                    panel.child(div().text_color(rgb(p.warning)).child(notice))
                })
                .children(info.streams.iter().map(|s| {
                    div().child(format!(
                        "{} · {}{}",
                        s.codec_type,
                        s.codec_name.as_deref().unwrap_or("Unknown"),
                        media_worker::Info::stream_language(s)
                            .and_then(playback_state::language_code)
                            .map_or_else(String::new, |lang| format!(" · {lang}"))
                    ))
                }));
            if !info.chapters.is_empty() {
                panel = panel
                    .child(div().pt(px(8.)).font_weight(p.interface.emphasis()).child("Chapters"))
                    .children(info.chapters.iter().enumerate().filter_map(|(index, chapter)| {
                        let at = milliseconds(chapter.start_time.parse().ok()?)?;
                        let label = format!("{}  {}", clock(at), chapter.tags.title.as_deref().unwrap_or("Untitled"));
                        Some(
                            crowbar_ui::button(
                                ("chapter-link", index),
                                None,
                                label,
                                p,
                                w,
                                crowbar_ui::ButtonVariant::Ghost,
                                true,
                            )
                            .aria_label(format!(
                                "Chapter {} · {} · {}",
                                index + 1,
                                clock(at),
                                chapter.tags.title.as_deref().unwrap_or("Untitled")
                            ))
                            .flex_shrink_0()
                            .on_click(cx.listener(move |view, _, _, cx| control(view, Control::Seek(at), cx))),
                        )
                    }));
            }
            row.child(panel)
        })
        .into_any_element()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::time::{Duration, Instant};

    pub(crate) const SOON: Duration = Duration::from_secs(20);

    pub(crate) fn in_player_session() -> bool {
        let thread = std::thread::current();
        let test = thread.name().expect("a named test");
        if let Ok(child) = std::env::var("VIEWER_ISOLATED_PLAYER") {
            assert_eq!(child, test);
            return true;
        }
        let root = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut child = if std::env::var("CROWBAR_HOST_BUS_TESTS").as_deref() == Ok("1") {
            let mut command = std::process::Command::new("/usr/bin/dbus-run-session");
            command.arg("--").arg(exe);
            command
        } else {
            std::process::Command::new(exe)
        };
        let result = child
            .args(["--exact", test])
            .env_clear()
            .env("VIEWER_ISOLATED_PLAYER", test)
            .env("LANG", "en_US.UTF-8")
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", root.path())
            .env("XDG_STATE_HOME", root.path())
            .env("XDG_RUNTIME_DIR", root.path())
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("CROWBAR_ACTIONS_SOCKET", "")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("test result: ok. 1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&result.stderr)
        );
        false
    }

    /// Tells the view that the player is paused at `ms`, as it hears from the player.
    pub(crate) fn hear_of(media: &mut Media, ms: u64) {
        media.latest.state.position = Some(ms as f64 / 1000.);
        media.latest.state.paused = true;
        media.return_to_kept();
    }

    /// A seek to a time shows the first frame from 5 ms before it, so one to where the first
    /// frame begins would show a frame that was cut.
    #[test]
    fn playing_and_seeks_to_an_end_go_to_the_frame_itself() {
        let frame = |n: u64| VideoFrame {
            before: n.saturating_sub(1) * 2_083,
            start: n * 2_083,
            end: (n + 1) * 2_083,
            key: false,
            enter: 0,
        };
        let (first, last) = (frame(48), frame(150));
        let shows = |control: Option<Control>, wanted: VideoFrame| matches!(control, Some(Control::Show(frame)) if frame == wanted);
        for (ms, ended) in [(0, false), (98, false), (200, true), (312, false), (400, false)] {
            assert!(shows(before_playing(ms, ended, first, last), first), "from {ms} ms");
        }
        assert!(before_playing(100, false, first, last).is_none() && before_playing(200, false, first, last).is_none());
        for ms in [0, 99, 100, 104] {
            assert!(shows(Some(within(ms, first, last)), first), "to {ms} ms");
        }
        for ms in [313, 400, u64::MAX] {
            assert!(shows(Some(within(ms, first, last)), last), "to {ms} ms");
        }
        assert!(matches!(within(200, first, last), Control::Seek(200)));
    }

    #[gpui::test]
    fn a_broken_next_file_closes_playback_and_keeps_the_playlist(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let clip = media::tests::fixture(dir.path(), "mp4");
        let broken = dir.path().join("broken.mp4");
        std::fs::write(&broken, b"corrupt").unwrap();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([clip, broken], w, cx));
        let wait = |win: &mut gpui::VisualTestContext, ready: fn(&Viewer) -> bool| {
            let start = Instant::now();
            loop {
                win.run_until_parked();
                if win.update(|_, cx| !viewer.read(cx).busy && ready(viewer.read(cx))) {
                    return;
                }
                assert!(start.elapsed() < SOON);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(win, |s| matches!(s.document, Some(Document::Media(_))));
        win.simulate_keystrokes("space");
        wait(
            win,
            |s| matches!(&s.document, Some(Document::Media(m)) if !m.latest.state.paused && m.position() > 0),
        );
        let frame = win.update(|_, cx| {
            let Some(Document::Media(media)) = &viewer.read(cx).document else {
                panic!()
            };
            media.frame().unwrap()
        });
        win.simulate_keystrokes("alt-right");
        wait(win, |s| s.grid.visible);
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.document.is_none() && s.path.is_none() && s.position().is_none());
            assert!(s.status.contains("Could not open this file"));
        });
        assert_eq!(frame.quote_pixels().unwrap_err(), "The video closed.");
        win.simulate_keystrokes("left enter");
        wait(
            win,
            |s| matches!(&s.document, Some(Document::Media(m)) if m.latest.state.paused),
        );
    }

    #[gpui::test]
    fn a_failed_player_cannot_discard_its_pending_replacement(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let first = media::tests::fixture(dir.path(), "mp4");
        let second = media::tests::fixture(dir.path(), "wav");
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([first], w, cx));
        let wait = |win: &mut gpui::VisualTestContext| {
            let deadline = Instant::now() + SOON;
            loop {
                win.run_until_parked();
                if win.update(|_, cx| !viewer.read(cx).busy) {
                    return;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(win);
        win.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                assert!(matches!(s.document, Some(Document::Media(_))));
                open(s, second.clone(), false, None, |_, result, _| result.unwrap(), cx);
                s.playback_failed("Playback stopped.".into(), cx);
            });
        });
        wait(win);
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert_eq!(s.path.as_ref(), Some(&second));
            assert!(matches!(&s.document, Some(Document::Media(m)) if m.latest.state.paused));
        });
    }

    #[gpui::test]
    fn standalone_audio_seeks_to_its_bounds_and_ignores_markup(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.wav");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=12"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path), w, cx));
        for (key, expected) in [(None, 0), (Some("end"), 12_000), (Some("home"), 0)] {
            if let Some(key) = key {
                win.simulate_keystrokes(key);
            }
            let start = Instant::now();
            loop {
                win.run_until_parked();
                let position = win.update(|_, cx| match &viewer.read(cx).document {
                    Some(Document::Media(media)) => Some(media.position()),
                    _ => None,
                });
                if position.is_some_and(|ms| ms.abs_diff(expected) < 150) {
                    break;
                }
                assert!(start.elapsed() < SOON, "{key:?} at {position:?}, expected {expected}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        win.simulate_keystrokes("space");
        let wait = |win: &mut gpui::VisualTestContext, elapsed| {
            let start = Instant::now();
            loop {
                win.run_until_parked();
                if win.update(|_, cx| {
                    matches!(&viewer.read(cx).document, Some(Document::Media(media))
                        if !media.latest.state.paused && media.position() > elapsed)
                }) {
                    break;
                }
                assert!(start.elapsed() < SOON);
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(win, 0);
        win.simulate_keystrokes("tab ctrl-e");
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.markup.is_none());
            assert_eq!(s.hud.text(), Some("Audio has no video frame to mark up."));
        });
        wait(win, 350);
    }

    fn recording(root: &Path) -> PathBuf {
        let long = root.join("long.wav");
        assert!(
            std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=8000:cl=mono:d=302"
                ])
                .arg(&long)
                .status()
                .unwrap()
                .success()
        );
        long
    }

    #[gpui::test]
    fn repeating_a_track_keeps_the_desktop_player_and_its_unsaved_position(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let path = recording(dir.path());
        let preferences = Preferences {
            volume: Some(40.),
            ..Default::default()
        };
        let writer = PlaybackState::open(&path).writer();
        writer.save(302_000, 0, preferences.clone());
        drop(writer);
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([path.clone(), path.clone()], w, cx));
        let wait = |win: &mut gpui::VisualTestContext, generation, position| {
            let start = Instant::now();
            loop {
                win.run_until_parked();
                if let Some(pair) = win.update(|_, cx| {
                    let view = viewer.read(cx);
                    let Some(Document::Media(media)) = &view.document else {
                        return None;
                    };
                    (view.generation >= generation
                        && !view.busy
                        && media.position().abs_diff(position) < 500
                        && (media.latest.state.volume - 40.).abs() < 0.01)
                        .then(|| (view.generation, media.activity.commands.clone()))
                }) {
                    return pair;
                }
                assert!(start.elapsed() < SOON, "waiting for track {generation} at {position}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let (generation, original) = wait(win, 0, 0);
        win.update(|_, cx| {
            viewer.update(cx, |view, _| {
                let Some(Document::Media(media)) = &mut view.document else {
                    panic!()
                };
                let actual = media.latest.state;
                let mut next = Update {
                    source: media.latest.source.clone(),
                    completed_jump: media.latest.completed_jump,
                    state: actual,
                    image: None,
                };
                let mut level = |channel: Option<f64>, gain: f64| {
                    next.state.channel_volume = channel;
                    next.state.gain = Some(gain);
                    next.state.volume = channel.unwrap_or(100.) * gain / 100.;
                    let changed = media.volume_changed(&next);
                    media.latest.state = next.state;
                    changed
                };
                assert!(!level(None, 40.));
                assert!(!level(Some(100.), 40.));
                assert!(!level(Some(40.), 40.));
                assert!(!level(Some(40.), 100.));
                assert!(level(Some(45.), 100.));
                media.latest.state = actual;
            });
        });
        win.update(|_, cx| viewer.update(cx, |view, cx| control(view, Control::Seek(3_000), cx)));
        wait(win, generation, 3_000);
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        win.executor().advance_clock(quiet::HUD_DURATION);
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(viewer.read(cx).hud.text(), None));
        win.simulate_keystrokes("n");
        let (_, replacement) = wait(win, generation + 1, 3_000);
        assert!(original.same_channel(&replacement));
        win.update(|_, cx| assert_eq!(viewer.read(cx).hud.text(), Some("2 / 2")));
        assert!(
            crowbar_ui::assert_window_tree(win)
                .find(Role::Status, "2 / 2")
                .is_some()
        );
        win.update(|_, cx| {
            viewer.update(cx, |view, _| {
                let Some(Document::Media(mut media)) = view.document.take() else {
                    panic!()
                };
                media.resume(151_000);
            });
        });
        let saved = PlaybackState::open(&path);
        assert_eq!(saved.resume_ms(302_000), Some(151_000));
        assert_eq!(saved.preferences(), &preferences);
    }

    #[gpui::test]
    fn timeline_seeks_from_the_keyboard_and_accessibility_tree(cx: &mut gpui::TestAppContext) {
        use gpui::accesskit::{Action, ActionData, ActionRequest, TreeId};

        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let root = tempfile::tempdir().unwrap();
        let video = crate::media::tests::fixture(root.path(), "mp4");
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(video), w, cx));
        let position = |win: &mut gpui::VisualTestContext, expected| {
            let deadline = Instant::now() + SOON;
            loop {
                win.run_until_parked();
                let tree = crowbar_ui::assert_window_tree(win);
                if let Some(control) = tree.find(Role::Slider, "Playback position")
                    && control.numeric_value == Some(expected as f64)
                    && win.update(|_, cx| {
                        matches!(&viewer.read(cx).document,
                        Some(Document::Media(m)) if m.latest.image.is_some() && m.position() == expected)
                    })
                {
                    return control.id;
                }
                assert!(Instant::now() < deadline, "expected {expected} ms");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let slider = position(win, 0);
        let action = |win: &mut gpui::VisualTestContext, action, data| {
            win.simulate_a11y_action(ActionRequest {
                action,
                data,
                target_node: slider,
                target_tree: TreeId::ROOT,
            });
            win.run_until_parked();
        };
        action(win, Action::Focus, None);
        assert_eq!(win.last_a11y_tree_update().unwrap().focus, slider);
        action(win, Action::Increment, None);
        position(win, 1000);
        action(win, Action::SetValue, Some(ActionData::NumericValue(2500.)));
        position(win, 2500);
        action(win, Action::Decrement, None);
        position(win, 1500);
        action(win, Action::SetValue, Some(ActionData::NumericValue(-100.)));
        position(win, 0);
        let point = win.debug_bounds("Playback timeline").unwrap().center();
        win.simulate_mouse_move(point, None, Default::default());
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(viewer.read(cx).scrub_at, Some(1500)));
        position(win, 0);
        win.simulate_keystrokes("f6");
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
        win.simulate_keystrokes("f6 shift-right");
        position(win, 1000);
        assert_eq!(win.last_a11y_tree_update().unwrap().focus, slider);
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        win.update(|w, cx| assert!(viewer.read(cx).focus.is_focused(w)));
        assert!(
            crowbar_ui::assert_window_tree(win)
                .find(Role::Slider, "Playback position")
                .is_none()
        );
        win.simulate_keystrokes("f6");
        let restored = position(win, 1000);
        assert_eq!(win.last_a11y_tree_update().unwrap().focus, restored);
        win.simulate_keystrokes("f");
        win.run_until_parked();
        win.update(|w, _| assert!(w.is_fullscreen()));
        win.simulate_keystrokes("f6");
        let from_fullscreen = position(win, 1000);
        assert_eq!(win.last_a11y_tree_update().unwrap().focus, from_fullscreen);
        win.update(|w, _| assert!(!w.is_fullscreen()));
    }

    #[gpui::test]
    fn quiet_playback_confirms_levels_and_double_clicks_the_video(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let root = tempfile::tempdir().unwrap();
        let video = crate::media::tests::fixture(root.path(), "mp4");
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(video), w, cx));
        let wait = |win: &mut gpui::VisualTestContext, matches: fn(&Media) -> bool| {
            let start = Instant::now();
            loop {
                win.run_until_parked();
                if win
                    .update(|_, cx| matches!(&viewer.read(cx).document, Some(Document::Media(media)) if matches(media)))
                {
                    return;
                }
                assert!(start.elapsed() < SOON);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(win, |m| m.latest.image.is_some());
        win.update(|_, cx| {
            viewer.update(cx, |s, _| {
                let Some(Document::Media(media)) = &mut s.document else {
                    panic!()
                };
                media.preferences.subtitle_language = Some("fr".into());
                media.preferences.audio_language = Some("ja".into());
            });
        });
        win.simulate_keystrokes("c");
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            let Some(Document::Media(media)) = &s.document else {
                panic!()
            };
            assert_eq!(media.preferences.subtitle_language.as_deref(), Some("fr"));
            assert_eq!(s.status, "No subtitles available.");
        });
        win.simulate_keystrokes("a");
        win.run_until_parked();
        win.update(|_, cx| {
            let s = viewer.read(cx);
            let Some(Document::Media(media)) = &s.document else {
                panic!()
            };
            assert_eq!(media.preferences.audio_language.as_deref(), Some("ja"));
            assert_eq!(s.status, "No other audio tracks.");
        });
        for height in [12., 32.] {
            win.run_until_parked();
            let line = win.debug_bounds("Playback timeline").unwrap();
            let tick = win.debug_bounds("Chapter tick 1").unwrap();
            assert_eq!(line.size.height, px(height));
            assert_eq!(tick.origin.y, line.origin.y);
            assert_eq!(tick.size.height, line.size.height);
            assert!(tick.origin.x >= line.origin.x && tick.right() <= line.right());
            win.simulate_mouse_move(line.center(), None, Default::default());
        }
        win.simulate_keystrokes("tab");
        let expire = |win: &mut gpui::VisualTestContext| {
            win.run_until_parked();
            win.executor().advance_clock(quiet::HUD_DURATION);
            win.run_until_parked();
            win.update(|_, cx| assert_eq!(viewer.read(cx).hud.text(), None));
        };
        expire(win);
        let message = |win: &mut gpui::VisualTestContext, key: &str, ready: fn(&Media) -> bool, text: &str| {
            win.simulate_keystrokes(key);
            wait(win, ready);
            win.update(|_, cx| assert_eq!(viewer.read(cx).hud.text(), Some(text)));
            assert!(crowbar_ui::assert_window_tree(win).find(Role::Status, text).is_some());
            expire(win);
        };
        message(win, "down", |m| m.latest.state.volume < 100., "Volume 95%");
        message(win, "]", |m| m.latest.state.speed > 1., "Speed 1.25×");
        message(win, "m", |m| m.latest.state.muted, "Muted");
        message(win, "m", |m| !m.latest.state.muted, "Volume 95%");
        message(win, "r", |m| m.loop_enabled, "Looping enabled.");
        message(win, "r", |m| !m.loop_enabled, "Looping disabled.");
        let position = win.update(|w, _| gpui::Bounds::new(gpui::Point::default(), w.viewport_size()).center());
        for fullscreen in [true, false] {
            win.simulate_event(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count: 2,
                modifiers: Default::default(),
                first_mouse: false,
            });
            win.simulate_event(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position,
                click_count: 2,
                modifiers: Default::default(),
            });
            win.run_until_parked();
            win.update(|w, _| assert_eq!(w.is_fullscreen(), fullscreen));
        }
    }

    #[gpui::test]
    fn playback_keys_and_end_advance_the_playlist(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let first = crate::media::tests::fixture(root.path(), "mp4");
        let second = crate::media::tests::fixture(root.path(), "wav");
        let captioned = crate::media::tests::captioned_movie(root.path(), &first);
        let long = recording(root.path());
        let broken = root.path().join("broken.mp4");
        std::fs::write(&broken, []).unwrap();
        cx.executor().allow_parking();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new([first, second, broken, long, captioned], w, cx));
        let check = |win: &mut gpui::VisualTestContext, keys: &str, matches: fn(&Media) -> bool| {
            if !keys.is_empty() {
                win.simulate_keystrokes(keys);
            }
            let deadline = Instant::now() + SOON;
            loop {
                win.run_until_parked();
                if win.update(|_, cx| {
                    let s = viewer.read(cx);
                    if let Some(Document::Media(media)) = &s.document {
                        if matches(media) && !s.busy {
                            return true;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "{keys} {} {} {}",
                            media.title,
                            media.position(),
                            s.status
                        );
                    }
                    assert!(Instant::now() < deadline, "{keys} {}", s.status);
                    false
                }) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        check(win, "", |media| media.latest.state.paused);
        let name = "org.mpris.MediaPlayer2.crowbaros_viewer";
        let session = (std::env::var_os("DBUS_SESSION_BUS_ADDRESS").unwrap() != "unix:path=/nonexistent")
            .then(|| zbus::blocking::Connection::session().unwrap());
        if let Some(bus) = &session {
            let observer = zbus::blocking::fdo::DBusProxy::new(bus).unwrap();
            let deadline = Instant::now() + SOON;
            while !observer.name_has_owner(name.try_into().unwrap()).unwrap() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            let proxy =
                zbus::blocking::Proxy::new(bus, name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player")
                    .unwrap();
            proxy.call::<_, _, ()>("Play", &()).unwrap();
            check(win, "", |media| !media.latest.state.paused && media.position() >= 100);
            proxy.call::<_, _, ()>("Pause", &()).unwrap();
            check(win, "", |media| media.latest.state.paused);
            {
                use futures_lite::{
                    StreamExt,
                    future::{block_on, poll_once},
                };
                let mut signals = block_on(proxy.inner().receive_signal("Seeked")).unwrap();
                proxy.call::<_, _, ()>("Seek", &(1_000_000_i64,)).unwrap();
                check(win, "", |media| media.position() >= 1_000 && media.latest.state.paused);
                let deadline = Instant::now() + SOON;
                let at = loop {
                    win.run_until_parked();
                    if let Some(Some(signal)) = block_on(poll_once(signals.next())) {
                        break signal.body().deserialize::<i64>().unwrap();
                    }
                    assert!(Instant::now() < deadline, "a completed seek must emit Seeked");
                    std::thread::sleep(Duration::from_millis(5));
                };
                assert!(at >= 1_000_000);
                assert_eq!(at, proxy.get_property::<i64>("Position").unwrap());
            }
            proxy.call::<_, _, ()>("Stop", &()).unwrap();
            check(win, "", |media| media.position() == 0);
            let deadline = Instant::now() + SOON;
            while proxy.get_property::<String>("PlaybackStatus").unwrap() != "Stopped" {
                assert!(Instant::now() < deadline, "Stop must publish Stopped");
                std::thread::sleep(Duration::from_millis(5));
            }
            check(win, "4", |media| media.position().abs_diff(1_200) < 80);
            win.update(|_, cx| {
                let Some(Document::Media(media)) = &viewer.read(cx).document else {
                    panic!()
                };
                assert!(media.latest.state.paused && !media.stopped);
                assert_eq!(media.checkpoint(), media.position());
            });
            check(win, "m", |media| media.latest.state.muted);
            let owner = observer.get_name_owner(name.try_into().unwrap()).unwrap();
            proxy.call::<_, _, ()>("Next", &()).unwrap();
            check(win, "", |media| {
                media.title.ends_with("wav") && media.latest.state.muted
            });
            assert_eq!(observer.get_name_owner(name.try_into().unwrap()).unwrap(), owner);
            proxy.call::<_, _, ()>("Previous", &()).unwrap();
            check(win, "", |media| {
                media.title.ends_with("mp4") && media.latest.state.muted
            });
            assert_eq!(observer.get_name_owner(name.try_into().unwrap()).unwrap(), owner);
            check(win, "m", |media| !media.latest.state.muted);
        }
        check(win, "up", |media| media.latest.state.volume > 100.);
        check(win, "down", |media| media.latest.state.volume <= 100.);
        check(win, "m", |media| media.latest.state.muted);
        check(win, "m", |media| !media.latest.state.muted);
        win.simulate_keystrokes("i");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        let bounds = tree.find(Role::Slider, "Playback position").unwrap().bounds.unwrap();
        let scale = win.update(|w, _| f64::from(w.scale_factor()));
        let middle = gpui::point(
            px((bounds.x0.midpoint(bounds.x1) / scale) as f32),
            px((bounds.y0.midpoint(bounds.y1) / scale) as f32),
        );
        win.simulate_mouse_move(middle, None, Default::default());
        win.run_until_parked();
        win.simulate_click(middle, Default::default());
        check(win, "", |media| media.position() == 1500);
        win.simulate_mouse_move(gpui::point(px(2.), px(2.)), None, Default::default());
        win.run_until_parked();
        win.update(|_, cx| assert!(viewer.read(cx).scrub_at.is_none()));
        check(win, "i 0", |media| media.position() == 0);
        check(win, "enter 5", |media| {
            media.title.ends_with("mp4") && media.position() == 1500
        });
        check(win, "shift-left", |media| media.position() == 500);
        check(win, "pagedown", |media| media.position() == 1000);
        check(win, ".", |media| media.position() == 1100);
        check(win, ",", |media| media.position() == 1000);
        check(win, "r", |media| media.loop_enabled);
        check(win, "r ]", |media| !media.loop_enabled && media.latest.state.speed > 1.);
        check(win, "backspace", |media| {
            (media.latest.state.speed - 1.).abs() < f64::EPSILON
        });
        check(win, "m", |media| media.latest.state.muted);
        check(win, "9", |media| media.position() == 2700);
        check(win, "space", Media::ended);
        check(win, "enter", |media| {
            media.title.ends_with("wav") && !media.latest.state.paused && media.latest.state.muted
        });
        check(win, "m", |media| !media.latest.state.muted);
        win.simulate_keystrokes("alt-right");
        let deadline = Instant::now() + SOON;
        loop {
            win.run_until_parked();
            if win.update(|_, cx| !viewer.read(cx).busy) {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.grid.visible && s.status.contains("Could not open this file"));
            assert!(s.document.is_none() && s.path.is_none());
        });
        if let Some(bus) = &session {
            let observer = zbus::blocking::fdo::DBusProxy::new(bus).unwrap();
            let deadline = Instant::now() + SOON;
            while observer.name_has_owner(name.try_into().unwrap()).unwrap() {
                assert!(Instant::now() < deadline, "the closed track still owns MPRIS");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        check(win, "home enter", |media| {
            media.title.ends_with("mp4") && media.latest.state.paused
        });
        check(win, "end", |media| {
            media.title == "movie.mkv" && media.latest.state.subtitle == Some(2)
        });
        check(win, "a", |media| {
            media.latest.state.audio == Some(2) && media.latest.state.subtitle.is_none()
        });
        check(win, "c", |media| media.latest.state.subtitle == Some(1));
        check(win, "alt-left", |media| media.title == "long.wav");
        check(win, "5", |media| media.position().abs_diff(151_000) < 500);
        check(win, "alt-right", |media| {
            media.title == "movie.mkv" && media.latest.state.audio == Some(2) && media.latest.state.subtitle == Some(1)
        });
        check(win, "alt-left", |media| {
            media.title == "long.wav" && media.position().abs_diff(151_000) < 500
        });
        win.update(|_, cx| viewer.update(cx, |view, cx| control(view, Control::Seek(301_500), cx)));
        check(win, "", |media| media.position().abs_diff(301_500) < 500);
        check(win, "space", Media::ended);
        check(win, "alt-right", |media| media.title == "movie.mkv");
        check(win, "alt-left", |media| {
            media.title == "long.wav" && media.position() < 5000
        });
        win.update(|_, cx| {
            let s = viewer.read(cx);
            let path = s.path.as_ref().unwrap();
            assert_eq!(PlaybackState::open(path).resume_ms(302_000), None);
        });
    }

    proptest::proptest! {
        #[test]
        fn chapter_and_preview_markers_stay_on_the_timeline(at in 0..=u64::MAX, duration in 0..=u64::MAX) {
            proptest::prop_assert!((0.0..=1.0).contains(&timeline_fraction(at, duration)));
        }

        #[test]
        fn scrub_time_stays_on_the_track(duration in 1..=9_000_000_000_000_u64, percent in -200..=200_i32) {
            let at = scrub_position(percent as f32, 100., duration);
            proptest::prop_assert!(at <= duration);
            if percent >= 100 {
                proptest::prop_assert_eq!(at, duration);
            }
        }
    }

    #[gpui::test]
    fn viewer_startup_seeks_the_paused_video_to_the_requested_frame(cx: &mut gpui::TestAppContext) {
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let root = tempfile::tempdir().unwrap();
        let video = media::tests::fixture(root.path(), "mp4");
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| {
            let mut viewer = Viewer::new(None, w, cx);
            viewer.open_at(vec![video], location(&["--at".into(), "1.5".into()]).unwrap(), cx);
            viewer
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        loop {
            win.run_until_parked();
            let reached = win.update(|_, cx| {
                let viewer = viewer.read(cx);
                let Some(Document::Media(media)) = &viewer.document else {
                    assert!(viewer.busy, "{}", viewer.status);
                    return false;
                };
                media.latest.state.paused
                    && (1450..=1550).contains(&media.position())
                    && media
                        .latest
                        .image
                        .as_ref()
                        .is_some_and(|image| image.as_bytes(0).unwrap()[0] > 200)
            });
            if reached {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn live_jump_pauses_and_acknowledges_the_open_media_at_the_cited_time(cx: &mut gpui::TestAppContext) {
        use crate::jump::tests::{attach, exchange};
        if !in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        cx.update(init);
        for extension in ["mp4", "wav"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let path = media::tests::fixture(root, extension);
            let (viewer, win) = cx.add_window_view(|w, cx| {
                attach(root, "0xf", cx);
                Viewer::new(Some(path), w, cx)
            });
            let shows = |win: &mut gpui::VisualTestContext, what: &str, ready: &dyn Fn(&Media) -> bool| {
                let deadline = Instant::now() + SOON;
                loop {
                    win.run_until_parked();
                    if viewer.read_with(
                        win,
                        |view, _| matches!(&view.document, Some(Document::Media(media)) if !view.busy && ready(media)),
                    ) {
                        return;
                    }
                    assert!(Instant::now() < deadline, "{extension}: {what}");
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            let answered = std::rc::Rc::new(std::cell::Cell::new((0_u64, 0_u64)));
            let answer = answered.clone();
            let _answers = win.update(|_, cx| {
                cx.observe(&viewer, move |viewer, cx| {
                    if let Some(Document::Media(media)) = &viewer.read(cx).document
                        && media.pending_jump.is_none()
                        && media.jump_serial != answer.get().0
                    {
                        answer.set((media.jump_serial, media.position()));
                    }
                })
            });
            let assert_answered_at = |win: &mut gpui::VisualTestContext, ms: u64, within: u64| {
                let within = if extension == "wav" { 250 } else { within };
                let now = viewer.read_with(win, |view, _| {
                    let Some(Document::Media(media)) = &view.document else {
                        panic!()
                    };
                    media.position()
                });
                for at in [answered.get().1, now] {
                    assert!(at.abs_diff(ms) <= within, "{extension}: at {at} ms, not {ms} ms");
                }
            };
            shows(win, "the open file", &|_| true);
            win.simulate_keystrokes("space");
            let focus = win.update(|w, cx| w.focused(cx).unwrap());
            for (at, ms, channel) in [("00:01.5", 1500, 0), ("0.5", 500, 2)] {
                if ms == 500 {
                    win.update(|_, cx| {
                        viewer.update(cx, |s, _| {
                            let Some(Document::Media(media)) = &mut s.document else {
                                panic!()
                            };
                            media.handle_desktop_command(DesktopCommand::Stop);
                        });
                    });
                    shows(win, "the stop", &|media| media.stopped && media.position() == 0);
                }
                exchange(win, root, "0xf", None, None, Some(at)).unwrap();
                assert_answered_at(win, ms, 50);
                win.update(|w, cx| {
                    let Some(Document::Media(media)) = &viewer.read(cx).document else {
                        panic!()
                    };
                    assert!(media.latest.state.paused);
                    assert!(!media.stopped);
                    assert_eq!(media.checkpoint(), media.position());
                    if extension == "mp4" {
                        assert!(media.latest.image.as_ref().unwrap().as_bytes(0).unwrap()[channel] > 200);
                    } else {
                        assert!(media.latest.image.is_none());
                    }
                    assert!(focus.is_focused(w));
                });
            }
            let (tx, rx) = async_channel::bounded(1);
            let _server = crowbar_actions::viewer::JumpServer::listen(
                root,
                None,
                || Ok(Some(("0xe".into(), 1))),
                move |request| tx.try_send(request).unwrap(),
            )
            .unwrap()
            .unwrap();
            viewer.update(win, |_, cx| {
                cx.spawn(async move |this, cx| {
                    let request = rx.recv().await.unwrap();
                    this.update(cx, |view, _| {
                        let Some(Document::Media(media)) = &mut view.document else {
                            panic!()
                        };
                        media.jump(1.5, request);
                        media.handle_desktop_command(DesktopCommand::Stop);
                    })
                    .unwrap();
                })
                .detach();
            });
            let stopped = exchange(win, root, "0xe", None, None, Some("1.5"));
            assert_eq!(stopped.unwrap_err().kind, crowbar_actions::ErrorKind::Conflict);
            exchange(win, root, "0xf", None, None, Some("1.518")).unwrap();
            assert_answered_at(win, 1_518, 100);
            viewer.read_with(win, |view, _| {
                let Some(Document::Media(media)) = &view.document else {
                    panic!()
                };
                assert!(media.latest.state.paused && !media.stopped);
            });
            for (page, at) in [(Some(1), None), (None, Some("4"))] {
                assert_eq!(
                    exchange(win, root, "0xf", page, None, at).unwrap_err().kind,
                    crowbar_actions::ErrorKind::InvalidInput
                );
            }
        }
    }

    #[test]
    fn scrub_position_clamps_pointer_and_preserves_duration_bounds() {
        assert_eq!(scrub_position(-10., 100., 600_000), 0);
        assert_eq!(scrub_position(50., 100., 600_000), 300_000);
        assert_eq!(scrub_position(150., 100., 600_000), 600_000);
    }
}
