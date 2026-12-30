//! Workspaces: nine of them, each spanning every output, one showing at a
//! time.
//!
//! A window belongs to one workspace. A window on a workspace that is not
//! showing stays quiet while idle: it is not drawn on any display, takes no
//! input from the person, and its client is told it left every output so it
//! gets no frame callbacks and stops drawing. When the Agent captures or uses
//! a shared window on a hidden workspace, Fulcrum progresses that
//! workspace off screen, keeping output membership while actively driven and
//! answering frame callbacks without touching physical displays, while leaving
//! idle hidden workspaces quiet. A window that held the person's keyboard lets
//! go of it when its workspace is hidden.

use crate::{
    State, log,
    model::{agent_workspaces::Visit, ids::SurfaceId, workspaces::WORKSPACES},
};

impl State {
    /// Shows a workspace. Its windows come back where they were. Showing
    /// one, even the one that shows, ends a visit to an Agent's workspace.
    pub fn show_workspace(&mut self, workspace: u32) {
        if !(1..=WORKSPACES).contains(&workspace) {
            return;
        }
        if workspace == self.workspace {
            self.end_agent_workspace_visit();
            return;
        }
        if let Some(visit) = self.agent_workspaces.end_visit() {
            self.reanchor_agent_workspace(visit.workspace);
            self.forget_agent_workspace_if_empty(visit.workspace);
        }
        self.workspace = workspace;
        log::debug!("workspace shown workspace={workspace}");
        self.workspace_changed();
    }

    /// Moves a window to another workspace: one of the nine, or its
    /// thread's Agent's workspace. The windows it belongs to and its dialogs
    /// go with it, except the shell's, and into an Agent's workspace only
    /// those that belong to its thread. The workspace showing stays. A
    /// window that crosses between an Agent's workspace and the person's
    /// keeps its place and size, kept inside where it lands, and a window in
    /// a mode fills its mode there.
    pub(crate) fn move_to_workspace(&mut self, surface: SurfaceId, workspace: u32) {
        let agent = crate::agent_workspaces::is_agent_workspace(workspace);
        let thread = self.window_thread(surface).map(str::to_string);
        if agent {
            let Some(thread) = thread.as_deref() else {
                return;
            };
            if self.agent_workspace_of(thread) != Some(workspace) {
                return;
            }
        } else if !(1..=WORKSPACES).contains(&workspace) {
            return;
        }
        let mut moved = false;
        for member in self.moving_with(surface, workspace) {
            moved |= self.move_one_to_workspace(member, workspace, agent);
        }
        if moved {
            self.workspace_changed();
        }
    }

    /// Brings a window, and the windows that go with it, from the Agent's
    /// workspace `from` to the person's workspace on `output`: where the
    /// Agent's workspace would show them there, kept on that display.
    pub(crate) fn bring_from_agent_workspace(&mut self, surface: SurfaceId, from: u32, output: u64) {
        let Some(workspace) = self.agent_workspace(from) else {
            return;
        };
        let (size, origin) = (workspace.size, workspace.origin);
        let there = self.agent_workspace_anchor(Some(output), size);
        let to = self.workspace();
        for member in self.moving_with(surface, to) {
            let bounds = self.content_bounds(member, self.placement_bounds(output));
            let geometry = self.window_geometry(member);
            if let Some(window) = self.window_mut(member).filter(|window| window.workspace == from) {
                window.shift(there.0 - origin.0, there.1 - origin.1);
                window.location =
                    crate::windows::clamp_location(window.location, (geometry.width, geometry.height), bounds);
            }
        }
        self.move_to_workspace(surface, to);
    }

    /// The windows that go with a window moved to a workspace: itself, and
    /// those of its family that may go there.
    pub(crate) fn moving_with(&self, surface: SurfaceId, workspace: u32) -> Vec<SurfaceId> {
        let agent = crate::agent_workspaces::is_agent_workspace(workspace);
        let thread = self.window_thread(surface);
        self.window_family(surface)
            .into_iter()
            .filter(|member| {
                *member == surface
                    || (!self.is_shell_window(*member) && (!agent || self.belongs_to_thread(*member, thread)))
            })
            .collect()
    }

    fn is_shell_window(&self, surface: SurfaceId) -> bool {
        self.is_agent_window(surface)
            || self
                .surface(surface)
                .and_then(|surface| self.client(surface.client))
                .is_some_and(|client| client.identity.is_shell())
    }

    /// Whether a window is the thread's own, or a dialog of no thread whose
    /// nearest window of a thread is the thread's, as a portal's picker is.
    fn belongs_to_thread(&self, surface: SurfaceId, thread: Option<&str>) -> bool {
        match self.window_thread(surface) {
            Some(own) => Some(own) == thread,
            None => {
                thread.is_some()
                    && self
                        .lineage(surface)
                        .skip(1)
                        .find_map(|ancestor| self.window_thread(ancestor))
                        == thread
            }
        }
    }

    fn move_one_to_workspace(&mut self, surface: SurfaceId, workspace: u32, agent: bool) -> bool {
        let Some(window) = self.window_mut(surface) else {
            return false;
        };
        if window.workspace == workspace {
            return false;
        }
        let left = window.workspace;
        window.workspace = workspace;
        let crossed = crate::agent_workspaces::is_agent_workspace(left) || agent;
        let snapped = matches!(
            window.mode,
            crate::model::modes::Mode::Left | crate::model::modes::Mode::Right
        );
        self.end_workspace_previews_where(|preview| preview.window == surface);
        if agent {
            self.check_workspace_preview_window(surface);
        }
        if snapped {
            self.join_tile_split(surface);
        }
        if crossed || snapped {
            self.fit_moved_window(surface);
        }
        if crate::agent_workspaces::is_agent_workspace(left) {
            self.forget_agent_workspace_if_empty(left);
        }
        true
    }

