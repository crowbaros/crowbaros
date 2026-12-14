// SPDX-License-Identifier: MIT
use crate::{
    FilesApp, fs_model,
    state::{Location, Pane},
};
use crowbar_fs::FileTarget;
use crowbar_ui::{ButtonVariant, TextInput, TextInputEvent, TextInputStyle, UiPalette, button, compact};
use gpui::{App, Context, Div, Entity, Focusable, Role, Subscription, Window, div, prelude::*, px, rgb};
use std::path::{Path, PathBuf};

#[derive(PartialEq, Eq)]
struct Destination {
    path: PathBuf,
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

    fn check(&self, approved: Option<FileTarget>) -> Result<Option<FileTarget>, String> {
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
    checking: bool,
    revision: u64,
    review: Option<(Destination, FileTarget)>,
}

impl SaveForm {
    pub(crate) fn new(suggestion: &str, p: UiPalette, w: &mut Window, cx: &mut Context<FilesApp>) -> Self {
        let name = cx.new(|cx| {
            let mut input = TextInput::new("File name", 4096, cx)
                .with_style(TextInputStyle::Bare)
                .with_aria_label("File name");
            input.palette = p;
            input.set_text_selected(suggestion, 0..fs_model::rename_stem_end(suggestion, false), cx);
            input
        });
        name.read(cx).focus_handle(cx).focus(w, cx);
        let events = cx.subscribe_in(&name, w, |app, _, event, w, cx| match event {
            TextInputEvent::Changed => {
                if let Some(save) = &mut app.save_form {
                    save.invalidate();
                    app.controller.error = None;
                    cx.notify();
                }
            }
            TextInputEvent::Cancel => app.cancel_picker(w, cx),
            TextInputEvent::Submit => app.check_destination(false, cx),
        });
        Self {
            name,
            _events: events,
            checking: false,
            revision: 0,
            review: None,
        }
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.review = None;
    }

    pub(crate) fn focused(&self, w: &Window, cx: &App) -> bool {
        self.name.read(cx).focus_handle(cx).is_focused(w)
    }

    fn candidate(&self, pane: &Pane, cx: &App) -> Option<Destination> {
        Destination::new(pane, self.name.read(cx).text())
    }

    fn reviewing(&self, pane: &Pane, cx: &App) -> bool {
        self.review
            .as_ref()
            .is_some_and(|(previous, _)| self.candidate(pane, cx).as_ref() == Some(previous))
    }

    pub(super) fn can_save(&self, pane: &Pane, cx: &App) -> bool {
        !self.checking && self.candidate(pane, cx).is_some() && !self.reviewing(pane, cx)
    }

    pub(super) fn field(&self, pane: &Pane, w: &Window, p: UiPalette, cx: &Context<FilesApp>) -> Div {
        let label = match &pane.location {
            Location::Directory(_) => "Name",
            _ => "Select a folder",
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .text_size(px(13.))
            .child(label)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .items_center()
                    .px_2()
                    .bg(rgb(p.canvas))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(if self.focused(w, cx) { p.focus } else { p.line }))
                    .child(self.name.clone()),
            )
    }

    pub(super) fn review_bar(&self, pane: &Pane, w: &Window, p: UiPalette, cx: &Context<FilesApp>) -> Option<Div> {
        if !self.reviewing(pane, cx) {
            return None;
        }
        let label = format!("“{}” already exists. Replace it?", self.name.read(cx).text());
        Some(
            div()
                .flex()
                .items_center()
                .px_4()
                .py_2()
                .gap_3()
                .bg(rgb(p.surface))
                .child(
                    div()
                        .id("review-filename")
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.))
                        .child(label),
                )
                .child(compact::keycap("Ctrl+Enter", p))
                .child(
                    button(
                        "picker-replace",
                        None,
                        "Replace",
                        p,
                        w,
                        ButtonVariant::Danger,
                        !self.checking,
                    )
                    .h(px(32.))
                    .px_3()
                    .rounded(px(7.))
                    .on_click(cx.listener(|app, _, _, cx| app.check_destination(true, cx))),
                )
                .child(
                    compact::quiet_action(
                        button("picker-back", None, "Go back", p, w, ButtonVariant::Secondary, true),
                        p,
                    )
                    .on_click(cx.listener(|app, _, w, cx| app.cancel_picker(w, cx))),
                ),
        )
    }
}

