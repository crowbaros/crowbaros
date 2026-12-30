//! The plain questions every module asks of the compositor: whose a surface
//! is, where a window is, and whether the session is locked. Nothing here
//! changes anything, though two lookups hand back what they find to be
//! changed, and nothing here calls a module above this one.

use fulcrum_wire::{
    ObjectId,
    protocol::wlr_layer_shell_unstable_v1::{zwlr_layer_shell_v1, zwlr_layer_surface_v1},
};

use crate::{
    State,
    client::{Client, ObjectKind},
    geometry::Rect,
    identity::Identity,
    model::{
        agent::{AGENT_APP_ID, AGENT_NAMESPACE},
        capture::WindowVisMeta,
        cursor::Cursor,
        grabs::Grab,
        ids::{BufferId, ClientId, SurfaceId},
        layer::{
            CAPTURE_NAMESPACE, LAUNCHER_NAMESPACE, LayerSurface, RECORDING_CAMERA_NAMESPACE, floats_over_fullscreen,
            marks_a_recording,
        },
        lock::LOCK_NAMESPACE,
        modes::Mode,
        output::Output,
        shares::{CaptureOutlineTarget, ShareTarget},
        surface::{MAX_SUBSURFACE_DEPTH, Role, Surface},
        window_placement::WindowPlacementConfig,
        windows::Window,
        xdg::{XdgRole, XdgSurface},
    },
};

impl State {
    pub(crate) fn has_input_held(&self) -> bool {
        self.seat.has_input_held()
    }

    pub(crate) fn capturing_desktop(&self) -> bool {
        self.layers
            .iter()
            .any(|layer| layer.mapped && layer.namespace == CAPTURE_NAMESPACE)
            || self.captures.active_stream_sessions().next().is_some()
            || self.captures.is_recording()
            || !self.capture_outline_targets().is_empty()
    }

    pub(crate) fn idle_visit_mut(&mut self) -> &mut Option<crate::model::lock::IdleVisit> {
        self.lock.idle_visit_mut()
    }

    pub(crate) fn idle_art_client(&self, client: ClientId) -> bool {
        self.client(client).is_some_and(|c| c.identity == Identity::IdleArt)
    }

    pub(crate) fn showing_idle_art(&self) -> bool {
        self.lock.idle_client().is_some() && self.outputs.iter().any(|o| self.idle_view(o.number).is_some())
    }

    pub(crate) fn starting_screensaver(&self) -> bool {
        self.lock.manual_visit() && !self.showing_idle_art()
    }

    pub(crate) fn idle_view(&self, output: u64) -> Option<SurfaceId> {
        let client = self.lock.idle_client()?;
        self.xdg
            .iter()
            .filter(|(_, xdg)| xdg.client == client && xdg.mapped && xdg.toplevel.idle_output == Some(output))
            .map(|(&id, _)| id)
            .max()
    }

    /// A client, while it is connected.
    pub(crate) fn client(&self, id: ClientId) -> Option<&Client> {
        self.clients.get(&id)
    }

    /// A client to send to or change, while it is connected.
    pub(crate) fn client_mut(&mut self, id: ClientId) -> Option<&mut Client> {
        self.clients.get_mut(&id)
    }

    /// A surface, while it exists.
    pub(crate) fn surface(&self, id: SurfaceId) -> Option<&Surface> {
        self.surfaces.get(&id)
    }

    /// A surface to change, while it exists.
    pub(crate) fn find_surface_mut(&mut self, id: SurfaceId) -> Option<&mut Surface> {
        self.surfaces.get_mut(&id)
    }

    pub(crate) fn any_surface_caches_buffer(&self, buffer: BufferId) -> bool {
        self.surfaces
            .values()
            .any(|surface| surface.cached.as_ref().is_some_and(|c| c.buffer == Some(Some(buffer))))
    }

