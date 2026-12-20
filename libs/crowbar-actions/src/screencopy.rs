// SPDX-License-Identifier: MIT
//! Direct `zwlr_screencopy_manager_v1` display capture over Wayland shared memory.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs::File,
    os::{fd::OwnedFd, unix::fs::FileExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use fulcrum_wire::{
    ArgReader, ConnectionError, Encode, Incoming, ObjectId,
    client::{self, Connect, Received, SendError, Session},
    protocol::{
        wayland::{wl_buffer, wl_callback, wl_output, wl_shm, wl_shm_pool},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1},
        xdg_output_unstable_v1::{zxdg_output_manager_v1, zxdg_output_v1},
    },
};
use rustix::fs::MemfdFlags;

use crate::error::ActionError;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
const WAIT_SLICE: Duration = Duration::from_millis(100);
const MAX_CAPTURE_BYTES: usize = 256 * 1024 * 1024;

/// A captured display frame in tightly packed BGRA8 pixel order (little-endian `ARGB8888`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Captures the named output directly through `zwlr_screencopy_manager_v1` on the
/// session's Wayland display, ignoring any inherited `WAYLAND_SOCKET`.
pub fn capture_output(output_name: &str) -> Result<CapturedFrame, ActionError> {
    let socket = resolve_wayland_socket(|name| std::env::var_os(name))?;
    capture_output_on(&socket, output_name)
}

/// Captures the named output directly through `zwlr_screencopy_manager_v1` on `socket_path`.
pub fn capture_output_on(socket_path: &Path, output_name: &str) -> Result<CapturedFrame, ActionError> {
    let deadline = Instant::now() + CAPTURE_TIMEOUT;
    let mut client = Client::connect(socket_path, deadline)?;
    client.roundtrip()?;

    let shm_global = client
        .session
        .global(wl_shm::NAME)
        .cloned()
        .ok_or_else(|| ActionError::unavailable("The compositor does not offer wl_shm."))?;
    let manager_global = client
        .session
        .global(zwlr_screencopy_manager_v1::NAME)
        .cloned()
        .ok_or_else(|| ActionError::unavailable("The compositor does not offer wlr-screencopy."))?;
    let xdg_output_global = client.session.global(zxdg_output_manager_v1::NAME).cloned();
    let output_globals: Vec<_> = client
        .session
        .globals()
        .iter()
        .filter(|global| global.interface == wl_output::NAME)
        .cloned()
        .collect();
    if output_globals.is_empty() {
        return Err(ActionError::unavailable("No display output is available to capture."));
    }

    let shm = client.bind(shm_global.name, wl_shm::NAME, 1)?;
    let manager = client.bind(manager_global.name, zwlr_screencopy_manager_v1::NAME, 1)?;

    let mut outputs: HashMap<u32, OutputInfo> = HashMap::with_capacity(output_globals.len());
    let mut need_xdg_names = Vec::new();
    for global in output_globals {
        let version = global.version.clamp(1, wl_output::VERSION);
        let id = client.bind(global.name, wl_output::NAME, version)?;
        outputs.insert(
            id,
            OutputInfo {
                name: None,
                transform: wl_output::transform::NORMAL,
            },
        );
        if version < 4 {
            need_xdg_names.push(id);
        }
    }

    let mut xdg_outputs: HashMap<u32, u32> = HashMap::new();
    let xdg_manager = if !need_xdg_names.is_empty()
        && let Some(global) = xdg_output_global.filter(|g| g.version >= 2)
    {
        let mgr = client.bind(global.name, zxdg_output_manager_v1::NAME, global.version.min(2))?;
        for output_id in need_xdg_names {
            let xdg_id = client.session.new_id(zxdg_output_v1::NAME);
            client.queue(
                mgr,
                zxdg_output_manager_v1::Request::GetXdgOutput {
                    id: xdg_id,
                    output: ObjectId(output_id),
                },
            )?;
            xdg_outputs.insert(xdg_id.0, output_id);
        }
        Some(mgr)
    } else {
        None
    };

    client.sync_with(|client, msg| {
        if let Some(info) = outputs.get_mut(&msg.header.object) {
            let mut reader = ArgReader::new(&msg.body, client.session.fds());
            if let Ok(event) = wl_output::Event::decode(msg.header.opcode, &mut reader) {
                match event {
                    wl_output::Event::Name { name } => info.name = Some(name),
                    wl_output::Event::Geometry { transform, .. } => {
                        if let Ok(t) = u32::try_from(transform) {
                            info.transform = t;
                        }
                    }
                    _ => {}
                }
            }
        } else if let Some(&output_id) = xdg_outputs.get(&msg.header.object) {
            let mut reader = ArgReader::new(&msg.body, client.session.fds());
            if let Ok(zxdg_output_v1::Event::Name { name }) =
                zxdg_output_v1::Event::decode(msg.header.opcode, &mut reader)
                && let Some(info) = outputs.get_mut(&output_id)
                && info.name.is_none()
            {
                info.name = Some(name);
            }
        }
        Ok(())
    })?;

    let (target_output, transform) = outputs
        .iter()
        .find_map(|(&id, info)| (info.name.as_deref() == Some(output_name)).then_some((id, info.transform)))
        .ok_or_else(|| ActionError::unavailable(format!("Display {output_name} was not found.")))?;

    let frame = client.session.new_id(zwlr_screencopy_frame_v1::NAME);
    client.send(
        manager,
        zwlr_screencopy_manager_v1::Request::CaptureOutput {
            frame,
            overlay_cursor: 0,
            output: ObjectId(target_output),
        },
    )?;

    let offer = loop {
        let msg = client.next_message()?;
        if msg.header.object != frame.0 {
            continue;
        }
        let mut reader = ArgReader::new(&msg.body, client.session.fds());
        let event = zwlr_screencopy_frame_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| ActionError::unavailable(format!("Unreadable screencopy event: {e}")))?;
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                break BufferOffer {
                    format,
                    width,
                    height,
                    stride,
                };
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                return Err(ActionError::unavailable(
                    "The compositor refused to capture the display.",
                ));
            }
            _ => {}
        }
    };

    let layout = validate_offer(offer)?;
    let fd = create_shm_file(layout.pool_size)?;
    let pool_fd = fd
        .try_clone()
        .map_err(|e| ActionError::unavailable(format!("Could not duplicate capture buffer fd: {e}")))?;

    let pool = client.session.new_id(wl_shm_pool::NAME);
    let buffer = client.session.new_id(wl_buffer::NAME);
    client.queue(
        shm,
        wl_shm::Request::CreatePool {
            id: pool,
            fd: pool_fd,
            size: layout.pool_size_i32,
        },
    )?;
    client.queue(
        pool.0,
        wl_shm_pool::Request::CreateBuffer {
            id: buffer,
            offset: 0,
            width: layout.width_i32,
            height: layout.height_i32,
            stride: layout.stride_i32,
            format: offer.format,
        },
    )?;
    client.queue(
        frame.0,
        zwlr_screencopy_frame_v1::Request::Copy {
            buffer: ObjectId(buffer.0),
        },
    )?;
    client.flush()?;

    let mut y_invert = false;
    loop {
        let msg = client.next_message()?;
        if msg.header.object != frame.0 {
            continue;
        }
        let mut reader = ArgReader::new(&msg.body, client.session.fds());
        let event = zwlr_screencopy_frame_v1::Event::decode(msg.header.opcode, &mut reader)
            .map_err(|e| ActionError::unavailable(format!("Unreadable screencopy event: {e}")))?;
        match event {
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                y_invert = (flags & zwlr_screencopy_frame_v1::flags::Y_INVERT) != 0;
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => break,
            zwlr_screencopy_frame_v1::Event::Failed => {
                return Err(ActionError::unavailable(
                    "The compositor could not capture the display.",
                ));
            }
            _ => {}
        }
    }

    let _ = client.queue(frame.0, zwlr_screencopy_frame_v1::Request::Destroy);
    let _ = client.queue(buffer.0, wl_buffer::Request::Destroy);
    let _ = client.queue(pool.0, wl_shm_pool::Request::Destroy);
    for xdg_id in xdg_outputs.keys() {
        let _ = client.queue(*xdg_id, zxdg_output_v1::Request::Destroy);
    }
    if let Some(mgr) = xdg_manager {
        let _ = client.queue(mgr, zxdg_output_manager_v1::Request::Destroy);
    }
    let _ = client.queue(manager, zwlr_screencopy_manager_v1::Request::Destroy);
    let _ = client.session.flush();
    drop(client);

    read_frame_from_fd(fd, offer, layout, y_invert, transform)
}

