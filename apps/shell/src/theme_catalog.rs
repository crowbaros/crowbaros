// SPDX-License-Identifier: MIT
//! Theme metadata crosses the launcher seam; no personal image path is opened.

use crate::channel::Sender;
use crate::compositor::CompositorClient;
use crate::launcher_client::LauncherClient;
use crate::theme::ThemeCatalog;

pub(crate) fn watch(sender: Sender<ThemeCatalog>, compositor: CompositorClient, launcher: LauncherClient) {
    std::thread::spawn(move || {
        let mut previous = None;
        loop {
            if let Ok(catalog) = launcher.themes()
                && previous.as_ref() != Some(&catalog)
            {
                if let Err(error) = compositor.set_theme(&catalog.active.colors) {
                    log::warn!("Applying compositor theme: {error}");
                } else {
                    previous = Some(catalog.clone());
                }
                if sender.send(catalog).is_err() {
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
}
