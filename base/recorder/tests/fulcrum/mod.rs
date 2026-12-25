// SPDX-License-Identifier: MIT
//! A stand-in for Fulcrum's recorder socket: one display, one window, and
//! pictures that change as told.

use fulcrum_wire::protocol::crowbar_recorder_v1::{
    crowbar_recorder_grant_v1 as grant, crowbar_recorder_source_manager_v1 as recorder,
};
use fulcrum_wire::protocol::ext_foreign_toplevel_list_v1::{
    ext_foreign_toplevel_handle_v1 as handle, ext_foreign_toplevel_list_v1 as list,
};
use fulcrum_wire::protocol::ext_image_capture_source_v1::{
    ext_foreign_toplevel_image_capture_source_manager_v1 as window_sources,
    ext_output_image_capture_source_manager_v1 as output_sources,
};
use fulcrum_wire::protocol::ext_image_copy_capture_v1::{
    ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as manager,
    ext_image_copy_capture_session_v1 as session,
};
use fulcrum_wire::protocol::linux_dmabuf_v1::{zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dmabuf};
use fulcrum_wire::protocol::wayland::{
    wl_buffer, wl_callback, wl_display, wl_output, wl_registry, wl_shm, wl_shm_pool,
};
use fulcrum_wire::socket::Connection;
use fulcrum_wire::{ArgReader, ConnectionError, Encode, Incoming, NewId, ObjectId};
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) const DISPLAY: &str = "TEST-1";
pub(crate) const WINDOW: &str = "0x2a";
const DISPLAY_GLOBAL: u32 = 1;
const WINDOW_HANDLE: u32 = 0xff00_0001;
const GLOBALS: [(&str, u32); 9] = [
    (wl_output::NAME, 4),
    (wl_shm::NAME, 1),
    (list::NAME, 1),
    (window_sources::NAME, 1),
    (output_sources::NAME, 1),
    (manager::NAME, 1),
    (recorder::NAME, 2),
    (dmabuf::NAME, 4),
    ("zxdg_output_manager_v1", 3),
];

#[derive(Clone, Copy, Debug)]
pub(crate) enum Do {
    Lock,
    Unlock,
    CloseWindow,
    /// Another window comes and goes.
    PassingWindow,
    RemoveDisplay,
    Resize(u32, u32),
    HangUp,
    /// What allowed a thread's recording ends, as this.
    EndGrant(u32),
}

/// What a ticket stands for.
#[derive(Clone, Debug)]
pub(crate) struct Allowed {
    pub(crate) thread: String,
    pub(crate) window: bool,
    pub(crate) desktop_sound: bool,
    pub(crate) seconds: u32,
    /// Its serial, name and description.
    pub(crate) microphone: Option<[&'static str; 3]>,
}

/// The tickets there are, and the keys of those that were used.
type Tickets = Arc<Mutex<HashMap<String, Allowed>>>;

/// What it does with buffers in the GPU's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refuses {
    Nothing,
    /// To take them, which ends the connection.
    Import,
    /// To draw into them.
    Drawing,
}

/// What the recorder asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Seen {
    pub(crate) pointer: bool,
    pub(crate) region: Option<[i32; 4]>,
    pub(crate) window: bool,
    pub(crate) pictures: u64,
    pub(crate) in_gpu: bool,
    pub(crate) listed: bool,
    pub(crate) sessions: usize,
    /// The recorder ended the last session itself.
    pub(crate) session_ended: bool,
    /// A source was still listened to, or the camera open, as it did.
    pub(crate) heard_to_the_end: bool,
    pub(crate) windows_destroyed: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Scene {
    pub(crate) size: (u32, u32),
    /// How often the picture changes, or never after the first.
    pub(crate) changes: Option<Duration>,
    pub(crate) locked: bool,
    /// How many connections are turned away first.
    pub(crate) turned_away: usize,
    /// The device, format and modifier of the GPU's memory that is offered.
    pub(crate) gpu: Option<(u64, u32, u64)>,
    pub(crate) refuses: Refuses,
}

