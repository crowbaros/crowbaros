// SPDX-License-Identifier: MIT
//! External process launching seam (`xdg-open` and terminal spawn) so controller workflows can be
//! tested without spawning real applications or terminals.

use std::{
    path::Path,
    process::{Child, Command, Stdio},
};

/// Launches an external application or terminal for Files.
pub(crate) trait ExternalLauncher: Send + Sync {
    fn open_file(&self, path: &Path) -> Result<(), String>;
    fn open_terminal(&self, dir: &Path) -> Result<(), String>;
    fn open_theme_studio(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String>;
    fn open_transfer(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String>;
}

#[derive(Default)]
pub(crate) struct SystemLauncher;

impl ExternalLauncher for SystemLauncher {
    fn open_theme_studio(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String> {
        crowbar_actions::apps::start(args)
            .map(|_| ())
            .map_err(|error| error.message)
    }

    fn open_file(&self, path: &Path) -> Result<(), String> {
        let child = Command::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not open file with xdg-open: {e}"))?;
        reap(child);
        Ok(())
    }

    fn open_transfer(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String> {
        crowbar_actions::apps::start(args)
            .map(|_| ())
            .map_err(|error| error.message)
    }

    fn open_terminal(&self, dir: &Path) -> Result<(), String> {
        crowbar_actions::apps::open_folder(&crowbar_actions::apps::OpenFolderArgs {
            app: crowbar_actions::apps::FolderApp::Terminal,
            path: dir.to_str().ok_or("Choose a folder with a displayable path.")?.into(),
            start_for: None,
        })
        .map(|_| ())
        .map_err(|error| error.message)
    }
}

/// Waits for a child in the background, so it does not linger as a zombie.
fn reap(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}
