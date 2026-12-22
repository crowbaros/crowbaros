// SPDX-License-Identifier: MIT
//! One capture session on the socket Fulcrum keeps for the recorder.

use crate::encode::{DmabufOffer, Memory, Offer};
use crate::gpu::Format;
use crate::picture::Size;
use crowbar_protocol::recorder::{Ending, Microphone, Target};
use fulcrum_wire::client::{self, Connect, Received, SendError, Session};
use fulcrum_wire::protocol::crowbar_recorder_v1::{
    crowbar_recorder_grant_v1 as grant, crowbar_recorder_source_manager_v1 as recorder,
};
use fulcrum_wire::protocol::ext_foreign_toplevel_list_v1::{
    ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1,
};
use fulcrum_wire::protocol::ext_image_capture_source_v1::{
    ext_foreign_toplevel_image_capture_source_manager_v1 as window_sources, ext_image_capture_source_v1,
    ext_output_image_capture_source_manager_v1 as output_sources,
};
use fulcrum_wire::protocol::ext_image_copy_capture_v1::{
    ext_image_copy_capture_frame_v1 as frame, ext_image_copy_capture_manager_v1 as manager,
    ext_image_copy_capture_session_v1 as session,
};
use fulcrum_wire::protocol::linux_dmabuf_v1::{zwp_linux_buffer_params_v1 as params, zwp_linux_dmabuf_v1 as dmabuf};
use fulcrum_wire::protocol::wayland::{wl_buffer, wl_callback, wl_output, wl_shm, wl_shm_pool};
use fulcrum_wire::{ArgReader, ConnectionError, Encode, Incoming, ObjectId};
use std::collections::{HashMap, VecDeque};
use std::fmt::Display;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

const LOCK_TIMEOUT: Duration = Duration::from_secs(1);
const RETRY_TIMEOUT: Duration = Duration::from_secs(1);
const RETRY_INTERVAL: Duration = Duration::from_millis(50);
/// How often who waits for the socket asks whether to go on.
const GIVE_UP_INTERVAL: Duration = Duration::from_millis(20);
const WAIT_SLICE: Duration = Duration::from_millis(100);
/// The version of `wl_output` that says a display's name.
const OUTPUT_VERSION: u32 = 4;
/// The version of the recorder's manager that takes tickets.
const GRANTING_VERSION: u32 = 2;
/// The version of `zwp_linux_dmabuf_v1` that lists no formats when bound.
const DMABUF_VERSION: u32 = 4;

/// Why there is no session.
#[derive(Debug)]
pub(crate) enum NoSession {
    Locked,
    NoTarget,
    /// Fulcrum does not allow what a ticket or a grant stands for.
    NotAllowed,
    Failed(io::Error),
}

impl From<io::Error> for NoSession {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// What Fulcrum lets the recorder record for a thread. All of it is Fulcrum's
/// word, and none of it that of whoever brought the ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    /// Goes on with this grant on another connection.
    pub key: String,
    pub thread: String,
    pub target: Target,
    pub desktop_sound: bool,
    pub microphone: Option<Microphone>,
    /// The longest the recording may be.
    pub limit: Duration,
}

/// What to capture.
#[derive(Clone, Debug)]
pub(crate) enum Errand {
    /// What the person chose.
    Persons(Target),
    /// What Fulcrum allowed a thread, and the stamp its file is to be named by.
    Threads(Grant, String),
}

impl Errand {
    pub(crate) fn target(&self) -> &Target {
        match self {
            Self::Persons(target) | Self::Threads(Grant { target, .. }, _) => target,
        }
    }

    pub(crate) fn grant(&self) -> Option<&Grant> {
        match self {
            Self::Persons(_) => None,
            Self::Threads(grant, _) => Some(grant),
        }
    }
}

/// What Fulcrum said.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Happening {
    /// New buffers are needed.
    Offer(Offer),
    /// The buffer asked for holds a picture.
    Filled(usize),
    /// The buffer asked for holds none, and another may be asked for.
    Missed(usize),
    /// Nothing more comes.
    Over(Ending),
}

