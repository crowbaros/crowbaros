// SPDX-License-Identifier: MIT

use super::{FilesController, LaunchJob, jobs::LaunchKind, jobs::displayable};
use crate::{
    fs_model::Entry,
    launcher::ExternalLauncher,
    state::{OpenWith, OpenWithApps, Overlay},
};
use crowbar_actions::{
    apps::MAX_START_ARGS,
    open_with::{FileApp, FileApps},
};
use std::{collections::HashSet, sync::Arc};

pub(crate) struct OpenWithJob {
    launcher: Arc<dyn ExternalLauncher>,
    pub(crate) lookup: u64,
    files: Vec<String>,
}

impl OpenWithJob {
    pub(crate) fn run(self) -> Result<FileApps, String> {
        self.launcher.apps_for(&self.files)
    }
}

impl FilesController {
    pub(crate) fn open_with_entries<'a>(&'a self, picking: bool, entry: &'a Entry) -> Option<Vec<&'a Entry>> {
        if picking || self.pane().location.is_trash() {
            return None;
        }
        let entries = self.pane().selection_or(entry);
        entries.iter().all(|entry| !entry.is_dir).then_some(entries)
    }

    pub(crate) fn show_open_with(&mut self, picking: bool, entry: &Entry) -> Option<OpenWithJob> {
        let entries = self.open_with_entries(picking, entry)?;
        let subject = match entries.as_slice() {
            [only] => format!("“{}”", only.name),
            several => format!("{} files", several.len()),
        };
        let files = if entries.len() > MAX_START_ARGS {
            Err(format!("Select up to {MAX_START_ARGS} files to open together."))
        } else {
            displayable(entries.into_iter().map(|entry| entry.path.clone()).collect())
        };
        let Some(Overlay::ContextMenu(entry, anchor)) = self.overlay.take() else {
            return None;
        };
        match files {
            Ok(files) => {
                self.overlay = Some(Overlay::OpenWith(OpenWith {
                    entry,
                    anchor,
                    files,
                    subject,
                    lookup: 0,
                    apps: OpenWithApps::Finding,
                    others: false,
                }));
                self.find_apps()
            }
            Err(error) => {
                self.clear_notices();
                self.error = Some(error);
                None
            }
        }
    }

    pub(crate) fn find_apps(&mut self) -> Option<OpenWithJob> {
        let Some(Overlay::OpenWith(open_with)) = &mut self.overlay else {
            return None;
        };
        self.open_with_gen = self.open_with_gen.wrapping_add(1);
        open_with.lookup = self.open_with_gen;
        open_with.apps = OpenWithApps::Finding;
        Some(OpenWithJob {
            launcher: Arc::clone(&self.launcher),
            lookup: open_with.lookup,
            files: open_with.files.clone(),
        })
    }

    pub(crate) fn apply_apps(&mut self, lookup: u64, apps: Result<FileApps, String>) -> Option<&OpenWith> {
        let Some(Overlay::OpenWith(open_with)) = &mut self.overlay else {
            return None;
        };
        if open_with.lookup != lookup {
            return None;
        }
        open_with.apps = apps.map_or_else(OpenWithApps::Failed, OpenWithApps::Found);
        Some(open_with)
    }

    pub(crate) fn show_other_apps(&mut self) -> Option<&OpenWith> {
        let Some(Overlay::OpenWith(open_with)) = &mut self.overlay else {
            return None;
        };
        open_with.others = true;
        Some(open_with)
    }

    pub(crate) fn leave_open_with_step(&mut self) -> Option<bool> {
        let Some(Overlay::OpenWith(open_with)) = &mut self.overlay else {
            return None;
        };
        let reached_menu = !std::mem::take(&mut open_with.others);
        if reached_menu {
            let menu = Overlay::ContextMenu(open_with.entry.clone(), open_with.anchor);
            self.overlay = Some(menu);
        }
        Some(reached_menu)
    }

    pub(crate) fn plan_app_icon_release(&mut self) -> Vec<String> {
        let shown: HashSet<_> = match &self.overlay {
            Some(Overlay::OpenWith(open_with)) => open_with.icons().collect(),
            _ => HashSet::new(),
        };
        let release = self.app_icons_on_screen.difference(&shown).cloned().collect();
        self.app_icons_on_screen = shown;
        release
    }

    pub(crate) fn keep_app_icon(&mut self, icon: String) {
        self.app_icons_on_screen.insert(icon);
    }

    pub(crate) fn open_with(&mut self, app: FileApp) -> Option<LaunchJob> {
        let Some(Overlay::OpenWith(OpenWith { files, subject, .. })) = self.overlay.take() else {
            return None;
        };
        self.clear_notices();
        Some(self.launch(LaunchKind::OpenWith { app, files, subject }))
    }

    pub(crate) fn open_default_apps(&mut self) -> LaunchJob {
        self.dismiss_overlay();
        self.clear_notices();
        self.launch(LaunchKind::OpenDefaultApps)
    }

    fn launch(&self, kind: LaunchKind) -> LaunchJob {
        LaunchJob {
            launcher: Arc::clone(&self.launcher),
            kind,
        }
    }
}
