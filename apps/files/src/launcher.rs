// SPDX-License-Identifier: MIT
//! External process launching seam (`xdg-open`, terminal spawn and Viewer's photo reader) so
//! controller workflows can be tested without spawning real applications or terminals.

use crowbar_actions::{
    open_with::{self, FileApps},
    viewer::{Preview, PreviewArgs},
};
use crowbar_protocol::settings::{SettingsApp, StudioSettingsPage};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::atomic::AtomicBool,
};

/// Launches an external application, a terminal or Viewer's photo reader for Files.
pub(crate) trait ExternalLauncher: Send + Sync {
    fn open_file(&self, path: &Path) -> Result<(), String>;
    fn open_terminal(&self, dir: &Path) -> Result<(), String>;
    fn open_theme_studio(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String>;
    fn open_transfer(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String>;
    fn read_photo(&self, args: PreviewArgs, cancelled: &AtomicBool) -> Result<Preview, String>;
    fn apps_for(&self, files: &[String]) -> Result<FileApps, String>;
    fn open_with(&self, app: &str, files: &[String]) -> Result<(), String>;
    fn open_default_apps(&self) -> Result<(), String>;
}

#[derive(Default)]
pub(crate) struct SystemLauncher;

fn file_command(path: &Path) -> Command {
    let mut command = Command::new("xdg-open");
    command
        .arg(path)
        .env_remove(crowbar_protocol::launcher::FILES_REVEAL_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

impl ExternalLauncher for SystemLauncher {
    fn read_photo(&self, args: PreviewArgs, cancelled: &AtomicBool) -> Result<Preview, String> {
        crowbar_actions::viewer::preview(args, cancelled).map_err(|error| error.message)
    }

    fn open_theme_studio(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String> {
        crowbar_actions::apps::start(args)
            .map(|_| ())
            .map_err(|error| error.message)
    }

    fn open_file(&self, path: &Path) -> Result<(), String> {
        let child = file_command(path)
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

    fn apps_for(&self, files: &[String]) -> Result<FileApps, String> {
        open_with::apps_for(files).map_err(|error| error.message)
    }

    fn open_with(&self, app: &str, files: &[String]) -> Result<(), String> {
        open_with::open(app, files).map(|_| ()).map_err(|error| error.message)
    }

    fn open_default_apps(&self) -> Result<(), String> {
        crowbar_actions::apps::start(&crowbar_actions::apps::AppsStartArgs {
            id: SettingsApp::StudioSettings.desktop_id().into(),
            files: Vec::new(),
            link: Some(StudioSettingsPage::DefaultApps.uri().into()),
            start_for: None,
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_another_app_does_not_pass_on_the_request_to_select_an_archive() {
        let command = file_command(Path::new("/tmp/book.html"));
        assert!(
            command
                .get_envs()
                .any(|(key, value)| { key == crowbar_protocol::launcher::FILES_REVEAL_ENV && value.is_none() })
        );
    }
}