pub(crate) struct Fulcrum {
    pub(crate) socket: PathBuf,
    orders: Sender<Do>,
    seen: Arc<Mutex<Seen>>,
    tickets: Tickets,
}

impl Fulcrum {
    pub(crate) fn start(folder: &Path, mut scene: Scene) -> Self {
        let socket = folder.join("fulcrum");
        let listener = UnixListener::bind(&socket).unwrap();
        let (orders, told) = channel();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let shared = Arc::clone(&seen);
        let tickets = Tickets::default();
        let given = Arc::clone(&tickets);
        let folder = folder.to_owned();
        std::thread::spawn(move || {
            for _ in 0..scene.turned_away {
                drop(listener.accept());
            }
            while let Ok((stream, _)) = listener.accept() {
                let mut client = Client::new(
                    Connection::new(stream).unwrap(),
                    scene,
                    Arc::clone(&shared),
                    folder.clone(),
                    Arc::clone(&given),
                );
                if client.serve(&told).is_none() {
                    return;
                }
                scene.locked = client.scene.locked;
            }
        });
        Self {
            socket,
            orders,
            seen,
            tickets,
        }
    }

    pub(crate) fn allows(&self, ticket: &str, what: Allowed) {
        self.tickets.lock().unwrap().insert(ticket.to_owned(), what);
    }

    pub(crate) fn tell(&self, order: Do) {
        self.orders.send(order).unwrap();
    }

    pub(crate) fn seen(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
}

struct Buffer {
    /// Its pixels, or none for one in the GPU's memory.
    file: Option<Arc<File>>,
    size: (u32, u32),
}

struct Client {
    wire: Connection,
    scene: Scene,
    seen: Arc<Mutex<Seen>>,
    folder: PathBuf,
    objects: HashMap<u32, &'static str>,
    registry: u32,
    pools: HashMap<u32, Arc<File>>,
    buffers: HashMap<u32, Buffer>,
    lock: u32,
    list: u32,
    session: u32,
    attached: Option<u32>,
    waiting: Option<u32>,
    changed: Instant,
    painted: Option<Instant>,
    over: bool,
    tickets: Tickets,
    grant: u32,
    key: String,
}

impl Client {
    fn new(wire: Connection, scene: Scene, seen: Arc<Mutex<Seen>>, folder: PathBuf, tickets: Tickets) -> Self {
        Self {
            wire,
            scene,
            seen,
            folder,
            objects: HashMap::from([(1, wl_display::NAME)]),
            registry: 0,
            pools: HashMap::new(),
            buffers: HashMap::new(),
            lock: 0,
            list: 0,
            session: 0,
            attached: None,
            waiting: None,
            changed: Instant::now(),
            painted: None,
            over: false,
            tickets,
            grant: 0,
            key: String::new(),
        }
    }

    fn send(&mut self, object: u32, event: impl Encode) {
        let (bytes, fds) = event.to_message(object).unwrap();
        self.wire.queue(bytes, fds).unwrap();
    }

    /// Serves until the client leaves, or gives `None` once the test is over.
    fn serve(&mut self, orders: &Receiver<Do>) -> Option<()> {
        loop {
            loop {
                match orders.try_recv() {
                    Ok(Do::HangUp) => return Some(()),
                    Ok(order) => self.obey(order),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
                }
            }
            while let Some(incoming) = self.wire.next_message().unwrap() {
                self.request(&incoming);
            }
            self.paint();
            if self.wire.flush().is_err() || self.over {
                return Some(());
            }
            match self.wire.fill() {
                Ok(0) => std::thread::sleep(Duration::from_millis(1)),
                Ok(_) => {}
                Err(ConnectionError::Closed | ConnectionError::Io(_)) => {
                    self.session_ends();
                    return Some(());
                }
                Err(error) => panic!("{error}"),
            }
        }
    }

    /// The recorder ended its session, or hung up with one open.
    fn session_ends(&mut self) {
        if std::mem::take(&mut self.session) == 0 {
            return;
        }
        let heard = super::tools::films(&self.folder)
            || ["desktop", "microphone"]
                .iter()
                .any(|source| super::tools::listens(&self.folder, source));
        let mut seen = self.seen.lock().unwrap();
        seen.session_ended = true;
        seen.heard_to_the_end |= heard;
    }