struct OutputInfo {
    name: Option<String>,
    transform: u32,
}

#[derive(Clone, Copy)]
struct BufferOffer {
    format: u32,
    width: u32,
    height: u32,
    stride: u32,
}

#[derive(Clone, Copy)]
struct BufferLayout {
    row_bytes: usize,
    pool_size: usize,
    pool_size_i32: i32,
    width_i32: i32,
    height_i32: i32,
    stride_i32: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    Argb8888,
    Xrgb8888,
    Abgr8888,
    Xbgr8888,
}

impl PixelFormat {
    fn from_wl_shm(format: u32) -> Option<Self> {
        match format {
            wl_shm::format::ARGB8888 => Some(Self::Argb8888),
            wl_shm::format::XRGB8888 => Some(Self::Xrgb8888),
            wl_shm::format::ABGR8888 => Some(Self::Abgr8888),
            wl_shm::format::XBGR8888 => Some(Self::Xbgr8888),
            _ => None,
        }
    }
}

fn validate_offer(offer: BufferOffer) -> Result<BufferLayout, ActionError> {
    if PixelFormat::from_wl_shm(offer.format).is_none() {
        return Err(ActionError::unavailable(format!(
            "Unsupported screencopy pixel format: {:#x}",
            offer.format
        )));
    }
    if offer.width == 0 || offer.height == 0 {
        return Err(ActionError::unavailable(
            "The compositor offered an empty capture buffer.",
        ));
    }
    let width = usize::try_from(offer.width).map_err(|_| ActionError::unavailable("Capture width overflow."))?;
    let height = usize::try_from(offer.height).map_err(|_| ActionError::unavailable("Capture height overflow."))?;
    let stride = usize::try_from(offer.stride).map_err(|_| ActionError::unavailable("Capture stride overflow."))?;
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| ActionError::unavailable("Capture row size overflow."))?;
    if stride < row_bytes {
        return Err(ActionError::unavailable("Capture stride is smaller than a pixel row."));
    }
    let pool_size = stride
        .checked_mul(height)
        .filter(|&size| size <= MAX_CAPTURE_BYTES)
        .ok_or_else(|| ActionError::unavailable("Capture buffer exceeds size limit."))?;
    let pool_size_i32 =
        i32::try_from(pool_size).map_err(|_| ActionError::unavailable("Capture buffer exceeds Wayland pool limit."))?;
    let width_i32 =
        i32::try_from(offer.width).map_err(|_| ActionError::unavailable("Capture width exceeds Wayland limit."))?;
    let height_i32 =
        i32::try_from(offer.height).map_err(|_| ActionError::unavailable("Capture height exceeds Wayland limit."))?;
    let stride_i32 =
        i32::try_from(offer.stride).map_err(|_| ActionError::unavailable("Capture stride exceeds Wayland limit."))?;
    Ok(BufferLayout {
        row_bytes,
        pool_size,
        pool_size_i32,
        width_i32,
        height_i32,
        stride_i32,
    })
}

