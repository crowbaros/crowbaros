//! The plain questions every module asks of the compositor: whose a surface
//! is, where a window is, and whether the session is locked. Nothing here
//! changes anything, and nothing here calls a module above this one.

use fulcrum_wire::ObjectId;

use crate::{
    State,
    client::ObjectKind,
    geometry::Rect,
    identity::Identity,
    model::{
        agent::{AGENT_APP_ID, AGENT_NAMESPACE},
        ids::{ClientId, SurfaceId},
        layer::LayerSurface,
        lock::LOCK_NAMESPACE,
        modes::Mode,
        surface::{MAX_SUBSURFACE_DEPTH, Role, Surface},
        windows::Window,
        xdg::XdgRole,
    },
};

impl State {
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

    /// Whether `thread` opened the window `surface`, which it then sees and
    /// uses with no share.
    pub(crate) fn thread_owns_window(&self, thread: &str, surface: SurfaceId) -> bool {
        self.window_thread(surface) == Some(thread)
    }

    /// The workspace an output shows: the Agent's workspace the person is
    /// looking at there, or else the person's.
    pub(crate) fn workspace_on_output(&self, output: u64) -> u32 {
        match self.agent_workspaces.visit {
            Some(visit) if visit.output == output => visit.workspace,
            _ => self.workspace,
        }
    }

    /// Whether a workspace shows on some display: the Agent's workspace the
    /// person is looking at, or the person's where a display still shows it.
    /// With no display, the person's workspace counts as showing, as before
    /// there were Agent's workspaces.
    pub(crate) fn workspace_is_showing(&self, workspace: u32) -> bool {
        match self.agent_workspaces.visit {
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
        let from_shell = self
            .surfaces
            .get(&surface)
            .and_then(|surface| self.clients.get(&surface.client))
            .is_some_and(|client| matches!(client.identity, Identity::Shell));
        from_shell
            && self
                .xdg
                .get(&surface)
                .is_some_and(|xdg| xdg.mapped && xdg.toplevel.app_id == AGENT_APP_ID)
            && self.windows.iter().any(|window| window.surface == surface)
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
        self.clients
            .values()
            .any(|client| !client.doomed && client.identity == Identity::Lever)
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

    /// Keep the focused lock screen, or use the first mapped one.
    pub(crate) fn lock_screen(&self) -> Option<SurfaceId> {
        self.mapped_layers()
            .filter(|layer| self.is_lock_screen(layer.surface))
            .min_by_key(|layer| self.seat.keyboard_focus != Some(layer.surface))
            .map(|layer| layer.surface)
    }
}