/// Fulcrum's socket for the recorder, which takes one connection at a time.
pub(crate) struct Fulcrum {
    socket: PathBuf,
    turns: Arc<Turns>,
}

/// Whether someone has the socket.
#[derive(Default)]
struct Turns {
    taken: Mutex<bool>,
    freed: Condvar,
}

/// The right to the socket, until it is dropped.
struct Ticket(Arc<Turns>);

impl Ticket {
    /// Wait for the socket, until `by` or until it is given up.
    fn wait(turns: &Arc<Turns>, by: Instant, given_up: &dyn Fn() -> bool) -> Option<Self> {
        loop {
            let left = by.saturating_duration_since(Instant::now());
            let mut taken = turns
                .freed
                .wait_timeout_while(
                    turns.taken.lock().unwrap_or_else(PoisonError::into_inner),
                    left.min(GIVE_UP_INTERVAL),
                    |taken| *taken,
                )
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            if !std::mem::replace(&mut *taken, true) {
                return Some(Self(Arc::clone(turns)));
            }
            drop(taken);
            if left.is_zero() || given_up() {
                return None;
            }
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        *self.0.taken.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.0.freed.notify_all();
    }
}

/// A session, and its turn on the socket.
pub(crate) struct Turn {
    pub capture: Capture,
    _ticket: Ticket,
}

impl Fulcrum {
    pub(crate) fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            turns: Arc::default(),
        }
    }

    /// Begin a session on what `errand` names, by `by`.
    pub(crate) fn capture(&self, errand: &Errand, pointer: bool, by: Instant) -> Result<Turn, NoSession> {
        self.capture_unless(errand, pointer, by, &|| false)
    }

    /// Begin a session as [`Fulcrum::capture`] does, unless it is given up while
    /// another has the socket.
    pub(crate) fn capture_unless(
        &self,
        errand: &Errand,
        pointer: bool,
        by: Instant,
        given_up: &dyn Fn() -> bool,
    ) -> Result<Turn, NoSession> {
        let ticket = Ticket::wait(&self.turns, by, given_up).ok_or_else(|| lost("another recording has it"))?;
        let capture = Self::persist(by, || Capture::open(&self.socket, errand, pointer, by))?;
        Ok(Turn {
            capture,
            _ticket: ticket,
        })
    }

    /// Learn what a ticket stands for, which uses it up, by `by`.
    pub(crate) fn redeem(&self, ticket: &str, by: Instant) -> Result<Grant, NoSession> {
        let _ticket = Ticket::wait(&self.turns, by, &|| false).ok_or_else(|| lost("another recording has it"))?;
        let mut capture = Self::persist(by, || Capture::connect(&self.socket, by))?;
        if capture.locked {
            return Err(NoSession::Locked);
        }
        capture.redeem(ticket, by)
    }

    /// Fulcrum turns a connection away until it has seen the last one end, so a
    /// failure is tried again for a moment.
    fn persist<T>(by: Instant, mut attempt: impl FnMut() -> Result<T, NoSession>) -> Result<T, NoSession> {
        let retry_until = by.min(Instant::now() + RETRY_TIMEOUT);
        loop {
            match attempt() {
                Err(NoSession::Failed(_)) if Instant::now() < retry_until => std::thread::sleep(RETRY_INTERVAL),
                done => return done,
            }
        }
    }

    /// Whether the desktop is there and not locked. It is while it is recorded.
    pub(crate) fn unlocked(&self) -> bool {
        let Some(_ticket) = Ticket::wait(&self.turns, Instant::now(), &|| false) else {
            return true;
        };
        Capture::connect(&self.socket, Instant::now() + LOCK_TIMEOUT).is_ok_and(|capture| !capture.locked)
    }
}

fn lost(error: impl Display) -> io::Error {
    io::Error::other(format!("The connection to Fulcrum failed: {error}"))
}

impl From<SendError> for NoSession {
    fn from(error: SendError) -> Self {
        Self::Failed(lost(error))
    }
}

