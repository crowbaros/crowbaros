//! Streaming capture client (`ext-image-copy-capture-v1` over dmabuf or SHM)
//! and frame-synced animator for measuring capture stream rate and verifying
//! watched-window outlines on the graphical guest and on real hardware.

#![forbid(unsafe_code)]

use std::{
    collections::{BTreeMap, HashMap},
    io::Write,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

use fulcrum_sys::gbm;
use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, DynamicNewId, Encode, Incoming, NewId, ObjectId,
    protocol::{
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1},
        wayland::{wl_buffer, wl_callback, wl_display, wl_output, wl_registry, wl_shm, wl_shm_pool, wl_surface},
    },
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, ftruncate, memfd_create},
};

use crate::{Client, Error, display_path};

const XR24: u32 = u32::from_le_bytes(*b"XR24");
const AR24: u32 = u32::from_le_bytes(*b"AR24");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamMode {
    Auto,
    Dmabuf,
    Shm,
}

/// Opens a toplevel window that alternates colours on every `wl_surface.frame`
/// callback so Fulcrum redraws continuously at display refresh rate.
pub fn run_animate(title: &str) -> Result<(), Error> {
    let mut client = Client::connect(&display_path()?)?;
    let window = client.open_toplevel(title, "org.crowbaros.Probe", (480, 320), 0xff22_6699)?;
    let buf_a = client.shm_buffer((480, 320), 0xff22_6699)?;
    let buf_b = client.shm_buffer((480, 320), 0xffcc_6633)?;
    println!("animate mapped");
    std::io::stdout().flush()?;

    let mut frame_index: u64 = 0;
    loop {
        let cb = client.new_id("wl_callback");
        client.request(window.surface, wl_surface::Request::Frame { callback: cb })?;
        let buf = if frame_index.is_multiple_of(2) { &buf_a } else { &buf_b };
        client.request(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buf.buffer)),
                x: 0,
                y: 0,
            },
        )?;
        client.request(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: 480,
                height: 320,
            },
        )?;
        client.request(window.surface, wl_surface::Request::Commit)?;
        frame_index += 1;

        let deadline = Instant::now() + Duration::from_secs(2);
        while !client.callback_done(cb.0) {
            if client.is_closed() {
                return Ok(());
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            client.wait_for_events(deadline - now)?;
        }
    }
}

struct Wire {
    conn: Connection,
    next_id: u32,
}

impl Wire {
    fn connect(path: &Path) -> Result<Self, Error> {
        let stream = UnixStream::connect(path)?;
        let conn = Connection::new(stream)?;
        Ok(Self { conn, next_id: 2 })
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send<E: Encode>(&mut self, object: u32, request: E) -> Result<(), Error> {
        let mut writer = ArgWriter::default();
        let opcode = request.opcode();
        request.encode(&mut writer);
        let (bytes, fds) = writer.finish(object, opcode)?;
        self.conn.queue(bytes, fds)?;
        self.flush()?;
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Error> {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.conn.flush()? {
            if Instant::now() >= deadline {
                return Err("timed out flushing Wayland socket".into());
            }
            let mut pfd = [PollFd::new(self.conn.stream(), PollFlags::OUT)];
            let ts = Timespec {
                tv_sec: 0,
                tv_nsec: 10_000_000,
            };
            let _ = poll(&mut pfd, Some(&ts));
        }
        Ok(())
    }

    fn next_message(&mut self, deadline: Instant) -> Result<Option<Incoming>, Error> {
        loop {
            if let Some(msg) = self.conn.next_message()? {
                return Ok(Some(msg));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            if self.conn.fill()? > 0 {
                continue;
            }
            let remaining = deadline.saturating_duration_since(now).min(Duration::from_millis(25));
            let ts = Timespec {
                tv_sec: remaining.as_secs() as i64,
                tv_nsec: remaining.subsec_nanos() as i64,
            };
            let mut pfd = [PollFd::new(self.conn.stream(), PollFlags::IN)];
            let _ = poll(&mut pfd, Some(&ts));
        }
    }

    fn bind(&mut self, registry: u32, name: u32, interface: &str, version: u32) -> Result<u32, Error> {
        let id = self.alloc_id();
        self.send(
            registry,
            wl_registry::Request::Bind {
                name,
                id: DynamicNewId {
                    interface: interface.to_string(),
                    version,
                    id,
                },
            },
        )?;
        Ok(id)
    }
}

fn open_gbm_render_device(preferred_dev: Option<u64>) -> Option<gbm::Device> {
    use std::os::unix::fs::MetadataExt;
    let entries = std::fs::read_dir("/dev/dri").ok()?;
    let mut nodes: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("renderD"))
        })
        .collect();
    nodes.sort();
    // Prefer the exact render node advertised by `dmabuf_device` (critical on multi-GPU machines).
    if let Some(target_dev) = preferred_dev {
        for path in &nodes {
            if let Ok(meta) = std::fs::metadata(path)
                && meta.rdev() == target_dev
                && let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(path)
                && let Ok(device) = gbm::Device::new(file.into())
            {
                return Some(device);
            }
        }
    }
    for path in nodes {
        if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            let fd: OwnedFd = file.into();
            if let Ok(device) = gbm::Device::new(fd) {
                return Some(device);
            }
        }
    }
    None
}

