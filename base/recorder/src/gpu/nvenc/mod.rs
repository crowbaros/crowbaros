// SPDX-License-Identifier: MIT
//! NVENC, the encoder of an NVIDIA card, called through its C interface.

mod ffi;

use super::{
    cuda::{Cuda, Frame},
    dl::{Library, functions, listed},
    error::Error,
};
use crate::picture::Size;
use ffi::Zeroed;
use std::{
    ffi::{CStr, c_int, c_void},
    ptr::null_mut,
    rc::Rc,
    slice,
    sync::OnceLock,
};

/// The constant quality of a recording, where a lower number is better. Small
/// text stays sharp at it.
const QUALITY: u8 = 21;
const SECONDS_BETWEEN_KEY_FRAMES: u32 = 2;

functions! {
    Entry {
        newest_version = c"NvEncodeAPIGetMaxSupportedVersion" (*mut u32) -> c_int;
        create = c"NvEncodeAPICreateInstance" (*mut ffi::FunctionList) -> c_int;
    }
}

fn entry() -> Result<&'static Entry, Error> {
    static ENTRY: OnceLock<Result<Entry, Error>> = OnceLock::new();
    ENTRY
        .get_or_init(|| {
            let library = Library::open(&["libnvidia-encode.so.1", "libnvidia-encode.so"])?;
            Entry::load(|name| library.symbol(name))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The version a driver offers, from how it packs it, if a recording can use
/// it.
fn usable(packed: u32) -> Result<(), Error> {
    let offered = (packed >> 4, packed & 0xf);
    if offered >= ffi::VERSION {
        Ok(())
    } else {
        Err(Error::DriverTooOld {
            offered,
            needed: ffi::VERSION,
        })
    }
}

/// What a failed call says of the card and its driver.
fn reason(call: &str, code: c_int, detail: &str) -> Error {
    match code {
        ffi::NO_ENCODE_DEVICE | ffi::UNSUPPORTED_DEVICE => Error::NoEncoder,
        ffi::DEVICE_NOT_EXIST => Error::DeviceLost,
        _ if detail.is_empty() => Error::failed(call, format_args!("NVENC error {code}")),
        _ => Error::failed(call, format_args!("NVENC error {code}, {detail}")),
    }
}

/// What a refusal to open a session says. The driver has two answers for a
/// limit that is reached, by its age.
fn refusal(code: c_int) -> Error {
    match code {
        ffi::OUT_OF_MEMORY | ffi::INCOMPATIBLE_CLIENT_KEY => Error::SessionLimit,
        ffi::INVALID_VERSION => Error::Unsupported("its driver does not take this version of NVENC".to_owned()),
        code => reason("opening an encoder session", code, ""),
    }
}

/// Calls a function of the driver's list, and says why it failed.
macro_rules! call {
    ($session:expr, $function:ident($($argument:expr),* $(,)?)) => {{
        let session: &Session = $session;
        match session.functions.$function {
            // SAFETY: the session is open, and each pointer is to a live
            // structure of the type and version the function takes.
            Some(function) => session.checked(stringify!($function), unsafe {
                function(session.encoder $(, $argument)*)
            }),
            None => Err(Error::Missing(concat!("NVENC's ", stringify!($function)).to_owned())),
        }
    }};
}

/// An encoder session that takes NV12 and gives H.264 in Annex B.
pub(super) struct Session {
    functions: Box<ffi::FunctionList>,
    encoder: *mut c_void,
    size: Size,
    _cuda: Rc<Cuda>,
}

impl Session {
    pub(super) fn open(cuda: &Rc<Cuda>, size: Size, rate: u32) -> Result<Rc<Self>, Error> {
        let entry = entry()?;
        let mut packed = 0;
        // SAFETY: the out-pointer is live.
        let code = unsafe { (entry.newest_version)(&raw mut packed) };
        if code != ffi::SUCCESS {
            return Err(reason("NvEncodeAPIGetMaxSupportedVersion", code, ""));
        }
        usable(packed)?;
        let mut functions = Box::new(ffi::FunctionList::zeroed());
        functions.version = ffi::FUNCTION_LIST_VERSION;
        // SAFETY: the list is live, and carries its version.
        let code = unsafe { (entry.create)(&raw mut *functions) };
        if code != ffi::SUCCESS {
            return Err(reason("NvEncodeAPICreateInstance", code, ""));
        }
        let mut session = Self {
            functions,
            encoder: null_mut(),
            size,
            _cuda: cuda.clone(),
        };
        let open = session
            .functions
            .open
            .ok_or_else(|| Error::Missing("NVENC's open".to_owned()))?;
        let mut parameters = ffi::OpenSession::zeroed();
        parameters.version = ffi::OPEN_SESSION_VERSION;
        parameters.device_kind = ffi::DEVICE_CUDA;
        parameters.device = cuda.context();
        parameters.api_version = ffi::API_VERSION;
        // SAFETY: both structures are live, and the CUDA context outlives the
        // session. A session that did not open is still destroyed if there is
        // a handle to one, as the API asks.
        let code = unsafe { open(&raw mut parameters, &raw mut session.encoder) };
        if code != ffi::SUCCESS {
            return Err(refusal(code));
        }
        session.check_abilities()?;
        session.configure(rate)?;
        let stream = cuda.stream_place();
        call!(&session, set_streams(stream, stream))?;
        Ok(Rc::new(session))
    }

    fn checked(&self, call: &str, code: c_int) -> Result<(), Error> {
        if code == ffi::SUCCESS {
            return Ok(());
        }
        let detail = self.functions.last_error.map_or_else(String::new, |last_error| {
            // SAFETY: the session is open, and the driver gives a string it
            // owns or null.
            unsafe {
                let text = last_error(self.encoder);
                if text.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(text).to_string_lossy().trim().to_owned()
                }
            }
        });
        Err(reason(call, code, &detail))
    }

    fn check_abilities(&self) -> Result<(), Error> {
        let mut count = 0;
        call!(self, codec_count(&raw mut count))?;
        let mut answer = Ok(());
        let codecs = listed(usize::try_from(count).unwrap_or(0), &ffi::NOTHING, |codecs| {
            let mut written = 0;
            answer = call!(self, codecs(codecs.as_mut_ptr(), count, &raw mut written));
            usize::try_from(written).ok()
        });
        answer?;
        if !codecs.contains(&ffi::H264) {
            return Err(Error::NoEncoder);
        }
        let least = (
            self.capability(ffi::CAPABILITY_WIDTH_LEAST)?,
            self.capability(ffi::CAPABILITY_HEIGHT_LEAST)?,
        );
        let most = (
            self.capability(ffi::CAPABILITY_WIDTH_MOST)?,
            self.capability(ffi::CAPABILITY_HEIGHT_MOST)?,
        );
        let Size { width, height } = self.size;
        if width < least.0 || height < least.1 || width > most.0 || height > most.1 {
            return Err(Error::Unsupported(format!(
                "its encoder takes {}x{} to {}x{}, not {width}x{height}",
                least.0, least.1, most.0, most.1
            )));
        }
        Ok(())
    }

    fn capability(&self, query: u32) -> Result<u32, Error> {
        let mut parameters = ffi::Capability::zeroed();
        parameters.version = ffi::CAPABILITY_VERSION;
        parameters.query = query;
        let mut value = 0;
        call!(self, capability(ffi::H264, &raw mut parameters, &raw mut value))?;
        Ok(u32::try_from(value).unwrap_or(0))
    }

    fn configure(&self, rate: u32) -> Result<(), Error> {
        let mut preset = Box::new(ffi::Preset::zeroed());
        preset.version = ffi::PRESET_VERSION;
        preset.config.version = ffi::CONFIG_VERSION;
        call!(
            self,
            preset(ffi::H264, ffi::PRESET_P4, ffi::TUNING_HIGH_QUALITY, &raw mut *preset)
        )?;
        let config = &mut preset.config;
        let between = rate.saturating_mul(SECONDS_BETWEEN_KEY_FRAMES);
        config.version = ffi::CONFIG_VERSION;
        config.profile = ffi::PROFILE_HIGH;
        config.group_length = between;
        config.p_interval = 1;
        config.rate.mode = ffi::RATE_VARIABLE;
        config.rate.average_bits = 0;
        config.rate.most_bits = 0;
        config.rate.quality = QUALITY;
        config.rate.quality_fraction = 0;
        config.h264.flags |= ffi::REPEAT_HEADERS;
        config.h264.idr_period = between;
        config.h264.entropy = ffi::ENTROPY_CABAC;
        let usability = &mut config.h264.usability;
        usability.signal_present = 1;
        usability.format = ffi::VIDEO_FORMAT_UNSPECIFIED;
        usability.full_range = 0;
        usability.colour_present = 1;
        usability.primaries = ffi::BT709;
        usability.transfer = ffi::BT709;
        usability.matrix = ffi::BT709;
        usability.restriction = 1;
        usability.timing_present = 1;
        usability.units_in_tick = 1;
        usability.time_scale = rate.saturating_mul(2);

        let mut parameters = Box::new(ffi::Initialize::zeroed());
        parameters.version = ffi::INITIALIZE_VERSION;
        parameters.codec = ffi::H264;
        parameters.preset = ffi::PRESET_P4;
        parameters.tuning = ffi::TUNING_HIGH_QUALITY;
        parameters.width = self.size.width;
        parameters.height = self.size.height;
        parameters.aspect_width = self.size.width;
        parameters.aspect_height = self.size.height;
        parameters.rate = rate;
        parameters.rate_divisor = 1;
        parameters.decide_types = 1;
        parameters.config = config;
        call!(self, initialize(&raw mut *parameters))
    }

    /// Gives `input` to the encoder, to write into `output`.
    pub(super) fn encode(&self, input: &Input, output: &Output, index: u64) -> Result<(), Error> {
        let mut picture = Box::new(ffi::Picture::zeroed());
        picture.version = ffi::PICTURE_VERSION;
        picture.width = self.size.width;
        picture.height = self.size.height;
        picture.pitch = input.pitch;
        picture.timestamp = index;
        picture.input = input.mapped;
        picture.output = output.buffer;
        picture.format = ffi::FORMAT_NV12;
        picture.structure = ffi::PICTURE_FRAME;
        call!(self, encode(&raw mut *picture))
    }

    /// Tells the encoder that no more pictures come.
    pub(super) fn end(&self) -> Result<(), Error> {
        let mut picture = Box::new(ffi::Picture::zeroed());
        picture.version = ffi::PICTURE_VERSION;
        picture.flags = ffi::FLAG_END_OF_STREAM;
        call!(self, encode(&raw mut *picture))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.encoder.is_null() {
            return;
        }
        if let Some(destroy) = self.functions.destroy {
            // SAFETY: the session is live, and every buffer of it held this
            // and is gone.
            unsafe { destroy(self.encoder) };
        }
    }
}

/// A frame the encoder reads. The encoder holds it while it is mapped.
pub(super) struct Input {
    session: Rc<Session>,
    frame: Frame,
    pitch: u32,
    registered: *mut c_void,
    mapped: *mut c_void,
}

impl Input {
    pub(super) fn new(session: &Rc<Session>, cuda: &Rc<Cuda>) -> Result<Self, Error> {
        let Size { width, height } = session.size;
        let frame = Frame::new(cuda, width, height)?;
        let pitch = u32::try_from(frame.pitch).map_err(|error| Error::failed("a frame", error))?;
        let mut parameters = Box::new(ffi::Register::zeroed());
        parameters.version = ffi::REGISTER_VERSION;
        parameters.kind = ffi::RESOURCE_CUDA_POINTER;
        parameters.width = width;
        parameters.height = height;
        parameters.pitch = pitch;
        parameters.resource = std::ptr::with_exposed_provenance_mut(
            usize::try_from(frame.pointer).map_err(|error| Error::failed("a frame", error))?,
        );
        parameters.format = ffi::FORMAT_NV12;
        call!(session, register(&raw mut *parameters))?;
        Ok(Self {
            session: session.clone(),
            frame,
            pitch,
            registered: parameters.registered,
            mapped: null_mut(),
        })
    }

    /// Takes the frame back from the encoder, fills it with `fill` and gives
    /// it to the encoder. No picture being encoded may be reading it.
    pub(super) fn refill(&mut self, fill: impl FnOnce(&Frame) -> Result<(), Error>) -> Result<(), Error> {
        self.unmap()?;
        fill(&self.frame)?;
        let mut parameters = Box::new(ffi::Map::zeroed());
        parameters.version = ffi::MAP_VERSION;
        parameters.registered = self.registered;
        call!(&self.session, map(&raw mut *parameters))?;
        self.mapped = parameters.mapped;
        Ok(())
    }

    fn unmap(&mut self) -> Result<(), Error> {
        let mapped = std::mem::replace(&mut self.mapped, null_mut());
        if mapped.is_null() {
            return Ok(());
        }
        call!(&self.session, unmap(mapped))
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = self.unmap();
        let _ = call!(&self.session, unregister(self.registered));
    }
}

/// Room for one encoded picture.
pub(super) struct Output {
    session: Rc<Session>,
    buffer: *mut c_void,
}

impl Output {
    pub(super) fn new(session: &Rc<Session>) -> Result<Self, Error> {
        let mut parameters = Box::new(ffi::Bitstream::zeroed());
        parameters.version = ffi::BITSTREAM_VERSION;
        call!(session, create_bitstream(&raw mut *parameters))?;
        Ok(Self {
            session: session.clone(),
            buffer: parameters.buffer,
        })
    }

    /// Adds the encoded picture to `bytes`, once the encoder has written it.
    pub(super) fn read(&self, bytes: &mut Vec<u8>) -> Result<(), Error> {
        let mut parameters = Box::new(ffi::Lock::zeroed());
        parameters.version = ffi::LOCK_VERSION;
        parameters.output = self.buffer;
        call!(&self.session, lock(&raw mut *parameters))?;
        if !parameters.data.is_null() {
            let size = usize::try_from(parameters.size).unwrap_or(0);
            // SAFETY: the locked buffer holds `size` bytes until it is
            // unlocked below.
            bytes.extend_from_slice(unsafe { slice::from_raw_parts(parameters.data.cast::<u8>(), size) });
        }
        call!(&self.session, unlock(self.buffer))
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = call!(&self.session, destroy_bitstream(self.buffer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_driver_is_usable_from_the_version_the_definitions_are_of(major in 0u32..40, minor in 0u32..16) {
            let answer = usable((major << 4) | minor);
            if (major, minor) >= ffi::VERSION {
                prop_assert_eq!(answer, Ok(()));
            } else {
                prop_assert_eq!(answer, Err(Error::DriverTooOld { offered: (major, minor), needed: ffi::VERSION }));
            }
        }
    }

    #[test]
    fn each_refusal_of_a_session_has_its_own_reason() {
        assert_eq!(refusal(ffi::OUT_OF_MEMORY), Error::SessionLimit);
        assert_eq!(refusal(ffi::INCOMPATIBLE_CLIENT_KEY), Error::SessionLimit);
        assert_eq!(refusal(ffi::NO_ENCODE_DEVICE), Error::NoEncoder);
        assert_eq!(refusal(ffi::UNSUPPORTED_DEVICE), Error::NoEncoder);
        assert_eq!(refusal(ffi::DEVICE_NOT_EXIST), Error::DeviceLost);
        assert!(matches!(refusal(ffi::INVALID_VERSION), Error::Unsupported(_)));
        assert!(matches!(refusal(20), Error::Failed(_)));
    }
}
