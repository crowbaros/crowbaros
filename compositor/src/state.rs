//! The compositor: its event loop, its clients, and how each request reaches
//! the code that carries it out.

use std::{collections::HashMap, io, os::fd::AsFd, time::Duration};

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{
        crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_ops_v1, crowbar_agent_tree_bridge_v1,
    },
    crowbar_windows_v1::crowbar_windows_v1,
    cursor_shape_v1::wp_cursor_shape_manager_v1,
    ext_foreign_toplevel_list_v1::ext_foreign_toplevel_list_v1,
    ext_image_capture_source_v1::{
        ext_foreign_toplevel_image_capture_source_manager_v1, ext_output_image_capture_source_manager_v1,
    },
    ext_image_copy_capture_v1::ext_image_copy_capture_manager_v1,
    idle_inhibit_unstable_v1::zwp_idle_inhibit_manager_v1,
    primary_selection_unstable_v1::zwp_primary_selection_device_manager_v1,
    virtual_keyboard_unstable_v1::zwp_virtual_keyboard_manager_v1,
    wayland::wl_display,
    wlr_foreign_toplevel_management_unstable_v1::zwlr_foreign_toplevel_manager_v1,
    wlr_screencopy_unstable_v1::zwlr_screencopy_manager_v1,
    wlr_virtual_pointer_unstable_v1::zwlr_virtual_pointer_manager_v1,
    xdg_foreign_unstable_v2::{zxdg_exporter_v2, zxdg_importer_v2},
    xdg_output_unstable_v1::zxdg_output_manager_v1,
};

use crate::{
    backend::Backend,
    client::{Client, ObjectKind, ProtocolError},
    event_loop::{EventLoop, Readiness, Remote, TimerKey, Token},
    geometry::Region,
    log,
    model::{
        connections::PathListener,
        globals::{GlobalKind, Globals},
        ids::{BufferId, ClientId, PoolId, PositionerId, RegionId, SurfaceId},
        layer::LayerSurface,
        output::Output,
        shm::{Buffer, Pool},
        surface::Surface,
        windows::Window,
        xdg::{Positioner, XdgSurface},
    },
};

