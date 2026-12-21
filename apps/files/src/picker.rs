// SPDX-License-Identifier: MIT
use crate::{
    FilesApp, fs_model,
    save::{DestinationCheck, SaveForm},
    state::{Location, Pane},
};
use crowbar_protocol::picker::{Picker, Selection};
use crowbar_ui::{
    ButtonLabel, ButtonVariant, Icon, TEXT_BODY, TextInput, TextInputEvent, TextInputStyle, UiPalette, button, compact,
};
use gpui::{Context, Div, Focusable, Role, Window, div, prelude::*, px, rgb};
use std::{
    io::{self, Write},
    path::Path,
};

fn accepts(spec: &Picker, entry: &fs_model::Entry) -> bool {
    !entry.is_special && entry.is_dir == spec.directory
}

fn selection<'a>(pane: &'a Pane, spec: &Picker) -> Vec<&'a Path> {
    if pane.loading || pane.location.is_trash() || pane.error.is_some() {
        return vec![];
    }
    let entries = pane.selected_entries();
    if entries.is_empty()
        && spec.directory
        && let Location::Directory(dir) = &pane.location
    {
        return vec![dir];
    }
    if (!spec.multiple && entries.len() > 1) || entries.iter().any(|e| !accepts(spec, e)) {
        return vec![];
    }
    entries.into_iter().map(|entry| entry.path.as_path()).collect()
}

fn encode(paths: &[&Path]) -> Selection {
    Selection {
        uris: paths
            .iter()
            .map(|path| format!("file://{}", crowbar_fs::percent_encode_path(path)))
            .collect(),
    }
}

fn write_once(output: &mut Option<impl Write>, paths: &[&Path]) -> io::Result<()> {
    if let Some(mut writer) = output.take() {
        serde_json::to_writer(&mut writer, &encode(paths))?;
        writer.flush()?;
    }
    Ok(())
}

impl SaveForm {
    pub(crate) fn for_picker(suggestion: &str, p: UiPalette, w: &mut Window, cx: &mut Context<FilesApp>) -> Self {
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
                    app.controller.invalidate_path_resolve();
                    app.controller.error = None;
                    cx.notify();
                }
            }
            TextInputEvent::Cancel => app.cancel_overlay(w, cx),
            TextInputEvent::Submit => app.check_destination(false, cx),
        });
        Self::from_input(name, events)
    }
    fn field(&self, pane: &Pane, w: &Window, p: UiPalette, cx: &Context<FilesApp>) -> Div {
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
            .text_size(p.interface.px(13.))
            .when(w.viewport_size().width >= px(380.), |d| d.child(label))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h(p.grow(32.))
                    .items_center()
                    .px_2()
                    .bg(rgb(p.canvas))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(if self.focused(w, cx) { p.focus } else { p.line }))
                    .child(self.name.clone()),
            )
    }

    fn review_bar(&self, pane: &Pane, w: &Window, p: UiPalette, cx: &Context<FilesApp>) -> Option<Div> {
        if !self.reviewing(pane, cx) {
            return None;
        }
        let label = format!("“{}” already exists. Replace it?", self.name.read(cx).text());
        let narrow = w.viewport_size().width < px(440.);
        Some(
            div()
                .flex()
                .items_center()
                .px_4()
                .py_2()
                .gap_3()
                .bg(rgb(p.surface))
                .when(narrow, |d| d.flex_wrap().justify_end().px_1().py_0().gap_1())
                .child(
                    div()
                        .id("review-filename")
                        .role(Role::Status)
                        .aria_label(label.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(p.interface.px(13.))
                        .when(narrow, |d| d.flex_none().w_full().child("Replace existing file?"))
                        .when(!narrow, |d| d.child(label)),
                )
                .when(!narrow, |d| d.child(compact::keycap("Ctrl+Enter", p)))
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
                    .h(p.grow(32.))
                    .px_3()
                    .when(narrow, |d| d.h(p.grow(28.)).px_2())
                    .rounded(px(7.))
                    .on_click(cx.listener(|app, _, _, cx| app.check_destination(true, cx))),
                )
                .child(
                    compact::quiet_action(
                        button("picker-back", None, "Go back", p, w, ButtonVariant::Secondary, true),
                        p,
                    )
                    .when(narrow, |d| d.h(p.grow(28.)))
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
        self.controller.invalidate_path_resolve();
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
                    Ok(DestinationCheck::Ready(path)) => Self::finish_picker(&mut app.picker_output, &[&path], cx),
                    Ok(DestinationCheck::Review(target)) => save.review = Some((candidate, target)),
                    Err(message) => app.controller.error = Some(message),
                }
            });
        })
        .detach();
    }
}

