//! The compositor: everything it keeps, and the backend it draws through.

use std::{collections::HashMap, io};

use crate::{
    client::Client,
    event_loop::{EventLoop, Remote, TimerId, TimerKey, Token},
    geometry::{Rect, Region},
    image::Image,
    model::{
        connections::PathListener,
        globals::Globals,
        ids::{BufferId, ClientId, PoolId, PositionerId, RegionId, SurfaceId},
        layer::{LayerSurface, ScreenshotOutput},
        output::Output,
        redraw::{Redraw, Redraws, monotonic_ns, output_period_ns},
        scene::{FrameTheme, Scene},
        shm::{Buffer, Pool},
        surface::Surface,
        window_placement::WindowPlacementConfig,
        windows::Window,
        xdg::{Positioner, XdgSurface},
    },
};

mod agent_input;
mod ask;
mod events;
mod placement;
mod questions;
mod seat;

/// What became of one request to draw an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// A rendered frame is on its way to the display, and the backend will
    /// call [`State::frame_shown`] when the display shows it.
    Flip,
    /// Only the cursor plane updated and is on its way to the display, and the
    /// backend will call [`State::frame_shown`] when the display shows it.
    CursorFlip,
    /// A frame went to the display, and the backend will not hear when it is
    /// shown.
    Sent,
    /// Nothing on the output had changed, or it could not be drawn. No frame
    /// went anywhere.
    Nothing,
}

pub trait Backend {
    /// Draws one output if what it shows has changed since the last frame.
    fn draw(&mut self, state: &State, output: u64) -> Drawn;

    /// A descriptor the backend watches with [`State::watch`] is ready.
    fn ready(&mut self, _state: &mut State, _source: u64) {}

    /// Shows an output in another of its modes: width, height, and refresh
    /// in millihertz.
    fn set_mode(&mut self, _state: &mut State, _output: u64, _mode: (i32, i32, i32)) -> Result<(), String> {
        Err("this backend shows each output in one mode".into())
    }

    /// Whether the backend has committed the requested mode to the display.
    fn mode_ready(&self, _output: u64) -> bool {
        true
    }

    /// The preferred mode the monitor advertises, for recovery after a refused rollback.
    fn preferred_mode(&self, _output: u64) -> Option<(i32, i32, i32)> {
        None
    }

    /// Renders an offscreen capture scene using this backend's GPU renderer
    /// when available, so dma-buf surfaces capture cleanly. Returns `None` if
    /// no GPU renderer is active or rendering fails.
    #[doc(hidden)]
    fn capture_scene_gpu(&mut self, _state: &State, _scene: &Scene) -> Option<Image> {
        None
    }

    /// Draws `scene` straight into a GPU `target` (such as a client's dma-buf)
    /// inside `damage` with no CPU readback. Returns `true` if drawn by this
    /// backend's GPU renderer, or `false` if this backend has no GPU renderer.
    #[doc(hidden)]
    fn render_scene_to_target(
        &mut self,
        _state: &State,
        _scene: &Scene,
        _target: &fulcrum_sys::gles::Target,
        _damage: &[Rect],
    ) -> bool {
        false
    }
}

