//! The Agent's surface and the summon gesture (ADR 0035).
//!
//! The Agent's surface is the shell's drawer: its layer surface whose
//! namespace is [`AGENT_NAMESPACE`]. The person can pop it out of the drawer,
//! and it is then a window of the shell's whose app ID is [`AGENT_APP_ID`],
//! laid out with the person's other windows. The shell draws it and holds
//! its state: whether it is up, and which of the two it is. The compositor
//! owns the gesture that summons it, Super+Space, which no client hears, and
//! tells the shell of each one. The shell then shows the surface, puts it
//! away, or moves the keyboard, by asking (see `control.rs`).

use crate::{State, identity::Identity, json::quote, log, model::ids::SurfaceId};

/// The namespace of the shell's layer surface that is the Agent's surface.
pub const AGENT_NAMESPACE: &str = "crowbaros-agent";

/// The app ID of the shell's window that is the Agent's surface, popped out
/// of the drawer. An app's window with this app ID is an app's window.
pub const AGENT_APP_ID: &str = "com.crowbaros.Agent";

/// The namespace of the shell's floating Agent mark overlay over a fullscreen
/// window.
pub const MARK_NAMESPACE: &str = "crowbaros-mark";

/// The namespace (and prefix) of any ask-card layer surface omitted from visual
/// captures alongside the Agent's surface and mark overlay (ADR 0044).
pub const ASK_NAMESPACE: &str = "crowbaros-ask";
pub const ASK_NAMESPACE_PREFIX: &str = "crowbaros-ask-";

/// What the compositor keeps for the Agent's surface. None of it is the
/// surface's own state, which is the shell's.
#[derive(Debug, Default)]
pub(crate) struct Agent {
    /// The output the pointer was on at the last summon gesture: where the
    /// surface the shell then makes goes.
    summoned_on: Option<u64>,
    /// The shell asked for the keyboard to go to the surface before the
    /// surface was shown: it takes the keyboard as it shows.
    wants_keyboard: bool,
    /// What had the keyboard when the surface took it, for the shell to
    /// give it back to. Forgotten once the keyboard goes anywhere else.
    keyboard_before: Option<SurfaceId>,
}

impl State {
    /// The summon gesture: the shell is told, with the display the pointer
    /// is on, that display's width on the desktop, and whether the Agent's
    /// surface has the keyboard. The shell decides what the gesture does.
    pub(crate) fn summon(&mut self) {
        let Some(output) = self
            .output_for_new_window()
            .and_then(|number| self.outputs.iter().find(|output| output.number == number))
        else {
            return;
        };
        let (number, (width, _)) = (output.number, output.logical_size());
        let keyboard = self.agent_has_keyboard();
        log::info!("summon output={} keyboard={keyboard}", output.name);
        let fields = format!(
            "\"output\":{},\"width\":{width},\"keyboard\":{keyboard}",
            quote(&output.name)
        );
        self.agent.summoned_on = Some(number);
        self.control_event_with("summon", &fields);
    }

    /// The output a new Agent's surface goes on, where the shell names
    /// none: the one the pointer was on at the last summon gesture, or the
    /// one it is on now if that display has gone.
    pub(crate) fn output_for_agent_surface(&self) -> Option<u64> {
        self.agent
            .summoned_on
            .filter(|number| self.outputs.iter().any(|output| output.number == *number))
            .or_else(|| self.output_for_new_window())
    }

    /// The output a floating Agent mark overlay goes on, where the shell names
    /// none: the output of the fullscreen window on the workspace that shows
    /// (preferring the active window if fullscreen), or the first output.
    pub(crate) fn output_for_mark_overlay(&self) -> Option<u64> {
        let active = self.window_for_desktop_context();
        let active_fullscreen = active.and_then(|root| {
            self.windows
                .iter()
                .find(|w| {
                    w.surface == root
                        && self.window_is_shown(w.surface)
                        && w.mode == crate::model::modes::Mode::Fullscreen
                })
                .and_then(|w| self.output_of_window(w.surface))
        });
        let any_fullscreen = self
            .windows
            .iter()
            .find(|w| self.window_is_shown(w.surface) && w.mode == crate::model::modes::Mode::Fullscreen)
            .and_then(|w| self.output_of_window(w.surface));
        active_fullscreen
            .or(any_fullscreen)
            .filter(|number| self.outputs.iter().any(|output| output.number == *number))
            .or_else(|| self.outputs.first().map(|output| output.number))
    }