enum BufferRing {
    Dmabuf {
        _device: gbm::Device,
        _gbm_buffers: Vec<gbm::Buffer>,
        wl_buffers: Vec<u32>,
    },
    Shm {
        wl_pools: Vec<u32>,
        wl_buffers: Vec<u32>,
    },
}

impl BufferRing {
    fn ids(&self) -> &[u32] {
        match self {
            BufferRing::Dmabuf { wl_buffers, .. } | BufferRing::Shm { wl_buffers, .. } => wl_buffers,
        }
    }

    fn mode_str(&self) -> &'static str {
        match self {
            BufferRing::Dmabuf { .. } => "dmabuf",
            BufferRing::Shm { .. } => "shm",
        }
    }

    fn destroy(self, wire: &mut Wire) {
        for id in self.ids() {
            let _ = wire.send(*id, wl_buffer::Request::Destroy);
        }
        if let BufferRing::Shm { wl_pools, .. } = self {
            for pool in wl_pools {
                let _ = wire.send(pool, wl_shm_pool::Request::Destroy);
            }
        }
    }
}

struct RingConstraints<'a> {
    size: (u32, u32),
    shm_formats: &'a [u32],
    dmabuf_device: Option<u64>,
    dmabuf_formats: &'a [(u32, Vec<u64>)],
}

