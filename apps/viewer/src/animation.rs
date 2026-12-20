// SPDX-License-Identifier: MIT

mod canvas;
mod gif;
mod timeline;
mod webp;

use timeline::Timeline;

use crate::image_input::Input;
use canvas::View;
use crowbar_markup::PixelRect;
use std::{
    collections::VecDeque,
    fmt,
    fs::File,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const MAX_FRAME_BYTES: usize = 80_000_000;
const HISTORY_BYTES: usize = 8 << 20;
const HISTORY_FRAMES: usize = 8;
const FASTEST: Duration = Duration::from_millis(20);
const ZERO_DELAY: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(crate) struct Job(Arc<AtomicBool>);

impl Job {
    pub(crate) fn token(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone)]
struct Frame {
    rgba: Vec<u8>,
    delay: Duration,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Summary {
    pub(crate) dimensions: (u32, u32),
    pub(crate) count: usize,
    pub(crate) complete: bool,
    pub(crate) duration: Duration,
    pub(crate) repeats: Option<u32>,
}

impl Summary {
    fn new(dimensions: (u32, u32), repeats: Option<u32>) -> Self {
        Self {
            dimensions,
            count: 0,
            complete: false,
            duration: Duration::ZERO,
            repeats,
        }
    }

    fn add(&mut self, delay: Duration) -> Result<(), String> {
        self.count = self.count.checked_add(1).ok_or("Invalid animation frame count.")?;
        self.duration = self.duration.checked_add(delay).ok_or("Invalid animation duration.")?;
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Animation {
    pub(crate) summary: Summary,
    pub(crate) index: usize,
    pub(crate) delay: Duration,
    dimensions: (u32, u32),
    stream: Arc<Mutex<Stream>>,
}

impl fmt::Debug for Animation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Animation")
            .field("summary", &self.summary)
            .field("index", &self.index)
            .field("delay", &self.delay)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Gif,
    WebP,
}

enum Decoder {
    Gif(Box<gif::Gif>),
    WebP(Box<webp::WebP>),
}

impl Decoder {
    fn for_view(kind: Kind, input: &Input, summary: &Summary, view: View) -> Result<Self, String> {
        match kind {
            Kind::Gif => Ok(Self::Gif(Box::new(gif::Gif::new(input, summary, view)?))),
            Kind::WebP => Ok(Self::WebP(Box::new(webp::WebP::new(input, summary.dimensions, view)?))),
        }
    }

    fn read(&mut self, input: &Input, wanted: bool) -> Result<Frame, String> {
        input.check().map_err(decode_error)?;
        match self {
            Self::Gif(gif) => gif.read(input, wanted),
            Self::WebP(webp) => webp.read(input, wanted),
        }
    }
}

struct Stream {
    input: Input,
    kind: Kind,
    view: View,
    decoder: Decoder,
    timeline: Timeline,
    bytes: usize,
    next: Option<usize>,
    history: VecDeque<(usize, Frame)>,
}

pub(crate) fn decode(
    file: &File,
    kind: Kind,
    limits: image::Limits,
    cancelled: Arc<AtomicBool>,
) -> Result<Option<(Animation, Vec<u8>)>, String> {
    let input = Input::new(file, cancelled).map_err(decode_error)?;
    input.check().map_err(decode_error)?;
    let Some(timeline) = Timeline::inspect(&input, kind)? else {
        return Ok(None);
    };
    let summary = timeline.summary;
    let view = View::whole(kind, summary.dimensions);
    let bytes = frame_bytes(view.output, limits)?;
    let decoder = Decoder::for_view(kind, &input, &summary, view)?;
    let mut stream = Stream {
        input,
        kind,
        view,
        decoder,
        timeline,
        bytes,
        next: Some(0),
        history: VecDeque::new(),
    };
    let frame = stream.read(0, &summary)?;
    let animation = Animation {
        summary,
        dimensions: view.output,
        index: 0,
        delay: frame.delay,
        stream: Arc::new(Mutex::new(stream)),
    };
    Ok(Some((animation, frame.rgba)))
}

impl Animation {
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        self.dimensions
    }

    pub(crate) fn region(
        &self,
        rect: PixelRect,
        output: (u32, u32),
        cancelled: Arc<AtomicBool>,
    ) -> Result<image::RgbaImage, String> {
        crate::vips::validate(self.summary.dimensions, rect, output)?;
        frame_bytes(output, image::Limits::no_limits())?;
        let stream = self.stream.lock().map_err(|_| "The animation reader stopped.")?;
        let input = &stream.input;
        input.start(cancelled).map_err(decode_error)?;
        let mut decoder = Decoder::for_view(stream.kind, input, &self.summary, View { rect, output })?;
        for _ in 0..self.index {
            decoder.read(input, false)?;
        }
        let frame = decoder.read(input, true)?;
        input.verify().map_err(decode_error)?;
        image::RgbaImage::from_raw(output.0, output.1, frame.rgba)
            .ok_or_else(|| "An animation frame does not match the selected area.".into())
    }

    pub(crate) fn frame(
        &self,
        target: impl Into<Target>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(Self, Vec<u8>), String> {
        let mut stream = self.stream.lock().map_err(|_| "The animation reader stopped.")?;
        stream.input.start(cancelled).map_err(decode_error)?;
        let Stream {
            input, timeline, kind, ..
        } = &mut *stream;
        let index = timeline.resolve(input, *kind, self.index, target.into())?;
        let summary = timeline.summary;
        let frame = stream.read(index, &summary)?;
        let animation = Self {
            summary,
            index,
            delay: frame.delay,
            ..self.clone()
        };
        Ok((animation, frame.rgba))
    }
}

impl Stream {
    fn read(&mut self, target: usize, summary: &Summary) -> Result<Frame, String> {
        if let Some((_, frame)) = self.history.iter().find(|(index, _)| *index == target) {
            self.input.verify().map_err(decode_error)?;
            return Ok(frame.clone());
        }
        if self.next.is_none_or(|next| next > target) {
            self.decoder = Decoder::for_view(self.kind, &self.input, summary, self.view)?;
            self.next = Some(0);
        }
        let keep = (HISTORY_BYTES / self.bytes).min(HISTORY_FRAMES);
        loop {
            let index = self.next.take().ok_or("Invalid animation frame position.")?;
            let wanted = target == index || target - index < keep;
            let frame = self.decoder.read(&self.input, wanted)?;
            self.next = index.checked_add(1);
            if wanted && frame.rgba.len() != self.bytes {
                return Err("An animation frame does not match the canvas size.".into());
            }
            if keep != 0 && wanted {
                if self.history.len() == keep {
                    self.history.pop_front();
                }
                self.history.push_back((index, frame.clone()));
            }
            if index == target {
                self.input.verify().map_err(decode_error)?;
                return Ok(frame);
            }
        }
    }
}

fn frame_bytes((width, height): (u32, u32), mut limits: image::Limits) -> Result<usize, String> {
    if width == 0 || height == 0 {
        return Err("This animation has no pixels.".into());
    }
    let bytes = (u64::from(width) * u64::from(height))
        .checked_mul(4)
        .and_then(|size| usize::try_from(size).ok())
        .filter(|size| *size <= MAX_FRAME_BYTES)
        .ok_or("This animation needs more than 80 MB for one frame.")?;
    limits.check_dimensions(width, height).map_err(decode_error)?;
    limits.reserve_usize(bytes * 2).map_err(decode_error)?;
    Ok(bytes)
}

fn buffer(bytes: usize) -> Result<Vec<u8>, String> {
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(bytes).map_err(decode_error)?;
    pixels.resize(bytes, 0);
    Ok(pixels)
}

fn decode_error(error: impl fmt::Display) -> String {
    format!("Cannot decode this animation: {error}")
}

pub(crate) fn motion_allowed(saved: Option<crowbar_theme::preferences::AppearancePreferences>) -> bool {
    !saved.unwrap_or_default().skip_transitions()
}

pub(crate) fn saved_motion() -> bool {
    motion_allowed(
        crowbar_theme::ThemeStore::for_user()
            .ok()
            .and_then(|store| store.saved_appearance().ok().flatten())
            .map(|saved| saved.preferences()),
    )
}

pub(crate) fn frame_delay((numerator, denominator): (u32, u32)) -> Duration {
    if denominator == 0 {
        return ZERO_DELAY;
    }
    let delay = Duration::from_secs_f64(f64::from(numerator) / f64::from(denominator) / 1000.0);
    if delay < FASTEST {
        ZERO_DELAY
    } else {
        delay.min(Duration::from_secs(60))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Index(usize),
    Step(isize),
}

impl From<usize> for Target {
    fn from(index: usize) -> Self {
        Self::Index(index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Playback {
    complete: bool,
    steps: isize,
    frame: usize,
    displayed: usize,
    frame_revision: u64,
    count: usize,
    repeats: Option<u32>,
    completed_repeats: u32,
    playing: bool,
    serial: u64,
}

impl Playback {
    pub(crate) fn start(summary: Summary, motion: bool) -> Self {
        Self {
            complete: summary.complete,
            ..Self::new(summary.count, motion, summary.repeats)
        }
    }

    fn new(count: usize, motion: bool, repeats: Option<u32>) -> Self {
        Self {
            frame: 0,
            complete: true,
            steps: 0,
            displayed: 0,
            frame_revision: 0,
            count: count.max(1),
            repeats,
            completed_repeats: 0,
            playing: count > 1 && motion,
            serial: 0,
        }
    }

    pub(crate) fn frame(self) -> usize {
        self.frame
    }

    pub(crate) fn displayed(self) -> usize {
        self.displayed
    }

    pub(crate) fn frame_revision(self) -> u64 {
        self.frame_revision
    }

    pub(crate) fn target(self) -> Target {
        if self.steps == 0 {
            Target::Index(self.frame)
        } else {
            Target::Step(self.steps)
        }
    }

    pub(crate) fn pending(self) -> bool {
        self.target() != Target::Index(self.displayed)
    }

    pub(crate) fn position(self, index: usize) -> String {
        if self.complete {
            format!("{} / {}", index + 1, self.count)
        } else {
            format!("{} / …", index + 1)
        }
    }

    pub(crate) fn show(&mut self, animation: &Animation) {
        self.complete = animation.summary.complete;
        self.count = animation.summary.count;
        self.frame = animation.index;
        self.steps = 0;
        self.presented();
    }

    pub(crate) fn playing(self) -> bool {
        self.playing
    }

    pub(crate) fn serial(self) -> u64 {
        self.serial
    }

    fn presented(&mut self) {
        self.displayed = self.frame;
    }

    pub(crate) fn freeze(&mut self) {
        if self.playing && self.frame == 0 && self.displayed == self.count - 1 {
            self.completed_repeats = self.completed_repeats.saturating_sub(1);
        }
        self.playing = false;
        self.request(self.displayed);
    }

    pub(crate) fn toggle(&mut self) {
        if self.playing && self.pending() {
            self.freeze();
            return;
        }
        self.playing = !self.playing && self.count > 1;
        if self.playing && self.at_end() {
            self.completed_repeats = 0;
            self.request(0);
        } else {
            self.bump();
        }
    }

    pub(crate) fn step(&mut self, forward: bool) {
        self.playing = false;
        self.completed_repeats = 0;
        if !self.complete {
            let steps = self.steps.saturating_add(if forward { 1 } else { -1 });
            self.request(self.displayed);
            self.steps = steps;
            return;
        }
        self.request(if forward {
            (self.frame + 1) % self.count
        } else {
            self.frame.checked_sub(1).unwrap_or(self.count - 1)
        });
    }

    pub(crate) fn tick(&mut self, serial: u64) -> bool {
        if serial != self.serial || !self.playing {
            return false;
        }
        if !self.complete {
            self.request(self.frame + 1);
            return true;
        }
        if self.at_end() {
            self.playing = false;
            self.bump();
            return false;
        }
        if self.frame + 1 == self.count && self.repeats.is_some() {
            self.completed_repeats += 1;
        }
        self.request((self.frame + 1) % self.count);
        true
    }

    fn at_end(self) -> bool {
        self.complete && self.frame + 1 == self.count && self.repeats == Some(self.completed_repeats)
    }

    fn request(&mut self, frame: usize) {
        self.frame = frame;
        self.steps = 0;
        self.bump();
        self.frame_revision = self.serial;
    }

    fn bump(&mut self) {
        self.serial = self.serial.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
