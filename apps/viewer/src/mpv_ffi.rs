// SPDX-License-Identifier: MIT
#![expect(
    unsafe_code,
    reason = "libmpv 2 client and software render APIs use C symbols and borrowed pointers"
)]
use crate::media_worker::Source;
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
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

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct State {
    pub(crate) position: Option<f64>,
    pub(crate) paused: bool,
    pub(crate) ended: bool,
    pub(crate) ready: bool,
}

impl State {
    pub(crate) fn observe_position(&mut self, time: f64) {
        if time.is_finite() && crate::media_worker::milliseconds(time.max(0.)).is_some() {
            self.position = Some(time.max(0.));
        }
    }
}

impl Player {
    pub(crate) fn open(source: &Source) -> Result<Self, String> {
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
        };
        let option = |key: &CStr, value: &CStr| checked(unsafe { (api.option)(handle, key.as_ptr(), value.as_ptr()) });
        for (key, value) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"terminal", c"no"),
            (c"sub-auto", c"no"),
            (c"audio-file-auto", c"no"),
            (c"cover-art-auto", c"no"),
            (c"demuxer", c"lavf"),
            (c"demuxer-lavf-o", c"protocol_whitelist=file"),
            (c"vo", c"libmpv"),
            (c"keep-open", c"yes"),
            (c"pause", c"yes"),
            (c"audio-client-name", c"CrowbarOS Viewer"),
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
        }
        player.command(&["loadfile", &source.descriptor_path(), "replace"])?;
        Ok(player)
    }

    fn command(&self, args: &[&str]) -> Result<(), String> {
        let values = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut argv = values.iter().map(|s| s.as_ptr()).collect::<Vec<_>>();
        argv.push(ptr::null());
        checked(unsafe { (self.api.command)(self.handle, 0, argv.as_ptr()) })
    }

    pub(crate) fn pause(&self, paused: bool) -> Result<(), String> {
        self.command(&["set", "pause", if paused { "yes" } else { "no" }])
    }

    pub(crate) fn seek(&self, ms: u64) -> Result<(), String> {
        self.command(&["seek", &format!("{}.{:03}", ms / 1000, ms % 1000), "absolute+exact"])
    }

    pub(crate) fn events(&self, state: &mut State) -> Result<(), String> {
        loop {
            let event = unsafe { &*(self.api.event)(self.handle, 0.) };
            match event.id {
                0 => return Ok(()),
                1 | 7 | 24 => return Err("Media playback stopped unexpectedly.".into()),
                5 => checked(event.error)?,
                21 => state.ready = true,
                22 if !event.data.is_null() => {
                    let prop = unsafe { &*event.data.cast::<Property>() };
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