fn allocate_ring(
    wire: &mut Wire,
    shm_id: u32,
    dmabuf_id: Option<u32>,
    constraints: &RingConstraints<'_>,
    mode: StreamMode,
) -> Result<BufferRing, Error> {
    let (width, height) = constraints.size;
    if mode != StreamMode::Shm
        && let Some(dmabuf_global) = dmabuf_id
        && let Some((fourcc, mods)) = constraints
            .dmabuf_formats
            .iter()
            .find(|(f, m)| (*f == XR24 || *f == AR24) && !m.is_empty())
        && let Some(device) = open_gbm_render_device(constraints.dmabuf_device)
    {
        // Strip DRM_FORMAT_MOD_INVALID so GBM falls back to implicit layout when no explicit modifiers exist.
        let explicit_mods: Vec<u64> = mods.iter().copied().filter(|m| *m != gbm::MODIFIER_INVALID).collect();
        let mut gbm_buffers = Vec::new();
        let mut wl_buffers = Vec::new();
        let mut ok = true;
        for _ in 0..2 {
            let Ok(gbm_buf) = device.create_buffer(width, height, *fourcc, &explicit_mods, gbm::USE_RENDERING) else {
                ok = false;
                break;
            };
            let params_id = wire.alloc_id();
            wire.send(
                dmabuf_global,
                zwp_linux_dmabuf_v1::Request::CreateParams {
                    params_id: NewId(params_id),
                },
            )?;
            let modifier = gbm_buf.modifier();
            for (idx, plane) in gbm_buf.planes().iter().enumerate() {
                let fd = gbm_buf.export(idx)?;
                wire.send(
                    params_id,
                    zwp_linux_buffer_params_v1::Request::Add {
                        fd,
                        plane_idx: idx as u32,
                        offset: plane.offset,
                        stride: plane.stride,
                        modifier_hi: (modifier >> 32) as u32,
                        modifier_lo: modifier as u32,
                    },
                )?;
            }
            let buf_id = wire.alloc_id();
            wire.send(
                params_id,
                zwp_linux_buffer_params_v1::Request::CreateImmed {
                    buffer_id: NewId(buf_id),
                    width: width as i32,
                    height: height as i32,
                    format: *fourcc,
                    flags: 0,
                },
            )?;
            wire.send(params_id, zwp_linux_buffer_params_v1::Request::Destroy)?;
            gbm_buffers.push(gbm_buf);
            wl_buffers.push(buf_id);
        }
        if ok && wl_buffers.len() == 2 {
            return Ok(BufferRing::Dmabuf {
                _device: device,
                _gbm_buffers: gbm_buffers,
                wl_buffers,
            });
        }
        for id in wl_buffers {
            let _ = wire.send(id, wl_buffer::Request::Destroy);
        }
    }

    if mode == StreamMode::Dmabuf {
        return Err("dmabuf capture requested but unavailable (no advertised dmabuf format or render node)".into());
    }

    let shm_fmt = if constraints.shm_formats.contains(&wl_shm::format::ARGB8888) {
        wl_shm::format::ARGB8888
    } else if constraints.shm_formats.contains(&wl_shm::format::XRGB8888) {
        wl_shm::format::XRGB8888
    } else {
        return Err("no supported SHM capture format advertised".into());
    };
    let stride = width.checked_mul(4).ok_or("stride overflow")?;
    let byte_len = (stride as usize).checked_mul(height as usize).ok_or("size overflow")?;
    let mut wl_pools = Vec::new();
    let mut wl_buffers = Vec::new();
    for _ in 0..2 {
        let fd = memfd_create("probe-stream-shm", MemfdFlags::CLOEXEC)?;
        ftruncate(&fd, byte_len as u64)?;
        let pool_id = wire.alloc_id();
        wire.send(
            shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool_id),
                fd,
                size: byte_len as i32,
            },
        )?;
        let buf_id = wire.alloc_id();
        wire.send(
            pool_id,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buf_id),
                offset: 0,
                width: width as i32,
                height: height as i32,
                stride: stride as i32,
                format: shm_fmt,
            },
        )?;
        wl_pools.push(pool_id);
        wl_buffers.push(buf_id);
    }
    Ok(BufferRing::Shm { wl_pools, wl_buffers })
}

