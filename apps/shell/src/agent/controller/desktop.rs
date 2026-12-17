// SPDX-License-Identifier: MIT
use super::types::{QuoteSource, ShareableWindow, VisualShareTarget, WINDOW_APP_ID};
use crate::compositor::Snapshot;
use std::collections::HashMap;

#[derive(Debug)]
pub(super) struct Desktop {
    /// Whether at least one `DesktopSnapshot` has been observed.
    desktop_known: bool,
    quote_windows: HashMap<String, (String, String)>,
    /// Active workspace reported by Fulcrum's latest snapshot.
    active_workspace: i32,
    /// Last non-Agent active window ID behind the Agent's surface (default when
    /// opening the Window picker; never moves an already-pinned target).
    last_active_window: Option<String>,
    /// Open non-Agent windows from Fulcrum's latest snapshot.
    shareable_windows: Vec<ShareableWindow>,
    /// Connected display names from Fulcrum.
    shareable_displays: Vec<String>,
    /// True once Fulcrum has supplied an authoritative display list so cached
    /// window `output` names never reintroduce a disconnected display.
    displays_authoritative: bool,
}

impl Desktop {
    pub(super) fn new() -> Self {
        Self {
            desktop_known: false,
            quote_windows: HashMap::new(),
            active_workspace: 1,
            last_active_window: None,
            shareable_windows: Vec::new(),
            shareable_displays: Vec::new(),
            displays_authoritative: false,
        }
    }

    pub(super) fn remember_source(&mut self, thread: &str, source: &QuoteSource) {
        self.forget_source(thread);
        if let (Some(id), Some(app)) = (&source.window_id, &source.app_id)
            && source.is_native_document()
            && self
                .shareable_windows
                .iter()
                .any(|window| window.personal && window.id == *id && window.app_id == *app)
        {
            self.quote_windows.insert(thread.into(), (id.clone(), app.clone()));
        }
    }

    pub(super) fn forget_source(&mut self, thread: &str) {
        self.quote_windows.remove(thread);
    }

    pub(super) fn source_window(&self, thread: &str) -> Option<&ShareableWindow> {
        let (id, app) = self.quote_windows.get(thread)?;
        self.shareable_windows
            .iter()
            .find(|window| window.personal && window.id == *id && window.app_id == *app)
    }

    pub(super) fn active_workspace(&self) -> i32 {
        self.active_workspace
    }

    pub(super) fn last_active_window(&self) -> Option<&String> {
        self.last_active_window.as_ref()
    }

    pub(super) fn shareable_windows(&self) -> &[ShareableWindow] {
        &self.shareable_windows
    }

    pub(super) fn shareable_displays(&self) -> &[String] {
        &self.shareable_displays
    }

    /// Default visual Share target: the active window behind the Agent's surface
    /// on the current workspace, falling back to the topmost shareable window on
    /// the current workspace. Never silently defaults to a window on another
    /// workspace or to a whole display — those require explicit selection.
    pub(super) fn default_visual_target(&self) -> Option<VisualShareTarget> {
        if let Some(id) = self.last_active_window.as_deref()
            && self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            return Some(VisualShareTarget::Window(id.to_string()));
        }
        self.shareable_windows
            .iter()
            .find(|w| w.workspace == self.active_workspace)
            .map(|w| VisualShareTarget::Window(w.id.clone()))
    }

    pub(super) fn is_visual_target_live(&self, target: &VisualShareTarget) -> bool {
        if !self.desktop_known {
            return true;
        }
        match target {
            VisualShareTarget::Window(id) => self.shareable_windows.iter().any(|w| w.id == *id),
            VisualShareTarget::Display(name) => self.shareable_displays.iter().any(|d| d == name),
        }
    }

    /// Checks whether `target` can be visibly captured right now: displays must
    /// be connected, and windows must be open AND on `self.active_workspace`
    /// (Fulcrum refuses off-workspace captures with `not_visible`).
    pub(super) fn check_visual_target_capturable_for(
        &self,
        target: &VisualShareTarget,
        for_use: bool,
    ) -> Result<(), String> {
        if !self.desktop_known {
            return Ok(());
        }
        match target {
            VisualShareTarget::Window(id) => {
                let Some(win) = self.shareable_windows.iter().find(|w| w.id == *id) else {
                    return Err("That window or display is no longer available.".to_string());
                };
                if win.workspace != self.active_workspace {
                    let verb = if for_use { "use" } else { "share" };
                    return Err(format!("Switch to workspace W{} to {verb} that window.", win.workspace));
                }
                Ok(())
            }
            VisualShareTarget::Display(name) => {
                if self.shareable_displays.iter().any(|d| d == name) {
                    Ok(())
                } else {
                    Err("That window or display is no longer available.".to_string())
                }
            }
        }
    }

    pub(super) fn check_visual_target_capturable(&self, target: &VisualShareTarget) -> Result<(), String> {
        self.check_visual_target_capturable_for(target, false)
    }

    pub(super) fn apply_desktop_snapshot(&mut self, snapshot: Snapshot, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        let before = self.quote_windows.len();
        self.quote_windows.retain(|_, (id, app)| {
            snapshot.connected
                && snapshot
                    .clients
                    .iter()
                    .any(|window| window.address == *id && window.class == *app && window.thread.is_none())
        });
        changed |= self.quote_windows.len() != before;
        if self.active_workspace != snapshot.workspace {
            self.active_workspace = snapshot.workspace;
            changed = true;
        }
        let next_windows: Vec<ShareableWindow> = snapshot
            .clients
            .iter()
            .filter(|c| !c.address.is_empty() && c.class != WINDOW_APP_ID)
            .map(|c| ShareableWindow {
                id: c.address.clone(),
                app_id: c.class.clone(),
                personal: snapshot.connected && c.thread.is_none(),
                title: c.title.clone(),
                workspace: c.workspace.id,
                output: c.output.clone(),
            })
            .collect();
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if !next_displays.is_empty() {
            self.displays_authoritative = true;
        } else if !self.displays_authoritative {
            for w in &next_windows {
                if !w.output.trim().is_empty() && !next_displays.contains(&w.output) {
                    next_displays.push(w.output.clone());
                }
            }
        }
        if self.shareable_windows != next_windows {
            self.shareable_windows = next_windows;
            changed = true;
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        if !snapshot.active.address.is_empty() && snapshot.active.class != WINDOW_APP_ID {
            let next_active = Some(snapshot.active.address);
            if self.last_active_window != next_active {
                self.last_active_window = next_active;
                changed = true;
            }
        } else if let Some(id) = self.last_active_window.as_deref()
            && !self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            self.last_active_window = None;
            changed = true;
        }
        changed
    }

    pub(super) fn apply_authoritative_displays(&mut self, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        self.displays_authoritative = true;
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        changed
    }
}
