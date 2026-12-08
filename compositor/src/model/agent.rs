use crate::model::ids::SurfaceId;

/// What the compositor keeps for the Agent's surface. None of it is the
/// surface's own state, which is the shell's.
#[derive(Debug, Default)]
pub(crate) struct Agent {
    /// The output the pointer was on at the last summon gesture: where the
    /// surface the shell then makes goes.
    pub(crate) summoned_on: Option<u64>,
    /// The shell asked for the keyboard to go to the surface before the
    /// surface was shown: it takes the keyboard as it shows.
    pub(crate) wants_keyboard: bool,
    /// What had the keyboard when the surface took it, for the shell to
    /// give it back to. Forgotten once the keyboard goes anywhere else.
    pub(crate) keyboard_before: Option<SurfaceId>,
}

/// The namespace of the shell's layer surface that is the Agent's surface.
pub const AGENT_NAMESPACE: &str = "crowbaros-agent";

/// The app ID of the shell's window that is the Agent's surface, popped out
/// of the drawer. An app's window with this app ID is an app's window.
pub const AGENT_APP_ID: &str = "com.crowbaros.Agent";
