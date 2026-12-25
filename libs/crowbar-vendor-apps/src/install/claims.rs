use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::Write;

use serde::{Deserialize, Serialize};

use super::{Context, label};
use crate::beneath::{Dir, read_json};
use crowbar_actions::error::ActionError;

const CLAIM: &str = ".claim-";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum For {
    Install,
    Update,
    Removal,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Claim {
    pub(super) app: String,
    pub(super) of: For,
    pub(super) packages: BTreeSet<String>,
}

pub(super) struct Held {
    apps: Dir,
    name: OsString,
    file: File,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.apps.remove_file(&self.name);
        let _ = self.file.unlock();
    }
}

pub(super) fn live(alone: &Dir) -> Result<Vec<Claim>, String> {
    let mut claims = Vec::new();
    for name in alone.entry_names()?.iter().filter(|name| name.starts_with(CLAIM)) {
        let unread = |e: String| format!("cannot read {name}: {e}");
        let Some(file) = alone.open_to_read(name.as_ref()).map_err(unread)? else {
            continue;
        };
        match file.try_lock_shared() {
            Ok(()) => {
                alone.remove_file(name.as_ref())?;
            }
            Err(TryLockError::WouldBlock) => {
                claims.push(read_json(file).map_err(unread)?);
            }
            Err(TryLockError::Error(e)) => return Err(format!("cannot tell whether {name} is held: {e}")),
        }
    }
    Ok(claims)
}

pub(super) fn is_being_removed(cx: &Context, app: &str) -> Result<bool, ActionError> {
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let under_way = live(&alone).map_err(ActionError::io)?;
    Ok(under_way
        .iter()
        .any(|claim| claim.of == For::Removal && claim.app == app))
}

pub(super) fn hold(cx: &Context, alone: &Dir, claim: &Claim) -> Result<Held, String> {
    let name = OsString::from(format!("{CLAIM}{}-{}", claim.app, std::process::id()));
    let mut file = alone.create_file(&name)?;
    let written = file.lock().and_then(|()| {
        let text = serde_json::to_vec(claim)?;
        file.write_all(&text)
    });
    let held = Held {
        apps: cx.home.apps_dir()?,
        name,
        file,
    };
    written.map_err(|e| format!("cannot say which Void packages {} needs: {e}", claim.app))?;
    Ok(held)
}

pub(super) fn for_what_it_needs(
    cx: &Context,
    app: &str,
    of: For,
    packages: &[String],
) -> Result<Option<Held>, ActionError> {
    if packages.is_empty() {
        return Ok(None);
    }
    let alone = cx.home.apps_alone().map_err(ActionError::io)?;
    let claim = Claim {
        app: app.to_string(),
        of,
        packages: packages.iter().cloned().collect(),
    };
    for removal in live(&alone).map_err(ActionError::io)? {
        let shared: Vec<&str> = removal
            .packages
            .intersection(&claim.packages)
            .map(String::as_str)
            .collect();
        if removal.of == For::Removal && !shared.is_empty() {
            return Err(ActionError::conflict(format!(
                "{} is being removed, and {} {} with it. Try again when it is done.",
                label(cx, &removal.app),
                shared.join(", "),
                if shared.len() == 1 { "goes" } else { "go" },
            )));
        }
    }
    hold(cx, &alone, &claim).map(Some).map_err(ActionError::io)
}
