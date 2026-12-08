use crate::{State, model::ids::SurfaceId};

impl State {
    /// Returns whether `root` is currently an active Agent drag icon over a
    /// window on the visible workspace.
    pub(crate) fn is_visible_agent_drag_icon(&self, root: SurfaceId) -> bool {
        self.agent_drag_window_for_icon(root)
            .is_some_and(|window| self.window_is_shown(window))
    }

    /// Returns active Agent drag icon surfaces shown on `output` so their
    /// frame callbacks are answered alongside the window they ride over.
    pub(crate) fn agent_drag_icons_on_output(&self, output: u64) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                let on_output = self
                    .windows
                    .iter()
                    .find(|w| w.surface == drag.window && self.window_is_shown(w.surface))
                    .is_some_and(|_| self.output_of_window(drag.window) == Some(output));
                on_output.then_some(icon)
            })
            .collect()
    }

    /// Returns active Agent drag icon surfaces belonging to windows on a hidden
    /// `workspace` so off-screen frame passes answer their callbacks too.
    pub(crate) fn agent_drag_icons_on_workspace(&self, workspace: u32) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                (self.workspace_of(drag.window) == Some(workspace)).then_some(icon)
            })
            .collect()
    }
}