    /// What is kept for a surface that is an xdg surface.
    pub(crate) fn xdg_surface(&self, id: SurfaceId) -> Option<&XdgSurface> {
        self.xdg.get(&id)
    }

    /// The same, to change.
    pub(crate) fn find_xdg_mut(&mut self, id: SurfaceId) -> Option<&mut XdgSurface> {
        self.xdg.get_mut(&id)
    }

    pub(super) fn toplevels_of(&self, client: ClientId) -> Vec<SurfaceId> {
        self.xdg
            .iter()
            .filter(|(_, xdg)| xdg.client == client && matches!(xdg.role, XdgRole::Toplevel { .. }))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The mapped windows, bottom to top.
    pub(crate) fn window_stack(&self) -> &[Window] {
        &self.windows
    }

    pub(crate) fn preview_windows(&self, workspace: u32) -> impl Iterator<Item = &Window> {
        self.window_stack()
            .iter()
            .filter(move |window| window.workspace == workspace && !window.minimized)
    }

    /// A mapped window, to change what is kept for it.
    pub(crate) fn window_mut(&mut self, surface: SurfaceId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|window| window.surface == surface)
    }

    /// A client known to be connected: the one whose request is being
    /// carried out, or the one a live object belongs to.
    pub(crate) fn connected_client(&self, id: ClientId) -> &Client {
        &self.clients[&id]
    }

    /// Every connected client.
    pub(crate) fn connected_clients(&self) -> impl Iterator<Item = (&ClientId, &Client)> {
        self.clients.iter()
    }

    /// A surface known to exist: the one a request just named.
    pub(crate) fn live_surface(&self, id: SurfaceId) -> &Surface {
        &self.surfaces[&id]
    }

    /// Whether a drag is under way.
    pub(crate) fn dragging(&self) -> bool {
        self.data.is_dragging()
    }

    /// What the capture outlines there are highlight.
    pub(crate) fn capture_outline_targets(&self) -> Vec<CaptureOutlineTarget> {
        self.shares.outlined_targets()
    }

    /// What the capture streams that are open watch, each of which keeps
    /// its outline for as long as its stream is open.
    pub(crate) fn open_capture_stream_targets(&self) -> Vec<CaptureOutlineTarget> {
        if self.locked() {
            return Vec::new();
        }
        self.captures.open_stream_targets(self.outputs())
    }

    pub(crate) fn has_active_window_capture(&self, surface: SurfaceId) -> bool {
        self.captures.has_active_window_session(surface)
    }

    /// Whether the recorder holds an open session, for the person or a thread.
    pub(crate) fn recorder_records(&self) -> bool {
        self.captures.is_recording()
    }

    /// The threads' recordings that the recorder holds a session of.
    pub(crate) fn recordings_with_sessions(&self) -> Vec<u64> {
        self.captures.recordings_with_sessions()
    }

    /// Whether the person's recorder is recording this window.
    pub(crate) fn is_window_recorded(&self, surface: SurfaceId) -> bool {
        self.captures.records_window(surface)
    }

    /// Where the person's pointer is on the desktop.
    pub(crate) fn pointer_at(&self) -> (f64, f64) {
        self.pointer
    }

    /// The surface at the top of a surface's subsurface tree.
    pub(crate) fn root_of(&self, surface: SurfaceId) -> SurfaceId {
        let mut at = surface;
        for _ in 0..=MAX_SUBSURFACE_DEPTH {
            match self.surfaces.get(&at).and_then(|surface| surface.parent) {
                Some(parent)
                    if self
                        .surfaces
                        .get(&at)
                        .is_some_and(|surface| surface.role == Role::Subsurface) =>
                {
                    at = parent;
                }
                _ => break,
            }
        }
        at
    }