/// The compositor.
pub struct State {
    pub(crate) event_loop: EventLoop,
    remote: Remote<State>,
    running: bool,
    pub(crate) clients: HashMap<ClientId, Client>,
    pub(crate) next_client: ClientId,
    pub(crate) globals: Globals,
    /// The shell's socket and the apps' socket.
    pub(crate) listeners: Vec<PathListener>,
    pub(crate) outputs: Vec<Output>,
    pub(crate) next_output: u64,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) planted_binds: usize,
    /// A callback's serial: the event loop's turns, as libwayland does.
    pub(crate) serial: u32,
    pub(crate) surfaces: HashMap<SurfaceId, Surface>,
    pub(crate) regions: HashMap<RegionId, Region>,
    pub(crate) pools: HashMap<PoolId, Pool>,
    pub(crate) buffers: HashMap<BufferId, Buffer>,
    /// The number given to the last surface, region, pool, or buffer.
    pub(crate) next_resource: u64,
    /// The descriptors this process may hold.
    pub(crate) descriptor_limit: usize,
    /// Bytes of pixels one client's surfaces may hold.
    pub(crate) pixel_budget: usize,
    /// How many times a listener could not accept.
    pub(crate) failed_accepts: u64,
    pub(crate) xdg: HashMap<SurfaceId, XdgSurface>,
    pub(crate) positioners: HashMap<PositionerId, Positioner>,
    /// Mapped windows, bottom to top.
    pub(crate) windows: Vec<Window>,
    /// Saved defaults used when a new ordinary floating window maps.
    window_placement: WindowPlacementConfig,
    /// Popups, in the order they were made.
    pub(crate) popups: Vec<SurfaceId>,
    pub(crate) serial_counter: u32,
    /// Where the pointer is on the desktop.
    pub(crate) pointer: (f64, f64),
    pub(crate) backend: Option<Box<dyn Backend>>,
    /// The draws that are due, on each output and off screen, and how many
    /// have run.
    pub(crate) redraws: Redraws,
    pub(crate) start_time: std::time::Instant,
    /// The shell's layer surfaces, in the order they were made.
    pub(crate) layers: Vec<LayerSurface>,
    /// Each output's usable area, after its layers reserved their room.
    pub(crate) usable: HashMap<u64, crate::geometry::Rect>,
    pub(crate) seat: crate::model::seat::Seat,
    /// Output reserved for the shell's next screenshot overlay.
    pub(crate) screenshot_output: Option<ScreenshotOutput>,
    /// What is kept for the Agent's surface (see `agent.rs`).
    pub(crate) agent: crate::model::agent::Agent,
    /// The workspace showing.
    pub(crate) workspace: u32,
    /// Each thread's Agent's workspace, and the one the person is looking
    /// at (`agent_workspaces.rs`).
    pub(crate) agent_workspaces: crate::model::agent_workspaces::AgentWorkspaces,
    pub(crate) controls: crate::model::control::Controls,
    pub(crate) theme_colors: FrameTheme,
    pub(crate) explicit_sync: crate::model::explicit_sync::ExplicitSync,
    /// Each monitor's mode, place, and scale, as the person chose them.
    pub(crate) layout: crate::layout::Layout,
    pub(crate) primary: crate::model::primary_selection::PrimarySelections,
    pub(crate) lock: crate::model::lock::Lock,
    pub(crate) idle_inhibitors: crate::model::idle_inhibit::IdleInhibitors,
    /// Windows exported to other clients, and their imports.
    pub(crate) foreign: crate::model::xdg_foreign::Foreign,
    /// The system's cursor images, for named shapes and the compositor's
    /// own pointer.
    pub(crate) cursor_theme: crate::model::cursor::Cursors,
    /// What the pointer is doing to a window, if anything.
    pub(crate) grab: Option<crate::model::grabs::Grab>,
    /// Commit counts, workspace-change redraw timings, and first-frame logs.
    pub(crate) evidence: crate::model::evidence::Evidence,
    pub(crate) clipboard: crate::model::clipboard::Clipboard,
    pub(crate) shares: crate::model::shares::Shares,
    pub(crate) agent_input: crate::model::agent_input::AgentInput,
    pub(crate) human_holds: crate::model::human_holds::HumanHolds,
    pub(crate) agent_ops: crate::model::agent_ops::AgentOpsState,
    pub(crate) window_actions: crate::model::window_actions::WindowActionsState,
    pub(crate) thread_sockets: crate::model::thread_sockets::ThreadSockets,
    pub(crate) captures: crate::model::capture::Captures,
    pub(crate) virtual_input: crate::model::virtual_input::VirtualInput,
    pub(crate) wlr_toplevels: crate::model::wlr_toplevels::WlrToplevels,
    /// Each watched window's tree of controls, its readers, and Lever's bridge (#530).
    pub(crate) trees: crate::model::trees::Trees,
    pub(crate) data: crate::model::data_device::DataDevices,
    pub(crate) dmabufs: crate::model::dmabuf::Dmabufs,
    pub(crate) asks: crate::model::ask::Asks,
    /// Lazy GLES renderer used for offscreen/dma-buf captures when the active
    /// backend (such as `Headless` in GPU tests) does not own one.
    pub(crate) capture_renderer: Option<crate::model::render::Renderer>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.thread_sockets.unlink_all();
    }
}

