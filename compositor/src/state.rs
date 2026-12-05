//! The compositor: its event loop, its clients, and how each request reaches
//! the code that carries it out.

use std::{borrow::Cow, collections::HashMap, io, os::fd::AsFd, time::Duration};

use fulcrum_wire::{
    ArgReader, ConnectionError, DecodeError, Incoming,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_clipboard_read_v1, crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_op_v1,
            crowbar_agent_ops_v1, crowbar_agent_tree_bridge_v1, crowbar_agent_tree_update_v1, crowbar_agent_tree_v1,
            crowbar_thread_socket_v1,
        },
        crowbar_windows_v1::{crowbar_windows_list_v1, crowbar_windows_op_v1, crowbar_windows_v1},
        cursor_shape_v1::{wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1},
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
            ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_cursor_session_v1, ext_image_copy_capture_frame_v1,
            ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        fractional_scale_v1::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1},
        idle_inhibit_unstable_v1::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1},
        linux_dmabuf_v1::{zwp_linux_buffer_params_v1, zwp_linux_dmabuf_feedback_v1, zwp_linux_dmabuf_v1},
        linux_drm_syncobj_v1::{
            wp_linux_drm_syncobj_manager_v1, wp_linux_drm_syncobj_surface_v1, wp_linux_drm_syncobj_timeline_v1,
        },
        presentation_time::{wp_presentation, wp_presentation_feedback},
        primary_selection_unstable_v1::{
            zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1,
            zwp_primary_selection_source_v1,
        },
        viewporter::{wp_viewport, wp_viewporter},
        virtual_keyboard_unstable_v1::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1},
        wayland::{
            wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
            wl_data_source, wl_display, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
            wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
        },
        wlr_foreign_toplevel_management_unstable_v1::{
            zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
        },
        wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1},
        wlr_screencopy_unstable_v1::{zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1},
        wlr_virtual_pointer_unstable_v1::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1},
        xdg_foreign_unstable_v2::{zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2},
        xdg_output_unstable_v1::{zxdg_output_manager_v1, zxdg_output_v1},
        xdg_shell::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base},
    },
};

