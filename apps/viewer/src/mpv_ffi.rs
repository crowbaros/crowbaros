// SPDX-License-Identifier: MIT
#![expect(
    unsafe_code,
    reason = "libmpv 2 client and software render APIs use C symbols and borrowed pointers"
)]
use crate::media_worker::Source;
use libloading::Library;
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    fs::File,
    os::fd::{AsRawFd, RawFd},
    ptr::{self, null_mut},
    sync::{Arc, OnceLock},
    thread::{self, Thread},
};

type Handle = *mut c_void;
type Callback = extern "C" fn(Handle);
const FLAG: c_int = 3;
const DOUBLE: c_int = 5;
const POSITION: u64 = 1;
const PAUSED: u64 = 2;
const END: u64 = 3;
const VOLUME: u64 = 4;
const MUTED: u64 = 5;
const SPEED: u64 = 6;
const GAIN: u64 = 7;
const OUTPUT_CHANGE: u64 = 8;
const SUBTITLE: u64 = 9;
const ADD_SUBTITLE: u64 = 10;
const AUDIO: u64 = 11;
const INT64: c_int = 4;
const SEEK: u64 = 1 << 32;

fn stream_levels(value: f64, channel_available: bool) -> (f64, f64) {
    let level = if value.is_finite() { value.clamp(0., 150.) } else { 0. };
    if channel_available {
        (level.min(100.), level.max(100.))
    } else {
        (100., level)
    }
}

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    key: u64,
    data: Handle,
}

#[repr(C)]
struct Property {
    name: *const c_char,
    format: c_int,
    data: Handle,
}

#[repr(C)]
struct Param(c_int, Handle);

struct Api {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    observe: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    event: unsafe extern "C" fn(Handle, f64) -> *const Event,
    wake: unsafe extern "C" fn(Handle, Callback, Handle),
    context: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    refresh: unsafe extern "C" fn(Handle, Callback, Handle),
    update: unsafe extern "C" fn(Handle) -> u64,
    render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    free: unsafe extern "C" fn(Handle),
    _library: Library,
}

impl Api {
    fn load() -> Result<Self, libloading::Error> {
        unsafe {
            let lib = Library::new("libmpv.so.2")?;
            Ok(Self {
                create: *lib.get(b"mpv_create")?,
                initialize: *lib.get(b"mpv_initialize")?,
                terminate: *lib.get(b"mpv_terminate_destroy")?,
                option: *lib.get(b"mpv_set_option_string")?,
                command: *lib.get(b"mpv_command_async")?,
                observe: *lib.get(b"mpv_observe_property")?,
                event: *lib.get(b"mpv_wait_event")?,
                wake: *lib.get(b"mpv_set_wakeup_callback")?,
                context: *lib.get(b"mpv_render_context_create")?,
                refresh: *lib.get(b"mpv_render_context_set_update_callback")?,
                update: *lib.get(b"mpv_render_context_update")?,
                render: *lib.get(b"mpv_render_context_render")?,
                free: *lib.get(b"mpv_render_context_free")?,
                _library: lib,
            })
        }
    }
}

pub(crate) struct Player {
    api: &'static Api,
    handle: Handle,
    context: Handle,
    size: Option<(u32, u32)>,
    owner: Arc<Thread>,
    requested_volume: Option<f64>,
    subtitles: BTreeMap<RawFd, Arc<File>>,
}