    /// The toplevel a popup belongs to, through its parents.
    pub(crate) fn toplevel_of(&self, surface: SurfaceId) -> Option<SurfaceId> {
        let mut at = surface;
        for _ in 0..=MAX_SUBSURFACE_DEPTH {
            match self.xdg.get(&at)?.role {
                XdgRole::Toplevel { .. } => return Some(at),
                XdgRole::Popup { parent, .. } => at = parent?,
                XdgRole::None => return None,
            }
        }
        None
    }

    /// The window geometry of an xdg surface, in its own coordinates: what
    /// the client set, or else the size of what it draws.
    pub(crate) fn window_geometry(&self, surface: SurfaceId) -> Rect {
        if let Some(geometry) = self.xdg.get(&surface).and_then(|xdg| xdg.geometry) {
            return geometry;
        }
        let (width, height) = self
            .surfaces
            .get(&surface)
            .map_or((0, 0), |surface| surface.current.size());
        Rect::new(0, 0, width, height)
    }

    /// The rectangle a window covers on the desktop.
    pub(crate) fn window_rect(&self, window: &Window) -> Rect {
        let geometry = self.window_geometry(window.surface);
        Rect::new(window.location.0, window.location.1, geometry.width, geometry.height)
    }

    /// Where a window's root surface is drawn on the desktop.
    pub(crate) fn window_origin(&self, window: &Window) -> (i32, i32) {
        let geometry = self.window_geometry(window.surface);
        (window.location.0 - geometry.x, window.location.1 - geometry.y)
    }

    pub(crate) fn layer_of(&self, surface: SurfaceId) -> Option<&LayerSurface> {
        self.layers.iter().find(|layer| layer.surface == surface)
    }

    pub(crate) fn layer_placement(&self, layer: &LayerSurface, origin: (i32, i32)) -> crate::geometry::TreePlacement {
        if layer.pending_resize.is_some()
            && let Some(root) = self.surface(layer.surface)
        {
            return crate::geometry::TreePlacement::new(origin)
                .resized(root.current.size(), (layer.rect.width, layer.rect.height));
        }
        crate::geometry::TreePlacement::new(origin)
    }

    pub(crate) fn layer_is_shown(&self, layer: &LayerSurface) -> bool {
        if !layer.mapped {
            return false;
        }
        if layer.namespace == AGENT_NAMESPACE {
            return !self
                .layers
                .iter()
                .take_while(|other| other.surface != layer.surface)
                .any(|other| {
                    other.mapped
                        && other.output == layer.output
                        && other.namespace == LAUNCHER_NAMESPACE
                        && other.current.keyboard == zwlr_layer_surface_v1::keyboard_interactivity::EXCLUSIVE
                });
        }
        !floats_over_fullscreen(&layer.namespace) || self.shows_fullscreen(layer.output)
    }

    /// Whether an output shows a fullscreen window.
    fn shows_fullscreen(&self, output: u64) -> bool {
        let workspace = self.workspace_on_output(output);
        self.windows.iter().any(|window| {
            window.mode == Mode::Fullscreen
                && !window.minimized
                && window.workspace == workspace
                && self.output_at_window_corner(window) == Some(output)
        })
    }

    /// The shell's layers of this kind that are shown, back to front, as they
    /// are drawn and clicked. The camera's preview is over the bar and the
    /// windows, a fullscreen one too, and right under the recording's marks.
    pub(crate) fn stacked_layers(&self, kind: u32) -> Vec<&LayerSurface> {
        let is_preview = |layer: &LayerSurface| layer.namespace == RECORDING_CAMERA_NAMESPACE;
        let kind_of = |layer: &LayerSurface| {
            if is_preview(layer) && !self.shows_fullscreen(layer.output) {
                zwlr_layer_shell_v1::layer::TOP
            } else {
                layer.layer()
            }
        };
        let shown = || {
            self.layers
                .iter()
                .filter(|layer| self.layer_is_shown(layer) && kind_of(layer) == kind)
        };
        let mut stacked: Vec<_> = shown().filter(|layer| !is_preview(layer)).collect();
        let mark = stacked.iter().position(|layer| marks_a_recording(&layer.namespace));
        let under = mark.unwrap_or(stacked.len());
        stacked.splice(under..under, shown().filter(|layer| is_preview(layer)));
        stacked
    }