use crate::{
    backend::Backend,
    client::{Client, ClientId, ObjectKind, ProtocolError},
    connections::PathListener,
    event_loop::{EventLoop, Readiness, Remote, TimerKey, Token},
    geometry::Region,
    globals::{GlobalKind, Globals},
    layer::LayerSurface,
    log,
    output::Output,
    shm::{Buffer, BufferId, Pool, PoolId},
    surface::{RegionId, Surface, SurfaceId},
    windows::Window,
    xdg::{Positioner, PositionerId, XdgSurface},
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
    serial: u32,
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
    pub(crate) offscreen_redraw: HashMap<u32, crate::redraw::OffscreenRedraw>,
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
    pub(crate) agent: crate::agent::Agent,
    /// The workspace showing.
    pub(crate) workspace: u32,
    /// Each thread's Agent's workspace, and the one the person is looking
    /// at (`agent_workspaces.rs`).
    pub(crate) agent_workspaces: crate::agent_workspaces::AgentWorkspaces,
    pub(crate) controls: crate::control::Controls,
    pub(crate) theme_colors: [u32; 3],
    pub(crate) explicit_sync: crate::explicit_sync::ExplicitSync,
    /// Each monitor's mode, place, and scale, as the person chose them.
    pub(crate) layout: crate::layout::Layout,
    pub(crate) primary: crate::primary_selection::PrimarySelections,
    pub(crate) lock: crate::lock::Lock,
    pub(crate) idle_inhibitors: crate::idle_inhibit::IdleInhibitors,
    /// Windows exported to other clients, and their imports.
    pub(crate) foreign: crate::xdg_foreign::Foreign,
    /// The system's cursor images, for named shapes and the compositor's
    /// own pointer.
    pub(crate) cursor_theme: crate::xcursor::CursorTheme,
    /// What the pointer is doing to a window, if anything.
    pub(crate) grab: Option<crate::grabs::Grab>,
    /// Commits by window and layer, and when they were last reported.
    pub(crate) commit_counts: std::collections::BTreeMap<String, u64>,
    pub(crate) last_report: Option<std::time::Instant>,
    /// When the workspaces last changed, and the layers that drew since.
    pub(crate) workspaces_changed: Option<crate::evidence::WorkspacesChanged>,
    pub(crate) clipboard: crate::clipboard::Clipboard,
    pub(crate) shares: crate::shares::Shares,
    pub(crate) agent_input: crate::agent_input::AgentInput,
    pub(crate) agent_ops: crate::agent_ops::AgentOpsState,
    pub(crate) window_actions: crate::window_actions::WindowActionsState,
    pub(crate) thread_sockets: crate::thread_sockets::ThreadSockets,
    pub(crate) captures: crate::capture::Captures,
    pub(crate) virtual_input: crate::virtual_input::VirtualInput,
    pub(crate) wlr_toplevels: crate::wlr_toplevels::WlrToplevels,
    /// Each watched window's tree of controls, its readers, and Lever's bridge (#530).
    pub(crate) trees: crate::trees::Trees,
    pub(crate) data: crate::data_device::DataDevices,
    pub(crate) dmabufs: crate::dmabuf::Dmabufs,
    pub(crate) asks: crate::ask::Asks,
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
            descriptor_limit: crate::limits::descriptor_limit(),
            pixel_budget: crate::limits::CLIENT_PIXEL_BYTES,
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
            agent: crate::agent::Agent::default(),
            workspace: 1,
            agent_workspaces: crate::agent_workspaces::AgentWorkspaces::default(),
            controls: crate::control::Controls::default(),
            theme_colors: [
                crate::scene::FRAME_FOCUSED,
                crate::scene::FRAME_UNFOCUSED,
                crate::windows::BACKGROUND,
            ],
            explicit_sync: crate::explicit_sync::ExplicitSync::default(),
            layout: crate::layout::Layout::default(),
            primary: crate::primary_selection::PrimarySelections::default(),
            lock: crate::lock::Lock::default(),
            idle_inhibitors: crate::idle_inhibit::IdleInhibitors::default(),
            foreign: crate::xdg_foreign::Foreign::default(),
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
            data: crate::data_device::DataDevices::default(),
            dmabufs: crate::dmabuf::Dmabufs::default(),
            asks: crate::ask::Asks::default(),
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
                Token::ControlListener => self.accept_control(crate::control::ChannelKind::Shell),
                Token::AuthorityListener => self.accept_control(crate::control::ChannelKind::Authority),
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
        // Flushing lets go of clients that are done, and a client that goes
        // can take a window or capture session with it: reconcile shares,
        // capture streams, and draws before the loop sleeps.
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
    pub fn watch(&mut self, fd: std::os::fd::BorrowedFd<'_>, source: u64) -> io::Result<()> {
        self.event_loop.add(fd, Token::Backend(source), false)
    }

    /// Where the pointer is on the desktop.
    pub fn pointer_position(&self) -> (f64, f64) {
        self.pointer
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
                let Some(client) = self.clients.get_mut(&id) else {
                    return;
                };
                if client.doomed {
                    break;
                }
                let left = self.descriptors_left();
                let client = self.clients.get_mut(&id).expect("the client was just found");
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
                // Descriptors are in this process from the moment they
                // arrive, whatever request takes them. The requests that
                // came with them are read first, in their order, so what
                // they let go of is free again: an app that destroys a pool
                // no buffer still uses, and makes another, has taken nothing. If an app's
                // descriptors then leave less than the shell's reserve, and
                // less than before they came, the app is refused, and those
                // no request took are closed. A request that passes one on
                // to another client checks for itself, before it does. An
                // app one of its own requests has already ended is checked
                // too: it would otherwise hold them until the turn ends.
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
    fn refuse_descriptors(&mut self, id: ClientId, over: crate::limits::OverBudget) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.conn.fds().clear();
            client.post_error(ProtocolError {
                object: 1,
                code: wl_display::error::NO_MEMORY,
                message: format!("no descriptor is taken: {over}"),
            });
            // The error is sent if the socket takes it now.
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

    /// One request, from its header to the code that carries it out.
    fn dispatch(&mut self, client_id: ClientId, incoming: Incoming) -> Result<(), ProtocolError> {
        let Incoming { header, body } = incoming;
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
        let Some(object) = client.objects.get(&header.object) else {
            return Err(ProtocolError {
                object: 1,
                code: wl_display::error::INVALID_OBJECT,
                message: format!("invalid object {}", header.object),
            });
        };
        let invalid_method = |why: String| ProtocolError {
            object: header.object,
            code: wl_display::error::INVALID_METHOD,
            message: why,
        };
        let Some(info) = object.info else {
            return Err(ProtocolError {
                object: header.object,
                code: wl_display::error::IMPLEMENTATION,
                message: format!("{}#{} has no requests here", object.interface, header.object),
            });
        };
        let Some(message) = info.requests.get(usize::from(header.opcode)) else {
            return Err(invalid_method(format!(
                "invalid method {}, object {}#{}",
                header.opcode, info.name, header.object
            )));
        };
        if message.since > object.version {
            return Err(invalid_method(format!(
                "{}#{}.{} needs version {}, the object has {}",
                info.name, header.object, message.name, message.since, object.version
            )));
        }
        let what = || format!("{}#{}.{}", info.name, header.object, message.name);
        // Every object argument names an existing object of the interface
        // the protocol says, as libwayland checks.
        for (arg, named) in message
            .object_args(&body)
            .map_err(|error| invalid_method(format!("invalid arguments for {}: {error}", what())))?
        {
            if named == 0 {
                continue;
            }
            let fits = client
                .objects
                .get(&named)
                .is_some_and(|object| arg.interface.is_none_or(|interface| object.interface == interface));
            if !fits {
                return Err(ProtocolError {
                    object: 1,
                    code: wl_display::error::INVALID_OBJECT,
                    message: format!("invalid object {named} for {}.{}", what(), arg.name),
                });
            }
        }
        let bad_arguments = |error: DecodeError| invalid_method(format!("invalid arguments for {}: {error}", what()));
        let destructor = message.destructor;
        let opcode = header.opcode;
        let id = header.object;
        let mut fds = std::mem::take(client.conn.fds());
        let decoded = {
            let mut args = ArgReader::new(&body, &mut fds);
            match &object.kind {
                ObjectKind::Display => wl_display::Request::decode(opcode, &mut args).map(Request::Display),
                ObjectKind::Registry => wl_registry::Request::decode(opcode, &mut args).map(Request::Registry),
                ObjectKind::Callback => wl_callback::Request::decode(opcode, &mut args).map(Request::Callback),
                ObjectKind::Output(_) => wl_output::Request::decode(opcode, &mut args).map(Request::Output),
                ObjectKind::Compositor => wl_compositor::Request::decode(opcode, &mut args).map(Request::Compositor),
                ObjectKind::Surface(surface) => {
                    wl_surface::Request::decode(opcode, &mut args).map(|request| Request::Surface(*surface, request))
                }
                ObjectKind::Region(region) => {
                    wl_region::Request::decode(opcode, &mut args).map(|request| Request::Region(*region, request))
                }
                ObjectKind::Subcompositor => {
                    wl_subcompositor::Request::decode(opcode, &mut args).map(Request::Subcompositor)
                }
                ObjectKind::Subsurface(surface) => wl_subsurface::Request::decode(opcode, &mut args)
                    .map(|request| Request::Subsurface(*surface, request)),
                ObjectKind::Shm => wl_shm::Request::decode(opcode, &mut args).map(Request::Shm),
                ObjectKind::Pool(pool) => {
                    wl_shm_pool::Request::decode(opcode, &mut args).map(|request| Request::Pool(*pool, request))
                }
                ObjectKind::Buffer(buffer) => {
                    wl_buffer::Request::decode(opcode, &mut args).map(|request| Request::Buffer(*buffer, request))
                }
                ObjectKind::XdgWmBase => xdg_wm_base::Request::decode(opcode, &mut args).map(Request::WmBase),
                ObjectKind::Positioner(positioner) => xdg_positioner::Request::decode(opcode, &mut args)
                    .map(|request| Request::Positioner(*positioner, request)),
                ObjectKind::XdgSurface(surface) => xdg_surface::Request::decode(opcode, &mut args)
                    .map(|request| Request::XdgSurface(*surface, request)),
                ObjectKind::Toplevel(surface) => {
                    xdg_toplevel::Request::decode(opcode, &mut args).map(|request| Request::Toplevel(*surface, request))
                }
                ObjectKind::Popup(surface) => {
                    xdg_popup::Request::decode(opcode, &mut args).map(|request| Request::Popup(*surface, request))
                }
                ObjectKind::Seat => wl_seat::Request::decode(opcode, &mut args).map(Request::Seat),
                ObjectKind::Keyboard => wl_keyboard::Request::decode(opcode, &mut args).map(Request::Keyboard),
                ObjectKind::Pointer => wl_pointer::Request::decode(opcode, &mut args).map(Request::Pointer),
                ObjectKind::LayerShell => {
                    zwlr_layer_shell_v1::Request::decode(opcode, &mut args).map(Request::LayerShell)
                }
                ObjectKind::Layer(surface) => zwlr_layer_surface_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::Layer(*surface, request)),
                ObjectKind::DataDeviceManager => {
                    wl_data_device_manager::Request::decode(opcode, &mut args).map(Request::DataDeviceManager)
                }
                ObjectKind::DataSource(source) => wl_data_source::Request::decode(opcode, &mut args)
                    .map(|request| Request::DataSource(*source, request)),
                ObjectKind::DataOffer(offer) => {
                    wl_data_offer::Request::decode(opcode, &mut args).map(|request| Request::DataOffer(*offer, request))
                }
                ObjectKind::PrimaryManager => {
                    zwp_primary_selection_device_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::PrimaryManager)
                }
                ObjectKind::PrimaryDevice => {
                    zwp_primary_selection_device_v1::Request::decode(opcode, &mut args).map(Request::PrimaryDevice)
                }
                ObjectKind::PrimarySource(source) => {
                    zwp_primary_selection_source_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::PrimarySource(*source, request))
                }
                ObjectKind::PrimaryOffer(offer) => zwp_primary_selection_offer_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::PrimaryOffer(*offer, request)),
                ObjectKind::DataDevice => wl_data_device::Request::decode(opcode, &mut args).map(Request::DataDevice),
                ObjectKind::Viewporter => wp_viewporter::Request::decode(opcode, &mut args).map(Request::Viewporter),
                ObjectKind::Dmabuf => zwp_linux_dmabuf_v1::Request::decode(opcode, &mut args).map(Request::Dmabuf),
                ObjectKind::BufferParams(params) => zwp_linux_buffer_params_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::BufferParams(*params, request)),
                ObjectKind::ExplicitSync => {
                    wp_linux_drm_syncobj_manager_v1::Request::decode(opcode, &mut args).map(Request::ExplicitSync)
                }
                ObjectKind::SyncobjSurface(surface) => {
                    wp_linux_drm_syncobj_surface_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::SyncobjSurface(*surface, request))
                }
                ObjectKind::SyncobjTimeline(timeline) => {
                    wp_linux_drm_syncobj_timeline_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::SyncobjTimeline(*timeline, request))
                }
                ObjectKind::Presentation => {
                    wp_presentation::Request::decode(opcode, &mut args).map(Request::Presentation)
                }
                ObjectKind::PresentationFeedback => {
                    wp_presentation_feedback::Request::decode(opcode, &mut args).map(Request::PresentationFeedback)
                }
                ObjectKind::FractionalScaleManager => {
                    wp_fractional_scale_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::FractionalScaleManager)
                }
                ObjectKind::FractionalScale(surface) => wp_fractional_scale_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::FractionalScale(*surface, request)),
                ObjectKind::IdleInhibitManager => {
                    zwp_idle_inhibit_manager_v1::Request::decode(opcode, &mut args).map(Request::IdleInhibitManager)
                }
                ObjectKind::IdleInhibitor(inhibitor) => zwp_idle_inhibitor_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::IdleInhibitor(*inhibitor, request)),
                ObjectKind::CursorShapeManager => {
                    wp_cursor_shape_manager_v1::Request::decode(opcode, &mut args).map(Request::CursorShapeManager)
                }
                ObjectKind::CursorShapeDevice => {
                    wp_cursor_shape_device_v1::Request::decode(opcode, &mut args).map(Request::CursorShapeDevice)
                }
                ObjectKind::Exporter => zxdg_exporter_v2::Request::decode(opcode, &mut args).map(Request::Exporter),
                ObjectKind::Importer => zxdg_importer_v2::Request::decode(opcode, &mut args).map(Request::Importer),
                ObjectKind::Exported(export) => zxdg_exported_v2::Request::decode(opcode, &mut args)
                    .map(|request| Request::Exported(*export, request)),
                ObjectKind::Imported(import) => zxdg_imported_v2::Request::decode(opcode, &mut args)
                    .map(|request| Request::Imported(*import, request)),
                ObjectKind::DmabufFeedback => {
                    zwp_linux_dmabuf_feedback_v1::Request::decode(opcode, &mut args).map(Request::DmabufFeedback)
                }
                ObjectKind::Viewport(surface) => {
                    wp_viewport::Request::decode(opcode, &mut args).map(|request| Request::Viewport(*surface, request))
                }
                ObjectKind::AgentManager => {
                    crowbar_agent_manager_v1::Request::decode(opcode, &mut args).map(Request::AgentManager)
                }
                ObjectKind::ThreadSocket(sock_id) => crowbar_thread_socket_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::ThreadSocket(*sock_id, request)),
                ObjectKind::AgentContext => {
                    crowbar_agent_context_v1::Request::decode(opcode, &mut args).map(Request::AgentContext)
                }
                ObjectKind::AgentOps => crowbar_agent_ops_v1::Request::decode(opcode, &mut args).map(Request::AgentOps),
                ObjectKind::AgentOp => crowbar_agent_op_v1::Request::decode(opcode, &mut args).map(Request::AgentOp),
                ObjectKind::Windows => crowbar_windows_v1::Request::decode(opcode, &mut args).map(Request::Windows),
                ObjectKind::WindowsList => {
                    crowbar_windows_list_v1::Request::decode(opcode, &mut args).map(Request::WindowsList)
                }
                ObjectKind::WindowsOp => {
                    crowbar_windows_op_v1::Request::decode(opcode, &mut args).map(Request::WindowsOp)
                }
                ObjectKind::AgentClipboardRead => {
                    crowbar_agent_clipboard_read_v1::Request::decode(opcode, &mut args).map(Request::AgentClipboardRead)
                }
                ObjectKind::AgentTreeBridge => {
                    crowbar_agent_tree_bridge_v1::Request::decode(opcode, &mut args).map(Request::AgentTreeBridge)
                }
                ObjectKind::AgentTreeUpdate => {
                    crowbar_agent_tree_update_v1::Request::decode(opcode, &mut args).map(Request::AgentTreeUpdate)
                }
                ObjectKind::AgentTree => {
                    crowbar_agent_tree_v1::Request::decode(opcode, &mut args).map(Request::AgentTree)
                }
                ObjectKind::ForeignToplevelList(list_id) => {
                    ext_foreign_toplevel_list_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::ForeignToplevelList(*list_id, request))
                }
                ObjectKind::ForeignToplevelHandle(handle_id) => {
                    ext_foreign_toplevel_handle_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::ForeignToplevelHandle(*handle_id, request))
                }
                ObjectKind::VirtualKeyboardManager => {
                    zwp_virtual_keyboard_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::VirtualKeyboardManager)
                }
                ObjectKind::VirtualKeyboard(device) => zwp_virtual_keyboard_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::VirtualKeyboard(*device, request)),
                ObjectKind::VirtualPointerManager => {
                    zwlr_virtual_pointer_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::VirtualPointerManager)
                }
                ObjectKind::VirtualPointer(device) => zwlr_virtual_pointer_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::VirtualPointer(*device, request)),
                ObjectKind::WlrToplevelManager(manager) => {
                    zwlr_foreign_toplevel_manager_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::WlrToplevelManager(*manager, request))
                }
                ObjectKind::WlrToplevelHandle(handle) => {
                    zwlr_foreign_toplevel_handle_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::WlrToplevelHandle(*handle, request))
                }
                ObjectKind::OutputCaptureSourceManager => {
                    ext_output_image_capture_source_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::OutputCaptureSourceManager)
                }
                ObjectKind::ToplevelCaptureSourceManager => {
                    ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(opcode, &mut args)
                        .map(Request::ToplevelCaptureSourceManager)
                }
                ObjectKind::CaptureSource(source_id) => ext_image_capture_source_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::CaptureSource(*source_id, request)),
                ObjectKind::XdgOutputManager => {
                    zxdg_output_manager_v1::Request::decode(opcode, &mut args).map(Request::XdgOutputManager)
                }
                ObjectKind::XdgOutput(_) => zxdg_output_v1::Request::decode(opcode, &mut args).map(Request::XdgOutput),
                ObjectKind::ScreencopyManager => {
                    zwlr_screencopy_manager_v1::Request::decode(opcode, &mut args).map(Request::ScreencopyManager)
                }
                ObjectKind::ScreencopyFrame(frame) => zwlr_screencopy_frame_v1::Request::decode(opcode, &mut args)
                    .map(|request| Request::ScreencopyFrame(*frame, request)),
                ObjectKind::CopyCaptureManager => ext_image_copy_capture_manager_v1::Request::decode(opcode, &mut args)
                    .map(Request::CopyCaptureManager),
                ObjectKind::CaptureSession(session_id) => {
                    ext_image_copy_capture_session_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureSession(*session_id, request))
                }
                ObjectKind::CaptureFrame(frame_id) => {
                    ext_image_copy_capture_frame_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureFrame(*frame_id, request))
                }
                ObjectKind::CaptureCursorSession(cursor_id) => {
                    ext_image_copy_capture_cursor_session_v1::Request::decode(opcode, &mut args)
                        .map(|request| Request::CaptureCursorSession(*cursor_id, request))
                }
                ObjectKind::Unimplemented => {
                    *client.conn.fds() = fds;
                    return Err(ProtocolError {
                        object: id,
                        code: wl_display::error::IMPLEMENTATION,
                        message: format!("{} is not carried out by this build yet", what()),
                    });
                }
            }
        };
        // Descriptors the message did not take stay for the next one.
        *client.conn.fds() = fds;
        let request = decoded.map_err(bad_arguments)?;
        let version = object.version;
        match request {
            Request::Display(request) => self.display_request(client_id, version, request)?,
            Request::Registry(wl_registry::Request::Bind { name, id: new }) => {
                self.bind(client_id, id, name, new)?;
            }
            Request::Callback(request) => match request {},
            Request::Output(wl_output::Request::Release) => {}
            Request::Compositor(request) => self.compositor_request(client_id, version, request)?,
            Request::Surface(surface, request) => self.surface_request(client_id, id, version, surface, request)?,
            Request::Region(region, request) => self.region_request(id, region, request)?,
            Request::Subcompositor(request) => self.subcompositor_request(client_id, id, request)?,
            Request::Subsurface(surface, request) => self.subsurface_request(id, surface, request, client_id)?,
            Request::Shm(request) => self.shm_request(client_id, id, request)?,
            Request::Pool(pool, request) => self.pool_request(client_id, id, pool, request)?,
            Request::Buffer(buffer, wl_buffer::Request::Destroy) => self.forget_buffer(buffer),
            Request::WmBase(request) => self.wm_base_request(client_id, id, version, request)?,
            Request::Positioner(positioner, request) => self.positioner_request(id, positioner, request)?,
            Request::XdgSurface(surface, request) => {
                self.xdg_surface_request(client_id, id, version, surface, request)?;
            }
            Request::Toplevel(surface, request) => self.toplevel_request(client_id, id, surface, request)?,
            Request::Popup(surface, request) => self.popup_request(id, surface, request)?,
            Request::LayerShell(request) => self.layer_shell_request(client_id, id, version, request)?,
            Request::Seat(request) => self.seat_request(client_id, id, version, request)?,
            Request::Keyboard(wl_keyboard::Request::Release) => {}
            Request::Pointer(request) => self.pointer_request(client_id, id, request)?,
            Request::Layer(surface, request) => self.layer_surface_request(id, surface, request)?,
            Request::DataDeviceManager(request) => self.data_device_manager_request(client_id, version, request)?,
            Request::DataSource(source, request) => self.data_source_request(client_id, id, source, request)?,
            Request::DataOffer(offer, request) => self.data_offer_request(id, offer, request)?,
            Request::PrimaryManager(request) => self.primary_manager_request(client_id, version, request)?,
            Request::PrimaryDevice(request) => self.primary_device_request(client_id, request)?,
            Request::PrimarySource(source, request) => self.primary_source_request(client_id, source, request)?,
            Request::PrimaryOffer(offer, request) => self.primary_offer_request(offer, request)?,
            Request::DataDevice(request) => self.data_device_request(client_id, id, request)?,
            Request::Viewporter(request) => self.viewporter_request(client_id, id, request)?,
            Request::Viewport(surface, request) => self.viewport_request(id, surface, request)?,
            Request::Dmabuf(request) => self.dmabuf_request(client_id, id, version, request)?,
            Request::BufferParams(params, request) => self.buffer_params_request(client_id, id, params, request)?,
            Request::DmabufFeedback(zwp_linux_dmabuf_feedback_v1::Request::Destroy) => {}
            Request::Presentation(request) => self.presentation_request(client_id, request)?,
            Request::ExplicitSync(request) => self.explicit_sync_request(client_id, id, request)?,
            Request::SyncobjSurface(surface, request) => {
                self.syncobj_surface_request(client_id, id, surface, request)?
            }
            Request::SyncobjTimeline(timeline, wp_linux_drm_syncobj_timeline_v1::Request::Destroy) => {
                self.forget_timeline(timeline);
            }
            Request::PresentationFeedback(request) => match request {},
            Request::FractionalScaleManager(request) => {
                self.fractional_scale_manager_request(client_id, id, request)?
            }
            Request::FractionalScale(surface, wp_fractional_scale_v1::Request::Destroy) => {
                self.forget_fractional_scale(surface);
            }
            Request::IdleInhibitManager(request) => self.idle_inhibit_manager_request(client_id, request)?,
            Request::IdleInhibitor(inhibitor, zwp_idle_inhibitor_v1::Request::Destroy) => {
                self.forget_inhibitor(inhibitor);
            }
            Request::CursorShapeManager(request) => {
                self.cursor_shape_manager_request(client_id, id, version, request)?
            }
            Request::CursorShapeDevice(request) => self.cursor_shape_device_request(client_id, id, version, request)?,
            Request::Exporter(request) => self.exporter_request(client_id, id, request)?,
            Request::Importer(request) => self.importer_request(client_id, request)?,
            Request::Exported(export, zxdg_exported_v2::Request::Destroy) => self.forget_export(export),
            Request::Imported(import, request) => self.imported_request(client_id, id, import, request)?,
            Request::AgentManager(request) => self.agent_manager_request(client_id, id, request)?,
            Request::ThreadSocket(sock_id, request) => self.thread_socket_request(sock_id, request)?,
            Request::AgentContext(request) => self.agent_context_request(client_id, id, request)?,
            Request::AgentOps(request) => self.agent_ops_request(client_id, id, request)?,
            Request::AgentOp(request) => self.agent_op_request(client_id, id, request)?,
            Request::AgentClipboardRead(request) => self.agent_clipboard_read_request(request)?,
            Request::AgentTreeBridge(request) => self.tree_bridge_request(client_id, id, version, request)?,
            Request::AgentTreeUpdate(request) => self.tree_update_request(client_id, id, request),
            Request::AgentTree(crowbar_agent_tree_v1::Request::Destroy) => self.agent_tree_request(client_id, id),
            Request::Windows(request) => self.windows_request(client_id, request)?,
            Request::WindowsList(crowbar_windows_list_v1::Request::Destroy) => {}
            Request::WindowsOp(crowbar_windows_op_v1::Request::Destroy) => {}
            Request::ForeignToplevelList(list_id, request) => self.foreign_toplevel_list_request(list_id, request)?,
            Request::ForeignToplevelHandle(handle_id, request) => {
                self.foreign_toplevel_handle_request(handle_id, request)?
            }
            Request::VirtualKeyboardManager(request) => {
                self.virtual_keyboard_manager_request(client_id, id, version, request)?
            }
            Request::VirtualKeyboard(device, request) => {
                self.virtual_keyboard_request(client_id, id, device, request)?
            }
            Request::VirtualPointerManager(request) => {
                self.virtual_pointer_manager_request(client_id, id, version, request)?
            }
            Request::VirtualPointer(device, request) => self.virtual_pointer_request(id, device, request)?,
            Request::WlrToplevelManager(manager, request) => {
                self.wlr_toplevel_manager_request(client_id, id, manager, request)
            }
            Request::WlrToplevelHandle(handle, request) => self.wlr_toplevel_handle_request(handle, request),
            Request::OutputCaptureSourceManager(request) => {
                self.output_capture_source_manager_request(client_id, id, request)?
            }
            Request::ToplevelCaptureSourceManager(request) => {
                self.toplevel_capture_source_manager_request(client_id, id, request)?
            }
            Request::CaptureSource(source_id, request) => self.capture_source_request(source_id, request)?,
            Request::XdgOutputManager(request) => self.xdg_output_manager_request(client_id, id, version, request)?,
            Request::XdgOutput(zxdg_output_v1::Request::Destroy) => {}
            Request::ScreencopyManager(request) => self.screencopy_manager_request(client_id, id, request)?,
            Request::ScreencopyFrame(frame, request) => self.screencopy_frame_request(client_id, id, frame, request)?,
            Request::CopyCaptureManager(request) => self.copy_capture_manager_request(client_id, id, request)?,
            Request::CaptureSession(session_id, request) => {
                self.copy_capture_session_request(client_id, id, session_id, request)?
            }
            Request::CaptureFrame(frame_id, request) => {
                self.copy_capture_frame_request(client_id, id, frame_id, request)?
            }
            Request::CaptureCursorSession(cursor_id, request) => {
                self.copy_capture_cursor_session_request(client_id, id, cursor_id, request)?
            }
        }
        if destructor && let Some(client) = self.clients.get_mut(&client_id) {
            client.destroy(id);
        }
        Ok(())
    }

    fn display_request(
        &mut self,
        client_id: ClientId,
        version: u32,
        request: wl_display::Request,
    ) -> Result<(), ProtocolError> {
        let serial = self.serial;
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
        match request {
            wl_display::Request::Sync { callback } => {
                client.create(
                    callback,
                    Cow::Borrowed(wl_callback::NAME),
                    Some(&wl_callback::INFO),
                    1,
                    ObjectKind::Callback,
                )?;
                client.send(callback.0, wl_callback::Event::Done { callback_data: serial });
                client.destroy(callback.0);
            }
            wl_display::Request::GetRegistry { registry } => {
                client.create(
                    registry,
                    Cow::Borrowed(wl_registry::NAME),
                    Some(&wl_registry::INFO),
                    version,
                    ObjectKind::Registry,
                )?;
                self.fill_registry(client_id, registry.0);
            }
        }
        Ok(())
    }
}

