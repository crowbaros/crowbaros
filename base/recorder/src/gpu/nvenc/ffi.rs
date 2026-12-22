// SPDX-License-Identifier: MIT
//! The part of NVENC's API that a recording uses, as `nvEncodeAPI.h` declares
//! it in version 12.0. A newer driver takes these structures by the version
//! each one carries.

use std::ffi::{c_char, c_int, c_void};

/// The API version these definitions are of, as (major, minor).
pub(super) const VERSION: (u32, u32) = (12, 0);
pub(super) const API_VERSION: u32 = VERSION.0 | (VERSION.1 << 24);

const fn structure(version: u32) -> u32 {
    API_VERSION | (version << 16) | (7 << 28)
}

const EXTENDED: u32 = 1 << 31;

pub(super) const FUNCTION_LIST_VERSION: u32 = structure(2);
pub(super) const OPEN_SESSION_VERSION: u32 = structure(1);
pub(super) const CAPABILITY_VERSION: u32 = structure(1);
pub(super) const CONFIG_VERSION: u32 = structure(8) | EXTENDED;
pub(super) const PRESET_VERSION: u32 = structure(4) | EXTENDED;
pub(super) const INITIALIZE_VERSION: u32 = structure(5) | EXTENDED;
pub(super) const BITSTREAM_VERSION: u32 = structure(1);
pub(super) const REGISTER_VERSION: u32 = structure(4);
pub(super) const MAP_VERSION: u32 = structure(4);
pub(super) const PICTURE_VERSION: u32 = structure(6) | EXTENDED;
pub(super) const LOCK_VERSION: u32 = structure(2);

pub(super) const SUCCESS: c_int = 0;
pub(super) const NO_ENCODE_DEVICE: c_int = 1;
pub(super) const UNSUPPORTED_DEVICE: c_int = 2;
pub(super) const DEVICE_NOT_EXIST: c_int = 5;
pub(super) const OUT_OF_MEMORY: c_int = 10;
pub(super) const INVALID_VERSION: c_int = 15;
pub(super) const INCOMPATIBLE_CLIENT_KEY: c_int = 21;

pub(super) const DEVICE_CUDA: u32 = 1;
pub(super) const RESOURCE_CUDA_POINTER: u32 = 1;
pub(super) const FORMAT_NV12: u32 = 1;
pub(super) const TUNING_HIGH_QUALITY: u32 = 1;
pub(super) const RATE_VARIABLE: u32 = 1;
pub(super) const PICTURE_FRAME: u32 = 1;
pub(super) const FLAG_END_OF_STREAM: u32 = 8;
pub(super) const REPEAT_HEADERS: u32 = 1 << 12;
pub(super) const ENTROPY_CABAC: u32 = 1;
pub(super) const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
pub(super) const BT709: u32 = 1;
pub(super) const CAPABILITY_WIDTH_MOST: u32 = 16;
pub(super) const CAPABILITY_HEIGHT_MOST: u32 = 17;
pub(super) const CAPABILITY_WIDTH_LEAST: u32 = 45;
pub(super) const CAPABILITY_HEIGHT_LEAST: u32 = 46;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Guid(u32, u16, u16, [u8; 8]);