    /// Layers that still have a client and an output to receive input on.
    pub(crate) fn mapped_layers(&self) -> impl Iterator<Item = &LayerSurface> {
        self.layers.iter().filter(|layer| {
            layer.mapped
                && self.clients.contains_key(&layer.client)
                && self.outputs.iter().any(|output| output.number == layer.output)
        })
    }

    /// The part of an output that the shell's layers have not reserved, on
    /// the desktop.
    pub fn usable_area(&self, output: u64) -> Rect {
        if let Some(area) = self.usable.get(&output) {
            return *area;
        }
        self.outputs
            .iter()
            .find(|candidate| candidate.number == output)
            .map_or(Rect::default(), crate::model::output::Output::rect)
    }

    pub(crate) fn is_toplevel(&self, surface: SurfaceId) -> bool {
        matches!(
            self.xdg.get(&surface).map(|xdg| xdg.role),
            Some(XdgRole::Toplevel { .. })
        )
    }

    /// The chain of a toplevel's parents, from the toplevel up. Parents
    /// never form a loop; the bound only keeps a mistake from hanging the
    /// compositor.
    pub(crate) fn lineage(&self, surface: SurfaceId) -> impl Iterator<Item = SurfaceId> + '_ {
        std::iter::successors(Some(surface), |at| self.xdg.get(at).and_then(|xdg| xdg.toplevel.parent))
            .take(self.xdg.len() + 1)
    }

    /// Whether `ancestor` is `surface` or one of its parents.
    pub(crate) fn is_ancestor_or_self(&self, ancestor: SurfaceId, surface: SurfaceId) -> bool {
        self.lineage(surface).any(|at| at == ancestor)
    }

    fn family_root(&self, surface: SurfaceId) -> SurfaceId {
        self.lineage(surface).last().unwrap_or(surface)
    }

    pub(crate) fn window_family(&self, surface: SurfaceId) -> Vec<SurfaceId> {
        let root = self.family_root(surface);
        self.windows
            .iter()
            .map(|window| window.surface)
            .filter(|candidate| self.family_root(*candidate) == root)
            .collect()
    }

    pub(crate) fn is_minimized(&self, surface: SurfaceId) -> bool {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .is_some_and(|window| window.minimized)
    }

    /// The workspace each window is on, as the shell is told it.
    pub(crate) fn workspace_of(&self, surface: SurfaceId) -> Option<u32> {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .map(|window| window.workspace)
    }

    pub(crate) fn mode_of(&self, surface: SurfaceId) -> Mode {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .map_or(Mode::Floating, |window| window.mode)
    }

    /// The output a window is on: the one that holds its corner, or the
    /// first.
    pub(crate) fn output_of_window(&self, surface: SurfaceId) -> Option<u64> {
        let window = self.windows.iter().find(|window| window.surface == surface)?;
        self.output_at_window_corner(window)
    }

    fn output_at_window_corner(&self, window: &Window) -> Option<u64> {
        self.outputs
            .iter()
            .find(|output| output.rect().contains(window.location.0, window.location.1))
            .or_else(|| self.outputs.first())
            .map(|output| output.number)
    }

    /// The thread whose program opened a window, if a thread's did.
    pub(crate) fn window_thread(&self, surface: SurfaceId) -> Option<&str> {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .and_then(|window| window.thread.as_deref())
    }

    /// Whether a window is some thread's: one a thread opened, or a dialog
    /// of one, as a portal's picker is.
    pub(crate) fn is_threads_window(&self, surface: SurfaceId) -> bool {
        self.lineage(surface).any(|at| self.window_thread(at).is_some())
    }

    /// Whether `thread` opened the window `surface`, which it then sees and
    /// uses with no share.
    pub(crate) fn thread_owns_window(&self, thread: &str, surface: SurfaceId) -> bool {
        self.window_thread(surface) == Some(thread)
    }

    /// The workspace an output shows: the Agent's workspace the person is
    /// looking at there, or else the person's.
    pub(crate) fn workspace_on_output(&self, output: u64) -> u32 {
        self.agent_workspaces
            .visited_on_output(output)
            .unwrap_or(self.workspace)
    }

    /// Whether a workspace shows on some display: the Agent's workspace the
    /// person is looking at, or the person's where a display still shows it.
    /// With no display, the person's workspace counts as showing, as before
    /// there were Agent's workspaces.
    pub(crate) fn workspace_is_showing(&self, workspace: u32) -> bool {
        match self.agent_workspaces.visit() {
            Some(visit) if visit.workspace == workspace => true,
            Some(visit) if workspace == self.workspace => {
                self.outputs.is_empty() || self.outputs.iter().any(|output| output.number != visit.output)
            }
            _ => workspace == self.workspace,
        }
    }

    /// Whether the session is locked.
    pub fn locked(&self) -> bool {
        self.lock.locked()
    }

    /// Whether the displays stay blank though there is a lock screen, for the
    /// recorder to let go of the microphone (see `lock.rs`).
    pub fn lock_screen_held(&self) -> bool {
        self.lock.screen_held()
    }

    /// Whether a surface belongs to the lock screen: the shell's layer
    /// surface of the lock namespace, or one of its subsurfaces.
    pub(crate) fn is_lock_screen(&self, surface: SurfaceId) -> bool {
        let root = self.root_of(surface);
        let from_shell = self
            .surfaces
            .get(&root)
            .and_then(|surface| self.clients.get(&surface.client))
            .is_some_and(|client| matches!(client.identity, Identity::Shell));
        from_shell
            && self
                .layer_of(root)
                .is_some_and(|layer| layer.namespace == LOCK_NAMESPACE)
    }

    /// Whether a window is the Agent's surface: the shell's own, with the
    /// Agent's app ID. An app cannot make one, whatever it calls its window.
    pub(crate) fn is_agent_window(&self, surface: SurfaceId) -> bool {
        self.is_agent_toplevel(surface)
            && self.xdg.get(&surface).is_some_and(|xdg| xdg.mapped)
            && self.windows.iter().any(|window| window.surface == surface)
    }

    pub(crate) fn is_agent_toplevel(&self, surface: SurfaceId) -> bool {
        self.xdg.get(&surface).is_some_and(|xdg| {
            matches!(xdg.role, XdgRole::Toplevel { .. })
                && xdg.toplevel.app_id == AGENT_APP_ID
                && self
                    .clients
                    .get(&xdg.client)
                    .is_some_and(|client| client.identity.is_shell())
        })
    }

    /// The Agent's surface, while it is shown: the drawer, or the window it
    /// was popped out into.
    pub(crate) fn agent_surface(&self) -> Option<SurfaceId> {
        self.mapped_layers()
            .filter(|layer| layer.namespace == AGENT_NAMESPACE)
            .last()
            .map(|layer| layer.surface)
            .or_else(|| {
                self.windows
                    .iter()
                    .rev()
                    .map(|window| window.surface)
                    .find(|surface| self.is_agent_window(*surface))
            })
    }

    /// Whether a live Lever Wayland manager connection exists.
    pub(crate) fn has_lever_wayland_client(&self) -> bool {
        self.lever_wayland_client().is_some()
    }

    pub(crate) fn lever_wayland_client(&self) -> Option<ClientId> {
        self.clients
            .iter()
            .find_map(|(&id, client)| (!client.doomed && client.identity == Identity::Lever).then_some(id))
    }

    #[expect(
        clippy::expect_used,
        reason = "protocol dispatch validates wl_surface arguments before calling request handlers"
    )]
    pub(crate) fn checked_surface(&self, client_id: ClientId, object: ObjectId) -> SurfaceId {
        self.surface_of(client_id, object)
            .expect("dispatch checked the argument's interface")
    }

    pub(crate) fn surface_of(&self, client_id: ClientId, object: ObjectId) -> Option<SurfaceId> {
        match self.clients.get(&client_id)?.objects.get(&object.0)?.kind {
            ObjectKind::Surface(surface) => Some(surface),
            _ => None,
        }
    }

    #[expect(clippy::expect_used, reason = "surface entry lives as long as its wl_surface object")]
    pub(crate) fn surface_mut(&mut self, id: SurfaceId) -> &mut Surface {
        self.surfaces
            .get_mut(&id)
            .expect("a surface lives as long as its object")
    }

    pub(crate) fn lock_surfaces_that_ask(&self) -> impl Iterator<Item = SurfaceId> {
        self.mapped_layers()
            .filter(|layer| layer.asks_for_every_key() && self.is_lock_screen(layer.surface))
            .map(|layer| layer.surface)
    }

    pub(crate) fn lock_screen_with_keys(&self) -> Option<SurfaceId> {
        self.lock_surfaces_that_ask()
            .max_by_key(|surface| self.seat.keyboard_focus() == Some(*surface))
    }

    #[expect(
        clippy::expect_used,
        reason = "xdg_surface entry lives as long as its Wayland object"
    )]
    pub(crate) fn xdg_mut(&mut self, surface: SurfaceId) -> &mut XdgSurface {
        self.xdg
            .get_mut(&surface)
            .expect("an xdg surface lives as long as its objects")
    }

    /// The desktop rectangle a mapped layer surface covers.
    pub(crate) fn layer_rect(&self, surface: SurfaceId) -> Option<Rect> {
        self.layer_of(surface)
            .filter(|layer| layer.mapped)
            .map(|layer| layer.rect)
    }

    /// The topmost exclusive layer above the windows. More recently mapped
    /// layers of the same kind are drawn above earlier ones and also take
    /// precedence here.
    pub(crate) fn exclusive_layer_keyboard_focus(&self) -> Option<SurfaceId> {
        self.mapped_layers()
            .filter(|layer| {
                layer.layer() >= zwlr_layer_shell_v1::layer::TOP
                    && layer.asks_for_every_key()
                    && !self.is_lock_screen(layer.surface)
            })
            .max_by_key(|layer| layer.layer())
            .map(|layer| layer.surface)
    }

    /// Every mapped layer surface.
    pub(crate) fn layer_surfaces(&self) -> Vec<SurfaceId> {
        self.layers
            .iter()
            .filter(|layer| layer.mapped)
            .map(|layer| layer.surface)
            .collect()
    }

    /// What a surface's tree covers, with its root surface's corner at `at`.
    pub(crate) fn tree_bounds_at(&self, id: SurfaceId, at: (i32, i32)) -> Option<Rect> {
        self.tree_bounds(id, at, 0)
    }

    pub(crate) fn tree_bounds(&self, id: SurfaceId, at: (i32, i32), depth: usize) -> Option<Rect> {
        let surface = self.surfaces.get(&id)?;
        surface.current.content.as_ref()?;
        let (width, height) = surface.current.size();
        let mut bounds = Rect::new(at.0, at.1, width, height);
        if depth < MAX_SUBSURFACE_DEPTH {
            for child in surface.stack.iter().filter(|child| **child != id) {
                let Some(child_surface) = self.surfaces.get(child) else {
                    continue;
                };
                let origin = (at.0 + child_surface.position.0, at.1 + child_surface.position.1);
                if let Some(child_bounds) = self.tree_bounds(*child, origin, depth + 1) {
                    bounds = bounds.union(&child_bounds);
                }
            }
        }
        Some(bounds)
    }

    /// The window a keyboard focus is in, itself or through a popup.
    pub(crate) fn window_of_focus(&self, focus: SurfaceId) -> Option<SurfaceId> {
        let root = self.root_of(focus);
        if self.windows.iter().any(|window| window.surface == root) {
            return Some(root);
        }
        self.toplevel_of(root)
            .filter(|toplevel| self.windows.iter().any(|window| window.surface == *toplevel))
    }

    pub(crate) fn window_placement(&self) -> &WindowPlacementConfig {
        self.window_actions.placement()
    }

    pub(crate) fn window_placement_mut(&mut self) -> &mut WindowPlacementConfig {
        self.window_actions.placement_mut()
    }

    pub(crate) fn launches_mut(&mut self) -> &mut crate::model::launches::Launches {
        self.window_actions.launches_mut()
    }

    /// Whether a toplevel that is not mapped yet answers the person's launch.
    pub(crate) fn answers_a_launch(&self, surface: SurfaceId) -> bool {
        self.window_actions
            .launches()
            .is_opening(surface, std::time::Instant::now())
    }

    /// Whether a toplevel that is not mapped yet was marked as one the person
    /// opens from another window.
    pub(crate) fn is_marked_following(&self, surface: SurfaceId) -> bool {
        self.window_actions
            .launches()
            .is_following(surface, std::time::Instant::now())
    }

    /// Whether a thread said a little while ago that it was starting an app.
    pub(crate) fn an_app_is_starting(&self) -> bool {
        self.window_actions.an_app_is_starting()
    }

    /// Whether the person is typing now.
    pub fn person_is_typing(&self) -> bool {
        self.window_actions.person_is_typing()
    }

    /// Whether a new window of the person's apps that maps now must leave
    /// their keyboard where it is: they are typing, and a thread said a
    /// little while ago that it was starting an app.
    pub(crate) fn holds_keyboard_for_a_starting_app(&self) -> bool {
        self.window_actions.an_app_is_starting() && self.person_is_typing()
    }

    pub(crate) fn pointer_grab(&self) -> Option<Grab> {
        self.grab
    }

    /// Whether a window is being resized, for its configure's states.
    pub(crate) fn resizing(&self, window: SurfaceId) -> bool {
        matches!(self.grab, Some(Grab::Resize { window: grabbed, .. }) if grabbed == window)
    }

    pub(crate) fn thread_can_see_meta(&self, thread: &str, meta: &WindowVisMeta) -> bool {
        if self.thread_owns_window(thread, meta.surface) {
            return true;
        }
        if self.locked() || self.is_agent_window(meta.surface) {
            return false;
        }
        self.shares.is_capture_authorized_wayland(
            thread,
            &ShareTarget::Window(meta.surface),
            meta.disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        )
    }

    /// The cursor surface, for its frame callbacks.
    pub(crate) fn cursor_surface(&self) -> Option<SurfaceId> {
        match self.seat.cursor() {
            Some(Cursor::Surface { surface, .. }) => Some(surface),
            _ => None,
        }
    }

    pub(crate) fn drag_icon(&self) -> Option<SurfaceId> {
        self.data.drag_icon()
    }

    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }

    /// The workspace showing, from 1 to [`WORKSPACES`].
    pub fn workspace(&self) -> u32 {
        self.workspace
    }

    /// The objects of one kind a client holds.
    pub(crate) fn objects_of(&self, client_id: ClientId, keyboard: bool) -> Vec<u32> {
        self.clients.get(&client_id).map_or(Vec::new(), |client| {
            client
                .objects
                .iter()
                .filter(|(_, object)| {
                    if keyboard {
                        matches!(object.kind, ObjectKind::Keyboard)
                    } else {
                        matches!(object.kind, ObjectKind::Pointer)
                    }
                })
                .map(|(id, _)| *id)
                .collect()
        })
    }
}