/// How many times one client's socket is read in one turn of the loop,
/// before other work gets its turn.
const READS_PER_TURN: usize = 8;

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
    pub(crate) seat: crate::seat::Seat,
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
    pub(crate) shares: crate::shares::Shares,
    pub(crate) agent_input: crate::agent_input::AgentInput,
    pub(crate) agent_ops: crate::agent_ops::AgentOpsState,
    pub(crate) window_actions: crate::model::window_actions::WindowActionsState,
    pub(crate) thread_sockets: crate::model::thread_sockets::ThreadSockets,
    pub(crate) captures: crate::capture::Captures,
    pub(crate) virtual_input: crate::virtual_input::VirtualInput,
    pub(crate) wlr_toplevels: crate::model::wlr_toplevels::WlrToplevels,
    /// Each watched window's tree of controls, its readers, and Lever's bridge (#530).
    pub(crate) trees: crate::trees::Trees,
    pub(crate) data: crate::model::data_device::DataDevices,
    pub(crate) dmabufs: crate::model::dmabuf::Dmabufs,
    pub(crate) asks: crate::model::ask::Asks,
    /// Lazy GLES renderer used for offscreen/dma-buf captures when the active
    /// backend (such as `Headless` in GPU tests) does not own one.
    pub(crate) capture_renderer: Option<crate::render::Renderer>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cleanup_all_thread_sockets();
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
            seat: crate::seat::Seat::new(),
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

    /// The globals of ADR 0020's table that every compositor has. Each is
    /// advertised now so that what a client is offered can be checked. Their
    /// requests are carried out as Milestones 1 and 2 build them; until then
    /// a request on one is a protocol error.
    fn add_table_globals(&mut self) {
        use fulcrum_wire::protocol::{viewporter, wayland, wlr_layer_shell_unstable_v1 as layer, xdg_shell};
        self.add_global(&wayland::wl_compositor::INFO, 6, GlobalKind::Compositor);
        self.add_global(&wayland::wl_subcompositor::INFO, 1, GlobalKind::Subcompositor);
        self.add_global(&zxdg_output_manager_v1::INFO, 2, GlobalKind::XdgOutputManager);
        self.add_global(&zwlr_screencopy_manager_v1::INFO, 1, GlobalKind::ScreencopyManager);
        self.add_global(&wayland::wl_shm::INFO, 2, GlobalKind::Shm);
        self.add_global(
            &xdg_shell::xdg_wm_base::INFO,
            crate::xdg::XDG_WM_BASE_VERSION,
            GlobalKind::XdgWmBase,
        );
        self.add_global(
            &layer::zwlr_layer_shell_v1::INFO,
            crate::layer::LAYER_SHELL_VERSION,
            GlobalKind::LayerShell,
        );
        self.add_global(&wayland::wl_seat::INFO, crate::seat::SEAT_VERSION, GlobalKind::Seat);
        self.add_global(
            &wayland::wl_data_device_manager::INFO,
            crate::data_device::DATA_DEVICE_MANAGER_VERSION,
            GlobalKind::DataDeviceManager,
        );
        self.add_global(
            &fulcrum_wire::protocol::presentation_time::wp_presentation::INFO,
            crate::presentation::PRESENTATION_VERSION,
            GlobalKind::Presentation,
        );
        self.add_global(
            &fulcrum_wire::protocol::fractional_scale_v1::wp_fractional_scale_manager_v1::INFO,
            crate::fractional_scale::FRACTIONAL_SCALE_VERSION,
            GlobalKind::FractionalScaleManager,
        );
        self.add_global(
            &viewporter::wp_viewporter::INFO,
            crate::viewporter::VIEWPORTER_VERSION,
            GlobalKind::Viewporter,
        );
        self.add_global(
            &zwp_primary_selection_device_manager_v1::INFO,
            crate::primary_selection::PRIMARY_SELECTION_VERSION,
            GlobalKind::PrimarySelection,
        );
        self.add_global(
            &zwp_idle_inhibit_manager_v1::INFO,
            crate::idle_inhibit::IDLE_INHIBIT_VERSION,
            GlobalKind::IdleInhibitManager,
        );
        self.add_global(
            &wp_cursor_shape_manager_v1::INFO,
            crate::cursor_shape::CURSOR_SHAPE_VERSION,
            GlobalKind::CursorShapeManager,
        );
        self.add_global(
            &zxdg_exporter_v2::INFO,
            crate::xdg_foreign::XDG_FOREIGN_VERSION,
            GlobalKind::Exporter,
        );
        self.add_global(
            &zxdg_importer_v2::INFO,
            crate::xdg_foreign::XDG_FOREIGN_VERSION,
            GlobalKind::Importer,
        );
        self.add_global(
            &crowbar_agent_manager_v1::INFO,
            crate::thread_sockets::AGENT_MANAGER_VERSION,
            GlobalKind::AgentManager,
        );
        self.add_global(
            &crowbar_agent_context_v1::INFO,
            crate::agent_ops::AGENT_CONTEXT_VERSION,
            GlobalKind::AgentContext,
        );
        self.add_global(
            &crowbar_agent_ops_v1::INFO,
            crate::agent_ops::AGENT_OPS_VERSION,
            GlobalKind::AgentOps,
        );
        self.add_global(
            &crowbar_agent_tree_bridge_v1::INFO,
            crate::trees::TREE_BRIDGE_VERSION,
            GlobalKind::AgentTreeBridge,
        );
        self.add_global(
            &crowbar_windows_v1::INFO,
            crate::window_actions::WINDOWS_VERSION,
            GlobalKind::Windows,
        );
        self.add_global(
            &ext_foreign_toplevel_list_v1::INFO,
            crate::capture::FOREIGN_TOPLEVEL_LIST_VERSION,
            GlobalKind::ForeignToplevelList,
        );
        self.add_global(
            &zwp_virtual_keyboard_manager_v1::INFO,
            crate::virtual_input::VIRTUAL_KEYBOARD_MANAGER_VERSION,
            GlobalKind::VirtualKeyboardManager,
        );
        self.add_global(
            &zwlr_virtual_pointer_manager_v1::INFO,
            crate::virtual_input::VIRTUAL_POINTER_MANAGER_VERSION,
            GlobalKind::VirtualPointerManager,
        );
        self.add_global(
            &zwlr_foreign_toplevel_manager_v1::INFO,
            crate::wlr_toplevels::WLR_TOPLEVEL_MANAGER_VERSION,
            GlobalKind::WlrToplevelManager,
        );
        self.add_global(
            &ext_output_image_capture_source_manager_v1::INFO,
            crate::capture::CAPTURE_SOURCE_MANAGER_VERSION,
            GlobalKind::OutputCaptureSourceManager,
        );
        self.add_global(
            &ext_foreign_toplevel_image_capture_source_manager_v1::INFO,
            crate::capture::CAPTURE_SOURCE_MANAGER_VERSION,
            GlobalKind::ToplevelCaptureSourceManager,
        );
        self.add_global(
            &ext_image_copy_capture_manager_v1::INFO,
            crate::capture::COPY_CAPTURE_MANAGER_VERSION,
            GlobalKind::CopyCaptureManager,
        );
    }

    /// Hands work to the compositor from another thread.
    pub fn remote(&self) -> Remote<State> {
        self.remote.clone()
    }

    /// Ends [`State::run`] after the current turn.
    pub fn stop(&mut self) {
        self.running = false;
    }

    /// Runs until [`State::stop`].
    pub fn run(&mut self) -> io::Result<()> {
        while self.running {
            self.turn(None)?;
        }
        Ok(())
    }

    /// One turn of the loop: waits for at most `limit`, or until something
    /// is ready, handles it, and sends what is queued.
    pub fn turn(&mut self, limit: Option<Duration>) -> io::Result<()> {
        let (ready, timers) = self.event_loop.wait(limit)?;
        self.serial = self.serial.wrapping_add(1);
        for (token, readiness) in ready {
            match token {
                Token::Listener(index) => self.accept(index),
                Token::Client(id) => self.client_ready(id, readiness),
                Token::Waker => {
                    for job in self.remote.take() {
                        job(self);
                    }
                }
                Token::ControlListener => self.accept_control(crate::model::control::ChannelKind::Shell),
                Token::AuthorityListener => self.accept_control(crate::model::control::ChannelKind::Authority),
                Token::Control(id) => self.control_ready(id, readiness),
                Token::Clipboard => self.clipboard_ready(),
                Token::ThreadListener(sock_id) => self.accept_thread_socket(sock_id),
                Token::RootHelperListener => self.accept_root_helper(),
                Token::RootHelper(id) => self.root_helper_ready(id, readiness),
                Token::Held(surface) => self.release_held(surface),
                Token::Backend(source) => {
                    if let Some(mut backend) = self.backend.take() {
                        backend.ready(self, source);
                        if self.backend.is_none() {
                            self.backend = Some(backend);
                        }
                    }
                }
            }
        }
        for timer in timers {
            match timer {
                TimerKey::RetryListener(index) => self.retry_listener(index),
                TimerKey::RetryThreadListener(sock_id) => self.retry_thread_listener(sock_id),
                TimerKey::FrameWait(output, draw) => self.wait_over(output, Some(draw)),
                TimerKey::OffscreenFrameWait(workspace, draw) => self.offscreen_wait_over(workspace, draw),
                TimerKey::Clipboard(generation) => self.clipboard_timeout(generation),
                TimerKey::IdleLock => self.idle_timer(),
                TimerKey::LockShown(id) => self.answer_lock_anyway(id),
                TimerKey::CaptureOutline(id) => self.capture_outline_expired(id),
                TimerKey::AgentInputWait(id) => self.agent_input_wait_timeout(id),
                TimerKey::AgentInputPace(id) => self.agent_input_pace_tick(id),
                TimerKey::CapturePace(session_id) => self.capture_pace_timer(session_id),
                TimerKey::CaptureStreamPromote(session_id) => self.capture_stream_promote_timer(session_id),
                TimerKey::CaptureStreamIdle(session_id) => self.capture_stream_idle_timer(session_id),
                TimerKey::HumanHoldCheck => self.human_hold_timer_expired(),
                TimerKey::AskDwell(generation) => self.ask_dwell_timer(generation),
                TimerKey::AskProgress(generation) => self.ask_progress_timer(generation),
                TimerKey::TreeWait(surface) => self.tree_wait_timer(surface),
                TimerKey::TreeIdle(surface) => self.tree_idle_timer(surface),
                TimerKey::VirtualInput(queue) => self.virtual_input_timer(queue),
            }
        }
        self.agent_input_reconcile_owners();
        self.reconcile_capture_state();
        self.reconcile_trees();
        self.tell_shell_of_changes();
        self.tell_agent_of_changes();
        self.run_due_draws();
        self.run_due_offscreen_draws();
        // Reconcile shares, captures, and draws before sleeping if flushing disconnected any client.
        let disconnected = self.flush_clients();
        if disconnected {
            self.agent_input_reconcile_owners();
            self.reconcile_capture_state();
            self.reconcile_trees();
            self.tell_shell_of_changes();
            self.tell_agent_of_changes();
        }
        if disconnected || !self.draws_due.is_empty() || !self.offscreen_draws_due.is_empty() {
            self.run_due_draws();
            self.run_due_offscreen_draws();
            let _ = self.flush_clients();
        }
        self.answer_locks_shown();
        Ok(())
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

    /// Sets where frames go. Without a backend nothing is drawn.
    pub fn set_backend(&mut self, backend: impl Backend + 'static) {
        self.backend = Some(Box::new(backend));
        self.queue_redraw_all();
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

    fn client_ready(&mut self, id: ClientId, readiness: Readiness) {
        if readiness.readable || readiness.hung_up {
            for _ in 0..READS_PER_TURN {
                let left = self.descriptors_left();
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                if client.doomed {
                    break;
                }
                let waiting = client.conn.queued_fds();
                match client.conn.fill() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) => {
                        client.fail(&error);
                        // What arrived before the close is still read.
                    }
                }
                let arrived = client.conn.queued_fds() > waiting;
                self.take_messages(id);
                if !self.clients.contains_key(&id) {
                    break;
                }
                // Check fd reserve after dispatching buffered requests so freed fds count first; disconnect on excess so dead clients free fds now.
                if arrived && let Err(over) = self.may_keep_descriptors(id, left) {
                    self.refuse_descriptors(id, over);
                    break;
                }
                if self.clients.get(&id).is_none_or(|client| client.doomed) {
                    break;
                }
            }
        }
        if readiness.writable
            && let Some(client) = self.clients.get_mut(&id)
            && let Err(error) = client.conn.flush()
        {
            client.fail(&error);
        }
    }

    /// Closes the descriptors a client sent that no request has taken, and
    /// ends the client with a protocol error, unless it is ended already. The
    /// client goes now, and what its requests took with it, not when the
    /// turn ends: until it does, the shell's reserve is short by what it
    /// holds.
    fn refuse_descriptors(&mut self, id: ClientId, over: crate::model::limits::OverBudget) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.conn.fds().clear();
            client.post_error(ProtocolError {
                object: 1,
                code: wl_display::error::NO_MEMORY,
                message: format!("no descriptor is taken: {over}"),
            });
            let _ = client.conn.flush();
            self.disconnect(id);
        }
    }

    fn take_messages(&mut self, id: ClientId) {
        loop {
            let Some(client) = self.clients.get_mut(&id) else {
                return;
            };
            if client.doomed {
                return;
            }
            let incoming = match client.conn.next_message() {
                Ok(Some(incoming)) => incoming,
                Ok(None) => return,
                Err(error) => {
                    client.post_error(ProtocolError {
                        object: 1,
                        code: wl_display::error::INVALID_METHOD,
                        message: format!("unreadable message: {error}"),
                    });
                    return;
                }
            };
            if let Err(error) = self.dispatch(id, incoming)
                && let Some(client) = self.clients.get_mut(&id)
            {
                client.post_error(error);
            }
        }
    }

    /// Sends what is queued for every client, watches the sockets that are
    /// full, and lets go of the clients that are done. Returns whether any
    /// client disconnected.
    fn flush_clients(&mut self) -> bool {
        let mut gone = Vec::new();
        for (id, client) in &mut self.clients {
            let flushed = match client.conn.flush() {
                Ok(flushed) => flushed,
                Err(error) => {
                    client.fail(&error);
                    true
                }
            };
            if client.doomed {
                gone.push(*id);
                continue;
            }
            if flushed == client.watching_writes {
                let watch = !flushed;
                if self
                    .event_loop
                    .set_writable(client.conn.stream().as_fd(), Token::Client(*id), watch)
                    .is_ok()
                {
                    client.watching_writes = watch;
                }
            }
        }
        let disconnected = !gone.is_empty();
        for id in gone {
            self.disconnect(id);
        }
        disconnected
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

    /// An app refused for the reserve goes at once, with the descriptors
    /// its requests took. If it stayed until the turn ended, each app
    /// refused in the turn would leave the shell that much short.
    #[test]
    fn an_app_refused_for_the_reserve_goes_at_once() {
        use std::os::fd::OwnedFd;

        use fulcrum_wire::socket::Connection;

        use crate::{event_loop::Readiness, limits::RESERVE};

        let words = |words: &[u32]| -> Vec<u8> { words.iter().flat_map(|word| word.to_ne_bytes()).collect() };
        let sync = words(&[1, 12 << 16, 2]);
        let unknown = words(&[1, (8 << 16) | 9]);
        for (sent, why) in [
            (sync.clone(), "the refused app is still held"),
            (
                [sync, unknown].concat(),
                "the app a request of its own ended is still held",
            ),
        ] {
            let mut state = State::new().unwrap();
            let (stream, peer) = UnixStream::pair().unwrap();
            state.clients.insert(1, Client::new(1, stream, Identity::App).unwrap());
            let before = state.descriptors_held();
            state.set_descriptor_limit(before + RESERVE);

            let descriptor: OwnedFd = std::fs::File::open("/dev/null").unwrap().into();
            let mut peer = Connection::new(peer).unwrap();
            peer.queue(sent, vec![descriptor]).unwrap();
            assert!(peer.flush().unwrap());

            state.client_ready(
                1,
                Readiness {
                    readable: true,
                    writable: false,
                    hung_up: false,
                },
            );

            assert!(!state.clients.contains_key(&1), "{why}");
            assert_eq!(state.descriptors_held(), before - 1);
        }
    }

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