fn create_shm_file(size: usize) -> Result<OwnedFd, ActionError> {
    let fd = rustix::fs::memfd_create("crowbar-screencopy", MemfdFlags::CLOEXEC)
        .map_err(|e| ActionError::unavailable(format!("Could not allocate capture buffer: {e}")))?;
    let len = u64::try_from(size).map_err(|_| ActionError::unavailable("Capture buffer size overflow."))?;
    rustix::fs::ftruncate(&fd, len)
        .map_err(|e| ActionError::unavailable(format!("Could not size capture buffer: {e}")))?;
    Ok(fd)
}

fn read_frame_from_fd(
    fd: OwnedFd,
    offer: BufferOffer,
    layout: BufferLayout,
    y_invert: bool,
    transform: u32,
) -> Result<CapturedFrame, ActionError> {
    let format = PixelFormat::from_wl_shm(offer.format)
        .ok_or_else(|| ActionError::unavailable("Unsupported screencopy pixel format."))?;
    let file = File::from(fd);

    if cfg!(target_endian = "little")
        && format == PixelFormat::Argb8888
        && offer.stride as usize == layout.row_bytes
        && !y_invert
        && transform == wl_output::transform::NORMAL
    {
        let mut bgra = vec![0u8; layout.pool_size];
        file.read_exact_at(&mut bgra, 0)
            .map_err(|e| ActionError::unavailable(format!("Could not read captured pixels: {e}")))?;
        return Ok(CapturedFrame {
            width: offer.width,
            height: offer.height,
            bgra,
        });
    }

    let mut raw = vec![0u8; layout.pool_size];
    file.read_exact_at(&mut raw, 0)
        .map_err(|e| ActionError::unavailable(format!("Could not read captured pixels: {e}")))?;
    let (width, height, bgra) = normalize_to_bgra(
        &raw,
        offer.width,
        offer.height,
        offer.stride,
        format,
        y_invert,
        transform,
    )?;
    Ok(CapturedFrame { width, height, bgra })
}

fn normalize_to_bgra(
    raw: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    format: PixelFormat,
    y_invert: bool,
    transform: u32,
) -> Result<(u32, u32, Vec<u8>), ActionError> {
    let w = usize::try_from(width).map_err(|_| ActionError::unavailable("Capture width overflow."))?;
    let h = usize::try_from(height).map_err(|_| ActionError::unavailable("Capture height overflow."))?;
    let s = usize::try_from(stride).map_err(|_| ActionError::unavailable("Capture stride overflow."))?;
    let row_bytes = w
        .checked_mul(4)
        .ok_or_else(|| ActionError::unavailable("Capture row size overflow."))?;
    let needed = s
        .checked_mul(h)
        .ok_or_else(|| ActionError::unavailable("Capture size overflow."))?;
    if s < row_bytes || raw.len() < needed {
        return Err(ActionError::unavailable("Capture buffer is shorter than expected."));
    }

    let (out_w, out_h) = match transform {
        wl_output::transform::_90
        | wl_output::transform::_270
        | wl_output::transform::FLIPPED_90
        | wl_output::transform::FLIPPED_270 => (h, w),
        _ => (w, h),
    };
    let mut bgra = vec![0u8; out_w * out_h * 4];

    if transform == wl_output::transform::NORMAL {
        for dst_y in 0..h {
            let src_y = if y_invert { h - 1 - dst_y } else { dst_y };
            let src_row = &raw[src_y * s..src_y * s + row_bytes];
            let dst_row = &mut bgra[dst_y * row_bytes..(dst_y + 1) * row_bytes];
            convert_row_to_bgra(src_row, dst_row, format);
        }
    } else {
        for src_row_idx in 0..h {
            let logical_y = if y_invert { h - 1 - src_row_idx } else { src_row_idx };
            let src_row = &raw[src_row_idx * s..src_row_idx * s + row_bytes];
            for (x, pixel) in src_row.as_chunks::<4>().0.iter().enumerate() {
                let (dst_x, dst_y) = transform_coords(x, logical_y, w, h, transform);
                let dst_offset = (dst_y * out_w + dst_x) * 4;
                bgra[dst_offset..dst_offset + 4].copy_from_slice(&pixel_to_bgra(*pixel, format));
            }
        }
    }

    let out_width = u32::try_from(out_w).map_err(|_| ActionError::unavailable("Output width overflow."))?;
    let out_height = u32::try_from(out_h).map_err(|_| ActionError::unavailable("Output height overflow."))?;
    Ok((out_width, out_height, bgra))
}

fn transform_coords(x: usize, y: usize, w: usize, h: usize, transform: u32) -> (usize, usize) {
    match transform {
        wl_output::transform::_90 => (h - 1 - y, x),
        wl_output::transform::_180 => (w - 1 - x, h - 1 - y),
        wl_output::transform::_270 => (y, w - 1 - x),
        wl_output::transform::FLIPPED => (w - 1 - x, y),
        wl_output::transform::FLIPPED_90 => (y, x),
        wl_output::transform::FLIPPED_180 => (x, h - 1 - y),
        wl_output::transform::FLIPPED_270 => (h - 1 - y, w - 1 - x),
        _ => (x, y),
    }
}