    fn set_locked(&mut self, locked: bool) {
        self.scene.locked = locked;
        if self.lock != 0 {
            let state = u32::from(locked);
            self.send(self.lock, recorder::Event::LockState { state });
        }
    }

    fn obey(&mut self, order: Do) {
        match order {
            Do::Lock => {
                self.set_locked(true);
                self.stop();
            }
            Do::Unlock => self.set_locked(false),
            Do::CloseWindow => {
                self.stop();
                self.send(WINDOW_HANDLE, handle::Event::Closed);
            }
            Do::PassingWindow if self.list == 0 => {}
            Do::PassingWindow => {
                let toplevel = NewId(WINDOW_HANDLE + 1);
                self.objects.insert(toplevel.0, handle::NAME);
                self.send(self.list, list::Event::Toplevel { toplevel });
                self.send(toplevel.0, handle::Event::Closed);
            }
            Do::RemoveDisplay => {
                let name = DISPLAY_GLOBAL;
                self.send(self.registry, wl_registry::Event::GlobalRemove { name });
                self.stop();
            }
            Do::Resize(width, height) => {
                self.scene.size = (width, height);
                self.changed = Instant::now();
                self.constraints();
            }
            Do::HangUp => {}
            Do::EndGrant(ending) => {
                self.tickets.lock().unwrap().remove(&self.key);
                self.send(self.grant, grant::Event::Ended { ending });
                self.stop();
            }
        }
    }

    fn stop(&mut self) {
        self.fail(frame::failure_reason::STOPPED);
        if self.session != 0 {
            self.send(self.session, session::Event::Stopped);
        }
    }

    fn fail(&mut self, reason: u32) {
        if let Some(frame) = self.waiting.take() {
            self.send(frame, frame::Event::Failed { reason });
        }
    }

    fn constraints(&mut self) {
        let (width, height) = self.scene.size;
        self.send(self.session, session::Event::BufferSize { width, height });
        for format in [wl_shm::format::ARGB8888, wl_shm::format::XRGB8888] {
            self.send(self.session, session::Event::ShmFormat { format });
        }
        if let Some((device, format, modifier)) = self.scene.gpu {
            let (device, modifiers) = (device.to_ne_bytes().to_vec(), modifier.to_ne_bytes().to_vec());
            self.send(self.session, session::Event::DmabufDevice { device });
            self.send(self.session, session::Event::DmabufFormat { format, modifiers });
        }
        self.send(self.session, session::Event::Done);
    }

    fn paint(&mut self) {
        let (Some(frame), Some(buffer)) = (self.waiting, self.attached) else {
            return;
        };
        let buffer = &self.buffers[&buffer];
        if buffer.file.is_none() && self.scene.refuses == Refuses::Drawing {
            return self.fail(frame::failure_reason::UNKNOWN);
        }
        if buffer.size != self.scene.size {
            return self.fail(frame::failure_reason::BUFFER_CONSTRAINTS);
        }
        let due = self.painted.is_none_or(|painted| {
            self.scene.changes.is_some_and(|every| painted.elapsed() >= every) || self.changed > painted
        });
        if !due {
            return;
        }
        let mut seen = self.seen.lock().unwrap();
        seen.pictures += 1;
        let shade = (seen.pictures * 5) as u8;
        drop(seen);
        let (width, height) = buffer.size;
        if let Some(file) = &buffer.file {
            file.write_all_at(&vec![shade; (width * height * 4) as usize], 0)
                .unwrap();
        }
        self.painted = Some(Instant::now());
        self.waiting = None;
        self.send(frame, frame::Event::Ready);
    }