/// What the recording follows, and how its going away is told.
#[derive(Clone, Copy, Debug)]
enum Subject {
    Display {
        global: u32,
    },
    Window {
        handle: u32,
    },
    /// A window that no list names to the recorder.
    GrantedWindow,
}

struct Output {
    global: u32,
    object: u32,
    name: Option<String>,
}

pub(crate) struct Capture {
    wayland: Session,
    outputs: Vec<Output>,
    windows: HashMap<u32, Option<String>>,
    list: u32,
    shm: u32,
    dmabuf: u32,
    lock: u32,
    grant: u32,
    /// What Fulcrum answered to a ticket or a key.
    granted: Option<Option<Grant>>,
    session: u32,
    subject: Option<Subject>,
    offer: Offer,
    size: Size,
    buffers: Vec<u32>,
    asked: Option<(u32, usize)>,
    settled: Option<u32>,
    /// The frame asked for is already given back to Fulcrum.
    recalled: bool,
    locked: bool,
    happenings: VecDeque<Happening>,
}

impl Capture {
    /// Connect to `socket` and learn what there is to record, by `by`.
    fn connect(socket: &Path, by: Instant) -> Result<Self, NoSession> {
        let stream = client::connect(socket, Connect::Before(by)).map_err(lost)?;
        let nothing = Size { width: 0, height: 0 };
        let mut this = Self {
            wayland: Session::new(stream).map_err(lost)?,
            outputs: Vec::new(),
            windows: HashMap::new(),
            list: 0,
            shm: 0,
            dmabuf: 0,
            lock: 0,
            grant: 0,
            granted: None,
            session: 0,
            subject: None,
            offer: Offer {
                size: nothing,
                shm_formats: Vec::new(),
                dmabuf: None,
            },
            size: nothing,
            buffers: Vec::new(),
            asked: None,
            settled: None,
            recalled: false,
            locked: false,
            happenings: VecDeque::new(),
        };
        this.wayland.get_registry()?;
        this.settle(by)?;
        this.shm = this.bind(wl_shm::NAME, 1)?;
        this.lock = this.bind(recorder::NAME, GRANTING_VERSION)?;
        let displays: Vec<_> = this
            .wayland
            .globals()
            .iter()
            .filter(|global| global.interface == wl_output::NAME)
            .map(|global| (global.name, global.version.min(OUTPUT_VERSION)))
            .collect();
        for (global, version) in displays {
            let object = this.wayland.bind(global, wl_output::NAME, version)?;
            this.outputs.push(Output {
                global,
                object,
                name: None,
            });
        }
        this.settle(by)?;
        Ok(this)
    }

    /// Begin a session on what `errand` names, by `by`.
    fn open(socket: &Path, errand: &Errand, pointer: bool, by: Instant) -> Result<Self, NoSession> {
        let mut this = Self::connect(socket, by)?;
        if this.locked {
            return Err(NoSession::Locked);
        }
        let source = match errand {
            Errand::Threads(grant, _) => {
                let target = this.redeem(&grant.key, by)?.target;
                this.granted_source(&target)?
            }
            Errand::Persons(target) => {
                if matches!(target, Target::Window { .. }) {
                    this.list = this.bind(ext_foreign_toplevel_list_v1::NAME, 1)?;
                    this.settle(by)?;
                }
                this.source(target)?
            }
        };
        let manager = this.bind(manager::NAME, 1)?;
        let session = this.wayland.new_id(session::NAME);
        this.session = session.0;
        let options = if pointer { manager::options::PAINT_CURSORS } else { 0 };
        this.send(
            manager,
            manager::Request::CreateSession {
                session,
                source: ObjectId(source),
                options,
            },
        )?;
        this.send(source, ext_image_capture_source_v1::Request::Destroy)?;
        Ok(this)
    }

    fn bind(&mut self, interface: &'static str, version: u32) -> io::Result<u32> {
        let name = self
            .wayland
            .global(interface)
            .map(|global| global.name)
            .ok_or_else(|| io::Error::other(format!("Fulcrum does not offer the recorder {interface}.")))?;
        self.wayland.bind(name, interface, version).map_err(lost)
    }