fn convert_row_to_bgra(src: &[u8], dst: &mut [u8], format: PixelFormat) {
    if cfg!(target_endian = "little") && format == PixelFormat::Argb8888 {
        dst.copy_from_slice(src);
        return;
    }
    for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
        *d = pixel_to_bgra(*s, format);
    }
}

fn pixel_to_bgra(pixel: [u8; 4], format: PixelFormat) -> [u8; 4] {
    let word = u32::from_ne_bytes(pixel);
    match format {
        PixelFormat::Argb8888 => {
            let [a, r, g, b] = word.to_be_bytes();
            [b, g, r, a]
        }
        PixelFormat::Xrgb8888 => {
            let [_, r, g, b] = word.to_be_bytes();
            [b, g, r, 0xff]
        }
        PixelFormat::Abgr8888 => {
            let [a, b, g, r] = word.to_be_bytes();
            [b, g, r, a]
        }
        PixelFormat::Xbgr8888 => {
            let [_, b, g, r] = word.to_be_bytes();
            [b, g, r, 0xff]
        }
    }
}

fn resolve_wayland_socket(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, ActionError> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    let display = set("WAYLAND_DISPLAY").unwrap_or_else(|| OsString::from("wayland-0"));
    let path = PathBuf::from(&display);
    if path.is_absolute() {
        return Ok(path);
    }
    let Some(runtime) = set("XDG_RUNTIME_DIR") else {
        return Err(ActionError::unavailable(
            "WAYLAND_DISPLAY is relative and XDG_RUNTIME_DIR is not set.",
        ));
    };
    Ok(PathBuf::from(runtime).join(path))
}

struct Client {
    session: Session,
    path: PathBuf,
    deadline: Instant,
}

impl Client {
    fn connect(path: &Path, deadline: Instant) -> Result<Self, ActionError> {
        let stream = client::connect(path, Connect::Before(deadline)).map_err(|e| {
            ActionError::unavailable(format!(
                "Could not reach the Wayland compositor at {}: {e}",
                path.display()
            ))
        })?;
        let session = Session::new(stream)
            .map_err(|e| ActionError::unavailable(format!("Could not use {}: {e}", path.display())))?;
        let mut client = Self {
            session,
            path: path.to_path_buf(),
            deadline,
        };
        let registry = client.session.get_registry();
        client.sent(registry)?;
        Ok(client)
    }

    fn lost(&self, err: impl std::fmt::Display) -> ActionError {
        ActionError::unavailable(format!("Lost connection to Wayland at {}: {err}", self.path.display()))
    }

    fn timed_out(&self) -> ActionError {
        ActionError::unavailable(format!(
            "Wayland at {} did not answer within {} seconds.",
            self.path.display(),
            CAPTURE_TIMEOUT.as_secs()
        ))
    }

    fn queue(&mut self, object: u32, message: impl Encode) -> Result<(), ActionError> {
        self.session.queue(object, message).map_err(|e| match e {
            SendError::TooLong(err) => ActionError::invalid_input(format!("Wayland request is too long: {err}")),
            SendError::Connection(err) => self.lost(err),
        })
    }

