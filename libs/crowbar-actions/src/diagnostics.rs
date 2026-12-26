// SPDX-License-Identifier: MIT
//! What Base keeps when something fails, as an OS action: `diagnostics core`
//! copies one core dump to the person.
//!
//! Base keeps cores root's alone in [`CORES_DIR`], since a core holds what
//! its program held: a core of the shell, Fulcrum, the unlock helper, or the
//! root helper may hold the person's password, and one of Lever, a harness, or
//! the keyring's daemon values from the keyring. The `socklog` group, the person
//! among it, may list the directory, and the system's log says when a
//! program dumped core, and where. `diagnostics
//! core` goes to Base's root helper, which reads the core and has the
//! person's own account write the copy under [`CORES_IN_HOME`] in their
//! home, only on the person's yes at Fulcrum's ask.

use crate::error::ActionError;
use crate::root_helper;
pub use crowbar_ipc::root_helper::{CORES_DIR, CORES_IN_HOME, CoreCopy, core_program};
use crowbar_ipc::root_helper::{OutputStream, RootAct};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Arguments for `diagnostics core`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreNameArgs {
    pub name: String,
}

/// Copies the core named `name` to the person through the root helper at
/// `socket`, streaming anything it says. A name that is not one Base's core
/// dump handler gives is refused before anything is sent.
pub fn core_at(socket: &Path, name: &str, on_output: impl FnMut(OutputStream, &str)) -> Result<CoreCopy, ActionError> {
    if core_program(name).is_none() {
        return Err(ActionError::invalid_input(format!(
            "Invalid core name '{}': use a name from {CORES_DIR}, core.<program>.<process>.<time>.",
            name.escape_default()
        )));
    }
    let value = root_helper::run_acts_streaming(socket, &[RootAct::diagnostics_core(name)], on_output)?;
    serde_json::from_value(value)
        .map_err(|e| ActionError::corrupt_state(format!("Unreadable diagnostics core result from root helper: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_no_core_is_refused_before_the_root_helper_is_asked() {
        let socket = Path::new("/nonexistent/crowbar-root-helper.sock");
        for name in ["../../etc/shadow", "core.sleep.1", "core.a/b.1.2", ""] {
            let err = core_at(socket, name, |_, _| {}).unwrap_err();
            assert_eq!(err.kind, crate::error::ErrorKind::InvalidInput, "{name:?}");
        }
    }
}
