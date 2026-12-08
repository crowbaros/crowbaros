// SPDX-License-Identifier: MIT
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use super::protocol::{Adapter, Snapshot, Workspace};

/// The Hyprland socket. Retained for non-Fulcrum development environments.
pub(crate) struct Hyprland {
    pub(super) socket: PathBuf,
}

impl Hyprland {
    /// Where the running Hyprland session listens, from its environment.
    pub(super) fn socket_path() -> Result<PathBuf> {
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").context("No Hyprland session signature")?;
        if sig.contains('/') || sig.contains("..") {
            bail!("Invalid Hyprland signature")
        }
        Ok(
            PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").context("Missing runtime directory")?)
                .join("hypr")
                .join(sig)
                .join(".socket.sock"),
        )
    }

    fn request(&self, command: &str) -> Result<String> {
        let mut s = UnixStream::connect(&self.socket)?;
        s.set_read_timeout(Some(Duration::from_millis(500)))?;
        s.set_write_timeout(Some(Duration::from_millis(500)))?;
        s.write_all(command.as_bytes())?;
        let mut out = String::new();
        s.take(4 * 1024 * 1024).read_to_string(&mut out)?;
        Ok(out)
    }
}

impl Adapter for Hyprland {
    fn snapshot(&self) -> Result<Snapshot> {
        Ok(Snapshot {
            workspace: serde_json::from_str::<Workspace>(&self.request("j/activeworkspace")?)?.id,
            clients: serde_json::from_str(&self.request("j/clients")?)?,
            active: serde_json::from_str(&self.request("j/activewindow")?)?,
            connected: true,
            locked: false,
            visiting: None,
        })
    }

    fn focus_workspace(&self, id: i32) -> Result<()> {
        self.request(&format!("/eval hl.dispatch(hl.dsp.focus({{workspace=\"{id}\"}}))"))
            .map(drop)
    }

    fn focus_window(&self, address: &str) -> Result<()> {
        self.request(&format!(
            "/eval hl.dispatch(hl.dsp.focus({{window=\"address:{address}\"}}))"
        ))
        .map(drop)
    }
}