    /// Answers a ticket, which is used up, or the key it was changed for.
    fn redeem(&mut self, id: u32, ticket: &str) {
        self.grant = id;
        let mut tickets = self.tickets.lock().unwrap();
        let Some(allowed) = tickets.remove(ticket) else {
            drop(tickets);
            return self.send(id, grant::Event::Refused);
        };
        self.key = format!("key of {}", ticket.trim_start_matches("key of "));
        tickets.insert(self.key.clone(), allowed.clone());
        drop(tickets);
        let [microphone, microphone_name, microphone_description] = allowed
            .microphone
            .map_or([None, None, None], |words| words.map(|word| Some(word.to_owned())));
        self.send(
            id,
            grant::Event::Granted {
                key: self.key.clone(),
                thread: allowed.thread,
                window_id: allowed.window.then(|| WINDOW.to_owned()),
                display: (!allowed.window).then(|| DISPLAY.to_owned()),
                desktop_sound: u32::from(allowed.desktop_sound),
                seconds: allowed.seconds,
                microphone,
                microphone_name,
                microphone_description,
            },
        );
    }

    fn bind(&mut self, name: u32, id: u32) {
        let interface = GLOBALS[name as usize - 1].0;
        self.objects.insert(id, interface);
        match interface {
            wl_output::NAME => {
                self.send(id, wl_output::Event::Name { name: DISPLAY.into() });
                self.send(id, wl_output::Event::Done);
            }
            list::NAME => {
                self.list = id;
                self.seen.lock().unwrap().listed = true;
                let toplevel = NewId(WINDOW_HANDLE);
                self.objects.insert(WINDOW_HANDLE, handle::NAME);
                self.send(id, list::Event::Toplevel { toplevel });
                let identifier = WINDOW.to_owned();
                self.send(WINDOW_HANDLE, handle::Event::Identifier { identifier });
                self.send(WINDOW_HANDLE, handle::Event::Done);
            }
            recorder::NAME => {
                self.lock = id;
                let state = u32::from(self.scene.locked);
                self.send(id, recorder::Event::LockState { state });
            }
            _ => {}
        }
    }