impl State {
    pub(crate) fn window_placement(&self) -> &WindowPlacementConfig {
        &self.window_placement
    }

    pub(crate) fn window_placement_mut(&mut self) -> &mut WindowPlacementConfig {
        &mut self.window_placement
    }

    pub(crate) const DEFAULT_THEME_COLORS: [u32; 3] = [
        crate::model::scene::FRAME_FOCUSED,
        crate::model::scene::FRAME_UNFOCUSED,
        crate::model::windows::BACKGROUND,
    ];

    /// Makes the compositor. It accepts no client until [`State::listen`].
    pub fn new() -> io::Result<Self> {
        let event_loop = EventLoop::new()?;
        let remote = Remote::new(&event_loop);
        let mut state = State {
            event_loop,
            remote,
            running: true,
            clients: HashMap::new(),
            next_client: 0,
            globals: Globals::default(),
            listeners: Vec::new(),
            outputs: Vec::new(),
            next_output: 0,
            #[cfg(any(test, feature = "test-support"))]
            planted_binds: 0,
            serial: 0,
            surfaces: HashMap::new(),
            regions: HashMap::new(),
            pools: HashMap::new(),
            buffers: HashMap::new(),
            next_resource: 0,
            descriptor_limit: crate::model::limits::descriptor_limit(),
            pixel_budget: crate::model::limits::CLIENT_PIXEL_BYTES,
            failed_accepts: 0,
            xdg: HashMap::new(),
            positioners: HashMap::new(),
            windows: Vec::new(),
            window_placement: WindowPlacementConfig::default(),
            popups: Vec::new(),
            serial_counter: 0,
            pointer: (0.0, 0.0),
            backend: None,
            redraws: Redraws::default(),
            start_time: std::time::Instant::now(),
            layers: Vec::new(),
            usable: HashMap::new(),
            seat: crate::model::seat::Seat::new(),
            screenshot_output: None,
            agent: crate::model::agent::Agent::default(),
            workspace: 1,
            agent_workspaces: crate::model::agent_workspaces::AgentWorkspaces::default(),
            controls: crate::model::control::Controls::default(),
            theme_colors: FrameTheme::plain(Self::DEFAULT_THEME_COLORS),
            explicit_sync: crate::model::explicit_sync::ExplicitSync::default(),
            layout: crate::layout::Layout::default(),
            primary: crate::model::primary_selection::PrimarySelections::default(),
            lock: crate::model::lock::Lock::default(),
            idle_inhibitors: crate::model::idle_inhibit::IdleInhibitors::default(),
            foreign: crate::model::xdg_foreign::Foreign::default(),
            cursor_theme: crate::model::cursor::Cursors::new(),
            grab: None,
            evidence: crate::model::evidence::Evidence::default(),
            clipboard: Default::default(),
            shares: Default::default(),
            agent_input: Default::default(),
            human_holds: Default::default(),
            agent_ops: Default::default(),
            window_actions: Default::default(),
            thread_sockets: Default::default(),
            captures: Default::default(),
            virtual_input: Default::default(),
            wlr_toplevels: Default::default(),
            trees: Default::default(),
            data: crate::model::data_device::DataDevices::default(),
            dmabufs: crate::model::dmabuf::Dmabufs::default(),
            asks: crate::model::ask::Asks::default(),
            capture_renderer: None,
        };
        state.add_table_globals();
        Ok(state)
    }

    /// Hands work to the compositor from another thread.
    pub fn remote(&self) -> Remote<State> {
        self.remote.clone()
    }