    fn send(&mut self, object: u32, request: impl Encode) -> io::Result<()> {
        self.wayland.queue(object, request).map_err(lost)
    }

    /// Ask Fulcrum what a ticket or a key stands for.
    fn redeem(&mut self, ticket: &str, by: Instant) -> Result<Grant, NoSession> {
        let id = self.wayland.new_id(grant::NAME);
        self.grant = id.0;
        let ticket = ticket.to_owned();
        self.send(self.lock, recorder::Request::Redeem { id, ticket })?;
        self.settle(by)?;
        self.granted
            .take()
            .ok_or_else(|| lost("it did not say what a ticket is for"))?
            .ok_or(NoSession::NotAllowed)
    }

    /// The source of what was granted. Fulcrum made its choice, so the target
    /// only says what it is when it goes away.
    fn granted_source(&mut self, target: &Target) -> Result<u32, NoSession> {
        self.subject = Some(match target {
            Target::Window { .. } => Subject::GrantedWindow,
            Target::Display { output } | Target::Region { output, .. } => Subject::Display {
                global: self.output(output)?.global,
            },
        });
        let source = self.wayland.new_id(ext_image_capture_source_v1::NAME);
        self.send(self.grant, grant::Request::CreateSource { source })?;
        Ok(source.0)
    }

    fn output(&self, name: &str) -> Result<&Output, NoSession> {
        self.outputs
            .iter()
            .find(|output| output.name.as_deref() == Some(name))
            .ok_or(NoSession::NoTarget)
    }

    fn source(&mut self, target: &Target) -> Result<u32, NoSession> {
        let source = match target {
            Target::Display { output } | Target::Region { output, .. } => {
                let &Output { global, object, .. } = self.output(output)?;
                self.subject = Some(Subject::Display { global });
                let source = self.wayland.new_id(ext_image_capture_source_v1::NAME);
                let output = ObjectId(object);
                if let &Target::Region {
                    x, y, width, height, ..
                } = target
                {
                    if x < 0 || y < 0 || width <= 0 || height <= 0 {
                        return Err(NoSession::NoTarget);
                    }
                    let request = recorder::Request::CreateRegionSource {
                        source,
                        output,
                        x,
                        y,
                        width,
                        height,
                    };
                    self.send(self.lock, request)?;
                } else {
                    let manager = self.bind(output_sources::NAME, 1)?;
                    self.send(manager, output_sources::Request::CreateSource { source, output })?;
                }
                source
            }
            Target::Window { id } => {
                let handle = self
                    .windows
                    .iter()
                    .find_map(|(handle, name)| (name.as_deref() == Some(id)).then_some(*handle))
                    .ok_or(NoSession::NoTarget)?;
                self.subject = Some(Subject::Window { handle });
                let manager = self.bind(window_sources::NAME, 1)?;
                let source = self.wayland.new_id(ext_image_capture_source_v1::NAME);
                self.send(
                    manager,
                    window_sources::Request::CreateSource {
                        source,
                        toplevel_handle: ObjectId(handle),
                    },
                )?;
                source
            }
        };
        Ok(source.0)
    }

    /// Wait until Fulcrum has handled everything sent so far.
    fn settle(&mut self, by: Instant) -> io::Result<()> {
        let callback = self.wayland.sync().map_err(lost)?;
        while self.settled != Some(callback) {
            self.flush(by)?;
            match self.wayland.next_before(by, WAIT_SLICE).map_err(lost)? {
                Some(incoming) => self.take_in(incoming)?,
                None => return Err(lost("it did not answer")),
            }
        }
        Ok(())
    }

    fn flush(&mut self, by: Instant) -> io::Result<()> {
        if self.wayland.flush_before(by, WAIT_SLICE).map_err(lost)? {
            Ok(())
        } else {
            Err(lost("it is not reading"))
        }
    }