impl FilesApp {
    pub(crate) fn use_filename(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(save) = &mut self.save_form else { return };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.chars().any(char::is_control))
            .unwrap_or_default();
        save.name.update(cx, |field, cx| {
            field.set_text_selected(name, 0..fs_model::rename_stem_end(name, false), cx);
        });
    }

    pub(crate) fn cancel_picker(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(save) = &mut self.save_form
            && save.reviewing(self.controller.pane(), cx)
        {
            save.invalidate();
            save.name.read(cx).focus_handle(cx).focus(w, cx);
            cx.notify();
        } else {
            self.picker_output = None;
            cx.quit();
        }
    }

    pub(crate) fn check_destination(&mut self, confirm: bool, cx: &mut Context<Self>) {
        let Some(save) = &mut self.save_form else { return };
        if self.picker_output.is_none()
            || save.checking
            || self.controller.overlay.is_some()
            || self.controller.prompt.is_some()
        {
            return;
        }
        let pane = self.controller.pane();
        let Some(candidate) = save.candidate(pane, cx) else {
            self.controller.error = Some("Choose a folder and a file name without slashes, up to 255 bytes.".into());
            cx.notify();
            return;
        };
        if confirm != save.reviewing(pane, cx) {
            return;
        }
        let approved = save
            .review
            .as_ref()
            .filter(|_| confirm)
            .map(|(_, target)| target.clone());
        let revision = save.revision;
        save.checking = true;
        self.controller.error = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let result = candidate.check(approved);
            (candidate, result)
        });
        cx.spawn(async move |this, cx| {
            let (candidate, result) = task.await;
            let _ = this.update(cx, |app, cx| {
                let Some(save) = &mut app.save_form else { return };
                save.checking = false;
                cx.notify();
                if save.revision != revision
                    || save.candidate(app.controller.pane(), cx).as_ref() != Some(&candidate)
                    || app.controller.overlay.is_some()
                    || app.controller.prompt.is_some()
                    || app.picker_output.is_none()
                {
                    return;
                }
                save.review = None;
                match result {
                    Ok(None) => Self::finish_picker(&mut app.picker_output, &[&candidate.path], cx),
                    Ok(Some(target)) => save.review = Some((candidate, target)),
                    Err(message) => app.controller.error = Some(message),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[gpui::test]
    fn a_missing_save_folder_stays_unavailable_until_the_person_navigates(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("gone");
        let spec = crowbar_protocol::picker::Picker {
            title: "Save File".into(),
            accept: "Save".into(),
            directory: false,
            multiple: false,
            folder: None,
            wayland_parent: None,
            save_name: Some("notes.txt".into()),
        };
        cx.update(crowbar_ui::bootstrap_app);
        let (app, cx) = cx.add_window_view(|w, cx| {
            FilesApp::new(
                missing.clone(),
                false,
                Some(spec),
                crate::state::SavedState::default(),
                w,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            let pane = app.controller.pane();
            assert_eq!(pane.location.directory(), Some(missing.as_path()));
            assert!(pane.error.is_some());
            assert!(!app.save_form.as_ref().unwrap().can_save(pane, cx));
        });
    }

    #[gpui::test]
    fn a_mouse_choice_can_review_an_overwrite_from_the_browser_keyboard(cx: &mut gpui::TestAppContext) {
        use crate::state::SavedState;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test file.md");
        fs::write(&file, b"old").unwrap();
        let spec = crowbar_protocol::picker::Picker {
            title: "Save File".into(),
            accept: "Save".into(),
            directory: false,
            multiple: false,
            folder: None,
            wayland_parent: None,
            save_name: Some("new file.md".into()),
        };
        cx.update(|cx| {
            crowbar_ui::bootstrap_app(cx);
            crowbar_ui::bind_text_input_keys(cx);
            cx.bind_keys(crate::key_bindings(true));
        });
        let (app, cx) = cx.add_window_view(|w, cx| {
            FilesApp::new(dir.path().to_owned(), false, Some(spec), SavedState::default(), w, cx)
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            app.update(cx, |this, cx| {
                assert!(!this.save_form.as_ref().unwrap().focused(w, cx));
                this.use_filename(&file, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| app.update(cx, FilesApp::accept_picker));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(app.save_form.as_ref().unwrap().reviewing(app.controller.pane(), cx));
        });
        fs::write(&file, b"changed").unwrap();
        cx.simulate_keystrokes("ctrl-enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(
                app.controller
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("changed"))
            );
            assert!(app.save_form.as_ref().unwrap().review.is_none());
            assert!(app.picker_output.is_some());
        });
        assert_eq!(fs::read(&file).unwrap(), b"changed");
        use std::os::unix::ffi::OsStrExt;
        for bytes in [b"bad\xff.txt".as_slice(), b"bad\ntitle.txt"] {
            let invalid = dir.path().join(std::ffi::OsStr::from_bytes(bytes));
            cx.update(|_, cx| app.update(cx, |app, cx| app.use_filename(&invalid, cx)));
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                let form = app.save_form.as_ref().unwrap();
                assert!(form.name.read(cx).text().is_empty());
                assert!(!form.can_save(app.controller.pane(), cx));
            });
        }
    }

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