    /// After what shows changed: the person's keyboard leaves a hidden window,
    /// every window's client is told its outputs, the person's pointer looks
    /// again at what is under it, and every output is drawn again.
    pub(crate) fn workspace_changed(&mut self) {
        self.note_workspaces_changed();
        self.agent_input_workspace_changed();
        if let Some(focus) = self.desktop_keyboard_focus() {
            let root = self.root_of(focus);
            let hidden = self.window_stack().iter().any(|window| window.surface == root) && !self.window_is_shown(root);
            let popup_of_hidden = self.toplevel_of(root).is_some_and(|toplevel| {
                self.window_stack().iter().any(|window| window.surface == toplevel) && !self.window_is_shown(toplevel)
            });
            if hidden || popup_of_hidden {
                self.forget_desktop_keyboard_focus();
                self.refresh_keyboard_focus();
            }
        }
        let windows: Vec<SurfaceId> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of_window_tree(surface);
        }
        let unseen: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .map(|window| window.surface)
            .filter(|surface| self.is_window_offscreen_active(*surface))
            .collect();
        for surface in unseen {
            self.queue_offscreen_redraw_if_pending(surface);
        }
        self.refresh_pointer_focus();
        self.queue_redraw_all();
        self.shares_agent_surface_check();
    }

    /// Shows a window's workspace, unminimizes it if minimized, raises the
    /// window, and gives it the keyboard.
    pub(crate) fn focus_window(&mut self, surface: SurfaceId) {
        if self.locked() {
            return;
        }
        if let Some(workspace) = self.workspace_of(surface)
            && !self.workspace_is_showing(workspace)
        {
            self.switch_to_window_workspace(workspace);
        }
        let unminimized = self.unminimize_window_for_focus(surface);
        if let Some(workspace) = self.workspace_of(surface)
            && !self.window_is_shown(surface)
        {
            self.switch_to_window_workspace(workspace);
        }
        self.raise(surface);
        let before_focus = self.keyboard_focus_surface();
        self.set_keyboard_focus(Some(surface));
        if unminimized && (before_focus == Some(surface) || self.keyboard_focus_surface() != Some(surface)) {
            self.configure(surface);
        }
    }

    fn switch_to_window_workspace(&mut self, workspace: u32) {
        match self.agent_workspace_thread(workspace).map(str::to_string) {
            Some(thread) => {
                let _ = self.show_agent_workspace(&thread);
            }
            None => self.show_workspace(workspace),
        }
    }

    /// The person goes to `thread`'s Agent's workspace, on the display the
    /// pointer is on. Refused while the desktop is locked, with no display,
    /// or for a thread with no Agent's workspace.
    pub(crate) fn show_agent_workspace(&mut self, thread: &str) -> Result<(), &'static str> {
        if self.locked() {
            return Err("the desktop is locked");
        }
        let Some(id) = self.agent_workspace_of(thread) else {
            return Err("that thread has no Agent's workspace");
        };
        let Some(output) = self.output_for_new_window() else {
            return Err("no display to show it on");
        };
        let visit = Visit { workspace: id, output };
        if self.agent_workspaces.visit() == Some(visit) {
            return Ok(());
        }
        let left = self.agent_workspaces.end_visit();
        if let Some(left) = left {
            self.reanchor_agent_workspace(left.workspace);
        }
        self.agent_workspaces.start_visit(visit);
        self.reanchor_agent_workspace(id);
        if let Some(left) = left {
            self.forget_agent_workspace_if_empty(left.workspace);
        }
        log::debug!("agent workspace shown thread={thread} workspace={id} output={output}");
        self.workspace_changed();
        Ok(())
    }

    /// The person leaves the Agent's workspace they were looking at, if any.
    /// Returns whether they were looking at one.
    pub(crate) fn end_agent_workspace_visit(&mut self) -> bool {
        let Some(visit) = self.agent_workspaces.end_visit() else {
            return false;
        };
        self.reanchor_agent_workspace(visit.workspace);
        self.forget_agent_workspace_if_empty(visit.workspace);
        log::debug!("agent workspace left workspace={}", visit.workspace);
        self.workspace_changed();
        true
    }

    /// After displays or the room they leave changed: every Agent's
    /// workspace goes where it belongs, and a visit to a display that went
    /// ends.
    pub(crate) fn agent_workspaces_outputs_changed(&mut self) {
        if let Some(visit) = self.agent_workspaces.visit()
            && !self.outputs().iter().any(|output| output.number == visit.output)
        {
            self.end_agent_workspace_visit();
        }
        for id in self.agent_workspaces.ids() {
            self.reanchor_agent_workspace(id);
        }
    }

    /// Sends a thread's window back to its thread's Agent's workspace, kept
    /// inside it. Refused for a window no thread opened.
    pub(crate) fn return_window(&mut self, surface: SurfaceId) -> Result<(), &'static str> {
        let Some(thread) = self.window_thread(surface).map(str::to_string) else {
            return Err("no thread opened that window");
        };
        let id = self.ensure_agent_workspace(&thread);
        self.move_to_workspace(surface, id);
        Ok(())
    }
}