    /// Ends [`State::run`] after the current turn.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Whether [`State::stop`] has yet to be called.
    pub(crate) fn running(&self) -> bool {
        self.running
    }

    /// The work other threads have handed over since it was last taken.
    pub(crate) fn take_remote_jobs(&mut self) -> std::collections::VecDeque<crate::event_loop::Job<State>> {
        self.remote.take()
    }

    /// How many clients are connected.
    #[cfg(any(test, feature = "test-support"))]
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// Current desktop position of the person's pointer (for tests).
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pointer_position_for_tests(&self) -> (f64, f64) {
        self.pointer
    }

    /// Who each connected client is.
    #[cfg(any(test, feature = "test-support"))]
    pub fn client_identities(&self) -> Vec<crate::identity::Identity> {
        self.clients.values().map(|client| client.identity).collect()
    }

    /// Sets a timer the loop hands back as `key` once `at` has come.
    pub(crate) fn set_timer(&mut self, at: std::time::Instant, key: TimerKey) -> TimerId {
        self.event_loop.set_timer(at, key)
    }

    /// Lets go of a timer that has not run.
    pub(crate) fn cancel_timer(&mut self, timer: TimerId) {
        self.event_loop.cancel_timer(timer);
    }

    /// Whether a timer has yet to run.
    pub(crate) fn timer_is_set(&self, timer: TimerId) -> bool {
        self.event_loop.timer_is_set(timer)
    }

    /// Watches a descriptor, which the loop hands back as `token` when it
    /// is ready.
    pub(crate) fn watch_as(&self, fd: std::os::fd::BorrowedFd<'_>, token: Token, writable: bool) -> io::Result<()> {
        self.event_loop.add(fd, token, writable)
    }

    /// Watches a descriptor no longer.
    pub(crate) fn unwatch(&self, fd: std::os::fd::BorrowedFd<'_>) {
        self.event_loop.remove(fd);
    }

    /// Watches a descriptor for the backend. When it is readable, the
    /// backend's `ready` is called with `source`.
    pub(crate) fn watch(&self, fd: std::os::fd::BorrowedFd<'_>, source: u64) -> io::Result<()> {
        self.event_loop.add(fd, Token::Backend(source), false)
    }

    #[expect(clippy::expect_used, reason = "handler runs only while dispatching a live client")]
    pub(crate) fn dispatching_client(&mut self, client_id: ClientId) -> &mut Client {
        self.clients.get_mut(&client_id).expect("the client is dispatching")
    }