    /// What happened next, waiting for it until `until`.
    pub(crate) fn next(&mut self, until: Instant) -> io::Result<Option<Happening>> {
        loop {
            if let Some(happening) = self.happenings.pop_front() {
                return Ok(Some(happening));
            }
            self.flush(Instant::now() + WAIT_SLICE * 10)?;
            match self.wayland.next_before(until, WAIT_SLICE).map_err(lost)? {
                Some(incoming) => self.take_in(incoming)?,
                None => return Ok(None),
            }
        }
    }

    /// Read what Fulcrum says until `until`, and keep it for later. Gives what
    /// ended the session, if anything did.
    pub(crate) fn watch(&mut self, until: Instant) -> io::Result<Option<Ending>> {
        self.flush(Instant::now() + WAIT_SLICE)?;
        while self.over().is_none() {
            match self.wayland.next_before(until, WAIT_SLICE).map_err(lost)? {
                Some(incoming) => self.take_in(incoming)?,
                None => break,
            }
        }
        Ok(self.over())
    }

    fn over(&self) -> Option<Ending> {
        self.happenings.iter().find_map(|happening| match happening {
            Happening::Over(ending) => Some(*ending),
            _ => None,
        })
    }

    /// What ended the session, once everything Fulcrum said by now is read.
    pub(crate) fn ending(&mut self, by: Instant) -> io::Result<Option<Ending>> {
        self.settle(by)?;
        Ok(self.over())
    }

    /// Capture into these buffers from now on.
    pub(crate) fn attach(&mut self, size: Size, memory: Vec<Memory>) -> io::Result<()> {
        for buffer in std::mem::take(&mut self.buffers) {
            self.send(buffer, wl_buffer::Request::Destroy)?;
        }
        self.size = size;
        let [width, height] = [size.width, size.height].map(|length| i32::try_from(length).unwrap_or(i32::MAX));
        for memory in memory {
            let id = self.wayland.new_id(wl_buffer::NAME);
            match memory {
                Memory::Shm { fd, format, stride } => {
                    let stride = i32::try_from(stride).map_err(io::Error::other)?;
                    let pool = self.wayland.new_id(wl_shm_pool::NAME);
                    let bytes = stride.saturating_mul(height);
                    self.send(
                        self.shm,
                        wl_shm::Request::CreatePool {
                            id: pool,
                            fd,
                            size: bytes,
                        },
                    )?;
                    self.send(
                        pool.0,
                        wl_shm_pool::Request::CreateBuffer {
                            id,
                            offset: 0,
                            width,
                            height,
                            stride,
                            format,
                        },
                    )?;
                    self.send(pool.0, wl_shm_pool::Request::Destroy)?;
                }
                Memory::Dmabuf {
                    planes,
                    format,
                    modifier,
                } => {
                    if self.dmabuf == 0 {
                        self.dmabuf = self.bind(dmabuf::NAME, DMABUF_VERSION)?;
                    }
                    let params_id = self.wayland.new_id(params::NAME);
                    self.send(self.dmabuf, dmabuf::Request::CreateParams { params_id })?;
                    for (plane_idx, plane) in (0..).zip(planes) {
                        self.send(
                            params_id.0,
                            params::Request::Add {
                                fd: plane.descriptor,
                                plane_idx,
                                offset: plane.offset,
                                stride: plane.stride,
                                modifier_hi: (modifier >> 32) as u32,
                                modifier_lo: modifier as u32,
                            },
                        )?;
                    }
                    self.send(
                        params_id.0,
                        params::Request::CreateImmed {
                            buffer_id: id,
                            width,
                            height,
                            format,
                            flags: 0,
                        },
                    )?;
                    self.send(params_id.0, params::Request::Destroy)?;
                }
            }
            self.buffers.push(id.0);
        }
        Ok(())
    }

    /// Whether a picture is asked for and has not come.
    pub(crate) fn asked(&self) -> bool {
        self.asked.is_some()
    }

