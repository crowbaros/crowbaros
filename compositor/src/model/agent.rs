use crate::model::ids::SurfaceId;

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

impl Agent {
    /// Notes the output the pointer was on when the Agent was summoned.
    pub(crate) fn summoned_on(&mut self, output: u64) {
        self.summoned_on = Some(output);
    }

    /// The output the pointer was on at the last summon gesture, if any.
    pub(crate) fn last_summoned_on(&self) -> Option<u64> {
        self.summoned_on
    }

    /// Remembers that the shell asked for the keyboard before the surface showed.
    pub(crate) fn request_keyboard(&mut self) {
        self.wants_keyboard = true;
    }

    /// Consumes a pending keyboard request when the Agent's layer surface shows.
    pub(crate) fn take_keyboard_request(&mut self) -> bool {
        std::mem::take(&mut self.wants_keyboard)
    }

    /// Drops any pending keyboard request once the Agent's surface shows as a window.
    pub(crate) fn clear_keyboard_request(&mut self) {
        self.wants_keyboard = false;
    }

    /// The surface that held the keyboard when the Agent's surface took it.
    pub(crate) fn keyboard_before(&self) -> Option<SurfaceId> {
        self.keyboard_before
    }

    /// Clears any pending keyboard request and returns the surface that held
    /// the keyboard before the Agent's surface took it.
    pub(crate) fn unfocus(&mut self) -> Option<SurfaceId> {
        self.wants_keyboard = false;
        self.keyboard_before.take()
    }

    /// The desktop's focus is about to go from `current` to `next`: what has
    /// the keyboard as the Agent's surface, `agent`, takes it is remembered,
    /// and forgotten when the keyboard goes anywhere else.
    pub(crate) fn keyboard_goes_to(
        &mut self,
        next: Option<SurfaceId>,
        agent: Option<SurfaceId>,
        current: Option<SurfaceId>,
    ) {
        if next.is_none() || next != agent {
            self.keyboard_before = None;
        } else if current != agent {
            self.keyboard_before = current;
        }
    }
}

/// The namespace of the shell's layer surface that is the Agent's surface.
pub const AGENT_NAMESPACE: &str = "crowbaros-agent";

/// The namespace of the shell's floating Agent mark overlay over a fullscreen
/// window.
pub const MARK_NAMESPACE: &str = "crowbaros-mark";

/// The namespace (and prefix) of any ask-card layer surface omitted from visual
/// captures alongside the Agent's surface and mark overlay.
pub const ASK_NAMESPACE: &str = "crowbaros-ask";
pub const ASK_NAMESPACE_PREFIX: &str = "crowbaros-ask-";

/// The app ID of the shell's window that is the Agent's surface, popped out
/// of the drawer. An app's window with this app ID is an app's window.
pub const AGENT_APP_ID: &str = "com.crowbaros.Agent";