/// A request, decoded by the interface of the object it was sent to.
enum Request {
    Display(wl_display::Request),
    Registry(wl_registry::Request),
    Callback(wl_callback::Request),
    Output(wl_output::Request),
    Compositor(wl_compositor::Request),
    Surface(SurfaceId, wl_surface::Request),
    Region(RegionId, wl_region::Request),
    Subcompositor(wl_subcompositor::Request),
    Subsurface(SurfaceId, wl_subsurface::Request),
    Shm(wl_shm::Request),
    Pool(PoolId, wl_shm_pool::Request),
    Buffer(BufferId, wl_buffer::Request),
    WmBase(xdg_wm_base::Request),
    Positioner(PositionerId, xdg_positioner::Request),
    XdgSurface(SurfaceId, xdg_surface::Request),
    Toplevel(SurfaceId, xdg_toplevel::Request),
    Popup(SurfaceId, xdg_popup::Request),
    LayerShell(zwlr_layer_shell_v1::Request),
    Seat(wl_seat::Request),
    Keyboard(wl_keyboard::Request),
    Pointer(wl_pointer::Request),
    Layer(SurfaceId, zwlr_layer_surface_v1::Request),
    DataDeviceManager(wl_data_device_manager::Request),
    DataSource(crate::data_device::SourceId, wl_data_source::Request),
    DataOffer(crate::data_device::OfferId, wl_data_offer::Request),
    PrimaryManager(zwp_primary_selection_device_manager_v1::Request),
    PrimaryDevice(zwp_primary_selection_device_v1::Request),
    PrimarySource(
        crate::primary_selection::PrimarySourceId,
        zwp_primary_selection_source_v1::Request,
    ),
    PrimaryOffer(
        crate::primary_selection::PrimaryOfferId,
        zwp_primary_selection_offer_v1::Request,
    ),
    DataDevice(wl_data_device::Request),
    Viewporter(wp_viewporter::Request),
    Viewport(SurfaceId, wp_viewport::Request),
    Dmabuf(zwp_linux_dmabuf_v1::Request),
    BufferParams(crate::dmabuf::ParamsId, zwp_linux_buffer_params_v1::Request),
    DmabufFeedback(zwp_linux_dmabuf_feedback_v1::Request),
    FractionalScaleManager(wp_fractional_scale_manager_v1::Request),
    FractionalScale(SurfaceId, wp_fractional_scale_v1::Request),
    IdleInhibitManager(zwp_idle_inhibit_manager_v1::Request),
    IdleInhibitor(crate::idle_inhibit::InhibitorId, zwp_idle_inhibitor_v1::Request),
    CursorShapeManager(wp_cursor_shape_manager_v1::Request),
    CursorShapeDevice(wp_cursor_shape_device_v1::Request),
    Exporter(zxdg_exporter_v2::Request),
    Importer(zxdg_importer_v2::Request),
    Exported(crate::xdg_foreign::ExportId, zxdg_exported_v2::Request),
    Imported(crate::xdg_foreign::ImportId, zxdg_imported_v2::Request),
    Presentation(wp_presentation::Request),
    ExplicitSync(wp_linux_drm_syncobj_manager_v1::Request),
    SyncobjSurface(SurfaceId, wp_linux_drm_syncobj_surface_v1::Request),
    SyncobjTimeline(
        crate::explicit_sync::TimelineId,
        wp_linux_drm_syncobj_timeline_v1::Request,
    ),
    PresentationFeedback(wp_presentation_feedback::Request),
    AgentManager(crowbar_agent_manager_v1::Request),
    ThreadSocket(Option<u64>, crowbar_thread_socket_v1::Request),
    AgentContext(crowbar_agent_context_v1::Request),
    AgentOps(crowbar_agent_ops_v1::Request),
    AgentOp(crowbar_agent_op_v1::Request),
    AgentClipboardRead(crowbar_agent_clipboard_read_v1::Request),
    AgentTreeBridge(crowbar_agent_tree_bridge_v1::Request),
    AgentTreeUpdate(crowbar_agent_tree_update_v1::Request),
    AgentTree(crowbar_agent_tree_v1::Request),
    Windows(crowbar_windows_v1::Request),
    WindowsList(crowbar_windows_list_v1::Request),
    WindowsOp(crowbar_windows_op_v1::Request),
    ForeignToplevelList(crate::capture::ToplevelListId, ext_foreign_toplevel_list_v1::Request),
    ForeignToplevelHandle(
        crate::capture::ToplevelHandleId,
        ext_foreign_toplevel_handle_v1::Request,
    ),
    VirtualKeyboardManager(zwp_virtual_keyboard_manager_v1::Request),
    VirtualKeyboard(crate::virtual_input::VirtualDeviceId, zwp_virtual_keyboard_v1::Request),
    VirtualPointerManager(zwlr_virtual_pointer_manager_v1::Request),
    VirtualPointer(crate::virtual_input::VirtualDeviceId, zwlr_virtual_pointer_v1::Request),
    WlrToplevelManager(
        crate::wlr_toplevels::WlrManagerId,
        zwlr_foreign_toplevel_manager_v1::Request,
    ),
    WlrToplevelHandle(
        crate::wlr_toplevels::WlrHandleId,
        zwlr_foreign_toplevel_handle_v1::Request,
    ),
    OutputCaptureSourceManager(ext_output_image_capture_source_manager_v1::Request),
    ToplevelCaptureSourceManager(ext_foreign_toplevel_image_capture_source_manager_v1::Request),
    CaptureSource(crate::capture::CaptureSourceId, ext_image_capture_source_v1::Request),
    XdgOutputManager(zxdg_output_manager_v1::Request),
    XdgOutput(zxdg_output_v1::Request),
    ScreencopyManager(zwlr_screencopy_manager_v1::Request),
    ScreencopyFrame(Option<crate::screencopy::Frame>, zwlr_screencopy_frame_v1::Request),
    CopyCaptureManager(ext_image_copy_capture_manager_v1::Request),
    CaptureSession(
        crate::capture::CaptureSessionId,
        ext_image_copy_capture_session_v1::Request,
    ),
    CaptureFrame(crate::capture::CaptureFrameId, ext_image_copy_capture_frame_v1::Request),
    CaptureCursorSession(
        crate::capture::CursorSessionId,
        ext_image_copy_capture_cursor_session_v1::Request,
    ),
}

impl From<ConnectionError> for ProtocolError {
    fn from(error: ConnectionError) -> Self {
        ProtocolError {
            object: 1,
            code: wl_display::error::IMPLEMENTATION,
            message: error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{os::unix::net::UnixStream, rc::Rc};

    use fulcrum_sys::syncobj::Timeline;
    use fulcrum_wire::{NewId, codec::Header};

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
        // `wl_display.sync`, which takes no descriptor.
        let sync = words(&[1, 12 << 16, 2]);
        // A request `wl_display` has not, which ends the client that sends it.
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

            // A descriptor beside the requests, which none of them takes.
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
        // A surface's point holds a timeline like this, beside the compositor.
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