    /// Ask for the next picture in a buffer. Fulcrum answers once something
    /// changed.
    pub(crate) fn ask(&mut self, buffer: usize) -> io::Result<()> {
        let object = *self
            .buffers
            .get(buffer)
            .ok_or_else(|| io::Error::other("There is no such buffer."))?;
        let frame = self.wayland.new_id(frame::NAME);
        self.send(self.session, session::Request::CreateFrame { frame })?;
        self.send(
            frame.0,
            frame::Request::AttachBuffer {
                buffer: ObjectId(object),
            },
        )?;
        let [width, height] = [self.size.width, self.size.height].map(|side| i32::try_from(side).unwrap_or(i32::MAX));
        self.send(
            frame.0,
            frame::Request::DamageBuffer {
                x: 0,
                y: 0,
                width,
                height,
            },
        )?;
        self.send(frame.0, frame::Request::Capture)?;
        self.asked = Some((frame.0, buffer));
        Ok(())
    }

    /// Give up on the picture asked for, as new buffers take its place.
    pub(crate) fn withdraw(&mut self) -> io::Result<()> {
        self.asked
            .take()
            .map_or(Ok(()), |(frame, _)| self.send(frame, frame::Request::Destroy))
    }

    /// Take back the picture asked for, by `by`, and give its buffer. One that
    /// was already on its way happens instead.
    pub(crate) fn recall(&mut self, by: Instant) -> io::Result<Option<usize>> {
        let Some((frame, _)) = self.asked else {
            return Ok(None);
        };
        self.send(frame, frame::Request::Destroy)?;
        self.recalled = true;
        let settled = self.settle(by);
        self.recalled = false;
        settled?;
        Ok(self.asked.take().map(|(_, buffer)| buffer))
    }

    /// End the session. Fulcrum shows a lock screen once every session a lock
    /// stopped is ended.
    pub(crate) fn close(&mut self) -> io::Result<()> {
        self.send(self.session, session::Request::Destroy)?;
        self.flush(Instant::now() + WAIT_SLICE)
    }

    fn take_in(&mut self, incoming: Incoming) -> io::Result<()> {
        match self.wayland.sort(incoming) {
            Received::Error(error) => return Err(lost(error.message)),
            Received::Unreadable(_, error) => return Err(lost(error)),
            Received::Handled => {
                if let Some(Subject::Display { global }) = self.subject
                    && !self.wayland.globals().iter().any(|known| known.name == global)
                {
                    self.happenings.push_back(Happening::Over(Ending::DisplayRemoved));
                }
            }
            Received::Event(incoming) => self.event(&incoming).map_err(lost)?,
        }
        Ok(())
    }

