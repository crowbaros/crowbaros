// SPDX-License-Identifier: MIT
use crate::{
    fs_model,
    state::{Location, Pane},
};
use crowbar_fs::FileTarget;
use crowbar_ui::TextInput;
use gpui::{App, Entity, Focusable, Subscription, Window};
use std::path::PathBuf;

#[derive(PartialEq, Eq)]
pub(crate) struct Destination {
    pub(crate) path: PathBuf,
    pane: u64,
    generation: u64,
}

impl Destination {
    fn new(pane: &Pane, name: &str) -> Option<Self> {
        let Location::Directory(folder) = &pane.location else {
            return None;
        };
        if pane.loading || pane.error.is_some() || name.len() > 255 || name.chars().any(char::is_control) {
            return None;
        }
        Some(Self {
            path: folder.join(fs_model::validate_entry_name(name).ok()?),
            pane: pane.id,
            generation: pane.load_generation,
        })
    }

    pub(crate) fn check(&self, approved: Option<FileTarget>) -> Result<Option<FileTarget>, String> {
        let current = FileTarget::inspect(&self.path);
        if let Some(target) = approved {
            return if current.is_ok_and(|file| file == target && file.exists()) {
                Ok(None)
            } else {
                Err("That file changed. Review it again.".into())
            };
        }
        let target = current.map_err(|e| e.to_string())?;
        Ok(target.exists().then_some(target))
    }
}

pub(crate) struct SaveForm {
    pub(crate) name: Entity<TextInput>,
    _events: Subscription,
    pub(crate) checking: bool,
    pub(crate) revision: u64,
    pub(crate) review: Option<(Destination, FileTarget)>,
}

impl SaveForm {
    pub(crate) fn from_input(name: Entity<TextInput>, events: Subscription) -> Self {
        Self {
            name,
            _events: events,
            checking: false,
            revision: 0,
            review: None,
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.review = None;
    }

    pub(crate) fn focused(&self, w: &Window, cx: &App) -> bool {
        self.name.read(cx).focus_handle(cx).is_focused(w)
    }

    pub(crate) fn candidate(&self, pane: &Pane, cx: &App) -> Option<Destination> {
        Destination::new(pane, self.name.read(cx).text())
    }

    pub(crate) fn reviewing(&self, pane: &Pane, cx: &App) -> bool {
        self.review
            .as_ref()
            .is_some_and(|(previous, _)| self.candidate(pane, cx).as_ref() == Some(previous))
    }

    pub(crate) fn can_save(&self, pane: &Pane, cx: &App) -> bool {
        !self.checking && self.candidate(pane, cx).is_some() && !self.reviewing(pane, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_destination_stays_inside_a_loaded_folder_and_preserves_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut pane = Pane::new(8, dir.path().to_owned());
        for invalid in [
            "",
            "   ",
            ".",
            "..",
            "sub/file",
            "../other",
            "/other",
            "a\nb",
            &"é".repeat(128),
        ] {
            assert!(Destination::new(&pane, invalid).is_none());
        }
        let name = " Frost notes #2.md ";
        let dest = Destination::new(&pane, name).unwrap();
        assert_eq!(dest.path, dir.path().join(name));
        assert!(dest.check(None).unwrap().is_none());
        assert!(!dest.path.exists());
        let generation = pane.begin_reload(None);
        assert!(Destination::new(&pane, name).is_none());
        pane.apply_load(generation, Ok(Vec::new()));
        assert!(Destination::new(&pane, name).unwrap() != dest);
        pane.location = Location::Recents;
        assert!(Destination::new(&pane, name).is_none());
        pane.location = Location::Search {
            query: "note".into(),
            root: dir.path().to_owned(),
        };
        assert!(Destination::new(&pane, name).is_none());
    }

    #[test]
    fn a_replacement_needs_a_fresh_review_for_this_file() {
        let dir = tempfile::tempdir().unwrap();
        let pane = Pane::new(8, dir.path().to_owned());
        let chosen = Destination::new(&pane, "a b.md").unwrap();
        let other = Destination::new(&pane, "a c.md").unwrap();
        fs::write(&chosen.path, b"draft").unwrap();
        fs::write(&other.path, b"other").unwrap();
        let approval = chosen.check(None).unwrap().unwrap();
        assert!(chosen.check(Some(approval.clone())).unwrap().is_none());
        assert!(other.check(Some(approval.clone())).is_err());
        fs::write(&chosen.path, b"changed").unwrap();
        assert!(chosen.check(Some(approval)).is_err());
        assert_eq!(fs::read(&chosen.path).unwrap(), b"changed");
        let approval = chosen.check(None).unwrap().unwrap();
        fs::remove_file(&chosen.path).unwrap();
        std::os::unix::fs::symlink(&other.path, &chosen.path).unwrap();
        assert!(chosen.check(Some(approval)).is_err());
        assert!(chosen.check(None).is_err());
    }
}