    fn flush(&mut self) -> Result<(), ActionError> {
        match self.session.flush_before(self.deadline, WAIT_SLICE) {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.timed_out()),
            Err(e) => Err(self.lost(e)),
        }
    }

    fn send(&mut self, object: u32, message: impl Encode) -> Result<(), ActionError> {
        self.queue(object, message)?;
        self.flush()
    }

    fn sent<T>(&mut self, queued: Result<T, SendError>) -> Result<T, ActionError> {
        let made = match queued {
            Ok(made) => made,
            Err(SendError::TooLong(err)) => {
                return Err(ActionError::invalid_input(format!(
                    "Wayland request is too long: {err}"
                )));
            }
            Err(SendError::Connection(err)) => return Err(self.lost(err)),
        };
        self.flush()?;
        Ok(made)
    }

    fn bind(&mut self, name: u32, interface: &'static str, version: u32) -> Result<u32, ActionError> {
        self.session.bind(name, interface, version).map_err(|e| match e {
            SendError::TooLong(err) => ActionError::invalid_input(format!("Wayland bind is too long: {err}")),
            SendError::Connection(err) => self.lost(err),
        })
    }

    fn next_message(&mut self) -> Result<Incoming, ActionError> {
        loop {
            let msg = match self.session.next_before(self.deadline, WAIT_SLICE) {
                Ok(Some(msg)) => msg,
                Ok(None) => return Err(self.timed_out()),
                Err(ConnectionError::Closed) => {
                    return Err(ActionError::unavailable(format!(
                        "Wayland at {} closed the connection before capture finished.",
                        self.path.display()
                    )));
                }
                Err(e) => return Err(self.lost(e)),
            };
            match self.session.sort(msg) {
                Received::Error(error) => {
                    return Err(ActionError::unavailable(format!(
                        "Wayland protocol error on object {} (code {}): {}",
                        error.object, error.code, error.message
                    )));
                }
                Received::Handled => {}
                Received::Unreadable(_, err) => {
                    return Err(ActionError::unavailable(format!(
                        "Unreadable Wayland display or registry event: {err}"
                    )));
                }
                Received::Event(event) => return Ok(event),
            }
        }
    }

    fn roundtrip(&mut self) -> Result<(), ActionError> {
        self.sync_with(|_, _| Ok(()))
    }

    fn sync_with(
        &mut self,
        mut on_event: impl FnMut(&mut Self, Incoming) -> Result<(), ActionError>,
    ) -> Result<(), ActionError> {
        let sync = self.session.sync();
        let callback = self.sent(sync)?;
        loop {
            let msg = self.next_message()?;
            if msg.header.object == callback {
                let mut reader = ArgReader::new(&msg.body, self.session.fds());
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader);
                return Ok(());
            }
            on_event(self, msg)?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fulcrum_wire::{
        Connection,
        protocol::wayland::{wl_display, wl_registry},
    };
    use proptest::prelude::*;
    use std::{os::unix::net::UnixListener, thread};

    #[test]
    fn resolves_absolute_relative_and_default_wayland_socket_ignoring_wayland_socket_fd() {
        let env = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())).collect();
            move |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| OsString::from(v))
        };

        assert_eq!(
            resolve_wayland_socket(env(&[
                ("WAYLAND_SOCKET", "9"),
                ("WAYLAND_DISPLAY", "/run/crowbar-trusted/compositor/wayland"),
            ]))
            .ok(),
            Some(PathBuf::from("/run/crowbar-trusted/compositor/wayland"))
        );
        assert_eq!(
            resolve_wayland_socket(env(&[
                ("WAYLAND_SOCKET", "9"),
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("XDG_RUNTIME_DIR", "/run/user/1001"),
            ]))
            .ok(),
            Some(PathBuf::from("/run/user/1001/wayland-1"))
        );
        assert_eq!(
            resolve_wayland_socket(env(&[("XDG_RUNTIME_DIR", "/run/user/1001")])).ok(),
            Some(PathBuf::from("/run/user/1001/wayland-0"))
        );
        assert!(resolve_wayland_socket(env(&[("WAYLAND_DISPLAY", "wayland-0")])).is_err());
    }

    fn send_msg(conn: &mut Connection, object: u32, event: impl Encode) {
        let (bytes, fds) = event.to_message(object).unwrap_or_else(|e| panic!("{e}"));
        conn.queue(bytes, fds).unwrap_or_else(|e| panic!("{e}"));
        while !conn.flush().unwrap_or_else(|e| panic!("{e}")) {}
    }

    struct MockConfig {
        output_version: u32,
        output_name: &'static str,
        format: u32,
        width: u32,
        height: u32,
        stride: u32,
        flags: u32,
        fail_on_capture: bool,
        fail_on_copy: bool,
        pixels: Vec<u8>,
    }

    fn run_mock_server(config: MockConfig) -> (tempfile::TempDir, PathBuf, thread::JoinHandle<()>) {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let socket_path = dir.path().join("wayland-test");
        let listener = UnixListener::bind(&socket_path).unwrap_or_else(|e| panic!("{e}"));

        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap_or_else(|e| panic!("{e}"));
            let mut conn = Connection::new(stream).unwrap_or_else(|e| panic!("{e}"));
            let mut registry_id = 0u32;
            let mut shm_id = 0u32;
            let mut manager_id = 0u32;
            let mut xdg_mgr_id = 0u32;
            let mut pool_id = 0u32;
            let mut pool_fd: Option<OwnedFd> = None;
            let mut frame_id = 0u32;

            loop {
                let msg = match conn.next_message() {
                    Ok(Some(msg)) => msg,
                    Ok(None) => match conn.fill() {
                        Ok(0) => {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Ok(_) => continue,
                        Err(_) => break,
                    },
                    Err(_) => break,
                };
                if msg.header.object == client::DISPLAY_ID {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) else {
                        break;
                    };
                    match req {
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = registry.0;
                            send_msg(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name: 1,
                                    interface: wl_shm::NAME.to_owned(),
                                    version: 1,
                                },
                            );
                            send_msg(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name: 2,
                                    interface: zwlr_screencopy_manager_v1::NAME.to_owned(),
                                    version: 1,
                                },
                            );
                            send_msg(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name: 3,
                                    interface: wl_output::NAME.to_owned(),
                                    version: config.output_version,
                                },
                            );
                            if config.output_version < 4 {
                                send_msg(
                                    &mut conn,
                                    registry_id,
                                    wl_registry::Event::Global {
                                        name: 4,
                                        interface: zxdg_output_manager_v1::NAME.to_owned(),
                                        version: 2,
                                    },
                                );
                            }
                        }
                        wl_display::Request::Sync { callback } => {
                            send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                        }
                    }
                } else if msg.header.object == registry_id {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(wl_registry::Request::Bind { name, id }) =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader)
                    {
                        match name {
                            1 => shm_id = id.id,
                            2 => manager_id = id.id,
                            3 => {
                                let output_id = id.id;
                                send_msg(
                                    &mut conn,
                                    output_id,
                                    wl_output::Event::Geometry {
                                        x: 0,
                                        y: 0,
                                        physical_width: 0,
                                        physical_height: 0,
                                        subpixel: 0,
                                        make: String::new(),
                                        model: String::new(),
                                        transform: 0,
                                    },
                                );
                                send_msg(
                                    &mut conn,
                                    output_id,
                                    wl_output::Event::Mode {
                                        flags: wl_output::mode::CURRENT | wl_output::mode::PREFERRED,
                                        width: config.width as i32,
                                        height: config.height as i32,
                                        refresh: 60_000,
                                    },
                                );
                                send_msg(&mut conn, output_id, wl_output::Event::Scale { factor: 1 });
                                if config.output_version >= 4 {
                                    send_msg(
                                        &mut conn,
                                        output_id,
                                        wl_output::Event::Name {
                                            name: config.output_name.to_owned(),
                                        },
                                    );
                                }
                                send_msg(&mut conn, output_id, wl_output::Event::Done);
                            }
                            4 => xdg_mgr_id = id.id,
                            _ => {}
                        }
                    }
                } else if msg.header.object == xdg_mgr_id && xdg_mgr_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(zxdg_output_manager_v1::Request::GetXdgOutput { id, .. }) =
                        zxdg_output_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        send_msg(&mut conn, id.0, zxdg_output_v1::Event::LogicalPosition { x: 0, y: 0 });
                        send_msg(
                            &mut conn,
                            id.0,
                            zxdg_output_v1::Event::LogicalSize {
                                width: config.width as i32,
                                height: config.height as i32,
                            },
                        );
                        send_msg(
                            &mut conn,
                            id.0,
                            zxdg_output_v1::Event::Name {
                                name: config.output_name.to_owned(),
                            },
                        );
                        send_msg(&mut conn, id.0, zxdg_output_v1::Event::Done);
                    }
                } else if msg.header.object == manager_id && manager_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, .. }) =
                        zwlr_screencopy_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        frame_id = frame.0;
                        if config.fail_on_capture {
                            send_msg(&mut conn, frame_id, zwlr_screencopy_frame_v1::Event::Failed);
                        } else {
                            send_msg(
                                &mut conn,
                                frame_id,
                                zwlr_screencopy_frame_v1::Event::Buffer {
                                    format: config.format,
                                    width: config.width,
                                    height: config.height,
                                    stride: config.stride,
                                },
                            );
                        }
                    }
                } else if msg.header.object == shm_id && shm_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(wl_shm::Request::CreatePool { id, fd, .. }) =
                        wl_shm::Request::decode(msg.header.opcode, &mut reader)
                    {
                        pool_id = id.0;
                        pool_fd = Some(fd);
                    }
                } else if msg.header.object == pool_id && pool_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    let _ = wl_shm_pool::Request::decode(msg.header.opcode, &mut reader);
                } else if msg.header.object == frame_id && frame_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(zwlr_screencopy_frame_v1::Request::Copy { .. }) =
                        zwlr_screencopy_frame_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        if config.fail_on_copy {
                            send_msg(&mut conn, frame_id, zwlr_screencopy_frame_v1::Event::Failed);
                        } else {
                            if let Some(fd) = pool_fd.as_ref() {
                                let file = File::from(fd.try_clone().unwrap_or_else(|e| panic!("{e}")));
                                file.write_all_at(&config.pixels, 0).unwrap_or_else(|e| panic!("{e}"));
                            }
                            send_msg(
                                &mut conn,
                                frame_id,
                                zwlr_screencopy_frame_v1::Event::Flags { flags: config.flags },
                            );
                            send_msg(
                                &mut conn,
                                frame_id,
                                zwlr_screencopy_frame_v1::Event::Ready {
                                    tv_sec_hi: 0,
                                    tv_sec_lo: 1,
                                    tv_nsec: 2,
                                },
                            );
                        }
                    }
                }
            }
        });

        (dir, socket_path, handle)
    }

    #[test]
    fn captures_argb8888_fast_path_from_wl_output_v4() {
        let pixels = vec![0x30, 0x20, 0x10, 0xff, 0x60, 0x50, 0x40, 0xff];
        let (_dir, socket, handle) = run_mock_server(MockConfig {
            output_version: 4,
            output_name: "DP-1",
            format: wl_shm::format::ARGB8888,
            width: 2,
            height: 1,
            stride: 8,
            flags: 0,
            fail_on_capture: false,
            fail_on_copy: false,
            pixels: pixels.clone(),
        });
        let frame = capture_output_on(&socket, "DP-1").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 1);
        assert_eq!(frame.bgra, pixels);
        let _ = handle.join();
    }

    #[test]
    fn captures_padded_y_inverted_xrgb8888_with_xdg_output_fallback() {
        let mut raw = vec![0u8; 12 * 2];
        raw[0..4].copy_from_slice(&0x0011_2233u32.to_ne_bytes());
        raw[4..8].copy_from_slice(&0x0044_5566u32.to_ne_bytes());
        raw[12..16].copy_from_slice(&0x0077_8899u32.to_ne_bytes());
        raw[16..20].copy_from_slice(&0x00aa_bbccu32.to_ne_bytes());

        let (_dir, socket, handle) = run_mock_server(MockConfig {
            output_version: 3,
            output_name: "HDMI-A-1",
            format: wl_shm::format::XRGB8888,
            width: 2,
            height: 2,
            stride: 12,
            flags: zwlr_screencopy_frame_v1::flags::Y_INVERT,
            fail_on_capture: false,
            fail_on_copy: false,
            pixels: raw,
        });
        let frame = capture_output_on(&socket, "HDMI-A-1").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(
            frame.bgra,
            vec![
                0x99, 0x88, 0x77, 0xff, 0xcc, 0xbb, 0xaa, 0xff, 0x33, 0x22, 0x11, 0xff, 0x66, 0x55, 0x44, 0xff,
            ]
        );
        let _ = handle.join();
    }

    #[test]
    fn reports_missing_output_and_compositor_refusals() {
        let (_dir, socket, handle) = run_mock_server(MockConfig {
            output_version: 4,
            output_name: "DP-1",
            format: wl_shm::format::ARGB8888,
            width: 1,
            height: 1,
            stride: 4,
            flags: 0,
            fail_on_capture: false,
            fail_on_copy: false,
            pixels: vec![0; 4],
        });
        assert!(capture_output_on(&socket, "DP-2").is_err());
        let _ = handle.join();

        let (_dir, socket, handle) = run_mock_server(MockConfig {
            output_version: 4,
            output_name: "DP-1",
            format: wl_shm::format::ARGB8888,
            width: 1,
            height: 1,
            stride: 4,
            flags: 0,
            fail_on_capture: true,
            fail_on_copy: false,
            pixels: vec![0; 4],
        });
        assert!(capture_output_on(&socket, "DP-1").is_err());
        let _ = handle.join();

        let (_dir, socket, handle) = run_mock_server(MockConfig {
            output_version: 4,
            output_name: "DP-1",
            format: wl_shm::format::ARGB8888,
            width: 1,
            height: 1,
            stride: 4,
            flags: 0,
            fail_on_capture: false,
            fail_on_copy: true,
            pixels: vec![0; 4],
        });
        assert!(capture_output_on(&socket, "DP-1").is_err());
        let _ = handle.join();
    }

    #[test]
    fn validate_offer_rejects_invalid_formats_dimensions_strides_and_oversized_buffers() {
        assert!(
            validate_offer(BufferOffer {
                format: 0xdead_beef,
                width: 4,
                height: 4,
                stride: 16,
            })
            .is_err()
        );
        assert!(
            validate_offer(BufferOffer {
                format: wl_shm::format::ARGB8888,
                width: 0,
                height: 4,
                stride: 16,
            })
            .is_err()
        );
        assert!(
            validate_offer(BufferOffer {
                format: wl_shm::format::ARGB8888,
                width: 4,
                height: 0,
                stride: 16,
            })
            .is_err()
        );
        assert!(
            validate_offer(BufferOffer {
                format: wl_shm::format::ARGB8888,
                width: 4,
                height: 4,
                stride: 12,
            })
            .is_err()
        );
        assert!(
            validate_offer(BufferOffer {
                format: wl_shm::format::ARGB8888,
                width: 16384,
                height: 16384,
                stride: 16384 * 4,
            })
            .is_err()
        );
        assert!(
            validate_offer(BufferOffer {
                format: wl_shm::format::ARGB8888,
                width: 4,
                height: 4,
                stride: 16,
            })
            .is_ok()
        );
    }

    #[test]
    fn selects_the_named_output_among_multiple_displays() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let socket_path = dir.path().join("wayland-multi");
        let listener = UnixListener::bind(&socket_path).unwrap_or_else(|e| panic!("{e}"));
        let first_pixels = vec![0x11, 0x22, 0x33, 0xff];
        let second_pixels = vec![0xaa, 0xbb, 0xcc, 0xff];
        let expected = second_pixels.clone();

        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap_or_else(|e| panic!("{e}"));
            let mut conn = Connection::new(stream).unwrap_or_else(|e| panic!("{e}"));
            let mut registry_id = 0u32;
            let mut shm_id = 0u32;
            let mut manager_id = 0u32;
            let mut first_output_id = 0u32;
            let mut second_output_id = 0u32;
            let mut pool_id = 0u32;
            let mut pool_fd: Option<OwnedFd> = None;
            let mut frame_id = 0u32;
            let mut captured_output = 0u32;

            loop {
                let msg = match conn.next_message() {
                    Ok(Some(msg)) => msg,
                    Ok(None) => match conn.fill() {
                        Ok(0) => {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Ok(_) => continue,
                        Err(_) => break,
                    },
                    Err(_) => break,
                };
                if msg.header.object == client::DISPLAY_ID {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) else {
                        break;
                    };
                    match req {
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = registry.0;
                            for (name, interface, version) in [
                                (1, wl_shm::NAME, 1),
                                (2, zwlr_screencopy_manager_v1::NAME, 1),
                                (3, wl_output::NAME, 4),
                                (4, wl_output::NAME, 4),
                            ] {
                                send_msg(
                                    &mut conn,
                                    registry_id,
                                    wl_registry::Event::Global {
                                        name,
                                        interface: interface.to_owned(),
                                        version,
                                    },
                                );
                            }
                        }
                        wl_display::Request::Sync { callback } => {
                            send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                        }
                    }
                } else if msg.header.object == registry_id {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(wl_registry::Request::Bind { name, id }) =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader)
                    {
                        match name {
                            1 => shm_id = id.id,
                            2 => manager_id = id.id,
                            3 => {
                                first_output_id = id.id;
                                send_msg(&mut conn, id.id, wl_output::Event::Name { name: "DP-1".into() });
                                send_msg(&mut conn, id.id, wl_output::Event::Done);
                            }
                            4 => {
                                second_output_id = id.id;
                                send_msg(
                                    &mut conn,
                                    id.id,
                                    wl_output::Event::Name {
                                        name: "HDMI-A-1".into(),
                                    },
                                );
                                send_msg(&mut conn, id.id, wl_output::Event::Done);
                            }
                            _ => {}
                        }
                    }
                } else if msg.header.object == manager_id && manager_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, output, .. }) =
                        zwlr_screencopy_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        frame_id = frame.0;
                        captured_output = output.0;
                        send_msg(
                            &mut conn,
                            frame_id,
                            zwlr_screencopy_frame_v1::Event::Buffer {
                                format: wl_shm::format::ARGB8888,
                                width: 1,
                                height: 1,
                                stride: 4,
                            },
                        );
                    }
                } else if msg.header.object == shm_id && shm_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(wl_shm::Request::CreatePool { id, fd, .. }) =
                        wl_shm::Request::decode(msg.header.opcode, &mut reader)
                    {
                        pool_id = id.0;
                        pool_fd = Some(fd);
                    }
                } else if msg.header.object == pool_id && pool_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    let _ = wl_shm_pool::Request::decode(msg.header.opcode, &mut reader);
                } else if msg.header.object == frame_id && frame_id != 0 {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    if let Ok(zwlr_screencopy_frame_v1::Request::Copy { .. }) =
                        zwlr_screencopy_frame_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        let chosen = if captured_output == second_output_id {
                            &second_pixels
                        } else if captured_output == first_output_id {
                            &first_pixels
                        } else {
                            panic!("unexpected output id {captured_output}");
                        };
                        if let Some(fd) = pool_fd.as_ref() {
                            let file = File::from(fd.try_clone().unwrap_or_else(|e| panic!("{e}")));
                            file.write_all_at(chosen, 0).unwrap_or_else(|e| panic!("{e}"));
                        }
                        send_msg(&mut conn, frame_id, zwlr_screencopy_frame_v1::Event::Flags { flags: 0 });
                        send_msg(
                            &mut conn,
                            frame_id,
                            zwlr_screencopy_frame_v1::Event::Ready {
                                tv_sec_hi: 0,
                                tv_sec_lo: 1,
                                tv_nsec: 2,
                            },
                        );
                    }
                }
            }
        });

        let frame = capture_output_on(&socket_path, "HDMI-A-1").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(frame.bgra, expected);
        let _ = handle.join();
    }

    fn apply_forward_wayland_transform(
        upright: &[[u8; 4]],
        width: usize,
        height: usize,
        transform: u32,
    ) -> (usize, usize, Vec<[u8; 4]>) {
        let mut cur_w = width;
        let mut cur_h = height;
        let mut img = upright.to_vec();
        if transform >= wl_output::transform::FLIPPED {
            let mut flipped = vec![[0u8; 4]; cur_w * cur_h];
            for y in 0..cur_h {
                for x in 0..cur_w {
                    flipped[y * cur_w + (cur_w - 1 - x)] = img[y * cur_w + x];
                }
            }
            img = flipped;
        }
        let ccw_turns = transform % 4;
        for _ in 0..ccw_turns {
            let next_w = cur_h;
            let next_h = cur_w;
            let mut rotated = vec![[0u8; 4]; next_w * next_h];
            for y in 0..cur_h {
                for x in 0..cur_w {
                    let nx = y;
                    let ny = cur_w - 1 - x;
                    rotated[ny * next_w + nx] = img[y * cur_w + x];
                }
            }
            img = rotated;
            cur_w = next_w;
            cur_h = next_h;
        }
        (cur_w, cur_h, img)
    }

    proptest! {
        #[test]
        fn normalize_to_bgra_recovers_the_upright_image_across_formats_strides_flips_and_transforms(
            upright_w in 1usize..=12,
            upright_h in 1usize..=12,
            extra_stride in 0u32..=16,
            format_idx in 0usize..4,
            y_invert in any::<bool>(),
            transform in 0u32..=7,
            seed in any::<u32>(),
        ) {
            let formats = [
                PixelFormat::Argb8888,
                PixelFormat::Xrgb8888,
                PixelFormat::Abgr8888,
                PixelFormat::Xbgr8888,
            ];
            let format = formats[format_idx];
            let mut upright = vec![[0u8; 4]; upright_w * upright_h];
            let mut expected_upright = vec![0u8; upright_w * upright_h * 4];
            for y in 0..upright_h {
                for x in 0..upright_w {
                    let h = seed.wrapping_add((x as u32).wrapping_mul(73) ^ (y as u32).wrapping_mul(199));
                    let r = (h & 0xff) as u8;
                    let g = ((h >> 8) & 0xff) as u8;
                    let b = ((h >> 16) & 0xff) as u8;
                    let a = ((h >> 24) & 0xff) as u8;
                    upright[y * upright_w + x] = [r, g, b, a];
                    let expected_a = match format {
                        PixelFormat::Argb8888 | PixelFormat::Abgr8888 => a,
                        PixelFormat::Xrgb8888 | PixelFormat::Xbgr8888 => 0xff,
                    };
                    let off = (y * upright_w + x) * 4;
                    expected_upright[off..off + 4].copy_from_slice(&[b, g, r, expected_a]);
                }
            }

            let (buf_w, buf_h, physical) = apply_forward_wayland_transform(&upright, upright_w, upright_h, transform);
            let stride = buf_w as u32 * 4 + extra_stride;
            let mut raw = vec![0xeeu8; stride as usize * buf_h];
            for buf_y in 0..buf_h {
                let src_y = if y_invert { buf_h - 1 - buf_y } else { buf_y };
                for x in 0..buf_w {
                    let [r, g, b, a] = physical[src_y * buf_w + x];
                    let word = match format {
                        PixelFormat::Argb8888 | PixelFormat::Xrgb8888 => u32::from_be_bytes([a, r, g, b]),
                        PixelFormat::Abgr8888 | PixelFormat::Xbgr8888 => u32::from_be_bytes([a, b, g, r]),
                    };
                    let off = buf_y * stride as usize + x * 4;
                    raw[off..off + 4].copy_from_slice(&word.to_ne_bytes());
                }
            }

            let (out_w, out_h, out) = normalize_to_bgra(
                &raw,
                buf_w as u32,
                buf_h as u32,
                stride,
                format,
                y_invert,
                transform,
            )
            .unwrap_or_else(|e| panic!("{e}"));

            prop_assert_eq!((out_w as usize, out_h as usize), (upright_w, upright_h));
            prop_assert_eq!(out, expected_upright);
        }
    }
}