    fn event(&mut self, incoming: &Incoming) -> Result<(), ConnectionError> {
        let object = incoming.header.object;
        let opcode = incoming.header.opcode;
        let mut args = ArgReader::new(&incoming.body, self.wayland.fds());
        if object == self.session {
            let event = session::Event::decode(opcode, &mut args)?;
            self.session_event(event);
        } else if self.asked.is_some_and(|(frame, _)| frame == object) {
            let event = frame::Event::decode(opcode, &mut args)?;
            self.frame_event(&event);
        } else if object == self.grant {
            let event = grant::Event::decode(opcode, &mut args)?;
            self.grant_event(event);
        } else if object == self.lock {
            let recorder::Event::LockState { state } = recorder::Event::decode(opcode, &mut args)?;
            self.locked = state != recorder::lock_state::UNLOCKED;
            if self.locked {
                self.happenings.push_back(Happening::Over(Ending::Locked));
            }
        } else if object == self.list {
            if let ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } =
                ext_foreign_toplevel_list_v1::Event::decode(opcode, &mut args)?
            {
                self.windows.insert(toplevel.0, None);
            }
        } else if self.windows.contains_key(&object) {
            let event = ext_foreign_toplevel_handle_v1::Event::decode(opcode, &mut args)?;
            self.window_event(object, event);
        } else if let Some(output) = self.outputs.iter_mut().find(|output| output.object == object) {
            if let wl_output::Event::Name { name } = wl_output::Event::decode(opcode, &mut args)? {
                output.name = Some(name);
            }
        } else if self.wayland.interface(object) == Some(wl_callback::NAME) {
            self.settled = Some(object);
        }
        Ok(())
    }

    fn grant_event(&mut self, event: grant::Event) {
        match event {
            grant::Event::Granted {
                key,
                thread,
                window_id,
                display,
                desktop_sound,
                seconds,
                microphone,
                microphone_name,
                microphone_description,
            } => {
                let target = match (window_id, display) {
                    (Some(id), None) => Some(Target::Window { id }),
                    (None, Some(output)) => Some(Target::Display { output }),
                    _ => None,
                };
                let microphone = match (microphone, microphone_name, microphone_description) {
                    (None, ..) => Some(None),
                    (Some(serial), Some(name), Some(description)) => Some(Some(Microphone {
                        serial,
                        name,
                        description,
                    })),
                    _ => None,
                };
                let grant = target.zip(microphone).map(|(target, microphone)| Grant {
                    key,
                    thread,
                    target,
                    desktop_sound: desktop_sound == 1,
                    microphone,
                    limit: Duration::from_secs(u64::from(seconds)),
                });
                self.granted = Some(grant);
            }
            grant::Event::Refused => self.granted = Some(None),
            grant::Event::Ended { ending } => {
                let ending = match ending {
                    grant::ending::SHARE_ENDED => Ending::ShareEnded,
                    grant::ending::TURN_ENDED => Ending::TurnEnded,
                    _ => Ending::Stopped,
                };
                self.happenings.push_back(Happening::Over(ending));
            }
        }
    }

    fn window_event(&mut self, handle: u32, event: ext_foreign_toplevel_handle_v1::Event) {
        match event {
            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                self.windows.insert(handle, Some(identifier));
            }
            ext_foreign_toplevel_handle_v1::Event::Closed => {
                self.windows.remove(&handle);
                let _ = self
                    .wayland
                    .queue(handle, ext_foreign_toplevel_handle_v1::Request::Destroy);
                if matches!(self.subject, Some(Subject::Window { handle: followed }) if followed == handle) {
                    self.happenings.push_back(Happening::Over(Ending::WindowClosed));
                }
            }
            _ => {}
        }
    }

    fn session_event(&mut self, event: session::Event) {
        match event {
            session::Event::BufferSize { width, height } => self.offer.size = Size { width, height },
            session::Event::ShmFormat { format } => self.offer.shm_formats.push(format),
            session::Event::DmabufDevice { device } => {
                self.offer.dmabuf = device.try_into().ok().map(|device| DmabufOffer {
                    device: u64::from_ne_bytes(device),
                    formats: Vec::new(),
                });
            }
            session::Event::DmabufFormat { format, modifiers } => {
                if let Some(offer) = &mut self.offer.dmabuf {
                    let modifiers = modifiers.as_chunks().0.iter().copied().map(u64::from_ne_bytes);
                    offer.formats.push(Format {
                        fourcc: format,
                        modifiers: modifiers.collect(),
                    });
                }
            }
            session::Event::Done => {
                let offer = self.offer.clone();
                self.offer.shm_formats.clear();
                self.offer.dmabuf = None;
                self.happenings.push_back(Happening::Offer(offer));
            }
            session::Event::Stopped => {
                let ending = match self.subject {
                    _ if self.locked => Ending::Locked,
                    Some(Subject::Window { .. } | Subject::GrantedWindow) => Ending::WindowClosed,
                    Some(Subject::Display { .. }) | None => Ending::DisplayRemoved,
                };
                self.happenings.push_back(Happening::Over(ending));
            }
        }
    }

    fn frame_event(&mut self, event: &frame::Event) {
        let filled = match event {
            frame::Event::Ready => true,
            frame::Event::Failed { .. } => false,
            _ => return,
        };
        if let Some((frame, buffer)) = self.asked.take() {
            if !self.recalled {
                let _ = self.wayland.queue(frame, frame::Request::Destroy);
            }
            self.happenings.push_back(if filled {
                Happening::Filled(buffer)
            } else {
                Happening::Missed(buffer)
            });
        }
    }
}