pub(super) const NOTHING: Guid = Guid(0, 0, 0, [0; 8]);
pub(super) const H264: Guid = Guid(
    0x6bc8_2762,
    0x4e63,
    0x4ca4,
    [0xaa, 0x85, 0x1e, 0x50, 0xf3, 0x21, 0xf6, 0xbf],
);
pub(super) const PROFILE_HIGH: Guid = Guid(
    0xe7cb_c309,
    0x4f7a,
    0x4b89,
    [0xaf, 0x2a, 0xd5, 0x37, 0xc9, 0x2b, 0xe3, 0x10],
);
pub(super) const PRESET_P4: Guid = Guid(
    0x90a7_b826,
    0xdf06,
    0x4862,
    [0xb9, 0xd2, 0xcd, 0x6d, 0x73, 0xa0, 0x86, 0x81],
);

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct RateControl {
    version: u32,
    pub(super) mode: u32,
    constant: [u32; 3],
    pub(super) average_bits: u32,
    pub(super) most_bits: u32,
    buffer_size: u32,
    buffer_delay: u32,
    flags: u32,
    least: [u32; 3],
    most: [u32; 3],
    initial: [u32; 3],
    temporal_mask: u32,
    temporal: [u8; 8],
    pub(super) quality: u8,
    pub(super) quality_fraction: u8,
    lookahead: u16,
    low_delay_scale: u8,
    dc_offsets: [i8; 3],
    map_mode: u32,
    multi_pass: u32,
    alpha_ratio: u32,
    chroma_offsets: [i8; 2],
    reserved_two: u16,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Usability {
    overscan: [u32; 2],
    pub(super) signal_present: u32,
    pub(super) format: u32,
    pub(super) full_range: u32,
    pub(super) colour_present: u32,
    pub(super) primaries: u32,
    pub(super) transfer: u32,
    pub(super) matrix: u32,
    chroma_location: [u32; 3],
    pub(super) restriction: u32,
    pub(super) timing_present: u32,
    pub(super) units_in_tick: u32,
    pub(super) time_scale: u32,
    reserved: [u32; 12],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H264Config {
    pub(super) flags: u32,
    level: u32,
    pub(super) idr_period: u32,
    separate_planes: u32,
    deblocking: u32,
    temporal_layers: u32,
    sequence: u32,
    picture: u32,
    transform: u32,
    macroblock_order: u32,
    direct_mode: u32,
    pub(super) entropy: u32,
    stereo: u32,
    refresh_period: u32,
    refresh_count: u32,
    references: u32,
    slice_mode: u32,
    slice_data: u32,
    pub(super) usability: Usability,
    long_term: [u32; 2],
    chroma_format: u32,
    most_temporal_layers: u32,
    b_references: u32,
    reference_lists: [u32; 2],
    reserved: [u32; 267],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Config {
    pub(super) version: u32,
    pub(super) profile: Guid,
    pub(super) group_length: u32,
    pub(super) p_interval: i32,
    monochrome: u32,
    field_mode: u32,
    motion_precision: u32,
    pub(super) rate: RateControl,
    pub(super) h264: H264Config,
    reserved: [u32; 278],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
pub(super) struct Preset {
    pub(super) version: u32,
    pub(super) config: Config,
    reserved: [u32; 255],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
pub(super) struct Initialize {
    pub(super) version: u32,
    pub(super) codec: Guid,
    pub(super) preset: Guid,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) aspect_width: u32,
    pub(super) aspect_height: u32,
    pub(super) rate: u32,
    pub(super) rate_divisor: u32,
    asynchronous: u32,
    pub(super) decide_types: u32,
    flags: u32,
    private_size: u32,
    private: *mut c_void,
    pub(super) config: *mut Config,
    most_width: u32,
    most_height: u32,
    motion_hints: [u32; 8],
    pub(super) tuning: u32,
    buffer_format: u32,
    reserved: [u32; 287],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
pub(super) struct OpenSession {
    pub(super) version: u32,
    pub(super) device_kind: u32,
    pub(super) device: *mut c_void,
    reserved_pointer: *mut c_void,
    pub(super) api_version: u32,
    reserved: [u32; 253],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
pub(super) struct Capability {
    pub(super) version: u32,
    pub(super) query: u32,
    reserved: [u32; 62],
}

#[repr(C)]
pub(super) struct Bitstream {
    pub(super) version: u32,
    size: u32,
    heap: u32,
    reserved_number: u32,
    pub(super) buffer: *mut c_void,
    buffer_pointer: *mut c_void,
    reserved: [u32; 58],
    pointers: [*mut c_void; 64],
}

#[repr(C)]
pub(super) struct Register {
    pub(super) version: u32,
    pub(super) kind: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pitch: u32,
    subresource: u32,
    pub(super) resource: *mut c_void,
    pub(super) registered: *mut c_void,
    pub(super) format: u32,
    usage: u32,
    fence: *mut c_void,
    reserved: [u32; 247],
    pointers: [*mut c_void; 61],
}

#[repr(C)]
pub(super) struct Map {
    pub(super) version: u32,
    subresource: u32,
    input: *mut c_void,
    pub(super) registered: *mut c_void,
    pub(super) mapped: *mut c_void,
    pub(super) format: u32,
    reserved: [u32; 251],
    pointers: [*mut c_void; 63],
}

#[repr(C)]
pub(super) struct Picture {
    pub(super) version: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pitch: u32,
    pub(super) flags: u32,
    pub(super) index: u32,
    pub(super) timestamp: u64,
    duration: u64,
    pub(super) input: *mut c_void,
    pub(super) output: *mut c_void,
    event: *mut c_void,
    pub(super) format: u32,
    pub(super) structure: u32,
    kind: u32,
    codec: [u64; 194],
    motion_hint_counts: [u32; 8],
    motion_hints: *mut c_void,
    reserved_numbers: [u32; 6],
    reserved_pointers: [*mut c_void; 2],
    quality_map: *mut i8,
    quality_map_size: u32,
    reserved_flags: u32,
    hint_distances: [u16; 2],
    alpha: *mut c_void,
    superblock_hints: *mut c_void,
    superblock_hint_count: u32,
    reserved: [u32; 285],
    pointers: [*mut c_void; 58],
}

#[repr(C)]
pub(super) struct Lock {
    pub(super) version: u32,
    flags: u32,
    pub(super) output: *mut c_void,
    slice_offsets: *mut u32,
    index: u32,
    status: u32,
    slices: u32,
    pub(super) size: u32,
    timestamp: u64,
    duration: u64,
    pub(super) data: *mut c_void,
    kind: u32,
    structure: u32,
    quality: u32,
    satd: u32,
    long_term: [u32; 2],
    temporal_layer: u32,
    reserved_numbers: [u32; 12],
    macroblocks: [u32; 2],
    motion: [i32; 2],
    alpha_size: u32,
    reserved: [u32; 218],
    pointers: [*mut c_void; 64],
}

type Unused = Option<unsafe extern "C" fn()>;
type Session = *mut c_void;

/// `NV_ENCODE_API_FUNCTION_LIST`, which the driver fills.
#[repr(C)]
pub(in crate::gpu) struct FunctionList {
    pub(super) version: u32,
    reserved_number: u32,
    open_old: Unused,
    pub(super) codec_count: Option<unsafe extern "C" fn(Session, *mut u32) -> c_int>,
    profiles: [Unused; 2],
    pub(super) codecs: Option<unsafe extern "C" fn(Session, *mut Guid, u32, *mut u32) -> c_int>,
    input_formats: [Unused; 2],
    pub(super) capability: Option<unsafe extern "C" fn(Session, Guid, *mut Capability, *mut c_int) -> c_int>,
    presets: [Unused; 3],
    pub(super) initialize: Option<unsafe extern "C" fn(Session, *mut Initialize) -> c_int>,
    input_buffers: [Unused; 2],
    pub(super) create_bitstream: Option<unsafe extern "C" fn(Session, *mut Bitstream) -> c_int>,
    pub(super) destroy_bitstream: Option<unsafe extern "C" fn(Session, *mut c_void) -> c_int>,
    pub(super) encode: Option<unsafe extern "C" fn(Session, *mut Picture) -> c_int>,
    pub(super) lock: Option<unsafe extern "C" fn(Session, *mut Lock) -> c_int>,
    pub(super) unlock: Option<unsafe extern "C" fn(Session, *mut c_void) -> c_int>,
    input_locks: [Unused; 2],
    statistics: Unused,
    sequence: Unused,
    events: [Unused; 2],
    pub(super) map: Option<unsafe extern "C" fn(Session, *mut Map) -> c_int>,
    pub(super) unmap: Option<unsafe extern "C" fn(Session, *mut c_void) -> c_int>,
    pub(super) destroy: Option<unsafe extern "C" fn(Session) -> c_int>,
    invalidate: Unused,
    pub(super) open: Option<unsafe extern "C" fn(*mut OpenSession, *mut Session) -> c_int>,
    pub(super) register: Option<unsafe extern "C" fn(Session, *mut Register) -> c_int>,
    pub(super) unregister: Option<unsafe extern "C" fn(Session, *mut c_void) -> c_int>,
    reconfigure: Unused,
    reserved_pointer: *mut c_void,
    motion_buffers: [Unused; 2],
    motion_only: Unused,
    pub(super) last_error: Option<unsafe extern "C" fn(Session) -> *const c_char>,
    pub(super) set_streams: Option<unsafe extern "C" fn(Session, *mut c_void, *mut c_void) -> c_int>,
    pub(super) preset: Option<unsafe extern "C" fn(Session, Guid, Guid, u32, *mut Preset) -> c_int>,
    sequence_extended: Unused,
    reserved: [*mut c_void; 277],
}

/// Structures the driver takes with every field it is not told of at zero.
///
/// # Safety
///
/// Zero bytes are a valid value of the type.
pub(super) unsafe trait Zeroed: Sized {
    fn zeroed() -> Self {
        // SAFETY: as the implementation promises.
        unsafe { std::mem::zeroed() }
    }
}

macro_rules! zeroed {
    ($($name:ident)*) => {
        // SAFETY: each holds only integers, null pointers, absent functions
        // and arrays of them.
        $( unsafe impl Zeroed for $name {} )*
    };
}

zeroed! { Preset Initialize OpenSession Capability Bitstream Register Map Picture Lock FunctionList }

macro_rules! laid_out {
    ($($name:ident: $size:literal { $($field:ident = $offset:literal),* $(,)? })*) => {
        $( const _: () = {
            assert!(size_of::<$name>() == $size);
            $( assert!(std::mem::offset_of!($name, $field) == $offset); )*
        }; )*
    };
}

#[cfg(target_pointer_width = "64")]
laid_out! {
    Guid: 16 {}
    RateControl: 128 {
        mode = 4, average_bits = 20, most_bits = 24, least = 40, temporal = 80, quality = 88, lookahead = 90,
        map_mode = 96, multi_pass = 100, reserved = 112,
    }
    Usability: 112 {}
    H264Config: 1792 {
        idr_period = 8, transform = 32, entropy = 44, references = 60, slice_mode = 64, usability = 72,
        long_term = 184, chroma_format = 192, b_references = 200, reserved = 212, pointers = 1280,
    }
    Config: 3584 {
        profile = 4, group_length = 20, p_interval = 24, rate = 40, h264 = 168, reserved = 1960, pointers = 3072,
    }
    Preset: 5128 { config = 8, reserved = 3592, pointers = 4616 }
    Initialize: 1808 {
        codec = 4, preset = 20, width = 36, decide_types = 64, private_size = 72, private = 80, config = 88,
        most_width = 96, motion_hints = 104, tuning = 136, buffer_format = 140, reserved = 144, pointers = 1296,
    }
    OpenSession: 1552 { device = 8, api_version = 24 }
    Capability: 256 { query = 4 }
    Bitstream: 776 { buffer = 16, reserved = 32, pointers = 264 }
    Register: 1536 { width = 8, pitch = 16, resource = 24, registered = 32, format = 40, usage = 44, fence = 48 }
    Map: 1544 { input = 8, registered = 16, mapped = 24, format = 32 }
    Picture: 3360 {
        width = 4, flags = 16, timestamp = 24, input = 40, output = 48, event = 56, format = 64, structure = 68,
        kind = 72, codec = 80, motion_hint_counts = 1632,
    }
    Lock: 1544 { output = 8, index = 24, status = 28, size = 36, timestamp = 40, data = 56, kind = 64 }
    FunctionList: 2552 {
        codec_count = 16, codecs = 40, capability = 64, initialize = 96, create_bitstream = 120,
        destroy_bitstream = 128, encode = 136, lock = 144, unlock = 152, map = 208, unmap = 216, destroy = 224,
        open = 240, register = 248, unregister = 256, last_error = 304, set_streams = 312, preset = 320,
    }
}

const _: () = {
    assert!(FUNCTION_LIST_VERSION == 0x7002_000c);
    assert!(OPEN_SESSION_VERSION == 0x7001_000c);
    assert!(CAPABILITY_VERSION == 0x7001_000c);
    assert!(PRESET_VERSION == 0xf004_000c);
    assert!(CONFIG_VERSION == 0xf008_000c);
    assert!(INITIALIZE_VERSION == 0xf005_000c);
    assert!(BITSTREAM_VERSION == 0x7001_000c);
    assert!(REGISTER_VERSION == 0x7004_000c);
    assert!(MAP_VERSION == 0x7004_000c);
    assert!(PICTURE_VERSION == 0xf006_000c);
    assert!(LOCK_VERSION == 0x7002_000c);
};