    /// The shell's `focus_agent`: the Agent's surface takes the keyboard, as
    /// a click on it would give it. The shell asks as it makes the surface,
    /// so one not shown yet takes the keyboard when it shows.
    pub(crate) fn focus_agent(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("the desktop is locked".into());
        }
        match self.agent_surface() {
            // Popped-out windows may be buried or on a hidden workspace, so bring them forward too.
            Some(surface) if self.is_agent_window(surface) => self.focus_window(surface),
            Some(surface) => self.set_keyboard_focus(Some(surface)),
            None => self.agent.wants_keyboard = true,
        }
        Ok(())
    }

    /// The window the keyboard goes back to when the Agent's surface lets
    /// go of it.
    pub(crate) fn agent_keyboard_before(&self) -> Option<SurfaceId> {
        self.agent.keyboard_before
    }

    /// The shell's `unfocus_agent`: the keyboard leaves the Agent's surface
    /// for the window that had it before, if that window is still shown,
    /// and for nothing otherwise. The shell asks as it puts the surface
    /// away, so a surface that has just gone counts as holding the keyboard.
    /// A keyboard that is in a window stays there.
    pub(crate) fn unfocus_agent(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("the desktop is locked".into());
        }
        self.agent.wants_keyboard = false;
        let before = self.agent.keyboard_before.take();
        let focus = self.seat.desktop_keyboard_focus;
        if focus.is_some() && focus != self.agent_surface() {
            return Ok(());
        }
        let window = before.filter(|before| self.window_is_shown(*before));
        self.set_keyboard_focus(window);
        Ok(())
    }

    /// The desktop's focus is about to go to `next`: what has the keyboard
    /// as the Agent's surface takes it is remembered, and forgotten when
    /// the keyboard goes anywhere else.
    pub(crate) fn note_focus_for_agent(&mut self, next: Option<SurfaceId>) {
        let agent = self.agent_surface();
        let current = self.seat.desktop_keyboard_focus;
        if next.is_none() || next != agent {
            self.agent.keyboard_before = None;
        } else if current != agent {
            self.agent.keyboard_before = current;
        }
    }

    /// A layer surface was shown: the Agent's surface takes the keyboard if
    /// the shell asked for that while making it.
    pub(crate) fn layer_shown(&mut self, surface: SurfaceId) {
        if let Some(layer) = self.layer_of(surface)
            && layer.namespace == MARK_NAMESPACE
        {
            let output = self.outputs.iter().find(|output| output.number == layer.output);
            let rect = layer.rect;
            log::info!(
                "agent mark overlay shown output={} at={},{} size={}x{}",
                output.map_or("", |output| output.name.as_str()),
                rect.x,
                rect.y,
                rect.width,
                rect.height
            );
            return;
        }
        if self.agent_surface() != Some(surface) {
            return;
        }
        if let Some(layer) = self.layer_of(surface) {
            let output = self.outputs.iter().find(|output| output.number == layer.output);
            let rect = layer.rect;
            log::info!(
                "agent surface shown output={} at={},{} size={}x{}",
                output.map_or("", |output| output.name.as_str()),
                rect.x,
                rect.y,
                rect.width,
                rect.height
            );
        }
        if std::mem::take(&mut self.agent.wants_keyboard) {
            self.set_keyboard_focus(Some(surface));
        }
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

    /// A window was shown. If it is the Agent's surface it has the keyboard
    /// by now, as a new window does, so nothing waits to give it one.
    pub(crate) fn window_shown(&mut self, surface: SurfaceId) {
        if self.is_agent_window(surface) {
            self.agent.wants_keyboard = false;
            log::info!("agent surface shown as a window");
        }
    }

    fn agent_has_keyboard(&self) -> bool {
        // A thread's ask over the surface borrows keyboard focus while the surface still holds it.
        let focus = if self.ask_is_threads() && self.ask_takes_keyboard() {
            self.seat.desktop_keyboard_focus
        } else {
            self.seat.keyboard_focus
        };
        let focus = focus.map(|focus| self.root_of(focus));
        focus.is_some() && focus == self.agent_surface()
    }

    /// The window that has the keyboard, or had it when the Agent's surface
    /// took it, if that window is still on the workspace that shows.
    pub(crate) fn window_for_desktop_context(&self) -> Option<SurfaceId> {
        let focus = if self.agent_has_keyboard() {
            self.agent.keyboard_before
        } else {
            self.seat.keyboard_focus
        };
        focus.map(|focus| self.root_of(focus)).filter(|root| {
            self.windows
                .iter()
                .any(|window| window.surface == *root && self.window_is_shown(window.surface))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        json::{Value, parse_object},
        windows::LEVER_SETTINGS_APP_ID,
    };

    #[test]
    fn the_app_ids_fulcrum_knows_by_name_are_the_two_written_once() {
        let written = parse_object(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/app-ids/app-ids.json"
        )))
        .unwrap();
        let known = [("agent", AGENT_APP_ID), ("lever-settings", LEVER_SETTINGS_APP_ID)]
            .map(|(app, app_id)| (app.to_string(), Value::String(app_id.to_string())));
        assert_eq!(written, BTreeMap::from(known));
    }
}