    /// Takes a lower descriptor limit than the process has, as a test does
    /// to reach the reserve without filling the process.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_descriptor_limit(&mut self, limit: usize) {
        self.descriptor_limit = limit;
    }

    /// Takes a smaller budget of pixels for each client, as a test does to
    /// reach it with small buffers.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_pixel_budget(&mut self, bytes: usize) {
        self.pixel_budget = bytes;
    }

    /// How many times a listener could not accept, as when the process had
    /// no descriptor left.
    #[cfg(any(test, feature = "test-support"))]
    pub fn failed_accepts(&self) -> u64 {
        self.failed_accepts
    }

    /// Returns the thread ID for a thread socket ID.
    pub(crate) fn thread_id_for_socket(&self, sock_id: u64) -> Option<&str> {
        self.thread_sockets.thread_id_for(sock_id)
    }

    pub(crate) fn next_resource(&mut self) -> u64 {
        self.next_resource += 1;
        self.next_resource
    }

    pub(crate) fn next_serial(&mut self) -> u32 {
        self.serial_counter = self.serial_counter.wrapping_add(1).max(1);
        self.serial_counter
    }

    pub(crate) fn next_icon_serial(&mut self) -> u64 {
        self.redraws.next_icon_serial()
    }

    /// Something that this output shows has changed: schedules a render-late
    /// draw before the next vertical blank on a paced output, or queues it for
    /// the end of this turn when the deadline has passed or no paced blank is
    /// known.
    pub(crate) fn queue_redraw(&mut self, number: u64) {
        let Some((redraw, refresh)) = self
            .outputs
            .iter()
            .find(|output| output.number == number)
            .map(|output| (output.redraw, output.refresh))
        else {
            return;
        };
        match redraw {
            Redraw::Idle => {
                let period_ns = output_period_ns(refresh);
                let now_instant = std::time::Instant::now();
                let now_ns = monotonic_ns();
                if let Some((deadline_ns, target_blank_ns)) = self.redraws.plan_deadline(number, period_ns, now_ns) {
                    let generation = self.redraws.next_deadline_generation(number);
                    let delay = std::time::Duration::from_nanos(deadline_ns.saturating_sub(now_ns));
                    let timer = self.set_timer(now_instant + delay, TimerKey::DrawDeadline(number, generation));
                    if let Some(old) = self
                        .redraws
                        .set_deadline_timer(number, generation, timer, target_blank_ns)
                    {
                        self.cancel_timer(old);
                    }
                    if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) {
                        output.redraw = Redraw::Scheduled;
                    }
                } else if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) {
                    output.redraw = Redraw::Queued;
                    self.redraws.queue(number);
                }
            }
            Redraw::Scheduled | Redraw::Queued => {}
            Redraw::Waiting { .. } => {
                if let Some(output) = self.outputs.iter_mut().find(|output| output.number == number) {
                    output.redraw = Redraw::Waiting { again: true };
                }
            }
        }
    }

    pub(crate) fn queue_redraw_all(&mut self) {
        let numbers: Vec<u64> = self.outputs.iter().map(|output| output.number).collect();
        for number in numbers {
            self.queue_redraw(number);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{borrow::Cow, os::unix::net::UnixStream, rc::Rc};

    use fulcrum_sys::syncobj::Timeline;
    use fulcrum_wire::{
        Incoming, NewId, codec::Header, protocol::linux_drm_syncobj_v1::wp_linux_drm_syncobj_timeline_v1,
    };

    use super::*;
    use crate::{client::ObjectKind, identity::Identity};

    /// Runs with no DRM device: the timeline has no syncobj behind it, and
    /// the request is handed to the dispatch as a client's bytes would be.
    #[test]
    fn a_timeline_whose_object_is_destroyed_is_let_go() {
        let mut state = State::new().unwrap();
        let (stream, _peer) = UnixStream::pair().unwrap();
        let mut client = Client::new(1, stream, Identity::App).unwrap();
        client
            .create(
                NewId(2),
                Cow::Borrowed(wp_linux_drm_syncobj_timeline_v1::NAME),
                Some(&wp_linux_drm_syncobj_timeline_v1::INFO),
                1,
                ObjectKind::SyncobjTimeline(7),
            )
            .unwrap();
        state.clients.insert(1, client);
        let device = std::fs::File::open("/dev/null").unwrap();
        let point = Rc::new(Timeline::unbacked(Rc::new(device.into())));
        state.explicit_sync.timelines.insert(7, point.clone());

        let destroy = Incoming {
            header: Header {
                object: 2,
                opcode: 0,
                size: 8,
            },
            body: Vec::new(),
        };
        assert!(state.dispatch(1, destroy).is_ok());

        assert_eq!(state.timelines_held(), 0, "the compositor still holds the timeline");
        assert_eq!(Rc::strong_count(&point), 1, "a point already set lost its timeline");
        assert!(!state.clients[&1].objects.contains_key(&2));
    }

    #[test]
    fn a_commit_whose_acquire_point_cannot_be_waited_for_is_refused_not_applied() {
        let mut state = State::new().unwrap();
        let device = std::fs::File::open("/dev/null").unwrap();
        let timeline = Rc::new(Timeline::unbacked(Rc::new(device.into())));
        let pending = crate::model::surface::Pending {
            acquire: Some(crate::model::timeline::Point { timeline, point: 1 }),
            ..Default::default()
        };

        let held = state.hold_commit(1, pending);

        let error = held.expect_err("a commit was let through before its acquire point");
        assert_eq!(
            error.code,
            fulcrum_wire::protocol::wayland::wl_display::error::NO_MEMORY
        );
    }
}