    fn request(&mut self, incoming: &Incoming) {
        let object = incoming.header.object;
        let opcode = incoming.header.opcode;
        let interface = self
            .objects
            .get(&object)
            .copied()
            .unwrap_or_else(|| panic!("no object {object}"));
        let args = &mut ArgReader::new(&incoming.body, self.wire.fds());
        match interface {
            wl_display::NAME => match wl_display::Request::decode(opcode, args).unwrap() {
                wl_display::Request::Sync { callback } => {
                    self.send(callback.0, wl_callback::Event::Done { callback_data: 0 });
                    self.send(1, wl_display::Event::DeleteId { id: callback.0 });
                }
                wl_display::Request::GetRegistry { registry } => {
                    self.registry = registry.0;
                    self.objects.insert(registry.0, wl_registry::NAME);
                    for (name, (interface, version)) in (1..).zip(GLOBALS) {
                        let interface = interface.to_owned();
                        self.send(
                            registry.0,
                            wl_registry::Event::Global {
                                name,
                                interface,
                                version,
                            },
                        );
                    }
                }
            },
            wl_registry::NAME => {
                let wl_registry::Request::Bind { name, id } = wl_registry::Request::decode(opcode, args).unwrap();
                self.bind(name, id.id);
            }
            wl_shm::NAME => {
                if let wl_shm::Request::CreatePool { id, fd, .. } = wl_shm::Request::decode(opcode, args).unwrap() {
                    self.objects.insert(id.0, wl_shm_pool::NAME);
                    self.pools.insert(id.0, Arc::new(File::from(fd)));
                }
            }
            wl_shm_pool::NAME => match wl_shm_pool::Request::decode(opcode, args).unwrap() {
                wl_shm_pool::Request::CreateBuffer {
                    id,
                    width,
                    height,
                    stride,
                    ..
                } => {
                    assert_eq!(stride, width * 4);
                    self.objects.insert(id.0, wl_buffer::NAME);
                    let file = Some(Arc::clone(&self.pools[&object]));
                    let size = (width as u32, height as u32);
                    self.buffers.insert(id.0, Buffer { file, size });
                }
                _ => {
                    self.pools.remove(&object);
                }
            },
            dmabuf::NAME => {
                if let dmabuf::Request::CreateParams { params_id } = dmabuf::Request::decode(opcode, args).unwrap() {
                    self.objects.insert(params_id.0, params::NAME);
                }
            }
            params::NAME => match params::Request::decode(opcode, args).unwrap() {
                params::Request::Add {
                    modifier_hi,
                    modifier_lo,
                    ..
                } => {
                    let modifier = (u64::from(modifier_hi) << 32) | u64::from(modifier_lo);
                    assert_eq!(Some(modifier), self.scene.gpu.map(|(_, _, modifier)| modifier));
                }
                params::Request::CreateImmed {
                    buffer_id,
                    width,
                    height,
                    format,
                    ..
                } => {
                    assert_eq!(Some(format), self.scene.gpu.map(|(_, format, _)| format));
                    self.objects.insert(buffer_id.0, wl_buffer::NAME);
                    let size = (width as u32, height as u32);
                    self.buffers.insert(buffer_id.0, Buffer { file: None, size });
                    self.seen.lock().unwrap().in_gpu = true;
                    if self.scene.refuses == Refuses::Import {
                        let event = wl_display::Event::Error {
                            object_id: ObjectId(object),
                            code: params::error::INVALID_WL_BUFFER,
                            message: "the buffer cannot be imported".to_owned(),
                        };
                        self.send(1, event);
                        self.over = true;
                    }
                }
                _ => {}
            },
            handle::NAME => {
                assert!(matches!(
                    handle::Request::decode(opcode, args).unwrap(),
                    handle::Request::Destroy
                ));
                self.seen.lock().unwrap().windows_destroyed += 1;
            }
            wl_buffer::NAME => {
                self.buffers.remove(&object);
            }
            recorder::NAME => match recorder::Request::decode(opcode, args).unwrap() {
                recorder::Request::CreateRegionSource {
                    source,
                    x,
                    y,
                    width,
                    height,
                    ..
                } => {
                    self.objects.insert(source.0, "source");
                    self.seen.lock().unwrap().region = Some([x, y, width, height]);
                }
                recorder::Request::Redeem { id, ticket } => {
                    self.objects.insert(id.0, grant::NAME);
                    self.redeem(id.0, &ticket);
                }
                recorder::Request::Destroy => {}
            },
            grant::NAME => {
                if let grant::Request::CreateSource { source } = grant::Request::decode(opcode, args).unwrap() {
                    self.objects.insert(source.0, "source");
                }
            }
            output_sources::NAME => {
                if let output_sources::Request::CreateSource { source, .. } =
                    output_sources::Request::decode(opcode, args).unwrap()
                {
                    self.objects.insert(source.0, "source");
                }
            }
            window_sources::NAME => {
                if let window_sources::Request::CreateSource {
                    source,
                    toplevel_handle,
                } = window_sources::Request::decode(opcode, args).unwrap()
                {
                    assert_eq!(toplevel_handle, ObjectId(WINDOW_HANDLE));
                    self.objects.insert(source.0, "source");
                    self.seen.lock().unwrap().window = true;
                }
            }
            manager::NAME => {
                if let manager::Request::CreateSession { session, options, .. } =
                    manager::Request::decode(opcode, args).unwrap()
                {
                    self.session = session.0;
                    self.objects.insert(session.0, session::NAME);
                    let mut seen = self.seen.lock().unwrap();
                    seen.pointer = options == manager::options::PAINT_CURSORS;
                    seen.sessions += 1;
                    seen.session_ended = false;
                    drop(seen);
                    self.constraints();
                }
            }
            session::NAME => match session::Request::decode(opcode, args).unwrap() {
                session::Request::CreateFrame { frame } => {
                    assert!(
                        !self.objects.values().any(|kind| *kind == frame::NAME),
                        "one frame at a time"
                    );
                    self.objects.insert(frame.0, frame::NAME);
                }
                session::Request::Destroy => self.session_ends(),
            },
            frame::NAME => match frame::Request::decode(opcode, args).unwrap() {
                frame::Request::Destroy => {
                    self.objects.remove(&object);
                    self.waiting = None;
                    self.attached = None;
                }
                frame::Request::AttachBuffer { buffer } => self.attached = Some(buffer.0),
                frame::Request::Capture => self.waiting = Some(object),
                frame::Request::DamageBuffer { .. } => {}
            },
            _ => {}
        }
    }
}
