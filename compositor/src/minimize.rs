use crate::{
    State,
    geometry::Rect,
    model::ids::SurfaceId,
    windows::{clamp_location, fit_axis},
};

impl State {
    pub(crate) fn minimize_window(&mut self, surface: SurfaceId) {
        let newly_hidden: Vec<SurfaceId> = self
            .window_family(surface)
            .into_iter()
            .filter(|member| !self.is_minimized(*member))
            .collect();
        if newly_hidden.is_empty() {
            return;
        }
        let shown = newly_hidden.iter().any(|member| self.shown_frame(*member).is_some());
        for &member in &newly_hidden {
            self.cancel_grab_for(member);
            if let Some(window) = self.window_mut(member) {
                window.minimized = true;
            }
        }
        self.end_workspace_previews_where(|preview| {
            newly_hidden.contains(&preview.window) || newly_hidden.contains(&preview.drawer)
        });
        let configured_by_focus = self.focus_after_minimize(&newly_hidden);
        self.end_pointer_focus_if_in(&newly_hidden);
        for &member in &newly_hidden {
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
        if shown {
            self.queue_redraw_all();
        }
        crate::log::debug!("window minimized surface={surface} newly_hidden={}", newly_hidden.len());
    }

    pub(crate) fn unminimize_window(&mut self, surface: SurfaceId) -> bool {
        self.unminimize_family(surface, None)
    }

    pub(crate) fn unminimize_window_for_focus(&mut self, surface: SurfaceId) -> bool {
        self.unminimize_family(surface, Some(surface))
    }

    fn unminimize_family(&mut self, surface: SurfaceId, skip_configure: Option<SurfaceId>) -> bool {
        let family = self.window_family(surface);
        let newly_shown: Vec<SurfaceId> = family
            .iter()
            .copied()
            .filter(|member| self.is_minimized(*member))
            .collect();
        if newly_shown.is_empty() {
            return false;
        }
        for &member in &newly_shown {
            if let Some(window) = self.window_mut(member) {
                window.minimized = false;
            }
            self.check_workspace_preview_window(member);
            self.refit_restored_window(member);
        }
        if let Some(&root) = family.first()
            && newly_shown.contains(&root)
        {
            self.raise(root);
        }
        if newly_shown.contains(&surface) && family.first() != Some(&surface) {
            self.raise(surface);
        }
        for &member in &newly_shown {
            if skip_configure != Some(member) {
                self.configure(member);
            }
            self.update_outputs_of_window_tree(member);
            self.queue_redraw_for(member);
            self.queue_redraw_for_frame(member);
        }
        self.refresh_pointer_focus();
        self.shares_agent_surface_check();
        crate::log::debug!("window unminimized surface={surface} newly_shown={}", newly_shown.len());
        true
    }

    pub(crate) fn sync_reparented_minimized(&mut self, child: SurfaceId, parent: SurfaceId) {
        if self.is_minimized(parent) && !self.is_minimized(child) {
            self.minimize_window(child);
        } else if !self.is_minimized(parent) && self.is_minimized(child) {
            self.unminimize_window(child);
        }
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
        let bounds = self.content_bounds(surface, self.placement_bounds(output));
        let target = self.toplevel_mode_rect(surface, mode);
        let size = self.window_geometry(surface);
        let (min, max) = self
            .xdg_surface(surface)
            .map_or(((0, 0), (0, 0)), |xdg| (xdg.toplevel.min_size, xdg.toplevel.max_size));
        let base_size = restore.unwrap_or((size.width, size.height));
        let current_rect = Rect::new(location.0, location.1, base_size.0.max(1), base_size.1.max(1));
        let output_rects: Vec<_> = self.outputs().iter().map(crate::model::output::Output::rect).collect();
        let on_any_output = output_rects
            .iter()
            .any(|rect| !rect.intersection(&current_rect).is_empty());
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
                    let old_size = (floating.width, floating.height);
                    let floating_on_any = output_rects
                        .iter()
                        .any(|output_rect| !output_rect.intersection(floating).is_empty());
                    floating.width = floating.width.min(bounds.width).max(1);
                    floating.height = floating.height.min(bounds.height).max(1);
                    if !floating_on_any || (floating.width, floating.height) != old_size {
                        let (x, y) =
                            clamp_location((floating.x, floating.y), (floating.width, floating.height), bounds);
                        (floating.x, floating.y) = (x, y);
                    }
                }
            }
            None => {
                if fitted_size != base_size {
                    window.restore = Some(fitted_size);
                }
                if !on_any_output || fitted_size != base_size {
                    window.location = clamp_location(location, fitted_size, bounds);
                }
            }
        }
    }
}