fn seconds(micros: u64) -> String {
    format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

extern "C" fn wake(owner: Handle) {
    unsafe { (&*owner.cast::<Thread>()).unpark() };
}

fn checked(code: c_int) -> Result<(), String> {
    if code < 0 {
        Err(format!("Playback failed (libmpv error {code})."))
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Landed,
    Sent,
    Queued,
    Running,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Seeking {
    newest: u64,
    stage: Stage,
}

impl Seeking {
    pub(crate) fn landed(self) -> bool {
        self.stage == Stage::Landed
    }

    pub(crate) fn send(&mut self) -> u64 {
        self.newest += 1;
        self.stage = Stage::Sent;
        self.newest
    }

    pub(crate) fn replied(&mut self, number: u64) {
        if number == self.newest {
            self.advance(Stage::Sent, Stage::Queued);
        }
    }

    pub(crate) fn began(&mut self) {
        self.advance(Stage::Queued, Stage::Running);
    }

    pub(crate) fn restarted(&mut self) {
        self.advance(Stage::Running, Stage::Landed);
    }

    fn advance(&mut self, from: Stage, to: Stage) {
        if self.stage == from {
            self.stage = to;
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) position: Option<f64>,
    pub(crate) paused: bool,
    pub(crate) ended: bool,
    pub(crate) ready: bool,
    pub(crate) restarts: u64,
    pub(crate) seeking: Seeking,
    pub(crate) volume: f64,
    pub(crate) channel_volume: Option<f64>,
    pub(crate) gain: Option<f64>,
    pub(crate) muted: bool,
    pub(crate) speed: f64,
    pub(crate) audio: Option<i64>,
    pub(crate) subtitle: Option<i64>,
    pub(crate) subtitle_failures: u64,
}

impl State {
    pub(crate) fn at_volume(&self, target: f64) -> bool {
        let (channel, gain) = stream_levels(target, self.channel_volume.is_some());
        (self.channel_volume.unwrap_or(100.) - channel).abs() < 0.01 && (self.gain.unwrap_or(100.) - gain).abs() < 0.01
    }

    fn update_volume(&mut self) {
        self.volume = (self.channel_volume.unwrap_or(100.) * self.gain.unwrap_or(100.) / 100.).clamp(0., 150.);
    }

    pub(crate) fn observe_position(&mut self, time: f64) {
        if time.is_finite() && crate::media_worker::milliseconds(time.max(0.)).is_some() {
            self.position = Some(time.max(0.));
        }
    }
}

impl Player {
    pub(crate) fn open(source: &Source, muted: bool) -> Result<Self, String> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        let api = API
            .get_or_init(|| Api::load().map_err(|_| "Install libmpv 2 to play media.".to_owned()))
            .as_ref()
            .map_err(Clone::clone)?;
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err("Could not create a media player.".into());
        }
        let mut player = Self {
            api,
            handle,
            context: null_mut(),
            size: source.info.render_size(),
            owner: Arc::new(thread::current()),
            requested_volume: None,
            subtitles: BTreeMap::new(),
        };
        let option = |key: &CStr, value: &CStr| checked(unsafe { (api.option)(handle, key.as_ptr(), value.as_ptr()) });
        for (key, value) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"terminal", c"no"),
            (c"sub-auto", c"no"),
            (c"sid", c"no"),
            (c"audio-file-auto", c"no"),
            (c"cover-art-auto", c"no"),
            (c"demuxer", c"lavf"),
            (c"demuxer-lavf-o", c"protocol_whitelist=file,advanced_editlist=1"),
            (c"vo", c"libmpv"),
            (c"keep-open", c"yes"),
            (c"pause", c"yes"),
            (c"mute", if muted { c"yes" } else { c"no" }),
            (c"audio-client-name", c"CrowbarOS Viewer"),
            (c"ao", c"pipewire"),
            (c"pipewire-volume-mode", c"channel"),
            (c"volume-max", c"150"),
            (c"vd-lavc-threads", c"4"),
        ] {
            option(key, value)?;
        }
        #[cfg(test)]
        option(c"ao", c"null")?;
        option(
            c"demuxer-lavf-format",
            &CString::new(source.info.demuxer()).map_err(|e| e.to_string())?,
        )?;
        if let Some(video) = source.info.video() {
            let number = source
                .info
                .streams
                .iter()
                .filter(|s| s.codec_type == "video" && s.index <= video.index)
                .count();
            option(c"vid", &CString::new(number.to_string()).map_err(|e| e.to_string())?)?;
        } else {
            option(c"vid", c"no")?;
        }
        let owner = Arc::as_ptr(&player.owner).cast_mut().cast();
        unsafe {
            checked((api.initialize)(handle))?;
            (api.wake)(handle, wake, owner);
            if player.size.is_some() {
                let mut params = [Param(1, c"sw".as_ptr().cast_mut().cast()), Param(0, null_mut())];
                let mut context = null_mut();
                checked((api.context)(&mut context, handle, params.as_mut_ptr()))?;
                player.context = context;
                (api.refresh)(context, wake, owner);
            }
            let time = c"time-pos";
            checked((api.observe)(handle, POSITION, time.as_ptr(), DOUBLE))?;
            checked((api.observe)(handle, PAUSED, c"pause".as_ptr(), FLAG))?;
            checked((api.observe)(handle, END, c"eof-reached".as_ptr(), FLAG))?;
            checked((api.observe)(handle, VOLUME, c"ao-volume".as_ptr(), DOUBLE))?;
            checked((api.observe)(handle, GAIN, c"volume".as_ptr(), DOUBLE))?;
            checked((api.observe)(handle, MUTED, c"mute".as_ptr(), FLAG))?;
            checked((api.observe)(handle, AUDIO, c"current-tracks/audio/id".as_ptr(), INT64))?;
            checked((api.observe)(handle, SPEED, c"speed".as_ptr(), DOUBLE))?;
            checked((api.observe)(
                handle,
                SUBTITLE,
                c"current-tracks/sub/id".as_ptr(),
                INT64,
            ))?;
        }
        player.command(&["loadfile", &source.descriptor_path(), "replace"])?;
        Ok(player)
    }

    fn command(&self, args: &[&str]) -> Result<(), String> {
        self.command_with_reply(args, 0)
    }

    fn command_with_reply(&self, args: &[&str], key: u64) -> Result<(), String> {
        let values = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut argv = values.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        argv.push(ptr::null());
        checked(unsafe { (self.api.command)(self.handle, key, argv.as_ptr()) })
    }

    pub(crate) fn pause(&self, paused: bool) -> Result<(), String> {
        self.command(&["set", "pause", if paused { "yes" } else { "no" }])
    }

    fn seek_to(&self, to: &str, how: &str, seeking: &mut Seeking) -> Result<(), String> {
        self.command_with_reply(&["seek", to, how], SEEK | seeking.send())
    }

    pub(crate) fn seek(&self, ms: u64, seeking: &mut Seeking) -> Result<(), String> {
        let to = format!("{}.{:03}", ms / 1000, ms % 1000);
        self.seek_to(&to, "absolute+exact", seeking)
    }

    /// Shows `frame`. The player shows the first one that begins no more than 5 ms
    /// before the time it is given, so it is given one that leaves out the one before.
    /// In a video that is `entered_late` it begins to look from before the key frame.
    pub(crate) fn show(
        &self,
        frame: crowbar_actions::ffmpeg::trim::Frame,
        entered_late: bool,
        seeking: &mut Seeking,
    ) -> Result<(), String> {
        const EARLY: u64 = 5_000;
        const SECOND: u64 = 1_000_000;
        let after = frame.start.saturating_sub(frame.before);
        let aim = frame.start.saturating_add(EARLY.saturating_sub(after / 2));
        if entered_late {
            let back = frame.start.saturating_sub(frame.enter).saturating_add(SECOND);
            self.command(&["set", "hr-seek-demuxer-offset", &seconds(back)])?;
        }
        self.seek_to(&seconds(aim), "absolute+exact", seeking)
    }

    /// Ends playback with `last`, before the frame after it, or with the file.
    pub(crate) fn end_with(&self, last: Option<crowbar_actions::ffmpeg::trim::Frame>) -> Result<(), String> {
        let end = last.map_or_else(
            || "none".into(),
            |last| seconds(last.end - crowbar_actions::ffmpeg::trim::margin(last.start, last.end)),
        );
        self.command(&["set", "end", &end])
    }

    pub(crate) fn seek_relative(&self, ms: i64, seeking: &mut Seeking) -> Result<(), String> {
        self.seek_to(&format!("{:.3}", ms as f64 / 1000.), "relative+exact", seeking)
    }
    pub(crate) fn frame_step(&self, forward: bool) -> Result<(), String> {
        self.command(&[if forward { "frame-step" } else { "frame-back-step" }])
    }
    pub(crate) fn volume(&mut self, value: f64, state: &State) -> Result<(), String> {
        self.requested_volume = Some(value);
        self.apply_volume(state)
    }

    fn apply_volume(&self, state: &State) -> Result<(), String> {
        let Some(value) = self.requested_volume else {
            return Ok(());
        };
        let (channel, gain) = stream_levels(value, state.channel_volume.is_some());
        if state.channel_volume.is_some() {
            self.command_with_reply(&["set", "ao-volume", &channel.to_string()], OUTPUT_CHANGE)?;
        }
        self.command(&["set", "volume", &gain.to_string()])
    }
    pub(crate) fn mute(&self, muted: bool) -> Result<(), String> {
        self.command(&["set", "mute", if muted { "yes" } else { "no" }])
    }
    pub(crate) fn speed(&self, value: f64) -> Result<(), String> {
        self.command(&["set", "speed", &value.clamp(0.25, 4.).to_string()])
    }
    pub(crate) fn loop_file(&self, enabled: bool) -> Result<(), String> {
        self.command(&["set", "loop-file", if enabled { "inf" } else { "no" }])
    }
    pub(crate) fn select_audio(&self, track: Option<u32>) -> Result<(), String> {
        self.command(&["set", "aid", &track.map_or_else(|| "no".into(), |n| n.to_string())])
    }
    pub(crate) fn select_subtitle(&self, track: Option<u32>) -> Result<(), String> {
        self.command(&["set", "sid", &track.map_or_else(|| "no".into(), |n| n.to_string())])
    }
    pub(crate) fn add_subtitle(&mut self, file: Arc<File>, demuxer: &str) -> Result<(), String> {
        self.command(&["set", "demuxer-lavf-format", demuxer])?;
        let descriptor = format!("/proc/self/fd/{}", file.as_raw_fd());
        self.command_with_reply(&["sub-add", &descriptor, "cached"], ADD_SUBTITLE)?;
        self.subtitles.insert(file.as_raw_fd(), file);
        Ok(())
    }

    pub(crate) fn events(&self, state: &mut State) -> Result<(), String> {
        loop {
            let event = unsafe { &*(self.api.event)(self.handle, 0.) };
            match event.id {
                0 => return Ok(()),
                1 | 7 | 24 => return Err("Media playback stopped unexpectedly.".into()),
                5 if event.key == ADD_SUBTITLE => {
                    if event.error < 0 {
                        state.subtitle_failures = state.subtitle_failures.wrapping_add(1);
                    }
                }
                5 if event.key == OUTPUT_CHANGE => {
                    if event.error < 0 && state.channel_volume.take().is_some() {
                        state.update_volume();
                        self.apply_volume(state)?;
                    }
                }
                5 => {
                    checked(event.error)?;
                    if event.key & SEEK != 0 {
                        state.seeking.replied(event.key & !SEEK);
                    }
                }
                18 => self.apply_volume(state)?,
                20 => state.seeking.began(),
                21 => {
                    state.ready = true;
                    state.seeking.restarted();
                    state.restarts = state.restarts.wrapping_add(1);
                }
                22 if !event.data.is_null() => {
                    let prop = unsafe { &*event.data.cast::<Property>() };
                    if matches!(event.key, SUBTITLE | AUDIO) {
                        let destination = if event.key == SUBTITLE {
                            &mut state.subtitle
                        } else {
                            &mut state.audio
                        };
                        *destination =
                            (prop.format == INT64 && !prop.data.is_null()).then(|| unsafe { *prop.data.cast::<i64>() });
                        continue;
                    }
                    if event.key == VOLUME {
                        let available = state.channel_volume.is_some();
                        state.channel_volume = (prop.format == DOUBLE && !prop.data.is_null())
                            .then(|| unsafe { *prop.data.cast::<f64>() });
                        state.update_volume();
                        if state.channel_volume.is_some() != available {
                            self.apply_volume(state)?;
                        }
                        continue;
                    }
                    if prop.data.is_null() {
                        continue;
                    }
                    match (event.key, prop.format) {
                        (POSITION, DOUBLE) => {
                            let time = unsafe { *prop.data.cast::<f64>() };
                            state.observe_position(time);
                        }
                        (PAUSED, FLAG) => state.paused = unsafe { *prop.data.cast::<c_int>() != 0 },
                        (END, FLAG) => state.ended = unsafe { *prop.data.cast::<c_int>() != 0 },
                        (GAIN, DOUBLE) => {
                            state.gain = Some(unsafe { *prop.data.cast::<f64>() });
                            state.update_volume();
                        }
                        (MUTED, FLAG) => state.muted = unsafe { *prop.data.cast::<c_int>() != 0 },
                        (SPEED, DOUBLE) => state.speed = unsafe { *prop.data.cast::<f64>() }.clamp(0.25, 4.),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    pub(crate) fn render(&self) -> Result<Option<image::RgbaImage>, String> {
        let Some((width, height)) = self.size else {
            return Ok(None);
        };
        if unsafe { (self.api.update)(self.context) } & 1 == 0 {
            return Ok(None);
        }
        let mut size = [width as c_int, height as c_int];
        let mut stride = width as usize * 4;
        let mut buffer = vec![0u32; (width * height) as usize];
        let mut params = [
            Param(17, size.as_mut_ptr().cast()),
            Param(18, c"rgb0".as_ptr().cast_mut().cast()),
            Param(19, ptr::from_mut(&mut stride).cast()),
            Param(20, buffer.as_mut_ptr().cast()),
            Param(0, null_mut()),
        ];
        checked(unsafe { (self.api.render)(self.context, params.as_mut_ptr()) })?;
        Ok(Some(image::RgbaImage::from_fn(width, height, |x, y| {
            let [r, g, b, _] = buffer[(y * width + x) as usize].to_ne_bytes();
            image::Rgba([r, g, b, 255])
        })))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            if !self.context.is_null() {
                (self.api.free)(self.context);
            }
            (self.api.terminate)(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stream_levels;

    proptest::proptest! {
        #[test]
        fn only_one_stage_changes_gain_at_any_volume(value in -200_f64..400.) {
            let (channel, gain) = stream_levels(value, true);
            proptest::prop_assert!((0.0..=100.).contains(&channel));
            proptest::prop_assert!((100.0..=150.).contains(&gain));
            proptest::prop_assert!(channel >= 100. || gain <= 100.);
            let (absent, fallback) = stream_levels(value, false);
            proptest::prop_assert_eq!(absent.to_bits(), 100_f64.to_bits());
            proptest::prop_assert_eq!(fallback.to_bits(), value.clamp(0., 150.).to_bits());
            proptest::prop_assert!((channel * gain / 100. - value.clamp(0., 150.)).abs() < 1e-10);
        }
    }
}