pub fn run_stream_watch(
    target: &str,
    seconds: f64,
    mode: StreamMode,
    hold_ms: u64,
    quiet_ms: u64,
) -> Result<(), Error> {
    let mut wire = Wire::connect(&display_path()?)?;
    let registry = wire.alloc_id();
    wire.send(
        1,
        wl_display::Request::GetRegistry {
            registry: NewId(registry),
        },
    )?;
    let sync = wire.alloc_id();
    wire.send(1, wl_display::Request::Sync { callback: NewId(sync) })?;

    let mut globals: HashMap<String, (u32, u32)> = HashMap::new();
    let mut output_globals: Vec<(u32, u32)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let msg = wire.next_message(deadline)?.ok_or("timed out discovering globals")?;
        let mut r = ArgReader::new(&msg.body, wire.conn.fds());
        if msg.header.object == 1 {
            if let wl_display::Event::Error {
                object_id,
                code,
                message,
            } = wl_display::Event::decode(msg.header.opcode, &mut r)?
            {
                return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
            }
        } else if msg.header.object == registry {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = wl_registry::Event::decode(msg.header.opcode, &mut r)?
            {
                if interface == wl_output::NAME {
                    output_globals.push((name, version));
                }
                globals.insert(interface, (name, version));
            }
        } else if msg.header.object == sync {
            let _ = wl_callback::Event::decode(msg.header.opcode, &mut r)?;
            break;
        }
    }

    let get_global = |name: &str| -> Result<(u32, u32), Error> {
        globals
            .get(name)
            .copied()
            .ok_or_else(|| format!("global {name} not offered").into())
    };
    let (shm_name, _) = get_global(wl_shm::NAME)?;
    let shm_id = wire.bind(registry, shm_name, wl_shm::NAME, 1)?;
    let dmabuf_id = globals
        .get(zwp_linux_dmabuf_v1::NAME)
        .copied()
        .map(|(n, v)| wire.bind(registry, n, zwp_linux_dmabuf_v1::NAME, v.min(4)))
        .transpose()?;
    let (cap_mgr_name, _) = get_global(ext_image_copy_capture_manager_v1::NAME)?;
    let cap_mgr_id = wire.bind(registry, cap_mgr_name, ext_image_copy_capture_manager_v1::NAME, 1)?;

    // Resolve the target capture source (either a 0x... foreign toplevel or a wl_output name).
    let source_id = if target.starts_with("0x") {
        let (list_name, _) = get_global(ext_foreign_toplevel_list_v1::NAME)?;
        let list_id = wire.bind(registry, list_name, ext_foreign_toplevel_list_v1::NAME, 1)?;
        let (src_mgr_name, _) = get_global(ext_foreign_toplevel_image_capture_source_manager_v1::NAME)?;
        let src_mgr_id = wire.bind(
            registry,
            src_mgr_name,
            ext_foreign_toplevel_image_capture_source_manager_v1::NAME,
            1,
        )?;
        let sync2 = wire.alloc_id();
        wire.send(1, wl_display::Request::Sync { callback: NewId(sync2) })?;
        let mut handle_ids: BTreeMap<u32, String> = BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let msg = wire
                .next_message(deadline)?
                .ok_or("timed out reading foreign toplevels")?;
            let mut r = ArgReader::new(&msg.body, wire.conn.fds());
            if msg.header.object == list_id {
                if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } =
                    ext_foreign_toplevel_list_v1::Event::decode(msg.header.opcode, &mut r)?
                {
                    handle_ids.insert(toplevel.0, String::new());
                }
            } else if let Some(entry) = handle_ids.get_mut(&msg.header.object) {
                if let ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } =
                    ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut r)?
                {
                    *entry = identifier;
                }
            } else if msg.header.object == sync2 {
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut r)?;
                break;
            }
        }
        let (&handle_obj, _) = handle_ids
            .iter()
            .find(|(_, id)| id.as_str() == target)
            .ok_or_else(|| format!("window {target} not visible in ext_foreign_toplevel_list_v1"))?;
        let sid = wire.alloc_id();
        wire.send(
            src_mgr_id,
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source: NewId(sid),
                toplevel_handle: ObjectId(handle_obj),
            },
        )?;
        sid
    } else {
        let (src_mgr_name, _) = get_global(ext_output_image_capture_source_manager_v1::NAME)?;
        let src_mgr_id = wire.bind(
            registry,
            src_mgr_name,
            ext_output_image_capture_source_manager_v1::NAME,
            1,
        )?;
        let mut bound_outputs: BTreeMap<u32, String> = BTreeMap::new();
        for (name, ver) in output_globals {
            let obj = wire.bind(registry, name, wl_output::NAME, ver.min(4))?;
            bound_outputs.insert(obj, String::new());
        }
        let sync2 = wire.alloc_id();
        wire.send(1, wl_display::Request::Sync { callback: NewId(sync2) })?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let msg = wire.next_message(deadline)?.ok_or("timed out reading outputs")?;
            let mut r = ArgReader::new(&msg.body, wire.conn.fds());
            if let Some(entry) = bound_outputs.get_mut(&msg.header.object) {
                if let wl_output::Event::Name { name } = wl_output::Event::decode(msg.header.opcode, &mut r)? {
                    *entry = name;
                }
            } else if msg.header.object == sync2 {
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut r)?;
                break;
            }
        }
        let (&out_obj, _) = bound_outputs
            .iter()
            .find(|(_, name)| name.as_str() == target)
            .ok_or_else(|| format!("output {target} not found"))?;
        let sid = wire.alloc_id();
        wire.send(
            src_mgr_id,
            ext_output_image_capture_source_manager_v1::Request::CreateSource {
                source: NewId(sid),
                output: ObjectId(out_obj),
            },
        )?;
        sid
    };

    let session_id = wire.alloc_id();
    wire.send(
        cap_mgr_id,
        ext_image_copy_capture_manager_v1::Request::CreateSession {
            session: NewId(session_id),
            source: ObjectId(source_id),
            options: 0,
        },
    )?;

    let mut width = 0u32;
    let mut height = 0u32;
    let mut shm_formats = Vec::new();
    let mut dmabuf_device_dev: Option<u64> = None;
    let mut dmabuf_formats: Vec<(u32, Vec<u64>)> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let msg = wire
            .next_message(deadline)?
            .ok_or("timed out waiting for session constraints")?;
        let mut r = ArgReader::new(&msg.body, wire.conn.fds());
        if msg.header.object == 1 {
            if let wl_display::Event::Error {
                object_id,
                code,
                message,
            } = wl_display::Event::decode(msg.header.opcode, &mut r)?
            {
                return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
            }
        } else if msg.header.object == session_id {
            match ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r)? {
                ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h } => {
                    width = w;
                    height = h;
                }
                ext_image_copy_capture_session_v1::Event::ShmFormat { format } => shm_formats.push(format),
                ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                    if let Ok(bytes) = <[u8; 8]>::try_from(device.as_slice()) {
                        dmabuf_device_dev = Some(u64::from_ne_bytes(bytes));
                    } else if let Ok(bytes) = <[u8; 4]>::try_from(device.as_slice()) {
                        dmabuf_device_dev = Some(u64::from(u32::from_ne_bytes(bytes)));
                    }
                }
                ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers } => {
                    let mods: Vec<u64> = modifiers
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .copied()
                        .map(u64::from_ne_bytes)
                        .collect();
                    dmabuf_formats.push((format, mods));
                }
                ext_image_copy_capture_session_v1::Event::Done => break,
                ext_image_copy_capture_session_v1::Event::Stopped => {
                    return Err("capture session stopped immediately (missing share or locked)".into());
                }
            }
        }
    }

    let dmabuf_offered = dmabuf_device_dev.is_some() && !dmabuf_formats.is_empty();
    let constraints = RingConstraints {
        size: (width, height),
        shm_formats: &shm_formats,
        dmabuf_device: dmabuf_device_dev,
        dmabuf_formats: &dmabuf_formats,
    };
    let ring = allocate_ring(&mut wire, shm_id, dmabuf_id, &constraints, mode)?;

    let submit_frame = |wire: &mut Wire, buf_id: u32, damage_rects: &[(i32, i32, i32, i32)]| -> Result<u32, Error> {
        let frame_id = wire.alloc_id();
        wire.send(
            session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
        )?;
        wire.send(
            frame_id,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer: ObjectId(buf_id),
            },
        )?;
        for &(x, y, w, h) in damage_rects {
            wire.send(
                frame_id,
                ext_image_copy_capture_frame_v1::Request::DamageBuffer {
                    x,
                    y,
                    width: w,
                    height: h,
                },
            )?;
        }
        wire.send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture)?;
        Ok(frame_id)
    };

    let full_rect = [(0i32, 0i32, width as i32, height as i32)];
    // Frame 1 warmup into slot 0 (initial full frame).
    let f1 = submit_frame(&mut wire, ring.ids()[0], &full_rect)?;
    let mut f1_damage = 0u64;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let msg = wire.next_message(deadline)?.ok_or("timed out waiting for frame 1")?;
        let mut r = ArgReader::new(&msg.body, wire.conn.fds());
        if msg.header.object == 1 {
            if let wl_display::Event::Error {
                object_id,
                code,
                message,
            } = wl_display::Event::decode(msg.header.opcode, &mut r)?
            {
                return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
            }
        } else if msg.header.object == f1 {
            match ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)? {
                ext_image_copy_capture_frame_v1::Event::Damage { .. } => f1_damage += 1,
                ext_image_copy_capture_frame_v1::Event::Ready => break,
                ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                    return Err(format!("frame 1 failed (reason {reason})").into());
                }
                _ => {}
            }
        }
    }
    wire.send(f1, ext_image_copy_capture_frame_v1::Request::Destroy)?;

    if hold_ms > 0 {
        // Hold a parked frame so an external check can observe the standing outline and mark.
        let mut slot = 1usize;
        let mut slot_dirty: [Vec<(i32, i32, i32, i32)>; 2] = [Vec::new(), full_rect.to_vec()];
        let mut active = submit_frame(&mut wire, ring.ids()[slot], &slot_dirty[slot])?;
        eprintln!("watching");
        let _ = std::io::stderr().flush();
        let hold_end = Instant::now() + Duration::from_millis(hold_ms);
        let mut extra_frames = 0u64;
        let mut extra_damage_frames = 0u64;
        let mut frame_damage: Vec<(i32, i32, i32, i32)> = Vec::new();
        while Instant::now() < hold_end {
            if let Some(msg) = wire.next_message(hold_end)? {
                let mut r = ArgReader::new(&msg.body, wire.conn.fds());
                if msg.header.object == active {
                    match ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)? {
                        ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                            frame_damage.push((x, y, width, height));
                        }
                        ext_image_copy_capture_frame_v1::Event::Ready => {
                            extra_frames += 1;
                            if !frame_damage.is_empty() {
                                extra_damage_frames += 1;
                            }
                            slot_dirty[slot].clear();
                            slot_dirty[slot ^ 1].extend_from_slice(&frame_damage);
                            frame_damage.clear();
                            wire.send(active, ext_image_copy_capture_frame_v1::Request::Destroy)?;
                            slot ^= 1;
                            active = submit_frame(&mut wire, ring.ids()[slot], &slot_dirty[slot])?;
                        }
                        ext_image_copy_capture_frame_v1::Event::Failed { .. } => break,
                        _ => {}
                    }
                } else if msg.header.object == session_id
                    && matches!(
                        ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r)?,
                        ext_image_copy_capture_session_v1::Event::Stopped
                    )
                {
                    break;
                }
            }
        }
        let _ = wire.send(active, ext_image_copy_capture_frame_v1::Request::Destroy);
        let _ = wire.send(session_id, ext_image_copy_capture_session_v1::Request::Destroy);
        let mode_str = ring.mode_str();
        ring.destroy(&mut wire);
        println!(
            "{{\"target\":\"{target}\",\"mode\":\"{mode_str}\",\"width\":{width},\"height\":{height},\"dmabuf_offered\":{dmabuf_offered},\"frames\":{},\"damage_frames\":{}}}",
            1 + extra_frames,
            u64::from(f1_damage > 0) + extra_damage_frames
        );
        return Ok(());
    }

    if quiet_ms > 0 {
        let parked = submit_frame(&mut wire, ring.ids()[1], &full_rect)?;
        let quiet_end = Instant::now() + Duration::from_millis(quiet_ms);
        let mut unexpected = 0u64;
        while Instant::now() < quiet_end {
            if let Some(msg) = wire.next_message(quiet_end)? {
                let mut r = ArgReader::new(&msg.body, wire.conn.fds());
                if msg.header.object == 1 {
                    if let wl_display::Event::Error {
                        object_id,
                        code,
                        message,
                    } = wl_display::Event::decode(msg.header.opcode, &mut r)?
                    {
                        return Err(format!("wl_display.error({code}) on {object_id:?}: {message}").into());
                    }
                } else if msg.header.object == parked {
                    match ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)? {
                        ext_image_copy_capture_frame_v1::Event::Ready => {
                            unexpected += 1;
                            break;
                        }
                        ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                            return Err(format!("quiet capture frame failed (reason {reason})").into());
                        }
                        _ => {}
                    }
                } else if msg.header.object == session_id
                    && matches!(
                        ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r)?,
                        ext_image_copy_capture_session_v1::Event::Stopped
                    )
                {
                    return Err("quiet capture session stopped unexpectedly".into());
                }
            }
        }
        let _ = wire.send(parked, ext_image_copy_capture_frame_v1::Request::Destroy);
        let _ = wire.send(session_id, ext_image_copy_capture_session_v1::Request::Destroy);
        let mode_str = ring.mode_str();
        ring.destroy(&mut wire);
        println!(
            "{{\"target\":\"{target}\",\"mode\":\"{mode_str}\",\"width\":{width},\"height\":{height},\"dmabuf_offered\":{dmabuf_offered},\"quiet_ms\":{quiet_ms},\"quiet_frames\":{unexpected}}}"
        );
        return Ok(());
    }

    // Timed streaming benchmark over `seconds`, rotating through both ring buffers
    // and passing each buffer's accumulated client damage rects.
    let start = Instant::now();
    let end = start + Duration::from_secs_f64(seconds.max(0.1));
    let mut frames = 0u64;
    let mut damage_frames = 0u64;
    let mut slot = 1usize;
    let mut slot_dirty: [Vec<(i32, i32, i32, i32)>; 2] = [Vec::new(), full_rect.to_vec()];
    while Instant::now() < end {
        let fid = submit_frame(&mut wire, ring.ids()[slot], &slot_dirty[slot])?;
        let mut frame_damage: Vec<(i32, i32, i32, i32)> = Vec::new();
        let mut got_ready = false;
        let mut stopped = false;
        while Instant::now() < end {
            let Some(msg) = wire.next_message(end)? else {
                break;
            };
            let mut r = ArgReader::new(&msg.body, wire.conn.fds());
            if msg.header.object == fid {
                match ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut r)? {
                    ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                        frame_damage.push((x, y, width, height));
                    }
                    ext_image_copy_capture_frame_v1::Event::Ready => {
                        got_ready = true;
                        break;
                    }
                    ext_image_copy_capture_frame_v1::Event::Failed { .. } => {
                        stopped = true;
                        break;
                    }
                    _ => {}
                }
            } else if msg.header.object == session_id
                && matches!(
                    ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut r)?,
                    ext_image_copy_capture_session_v1::Event::Stopped
                )
            {
                stopped = true;
                break;
            }
        }
        let _ = wire.send(fid, ext_image_copy_capture_frame_v1::Request::Destroy);
        if got_ready {
            frames += 1;
            if !frame_damage.is_empty() {
                damage_frames += 1;
            }
            slot_dirty[slot].clear();
            slot_dirty[slot ^ 1].extend_from_slice(&frame_damage);
            slot ^= 1;
        }
        if stopped {
            break;
        }
    }
    let elapsed = start.elapsed();
    let elapsed_ms = elapsed.as_millis() as u64;
    let fps = if elapsed.as_secs_f64() > 0.0 {
        frames as f64 / elapsed.as_secs_f64()
    } else {
        0.0
    };
    let _ = wire.send(session_id, ext_image_copy_capture_session_v1::Request::Destroy);
    let mode_str = ring.mode_str();
    ring.destroy(&mut wire);
    println!(
        "{{\"target\":\"{target}\",\"mode\":\"{mode_str}\",\"width\":{width},\"height\":{height},\"dmabuf_offered\":{dmabuf_offered},\"frames\":{frames},\"elapsed_ms\":{elapsed_ms},\"fps\":{fps:.2},\"damage_frames\":{damage_frames}}}"
    );
    Ok(())
}