impl FilesApp {
    pub(crate) fn finish_picker(output: &mut Option<io::Stdout>, paths: &[&Path], cx: &mut Context<Self>) {
        if let Err(error) = write_once(output, paths) {
            log::error!("Files could not return the selection: {error}");
        }
        cx.quit();
    }

    pub(crate) fn select_all_for_picker(&mut self) -> bool {
        let Some(spec) = self
            .picker
            .as_ref()
            .filter(|spec| spec.multiple && spec.save_name.is_none())
        else {
            return false;
        };
        self.controller
            .pane_mut()
            .select_all_matching(|entry| accepts(spec, entry));
        true
    }

    pub(crate) fn accept_picker(&mut self, cx: &mut Context<Self>) {
        if self.save_form.is_some() {
            self.check_destination(false, cx);
            return;
        }
        let Some(spec) = &self.picker else { return };
        let paths = selection(self.controller.pane(), spec);
        if paths.is_empty() || self.controller.prompt.is_some() || self.controller.overlay.is_some() {
            return;
        }
        Self::finish_picker(&mut self.picker_output, &paths, cx);
    }

    pub(crate) fn picker_bar(&self, spec: &Picker, window: &Window, p: UiPalette, cx: &mut Context<Self>) -> Div {
        let paths = selection(self.controller.pane(), spec);
        let count = paths.len();
        let pane = self.controller.pane();
        let saving = self.save_form.as_ref();
        let small = window.viewport_size().width < px(380.);
        let enabled = saving.map_or(count > 0, |form| form.can_save(pane, cx))
            && self.controller.prompt.is_none()
            && self.controller.overlay.is_none();
        let summary = match count {
            0 if spec.directory => "Select a folder".to_string(),
            0 if spec.multiple => "Select one or more files".to_string(),
            0 => "Select a file".to_string(),
            1 => paths[0]
                .file_name()
                .map_or_else(|| "/".into(), |name| name.to_string_lossy().into_owned()),
            n => format!("{n} selected"),
        };
        let row = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.))
            .px(px(16.))
            .py(px(10.))
            .when(small, |d| d.p_1().gap_1())
            .bg(rgb(p.surface))
            .child(match saving {
                Some(form) => form.field(pane, window, p, cx).into_any_element(),
                None => div()
                    .id("picker-selection")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_ellipsis_middle()
                    .text_size(p.interface.px(TEXT_BODY))
                    .child(summary)
                    .into_any_element(),
            })
            .when(
                !small && saving.is_none() && enabled && count == 1 && !spec.directory,
                |d| d.child(compact::shortcut("Space", "Preview", p)),
            )
            .when(
                !small && saving.is_none() && enabled && (spec.directory || count > 1),
                |d| d.child(compact::keycap("Ctrl+Enter", p)),
            );
        if let Some(review) = saving.and_then(|form| form.review_bar(pane, window, p, cx)) {
            return div().flex().flex_col().flex_shrink_0().child(review).child(row);
        }
        let cancel = if small {
            ButtonLabel::icon(Icon::Close, "Cancel")
        } else {
            "Cancel".into()
        };
        row.child(
            button("picker-cancel", None, cancel, p, window, ButtonVariant::Secondary, true)
                .map(|b| compact::quiet_action(b, p))
                .when(small, |b| b.w(px(28.)).px_0().flex_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.picker_output = None;
                    cx.quit();
                })),
        )
        .child(
            button(
                "picker-accept",
                None,
                spec.accept.clone(),
                p,
                window,
                ButtonVariant::Primary,
                enabled,
            )
            .h(p.grow(32.))
            .px_3()
            .rounded(px(7.))
            .max_w(p.grow(240.))
            .when(small, |b| b.max_w(window.viewport_size().width / 2.).px_1().flex_none())
            .truncate()
            .when(!enabled, |b| {
                b.bg(rgb(p.surface))
                    .border_color(rgb(p.line))
                    .text_color(rgb(p.muted))
                    .opacity(1.)
            })
            .when(enabled, |b| {
                b.on_click(cx.listener(|this, _, _, cx| this.accept_picker(cx)))
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::{ListingOptions, load_location},
        tree_tests::save_picker,
    };
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

    #[gpui::test]
    fn spelling_skips_file_names_and_locations(cx: &mut gpui::TestAppContext) {
        let _updates = cx.update(|cx| {
            crowbar_ui::spelling::install_for_tests(
                || panic!("file field requested a dictionary"),
                |_| panic!("unexpected save"),
                cx,
            )
        });
        let dir = tempfile::tempdir().unwrap();
        let (app, win) = save_picker(cx, dir.path(), "instalation");
        win.simulate_keystrokes("shift-f10");
        assert!(!app.read_with(win, |app, cx| {
            app.save_form.as_ref().unwrap().name.read(cx).has_edit_menu()
        }));
        win.simulate_keystrokes("ctrl-l");
        win.simulate_input("instalation");
        win.simulate_keystrokes("menu");
        app.read_with(win, |app, cx| {
            assert!(app.controller.prompt.is_some());
            assert!(!app.prompt_input.read(cx).has_edit_menu());
        });
    }

    #[gpui::test]
    fn returning_to_the_name_dismisses_the_location_prompt(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.txt"), b"original").unwrap();
        let (app, cx) = save_picker(cx, dir.path(), "notes.txt");
        cx.simulate_keystrokes("ctrl-l");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(app.read(cx).controller.prompt.is_some()));
        let tree = crowbar_ui::assert_window_tree(cx);
        let scale = cx.update(|w, _| w.scale_factor());
        let name = tree
            .find(Role::TextInput, "File name")
            .unwrap()
            .center_logical(scale)
            .unwrap();
        cx.simulate_click(name, gpui::Modifiers::none());
        cx.run_until_parked();
        cx.update(|w, cx| {
            let app = app.read(cx);
            assert!(app.save_form.as_ref().unwrap().focused(w, cx));
            assert!(app.controller.prompt.is_none());
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            crowbar_ui::assert_window_tree(cx)
                .find(Role::Button, "Replace")
                .is_some()
        );
    }

    #[gpui::test]
    fn escape_from_the_name_leaves_search_before_cancelling_save(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, cx) = save_picker(cx, dir.path(), "notes.txt");
        cx.simulate_keystrokes("tab / n o t e enter tab");
        cx.run_until_parked();
        cx.update(|w, cx| {
            let app = app.read(cx);
            assert!(matches!(app.controller.pane().location, Location::Search { .. }));
            assert!(app.save_form.as_ref().unwrap().focused(w, cx));
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(app.picker_output.is_some());
            assert_eq!(
                app.controller.pane().location,
                Location::Directory(dir.path().to_owned())
            );
            assert_eq!(app.save_form.as_ref().unwrap().name.read(cx).text(), "notes.txt");
        });
    }

    #[gpui::test]
    fn editing_the_name_supersedes_a_slow_location_lookup(cx: &mut gpui::TestAppContext) {
        use crate::{controller::PromptSubmitAction, state::PromptMode};
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("other")).unwrap();
        fs::write(dir.path().join("other/old.txt"), b"old").unwrap();
        let (app, cx) = save_picker(cx, dir.path(), "notes.txt");
        let pending = cx.update(|_, cx| {
            app.update(cx, |app, _| {
                app.controller.begin_prompt(PromptMode::Path);
                let PromptSubmitAction::ResolvePath(job) = app.controller.submit_prompt("other/old.txt".into()) else {
                    panic!("expected location lookup");
                };
                job
            })
        });
        cx.simulate_keystrokes("n e w");
        cx.run_until_parked();
        let result = pending.run(true);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert_eq!(app.save_form.as_ref().unwrap().name.read(cx).text(), "new.txt");
                assert!(app.controller.resolved_file(&result).is_none());
                assert!(app.controller.apply_path_resolve(result).is_none());
                assert_eq!(app.controller.pane().location.directory(), Some(dir.path()));
            });
        });
        cx.simulate_keystrokes("ctrl-l");
        cx.update(|_, cx| {
            app.read(cx)
                .prompt_input
                .clone()
                .update(cx, |input, cx| input.set_text("other/old.txt", cx));
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.save_form.as_ref().unwrap().name.read(cx).text(), "old.txt");
            assert_eq!(
                app.controller.pane().location,
                Location::Directory(dir.path().join("other"))
            );
        });
    }

    #[gpui::test]
    fn a_missing_save_folder_stays_unavailable_until_the_person_navigates(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("gone");
        let (app, cx) = save_picker(cx, &missing, "notes.txt");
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
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("test file.md");
        fs::write(&file, b"old").unwrap();
        let (app, cx) = save_picker(cx, dir.path(), "new file.md");
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            app.update(cx, |this, cx| {
                assert!(!this.save_form.as_ref().unwrap().focused(w, cx));
                this.use_filename(&file, cx);
            });
        });
        cx.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(cx);
        let scale = cx.update(|w, _| w.scale_factor());
        let save = tree.find(Role::Button, "Save").unwrap();
        let center = save.center_logical(scale).unwrap();
        cx.simulate_click(center, gpui::Modifiers::none());
        cx.run_until_parked();
        let review = crowbar_ui::assert_window_tree(cx);
        let replace = review.find(Role::Button, "Replace").unwrap();
        assert!(review.find(Role::Button, "Go back").is_some());
        assert!(replace.bounds.unwrap().y1 <= save.bounds.unwrap().y0);
        for action in ["Save", "Cancel"] {
            assert!(review.find(Role::Button, action).is_none(), "{action}");
        }
        cx.simulate_click(center, gpui::Modifiers::none());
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
    fn repeated_confirmation_flushes_one_response_and_cancellation_writes_nothing() {
        let mut bytes = Vec::new();
        let mut buffered = io::BufWriter::new(&mut bytes);
        let mut output = Some(&mut buffered);
        write_once(&mut output, &[Path::new("/tmp/first")]).unwrap();
        write_once(&mut output, &[Path::new("/tmp/second")]).unwrap();
        assert!(buffered.buffer().is_empty());
        let result: Selection = serde_json::from_slice(buffered.get_ref()).unwrap();
        assert_eq!(result.uris, ["file:///tmp/first"]);
        let mut cancelled: Option<&mut Vec<u8>> = None;
        write_once(&mut cancelled, &[Path::new("/tmp/late")]).unwrap();
        assert!(cancelled.is_none());
    }

    #[test]
    fn archives_and_non_utf8_names_return_as_files_only_after_a_valid_selection() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        fs::write(dir.join("a #.zip"), []).unwrap();
        fs::write(dir.join(OsStr::from_bytes(b"b\xff")), []).unwrap();
        fs::create_dir(dir.join("folder")).unwrap();
        std::os::unix::fs::symlink("missing", dir.join("broken")).unwrap();
        let mut pane = Pane::new(1, dir.to_owned());
        pane.select_first_on_load = false;
        let gen_id = pane.begin_reload(None);
        pane.apply_load(gen_id, load_location(&pane.location, dir, ListingOptions::default()));
        let mut spec = Picker {
            title: "Attach files".into(),
            accept: "Attach".into(),
            multiple: true,
            directory: false,
            folder: None,
            wayland_parent: None,
            save_name: None,
        };
        let index = |name: &str| pane.entries.iter().position(|e| e.name == name).unwrap();
        let broken = index("broken");
        let folder = index("folder");
        let zip = index("a #.zip");
        let other = pane
            .entries
            .iter()
            .position(|e| e.path.as_os_str().as_bytes().ends_with(b"b\xff"))
            .unwrap();
        assert!(selection(&pane, &spec).is_empty());
        spec.directory = true;
        assert_eq!(selection(&pane, &spec), [dir]);
        spec.directory = false;
        pane.move_selection(1);
        assert_eq!(pane.selected, Some(0));
        pane.select(broken, false, false);
        assert!(selection(&pane, &spec).is_empty());
        pane.select(folder, false, false);
        assert!(selection(&pane, &spec).is_empty());
        spec.directory = true;
        assert_eq!(selection(&pane, &spec), [dir.join("folder")]);
        spec.directory = false;
        pane.select(zip, false, false);
        pane.select(other, true, false);
        let uris = encode(&selection(&pane, &spec)).uris;
        assert_eq!(uris.len(), 2);
        assert!(uris.iter().any(|uri| uri.ends_with("/a%20%23.zip")));
        assert!(uris.iter().any(|uri| uri.ends_with("/b%FF")));
        spec.multiple = false;
        assert!(selection(&pane, &spec).is_empty());
        pane.select(zip, false, false);
        assert_eq!(selection(&pane, &spec), [dir.join("a #.zip")]);
        pane.begin_reload(None);
        assert!(selection(&pane, &spec).is_empty());
    }
}
