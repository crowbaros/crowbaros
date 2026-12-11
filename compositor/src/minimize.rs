use crate::{State, model::ids::SurfaceId, windows::clamp_location};

impl State {
    pub(crate) fn minimize_window(&mut self, surface: SurfaceId) {
        let family = self.window_family(surface);
        if family.is_empty() || family.iter().all(|member| self.is_minimized(*member)) {
            return;
        }
        let mut affected_outputs = Vec::new();
        for &member in &family {
            for output in self.outputs_showing(member) {
                if !affected_outputs.contains(&output) {
                    affected_outputs.push(output);
                }
            }
        }
        for &member in &family {
            self.cancel_grab_for(member);
            if let Some(window) = self.window_mut(member) {
                window.minimized = true;
            }
        }
        let configured_by_focus = self.focus_after_minimize(&family);
        for &member in &family {
            if configured_by_focus != Some(member) {
                self.configure(member);
            }
            self.update_outputs_of_window_tree(member);
            if self.is_window_offscreen_active(member) {
                self.queue_offscreen_redraw_if_pending(member);
            }
        }
        self.shares_agent_surface_check();
        self.refresh_pointer_focus();
        for output in affected_outputs {
            self.queue_redraw(output);
        }
        crate::log::debug!("window minimized surface={surface} family_len={}", family.len());
    }

    pub(crate) fn unminimize_window(&mut self, surface: SurfaceId) -> bool {
        self.unminimize_family(surface, None)
    }

    pub(crate) fn unminimize_window_for_focus(&mut self, surface: SurfaceId) -> bool {
        self.unminimize_family(surface, Some(surface))
    }

    fn unminimize_family(&mut self, surface: SurfaceId, skip_configure: Option<SurfaceId>) -> bool {
        let family = self.window_family(surface);
        if family.is_empty() || !family.iter().any(|member| self.is_minimized(*member)) {
            return false;
        }
        for &member in &family {
            if let Some(window) = self.window_mut(member) {
                window.minimized = false;
            }
            self.refit_restored_window(member);
        }
        if let Some(&root) = family.first() {
            self.raise(root);
        }
        if family.first() != Some(&surface) {
            self.raise(surface);
        }
        for &member in &family {
            if skip_configure != Some(member) {
                self.configure(member);
            }
            self.update_outputs_of_window_tree(member);
            self.queue_redraw_for(member);
        }
        self.refresh_pointer_focus();
        self.shares_agent_surface_check();
        crate::log::debug!("window unminimized surface={surface} family_len={}", family.len());
        true
    }

    pub(crate) fn auto_restore_for_prompt(&mut self, surface: SurfaceId) {
        if !self.is_minimized(surface) {
            return;
        }
        let family = self.window_family(surface);
        self.unminimize_window(surface);
        if !self.window_is_shown(surface) {
            for member in family {
                if let Some(window) = self.window_mut(member) {
                    window.attention = true;
                }
            }
        }
    }

    fn refit_restored_window(&mut self, surface: SurfaceId) {
        let Some(window) = self.window_stack().iter().find(|window| window.surface == surface) else {
            return;
        };
        let (mode, workspace, location, restore) = (window.mode, window.workspace, window.location, window.restore);
        if crate::agent_workspaces::is_agent_workspace(workspace) {
            if let Some(rect) = self.toplevel_mode_rect(surface, mode)
                && let Some(window) = self.window_mut(surface)
            {
                window.location = (rect.x, rect.y);
                window.fitted = Some(rect);
            }
            return;
        }
        let Some(output) = self.output_of_window(surface) else {
            return;
        };
        let bounds = self.placement_bounds(output);
        let target = self.toplevel_mode_rect(surface, mode);
        let size = self.window_geometry(surface);
        let (min, max) = self
            .xdg_surface(surface)
            .map_or(((0, 0), (0, 0)), |xdg| (xdg.toplevel.min_size, xdg.toplevel.max_size));
        let on_any_output = self.outputs().iter().any(|o| o.rect().contains(location.0, location.1));
        let base_size = restore.unwrap_or((size.width, size.height));
        let fitted_size = (
            fit_axis(base_size.0, bounds.width, min.0, max.0),
            fit_axis(base_size.1, bounds.height, min.1, max.1),
        );
        let Some(window) = self.window_mut(surface) else {
            return;
        };
        match target {
            Some(rect) => {
                window.location = (rect.x, rect.y);
                window.fitted = Some(rect);
                if let Some(floating) = window.floating.as_mut() {
                    floating.width = floating.width.min(bounds.width).max(1);
                    floating.height = floating.height.min(bounds.height).max(1);
                    let (x, y) = clamp_location((floating.x, floating.y), (floating.width, floating.height), bounds);
                    (floating.x, floating.y) = (x, y);
                }
            }
            None => {
                if fitted_size != base_size {
                    window.restore = Some(fitted_size);
                }
                let fits_in_bounds = on_any_output
                    && location.0 >= bounds.x
                    && location.1 >= bounds.y
                    && location.0 + fitted_size.0 <= bounds.x + bounds.width
                    && location.1 + fitted_size.1 <= bounds.y + bounds.height;
                if !fits_in_bounds {
                    window.location = clamp_location(location, fitted_size, bounds);
                }
            }
        }
    }
}

fn fit_axis(dim: i32, limit: i32, min: i32, max: i32) -> i32 {
    if dim <= limit {
        return dim;
    }
    let fitted = if max > 0 { limit.min(max) } else { limit };
    fitted.max(min).max(1).min(dim)
}
