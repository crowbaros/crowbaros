//! What Void has: whether its repositories carry a name, for a name with no
//! recipe, since a person should use xbps for what Void carries, and which
//! packages are installed, for a recipe that needs some.

use std::collections::HashMap;
use std::process::Stdio;

pub(crate) use crowbar_actions::software::{Carried, repositories_carry as carries};
use crowbar_actions::software::{InventoryQuery, has_xbps_stderr_error, parse_installed};

pub(crate) fn installed() -> Result<HashMap<String, String>, String> {
    let query = InventoryQuery::Installed;
    let out = query
        .command()
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {query}: {e}"))?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() || has_xbps_stderr_error(&said) {
        return Err(format!("{query} failed ({}): {}", out.status, said.trim()));
    }
    let list = String::from_utf8(out.stdout).map_err(|_| format!("{query} returned invalid text"))?;
    parse_installed(&list).map_err(|e| e.message)
}
