//! The compositor: everything it keeps, and the backend it draws through.

use std::{collections::HashMap, io, os::fd::AsFd};

use crate::{
    client::{Client, ObjectKind},
    event_loop::{EventLoop, Remote, Token},
    geometry::{Rect, Region},
    image::Image,
    log,
    model::{
        connections::PathListener,
        globals::Globals,
        ids::{BufferId, ClientId, PoolId, PositionerId, RegionId, SurfaceId},
        layer::LayerSurface,
        output::Output,
        scene::Scene,
        shm::{Buffer, Pool},
        surface::Surface,
        windows::Window,
        xdg::{Positioner, XdgSurface},
    },
};

/// What became of one request to draw an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// A frame is on its way to the display, and the backend will call
    /// [`State::frame_shown`] when the display shows it.
    Flip,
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
    /// Popups, in the order they were made.
    pub(crate) popups: Vec<SurfaceId>,
    pub(crate) serial_counter: u32,
    /// Where the pointer is on the desktop.
    pub(crate) pointer: (f64, f64),
    pub(crate) backend: Option<Box<dyn Backend>>,
    /// Outputs whose draw is queued for the end of this turn.
    pub(crate) draws_due: Vec<u64>,
    pub(crate) frames_drawn: u64,
    pub(crate) draw_passes: u64,
    /// Per-workspace off-screen redraw pacing state (independent of physical
    /// displays so hidden workspaces progress without tying to one output).
    pub(crate) offscreen_redraw: HashMap<u32, crate::model::redraw::OffscreenRedraw>,
    /// Hidden workspaces whose off-screen draw is queued for this turn.
    pub(crate) offscreen_draws_due: Vec<u32>,
    /// Hidden-workspace windows nudged for one off-screen frame pass after a
    /// read-only capture, cleared as soon as that pass runs so they never spin.
    pub(crate) offscreen_one_shot: std::collections::HashSet<SurfaceId>,
    /// How many off-screen workspace frame passes have run.
    pub(crate) offscreen_draws: u64,
    pub(crate) start_time: std::time::Instant,
    /// The shell's layer surfaces, in the order they were made.
    pub(crate) layers: Vec<LayerSurface>,
    /// Each output's usable area, after its layers reserved their room.
    pub(crate) usable: HashMap<u64, crate::geometry::Rect>,
    pub(crate) seat: crate::model::seat::Seat,
    /// Output reserved for the shell's next screenshot overlay.
    pub(crate) screenshot_output: Option<u64>,
    /// What is kept for the Agent's surface (see `agent.rs`).
    pub(crate) agent: crate::model::agent::Agent,
    /// The workspace showing.
    pub(crate) workspace: u32,
    /// Each thread's Agent's workspace, and the one the person is looking
    /// at (`agent_workspaces.rs`).
    pub(crate) agent_workspaces: crate::model::agent_workspaces::AgentWorkspaces,
    pub(crate) controls: crate::model::control::Controls,
    pub(crate) theme_colors: [u32; 3],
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
    pub(crate) cursor_theme: crate::xcursor::CursorTheme,
    /// What the pointer is doing to a window, if anything.
    pub(crate) grab: Option<crate::model::grabs::Grab>,
    /// Commits by window and layer, and when they were last reported.
    pub(crate) commit_counts: std::collections::BTreeMap<String, u64>,
    pub(crate) last_report: Option<std::time::Instant>,
    /// When the workspaces last changed, and the layers that drew since.
    pub(crate) workspaces_changed: Option<crate::model::evidence::WorkspacesChanged>,
    pub(crate) clipboard: crate::model::clipboard::Clipboard,
    pub(crate) shares: crate::model::shares::Shares,
    pub(crate) agent_input: crate::model::agent_input::AgentInput,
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
            popups: Vec::new(),
            serial_counter: 0,
            pointer: (0.0, 0.0),
            backend: None,
            draws_due: Vec::new(),
            frames_drawn: 0,
            draw_passes: 0,
            offscreen_redraw: HashMap::new(),
            offscreen_draws_due: Vec::new(),
            offscreen_one_shot: std::collections::HashSet::new(),
            offscreen_draws: 0,
            start_time: std::time::Instant::now(),
            layers: Vec::new(),
            usable: HashMap::new(),
            seat: crate::model::seat::Seat::new(),
            screenshot_output: None,
            agent: crate::model::agent::Agent::default(),
            workspace: 1,
            agent_workspaces: crate::model::agent_workspaces::AgentWorkspaces::default(),
            controls: crate::model::control::Controls::default(),
            theme_colors: [
                crate::model::scene::FRAME_FOCUSED,
                crate::model::scene::FRAME_UNFOCUSED,
                crate::model::windows::BACKGROUND,
            ],
            explicit_sync: crate::model::explicit_sync::ExplicitSync::default(),
            layout: crate::layout::Layout::default(),
            primary: crate::model::primary_selection::PrimarySelections::default(),
            lock: crate::model::lock::Lock::default(),
            idle_inhibitors: crate::model::idle_inhibit::IdleInhibitors::default(),
            foreign: crate::model::xdg_foreign::Foreign::default(),
            cursor_theme: crate::xcursor::CursorTheme::none(),
            grab: None,
            commit_counts: std::collections::BTreeMap::new(),
            last_report: None,
            workspaces_changed: None,
            clipboard: Default::default(),
            shares: Default::default(),
            agent_input: Default::default(),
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
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// Current desktop position of the person's pointer (for tests).
    #[doc(hidden)]
    pub fn pointer_position_for_tests(&self) -> (f64, f64) {
        self.pointer
    }

    /// Who each connected client is.
    pub fn client_identities(&self) -> Vec<crate::identity::Identity> {
        self.clients.values().map(|client| client.identity).collect()
    }

    /// Watches a descriptor for the backend. When it is readable, the
    /// backend's `ready` is called with `source`.
    pub(crate) fn watch(&mut self, fd: std::os::fd::BorrowedFd<'_>, source: u64) -> io::Result<()> {
        self.event_loop.add(fd, Token::Backend(source), false)
    }

    #[expect(clippy::expect_used, reason = "handler runs only while dispatching a live client")]
    pub(crate) fn dispatching_client(&mut self, client_id: ClientId) -> &mut Client {
        self.clients.get_mut(&client_id).expect("the client is dispatching")
    }

    /// Takes a lower descriptor limit than the process has, as a test does
    /// to reach the reserve without filling the process.
    #[doc(hidden)]
    pub fn set_descriptor_limit(&mut self, limit: usize) {
        self.descriptor_limit = limit;
    }

    /// Takes a smaller budget of pixels for each client, as a test does to
    /// reach it with small buffers.
    #[doc(hidden)]
    pub fn set_pixel_budget(&mut self, bytes: usize) {
        self.pixel_budget = bytes;
    }

    /// How many times a listener could not accept, as when the process had
    /// no descriptor left.
    pub fn failed_accepts(&self) -> u64 {
        self.failed_accepts
    }

    pub(crate) fn disconnect(&mut self, id: ClientId) {
        self.agent_input_client_disconnected(id);
        self.forget_client_agent_ops(id);
        self.forget_client_captures(id);
        self.forget_client_trees(id);
        if let Some(client) = self.clients.remove(&id) {
            let identity = client.identity;
            self.event_loop.remove(client.conn.stream().as_fd());
            for object in client.objects.values() {
                self.forget(&object.kind);
            }
            if identity == crate::identity::Identity::Lever {
                self.close_thread_sockets_for_owner(id);
                self.shares_lever_wayland_disconnected();
            }
            log::debug!("client {id} disconnected");
        }
    }

    /// Lets go of what an object held in the compositor, when its client is
    /// gone.
    fn forget(&mut self, kind: &ObjectKind) {
        match kind {
            ObjectKind::Surface(surface) => self.destroy_surface(*surface, false),
            ObjectKind::Region(region) => {
                self.regions.remove(region);
            }
            ObjectKind::Pool(pool) => self.forget_pool(*pool),
            ObjectKind::Buffer(buffer) => self.forget_buffer(*buffer),
            ObjectKind::Positioner(positioner) => {
                self.positioners.remove(positioner);
            }
            ObjectKind::XdgSurface(surface) => self.forget_xdg(*surface),
            ObjectKind::Layer(surface) => self.forget_layer(*surface),
            ObjectKind::DataSource(source) => self.forget_source(*source),
            ObjectKind::DataOffer(offer) => self.forget_offer(*offer),
            ObjectKind::PrimarySource(source) => self.forget_primary_source(*source),
            ObjectKind::PrimaryOffer(offer) => self.forget_primary_offer(*offer),
            ObjectKind::BufferParams(params) => {
                self.dmabufs.params.remove(params);
            }
            ObjectKind::SyncobjTimeline(timeline) => self.forget_timeline(*timeline),
            ObjectKind::IdleInhibitor(inhibitor) => self.forget_inhibitor(*inhibitor),
            ObjectKind::Exported(export) => self.forget_export(*export),
            ObjectKind::Imported(import) => self.forget_import(*import),
            ObjectKind::ThreadSocket(Some(sock_id)) => self.close_thread_socket(*sock_id, false),
            ObjectKind::ForeignToplevelList(list_id) => {
                self.captures.toplevel_lists.remove(list_id);
            }
            ObjectKind::ForeignToplevelHandle(handle_id) => self.forget_toplevel_handle(*handle_id),
            ObjectKind::VirtualKeyboard(device) => self.forget_virtual_keyboard(*device),
            ObjectKind::VirtualPointer(device) => self.forget_virtual_pointer(*device),
            ObjectKind::WlrToplevelManager(manager) => self.forget_wlr_toplevel_manager(*manager),
            ObjectKind::WlrToplevelHandle(handle) => self.forget_wlr_toplevel_handle(*handle),
            ObjectKind::CaptureSource(source_id) => {
                self.captures.sources.remove(source_id);
            }
            ObjectKind::CaptureSession(session_id) => self.forget_capture_session_object(*session_id),
            ObjectKind::CaptureFrame(frame_id) => self.forget_capture_frame(*frame_id),
            ObjectKind::CaptureCursorSession(cursor_id) => {
                self.captures.cursor_sessions.remove(cursor_id);
            }
            _ => {}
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
    use crate::identity::Identity;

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
}
