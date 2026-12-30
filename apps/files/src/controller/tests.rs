// SPDX-License-Identifier: MIT
use super::*;
use crate::fs_model::test_support::wait_for_a_later_time;
use std::{fs, sync::Mutex};

const AT: MenuAnchor = MenuAnchor::Pointer(gpui::Point {
    x: gpui::px(40.),
    y: gpui::px(40.),
});

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LaunchCall {
    File(PathBuf),
    Terminal(PathBuf),
    Theme(String, Vec<String>),
    Transfer(String, Vec<String>),
}

pub(crate) struct MockLauncher {
    calls: Mutex<Vec<LaunchCall>>,
    fail_with: Option<String>,
}

impl MockLauncher {
    pub(crate) fn ok() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            fail_with: None,
        })
    }

    fn failing(msg: &str) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            fail_with: Some(msg.to_string()),
        })
    }

    pub(crate) fn calls(&self) -> Vec<LaunchCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl ExternalLauncher for MockLauncher {
    fn read_photo(
        &self,
        _: crowbar_actions::viewer::PreviewArgs,
        _: &AtomicBool,
    ) -> Result<crowbar_actions::viewer::Preview, String> {
        Err("No photo reader here.".into())
    }

    fn open_theme_studio(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(LaunchCall::Theme(args.id.clone(), args.files.clone()));
        match &self.fail_with {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn open_transfer(&self, args: &crowbar_actions::apps::AppsStartArgs) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(LaunchCall::Transfer(args.id.clone(), args.files.clone()));
        match &self.fail_with {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn apps_for(&self, _: &[String]) -> Result<crowbar_actions::open_with::FileApps, String> {
        Ok(Default::default())
    }

    fn open_with(&self, _: &str, _: &[String]) -> Result<(), String> {
        Ok(())
    }

    fn open_default_apps(&self) -> Result<(), String> {
        Ok(())
    }

    fn open_file(&self, path: &Path) -> Result<(), String> {
        self.calls.lock().unwrap().push(LaunchCall::File(path.to_path_buf()));
        match &self.fail_with {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }

    fn open_terminal(&self, dir: &Path) -> Result<(), String> {
        self.calls.lock().unwrap().push(LaunchCall::Terminal(dir.to_path_buf()));
        match &self.fail_with {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
}

fn temp_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("crowbaros-files-ctrl-")
        .tempdir()
        .unwrap()
}

fn paste_selection(ctrl: &mut FilesController, revision: u64) -> Option<MutationJob> {
    use crate::transfer::{ClipboardOffer, GNOME_FILES, offer};
    let selection = ctrl.clipboard.as_ref().unwrap_or_else(|| panic!("no clipboard offer"));
    if selection.is_cut() {
        return ctrl.start_local_cut(selection.clone(), revision);
    }
    let bytes = offer(selection.items())
        .into_entries()
        .find_map(|entry| match entry {
            gpui::ClipboardEntry::Mime(GNOME_FILES, data) => Some(data),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the selection has no {GNOME_FILES}"));
    ctrl.start_clipboard_read(
        ClipboardOffer {
            mime: GNOME_FILES,
            data: Box::new(std::io::Cursor::new(bytes)),
            kde_marker: None,
        },
        revision,
    )
}

fn drain_reload(ctrl: &mut FilesController, batch: ReloadBatch) {
    for job in batch.pane_jobs {
        let res = job.run();
        ctrl.apply_pane_load(res);
    }
    let s = batch.sidebar_job.run();
    ctrl.apply_sidebar_load(s);
}

#[test]
fn external_launcher_seam_opens_files_and_terminals_without_spawning_processes() {
    let dir = temp_dir();
    let note = dir.path().join("readme.txt");
    fs::write(&note, "hello").unwrap();

    let launcher = MockLauncher::ok();
    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        launcher.clone(),
    );
    assert!(ctrl.apply_initial_open(init.run()).0);
    let entry = ctrl.pane().selected_entry().unwrap().clone();

    let OpenEntryAction::Launch(launch_job) = ctrl.open_entry(entry) else {
        panic!("expected external launch for regular file");
    };
    ctrl.apply_launch_result(launch_job.run());
    assert_eq!(ctrl.status.as_deref(), Some("Opened readme.txt"));
    assert_eq!(ctrl.error, None);

    let term_job = ctrl.open_terminal_here();
    ctrl.apply_launch_result(term_job.run());
    assert_eq!(ctrl.status.as_deref(), Some("Opened terminal"));
    assert_eq!(
        launcher.calls(),
        vec![LaunchCall::File(note), LaunchCall::Terminal(dir.path().to_path_buf()),]
    );

    let failing = MockLauncher::failing("xdg-open missing");
    let (mut ctrl_err, init_err, _sidebar_err) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        failing,
    );
    ctrl_err.apply_initial_open(init_err.run());
    let job = ctrl_err.open_terminal_here();
    ctrl_err.apply_launch_result(job.run());
    assert_eq!(ctrl_err.error.as_deref(), Some("xdg-open missing"));
}

#[test]
fn transfer_paths_capture_all_selected_entries_and_reject_trash_or_picker() {
    let dir = temp_dir();
    let one = dir.path().join("one.txt");
    let two = dir.path().join("two");
    fs::write(&one, "one").unwrap();
    fs::create_dir(&two).unwrap();
    let launcher = MockLauncher::ok();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        launcher.clone(),
    );
    ctrl.apply_initial_open(init.run());
    let one_idx = ctrl.pane().entries.iter().position(|entry| entry.path == one).unwrap();
    let two_idx = ctrl.pane().entries.iter().position(|entry| entry.path == two).unwrap();
    ctrl.pane_mut().selected = None;
    assert!(ctrl.start_transfer(false).is_none());
    assert_eq!(ctrl.error.as_deref(), Some("Select a file or folder to send."));
    ctrl.pane_mut().select(one_idx, false, false);
    ctrl.pane_mut().select(two_idx, true, false);
    let mut selected = ctrl.transfer_paths(false).unwrap();
    selected.sort();
    assert_eq!(selected, vec![one.clone(), two.clone()]);
    assert!(ctrl.start_transfer(true).is_none());
    let job = ctrl.start_transfer(false).unwrap();
    assert!(ctrl.error.is_none());
    ctrl.pane_mut().select(one_idx, false, false);
    assert_eq!(job.run().status.as_deref(), Some("Opened Transfer"));
    let calls = launcher.calls();
    let [LaunchCall::Transfer(id, paths)] = calls.as_slice() else {
        panic!("Expected one Transfer launch");
    };
    assert_eq!(id, "com.crowbaros.Transfer.desktop");
    let mut launched: Vec<_> = paths.iter().map(PathBuf::from).collect();
    launched.sort();
    assert_eq!(launched, selected);

    ctrl.pane_mut().location = Location::Trash;
    assert!(ctrl.start_transfer(false).is_none());
    assert_eq!(ctrl.error.as_deref(), Some("Send to device is unavailable here."));
}

#[test]
fn two_files_controllers_transfer_a_cut_and_refuse_a_replacement() {
    use crate::transfer::{FILES_CUT, offer};
    let dir = temp_dir();
    let destination = dir.path().join("target");
    fs::create_dir(&destination).unwrap();
    let source = dir.path().join("example");
    fs::write(&source, "original").unwrap();
    let window = |path: &Path| {
        let (mut ctrl, init, _) = FilesController::new(
            dir.path().into(),
            SavedState::default(),
            path.into(),
            MockLauncher::ok(),
        );
        ctrl.apply_initial_open(init.run());
        ctrl
    };
    let mut from = window(&source);
    let mut to = window(&destination);
    assert!(from.cut_selected());
    let item = offer(from.visible_clipboard());
    let bytes = item
        .into_entries()
        .find_map(|e| match e {
            gpui::ClipboardEntry::Mime(FILES_CUT, data) => Some(data),
            _ => None,
        })
        .unwrap();
    let paste = |ctrl: &mut FilesController| {
        let stream = Box::new(std::io::Cursor::new(bytes.clone()));
        let job = ctrl
            .start_clipboard_read(
                crate::transfer::ClipboardOffer {
                    mime: FILES_CUT,
                    data: stream,
                    kde_marker: None,
                },
                1,
            )
            .unwrap();
        let reload = ctrl.apply_mutation_result(job.run()).unwrap();
        drain_reload(ctrl, reload);
    };
    paste(&mut to);
    assert!(!source.exists());
    assert_eq!(fs::read(destination.join("example")).unwrap(), b"original");
    fs::write(&source, "replacement").unwrap();
    paste(&mut to);
    assert!(to.error.as_ref().unwrap().contains("not what was cut"));
    assert_eq!(fs::read(&source).unwrap(), b"replacement");
}

#[test]
fn a_local_cut_needs_every_listed_identity_before_any_file_moves() {
    let dir = temp_dir();
    let dest = temp_dir();
    for name in ["one", "two"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().into(),
        SavedState::default(),
        dir.path().into(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    ctrl.pane_mut().entries[1].identity = None;
    ctrl.select_entry(0, 0, false, false);
    ctrl.select_entry(0, 1, false, true);
    assert!(ctrl.cut_selected());
    let nav = ctrl.navigate_active(Location::Directory(dest.path().into()), None);
    ctrl.apply_pane_load(nav.run());
    let result = paste_selection(&mut ctrl, 1).unwrap().run();
    assert_eq!(result.error.as_deref(), Some(crate::transfer::MISSING_IDENTITY));
    assert_eq!(result.spent_selection, None);
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn external_cut_validates_the_whole_batch_then_moves_under_free_names() {
    let dir = temp_dir();
    let destination = dir.path().join("destination");
    fs::create_dir(&destination).unwrap();
    let one = dir.path().join("one");
    let two = dir.path().join("two");
    fs::write(&one, b"first").unwrap();
    fs::write(destination.join("two"), b"occupied").unwrap();
    let paste = || paste_external_cut(3, vec![one.clone(), two.clone()], &destination, 42);
    let missing = paste();
    assert!(missing.error.is_some());
    assert_eq!(missing.spent_selection, None);
    assert!(one.exists());
    fs::write(&two, b"second").unwrap();
    let done = paste();
    assert_eq!(done.error, None);
    assert_eq!(done.spent_selection, Some(42));
    assert!(!one.exists() && !two.exists());
    assert_eq!(fs::read(destination.join("one")).unwrap(), b"first");
    assert_eq!(fs::read(destination.join("two (copy)")).unwrap(), b"second");
    assert_eq!(fs::read(destination.join("two")).unwrap(), b"occupied");
}

#[test]
fn dropped_files_use_the_target_folder_and_report_partial_completion() {
    let dir = temp_dir();
    let destination = dir.path().join("folder");
    fs::create_dir(&destination).unwrap();
    let src = dir.path().join("example");
    fs::write(&src, "original").unwrap();
    fs::write(destination.join("example"), "keep").unwrap();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().into(),
        SavedState::default(),
        dir.path().into(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    let job = ctrl
        .start_copy_paths(&[src.clone(), dir.path().join("missing")], destination.clone())
        .unwrap();
    assert!(
        ctrl.start_copy_paths(std::slice::from_ref(&src), destination.clone())
            .is_none()
    );
    let reload = ctrl.apply_mutation_result(job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.error.as_ref().unwrap().contains("Copied 1 of 2"));
    assert_eq!(fs::read(destination.join("example")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(destination).unwrap().count(), 2);
    assert_eq!(fs::read(src).unwrap(), b"original");
}

#[test]
fn mutation_workflows_run_off_thread_and_preserve_prompts_when_busy() {
    let dir = temp_dir();
    let sub = dir.path().join("dest");
    fs::create_dir(&sub).unwrap();
    let file = dir.path().join("notes.txt");
    fs::write(&file, "hello").unwrap();
    let trash = dir.path().join(".Trash");

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.set_trash_root_override(trash.clone());
    ctrl.apply_initial_open(init.run());

    ctrl.begin_prompt(PromptMode::NewFolder(dir.path().to_path_buf()));
    let PromptSubmitAction::Mutation(mk_job) = ctrl.submit_prompt("alpha".into()) else {
        panic!("expected NewFolder mutation job");
    };
    assert_eq!(ctrl.active_operation, Some("Creating folder…"));
    ctrl.dismiss_notice();
    assert_eq!(ctrl.active_operation, Some("Creating folder…"));

    assert!(ctrl.start_duplicate().is_none());
    assert_eq!(ctrl.error.as_deref(), Some(BUSY_MUTATION_ERROR));

    ctrl.prompt = Some(PromptMode::Rename(file.clone()));
    assert!(matches!(
        ctrl.submit_prompt("renamed.txt".into()),
        PromptSubmitAction::None
    ));
    assert!(
        matches!(ctrl.prompt, Some(PromptMode::Rename(_))),
        "rename prompt must stay open instead of silently dropping while busy"
    );
    assert_eq!(ctrl.error.as_deref(), Some(BUSY_MUTATION_ERROR));
    ctrl.prompt = None;

    let target_entry = ctrl.pane().entries[0].clone();
    ctrl.show_confirm_delete(target_entry.clone());
    assert!(ctrl.start_delete_permanent(target_entry).is_none());
    assert!(
        matches!(ctrl.overlay, Some(Overlay::ConfirmDelete(_))),
        "delete confirmation must stay open while busy"
    );
    ctrl.dismiss_overlay();

    let reload = ctrl.apply_mutation_result(mk_job.run()).unwrap();
    assert!(ctrl.active_operation.is_none());
    assert_eq!(ctrl.status.as_deref(), Some("Created folder alpha"));
    drain_reload(&mut ctrl, reload);
    assert_eq!(ctrl.pane().selected_entry().unwrap().name, "alpha");

    let idx = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt").unwrap();
    ctrl.pane_mut().selected = Some(idx);
    assert!(ctrl.cut_selected());
    assert!(ctrl.visible_clipboard().first().unwrap().identity.is_some());

    let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
    ctrl.apply_pane_load(nav.run());
    let paste_job = paste_selection(&mut ctrl, 1).unwrap();
    let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.visible_clipboard().is_empty(), "spent cut clears clipboard");
    assert!(sub.join("notes.txt").exists());
    assert!(!file.exists());

    let moved_entry = ctrl.pane().selected_entry().unwrap().clone();
    let trash_job = ctrl.start_trash(moved_entry).unwrap();
    let reload = ctrl.apply_mutation_result(trash_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(!sub.join("notes.txt").exists());
    assert!(trash.join("files/notes.txt").exists());
}

#[test]
fn miller_columns_and_image_probing_populate_caches_with_zero_render_io() {
    let dir = temp_dir();
    let child = dir.path().join("photos");
    fs::create_dir(&child).unwrap();
    let pic = child.join("sample.png");
    image::RgbaImage::new(16, 12).save(&pic).unwrap();
    let doc = child.join("notes.txt");
    fs::write(&doc, "line 1\nline 2").unwrap();

    let saved = SavedState {
        view_mode: ViewMode::Columns,
        show_inspector: true,
        ..Default::default()
    };

    let (mut ctrl, init, _sidebar) =
        FilesController::new(dir.path().to_path_buf(), saved, child.clone(), MockLauncher::ok());
    ctrl.apply_initial_open(init.run());

    assert!(ctrl.columns_cache.get(dir.path()).is_none());
    let col_job = ctrl.sync_columns_job().unwrap();
    assert!(ctrl.apply_columns_result(col_job.run()));
    let anc = ctrl.columns_cache.get(dir.path()).unwrap();
    assert_eq!(anc.len(), 1);
    assert_eq!(anc[0].name, "photos");

    ctrl.set_view_mode(ViewMode::Grid);
    let pic_idx = ctrl.pane().entries.iter().position(|e| e.name == "sample.png").unwrap();
    ctrl.pane_mut().selected = Some(pic_idx);
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[pic_idx]));

    let probe_job = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe_job.run()));
    assert!(ctrl.can_preview_image(&ctrl.pane().entries[pic_idx]));

    assert!(ctrl.plan_image_release().is_empty());
    assert!(ctrl.grid_thumbnails[0].contains(&pic));

    wait_for_a_later_time(&pic);
    image::RgbaImage::new(32, 24).save(&pic).unwrap();
    let reload = ctrl.reload_all(None);
    drain_reload(&mut ctrl, reload);
    let reprobe = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(reprobe.run()));
    let released = ctrl.plan_image_release();
    assert!(
        released.contains(&pic),
        "changed image must be released so GPUI re-decodes"
    );

    let txt_idx = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt").unwrap();
    ctrl.pane_mut().selected = Some(txt_idx);
    let qp_job = ctrl.toggle_quick_preview().unwrap();
    assert!(matches!(
        ctrl.overlay,
        Some(Overlay::QuickPreview(_, QuickPreviewContent::Loading))
    ));
    assert!(ctrl.apply_quick_preview_result(qp_job.run()));
    assert!(matches!(
        &ctrl.overlay,
        Some(Overlay::QuickPreview(_, QuickPreviewContent::Ready(Some(t)))) if t == "line 1\nline 2"
    ));

    ctrl.dismiss_overlay();
    let stale_qp = ctrl.toggle_quick_preview().unwrap();
    ctrl.dismiss_overlay();
    let fresh_qp = ctrl.toggle_quick_preview().unwrap();
    assert!(!ctrl.apply_quick_preview_result(stale_qp.run()));
    assert!(ctrl.apply_quick_preview_result(fresh_qp.run()));
}

#[test]
fn selection_survives_a_refresh_and_extraction_respects_later_navigation() {
    let dir = temp_dir();
    for name in ["a", "b", "c"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().into(),
        SavedState::default(),
        dir.path().into(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    ctrl.pane_mut().extend_selection(1);
    ctrl.pane_mut().select(2, true, false);
    ctrl.pane_mut().select(1, true, false);
    let reload = ctrl.reload_all(None);
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.pane().is_selected(0) && ctrl.pane().is_selected(2));
    assert!(!ctrl.pane().is_selected(1));
    let archive = archive::run(
        archive::Action::Compress(archive::Format::Zip),
        &[dir.path().join("a")],
        &archive::Progress::default(),
    )
    .unwrap();
    let job = ctrl.start_archive(archive::Action::Extract, vec![archive]).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let nav = ctrl.navigate_active(Location::Directory(elsewhere.clone()), None);
    ctrl.apply_pane_load(nav.run());
    let reload = ctrl.apply_mutation_result(job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert_eq!(ctrl.pane().location, Location::Directory(elsewhere));
    assert!(dir.path().join("a (copy)/a").exists());
}

#[test]
fn failed_duplicate_reloads_both_panes_when_the_source_disappears() {
    let dir = temp_dir();
    let source = dir.path().join("notes.txt");
    fs::write(&source, "notes").unwrap();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    let split = ctrl.toggle_split().unwrap();
    ctrl.apply_pane_load(split.run());

    let duplicate = ctrl.start_duplicate().unwrap();
    fs::remove_file(source).unwrap();
    let reload = ctrl
        .apply_mutation_result(duplicate.run())
        .expect("refresh after failure");
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.error.is_some());
    assert!(ctrl.panes.iter().all(|pane| pane.entries.is_empty()));
}

#[test]
fn stale_cut_paste_is_refused_and_path_prompt_resolves_off_thread() {
    let dir = temp_dir();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let file = dir.path().join("doc.txt");
    fs::write(&file, "v1").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let idx = ctrl.pane().entries.iter().position(|e| e.name == "doc.txt").unwrap();
    ctrl.pane_mut().selected = Some(idx);
    assert!(ctrl.cut_selected());
    fs::write(dir.path().join("doc.txt.new"), "v2").unwrap();
    fs::rename(dir.path().join("doc.txt.new"), &file).unwrap();

    ctrl.begin_prompt(PromptMode::Path);
    let PromptSubmitAction::ResolvePath(resolve_job) = ctrl.submit_prompt("sub".into()) else {
        panic!("expected PathResolveJob");
    };
    let pane_job = ctrl.apply_path_resolve(resolve_job.run(false)).unwrap();
    assert!(ctrl.apply_pane_load(pane_job.run()));
    assert_eq!(ctrl.pane().location, Location::Directory(sub.clone()));

    let paste_job = paste_selection(&mut ctrl, 1).unwrap();
    let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.visible_clipboard().is_empty());
    assert!(ctrl.error.as_deref().unwrap().contains("not what was cut"));
    assert!(file.exists());
    assert!(!sub.join("doc.txt").exists());
}

#[test]
fn cut_uses_listed_identity_and_refuses_replacement_made_after_listing() {
    let dir = temp_dir();
    let sub = dir.path().join("dest");
    fs::create_dir(&sub).unwrap();
    let file = dir.path().join("draft.txt");
    fs::write(&file, "v1").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    fs::write(dir.path().join("draft.txt.tmp"), "v2").unwrap();
    fs::rename(dir.path().join("draft.txt.tmp"), &file).unwrap();

    let idx = ctrl.pane().entries.iter().position(|e| e.name == "draft.txt").unwrap();
    ctrl.pane_mut().selected = Some(idx);
    assert!(ctrl.cut_selected());

    let nav = ctrl.navigate_active(Location::Directory(sub.clone()), None);
    ctrl.apply_pane_load(nav.run());
    let paste_job = paste_selection(&mut ctrl, 1).unwrap();
    let reload = ctrl.apply_mutation_result(paste_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(ctrl.visible_clipboard().is_empty());
    assert!(ctrl.error.as_deref().unwrap().contains("not what was cut"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "v2");
    assert!(!sub.join("draft.txt").exists());
}

#[test]
fn context_menu_actions_target_captured_entry_across_in_flight_reload() {
    let dir = temp_dir();
    let file_a = dir.path().join("a.txt");
    let file_b = dir.path().join("b.txt");
    fs::write(&file_a, "a").unwrap();
    fs::write(&file_b, "b").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let idx_a = ctrl.pane().entries.iter().position(|e| e.name == "a.txt").unwrap();
    let idx_b = ctrl.pane().entries.iter().position(|e| e.name == "b.txt").unwrap();
    let entry_b = ctrl.pane().entries[idx_b].clone();
    ctrl.pane_mut().selected = Some(idx_a);

    let reload = ctrl.reload_all(None);
    ctrl.open_context_menu_for(0, idx_b, entry_b.clone(), AT);
    drain_reload(&mut ctrl, reload);

    assert_eq!(ctrl.pane().selected_entry().map(|e| e.name.as_str()), Some("b.txt"));

    ctrl.pane_mut().selected = Some(idx_a);
    let qp_job = ctrl.toggle_quick_preview().unwrap();
    assert_eq!(qp_job.entry.path, file_b);
    ctrl.dismiss_overlay();

    ctrl.copy_entry(entry_b.clone());
    assert_eq!(
        ctrl.visible_clipboard().first().map(|c| c.path.as_path()),
        Some(file_b.as_path())
    );
    assert!(ctrl.cut_entry(entry_b.clone()));
    assert_eq!(
        ctrl.visible_clipboard().first().map(|c| c.path.as_path()),
        Some(file_b.as_path())
    );

    let dup_job = ctrl.start_duplicate_entry(entry_b.clone()).unwrap();
    let after = ctrl.apply_mutation_result(dup_job.run()).unwrap();
    drain_reload(&mut ctrl, after);
    assert!(dir.path().join("b (copy).txt").exists());
    assert!(!dir.path().join("a (copy).txt").exists());
}

#[test]
fn quit_is_deferred_while_mutation_or_preference_save_is_in_flight() {
    let dir = temp_dir();
    fs::write(dir.path().join("one.txt"), "1").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    assert!(ctrl.request_quit(false));
    assert!(!ctrl.quit_requested);

    assert!(!ctrl.request_quit(true));
    assert!(ctrl.quit_requested);
    assert!(!ctrl.should_finish_quit(true));
    assert!(ctrl.should_finish_quit(false));
    ctrl.quit_requested = false;

    let dup = ctrl.start_duplicate().unwrap();
    assert!(!ctrl.request_quit(false));
    assert!(ctrl.quit_requested);
    assert!(!ctrl.should_finish_quit(false));
    assert!(
        ctrl.start_duplicate().is_none(),
        "no new mutation once quit is requested"
    );

    assert!(ctrl.apply_mutation_result(dup.run()).is_none());
    assert!(ctrl.should_finish_quit(false));
    assert!(!ctrl.should_finish_quit(true));
}

#[test]
fn returning_to_grid_does_not_decode_replaced_animated_webp_before_reprobe() {
    let dir = temp_dir();
    let pic = dir.path().join("banner.webp");

    let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
        let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
        buf.push(if animated { 0x02 } else { 0x00 });
        buf.extend_from_slice(&[0, 0, 0]);
        let wm1 = (w - 1).to_le_bytes();
        let hm1 = (h - 1).to_le_bytes();
        buf.extend_from_slice(&wm1[..3]);
        buf.extend_from_slice(&hm1[..3]);
        buf
    };

    fs::write(&pic, make_vp8x(false, 64, 64)).unwrap();
    let saved = SavedState {
        view_mode: ViewMode::Grid,
        show_inspector: false,
        ..Default::default()
    };
    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        saved,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let probe1 = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe1.run()));
    assert!(ctrl.plan_image_release().is_empty());
    assert!(ctrl.grid_thumbnails[0].contains(&pic));

    ctrl.set_view_mode(ViewMode::List);
    assert!(ctrl.sync_image_probe_job().is_none());
    let released = ctrl.plan_image_release();
    assert!(released.contains(&pic));

    wait_for_a_later_time(&pic);
    fs::write(&pic, make_vp8x(true, 64, 64)).unwrap();

    ctrl.set_view_mode(ViewMode::Grid);
    let reprobe = ctrl.sync_image_probe_job().unwrap();
    let _ = ctrl.plan_image_release();
    assert!(
        !ctrl.grid_thumbnails[0].contains(&pic),
        "unverified off-screen image must not authorize a fresh decode before revalidation"
    );
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[0]));

    assert!(ctrl.apply_image_probe_result(reprobe.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.grid_thumbnails[0].contains(&pic));
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[0]));
}

#[test]
fn the_picker_lists_the_resolved_folder_for_a_parent_of_a_link() {
    let dir = temp_dir();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("B/sub")).unwrap();
    fs::create_dir(root.join("A")).unwrap();
    std::os::unix::fs::symlink(root.join("B/sub"), root.join("A/link")).unwrap();
    fs::write(root.join("B/notes.txt"), "chosen").unwrap();
    let (mut ctrl, initial, _) = FilesController::new(
        root.clone(),
        SavedState::default(),
        root.join("A/link/.."),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(initial.open_folder());
    assert_eq!(ctrl.pane().location, Location::Directory(root.join("B")));
    assert!(
        ctrl.pane()
            .entries
            .iter()
            .any(|entry| entry.path == root.join("B/notes.txt"))
    );
}

#[test]
fn picker_path_rejects_remote_hosts_and_preserves_spaces() {
    let dir = temp_dir();
    let local = dir.path().join("report");
    let spaced = dir.path().join(" report ");
    fs::write(&local, "local").unwrap();
    fs::write(&spaced, "spaced").unwrap();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_owned(),
        SavedState::default(),
        dir.path().to_owned(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    for (text, expected) in [
        (format!("file://server{}", local.display()), None),
        (" report ".into(), Some(spaced.as_path())),
        (format!("file://localhost{}", local.display()), Some(local.as_path())),
    ] {
        ctrl.begin_prompt(PromptMode::Path);
        let PromptSubmitAction::ResolvePath(job) = ctrl.submit_prompt(text) else {
            panic!("expected path job")
        };
        let result = job.run(true);
        assert_eq!(ctrl.resolved_file(&result), expected);
        if expected.is_none() {
            assert!(ctrl.apply_path_resolve(result).is_none());
            assert!(ctrl.error.is_some());
        }
    }
}

#[test]
fn older_path_resolve_cannot_close_newer_prompt() {
    let dir = temp_dir();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let file = dir.path().join("keep.txt");
    fs::write(&file, "x").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    ctrl.begin_prompt(PromptMode::Path);
    let PromptSubmitAction::ResolvePath(resolve_job) = ctrl.submit_prompt("sub".into()) else {
        panic!("expected PathResolveJob");
    };

    let stale = resolve_job.run(false);
    ctrl.begin_prompt(PromptMode::Path);
    let PromptSubmitAction::ResolvePath(job) = ctrl.submit_prompt("keep.txt".into()) else {
        panic!("expected PathResolveJob");
    };
    let resolved = job.run(true);
    assert_eq!(ctrl.resolved_file(&resolved), Some(file.as_path()));
    ctrl.begin_prompt(PromptMode::Rename(file.clone()));
    assert!(ctrl.resolved_file(&resolved).is_none());
    assert!(ctrl.apply_path_resolve(stale).is_none());
    assert_eq!(ctrl.prompt, Some(PromptMode::Rename(file)));
    assert_eq!(ctrl.pane().location, Location::Directory(dir.path().to_path_buf()));
}

#[test]
fn mutation_prefer_select_only_applies_to_originating_pane_and_directory() {
    let dir = temp_dir();
    let dir_a = dir.path().join("a");
    let dir_b = dir.path().join("b");
    fs::create_dir(&dir_a).unwrap();
    fs::create_dir(&dir_b).unwrap();
    fs::write(dir_b.join("first.txt"), "1").unwrap();
    fs::write(dir_b.join("second.txt"), "2").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir_a.clone(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let split_job = ctrl.toggle_split().unwrap();
    ctrl.apply_pane_load(split_job.run());
    let nav_b = ctrl.navigate_active(Location::Directory(dir_b.clone()), None);
    ctrl.apply_pane_load(nav_b.run());
    let second_idx = ctrl.pane().entries.iter().position(|e| e.name == "second.txt").unwrap();
    ctrl.pane_mut().selected = Some(second_idx);

    ctrl.activate_pane(0);
    ctrl.begin_prompt(PromptMode::NewFolder(dir_a.clone()));
    let PromptSubmitAction::Mutation(mk_job) = ctrl.submit_prompt("created".into()) else {
        panic!("expected NewFolder mutation");
    };
    ctrl.activate_pane(1);

    let reload = ctrl.apply_mutation_result(mk_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);

    assert_eq!(
        ctrl.panes[1].selected_entry().map(|e| e.name.as_str()),
        Some("second.txt")
    );
    assert_eq!(ctrl.panes[0].selected_entry().map(|e| e.name.as_str()), Some("created"));
}

#[test]
fn over_budget_grid_image_replaced_with_animated_webp_revalidates_before_quick_preview() {
    let dir = temp_dir();
    let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
        let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
        buf.push(if animated { 0x02 } else { 0x00 });
        buf.extend_from_slice(&[0, 0, 0]);
        let wm1 = (w - 1).to_le_bytes();
        let hm1 = (h - 1).to_le_bytes();
        buf.extend_from_slice(&wm1[..3]);
        buf.extend_from_slice(&hm1[..3]);
        buf
    };

    let first = dir.path().join("01_first.webp");
    let second = dir.path().join("02_second.webp");
    fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
    fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

    let saved = SavedState {
        view_mode: ViewMode::Grid,
        show_inspector: false,
        ..Default::default()
    };
    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        saved,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let probe = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe.run()));
    assert!(ctrl.plan_image_release().is_empty());
    assert!(ctrl.grid_thumbnails[0].contains(&first));
    assert!(!ctrl.grid_thumbnails[0].contains(&second));

    wait_for_a_later_time(&second);
    fs::write(&second, make_vp8x(true, 64, 64)).unwrap();

    let second_idx = ctrl.pane().entries.iter().position(|e| e.path == second).unwrap();
    ctrl.pane_mut().selected = Some(second_idx);
    assert!(ctrl.toggle_quick_preview().is_none());
    let reprobe = ctrl
        .sync_image_probe_job()
        .expect("off-budget image must be re-probed before Quick Preview decodes it");
    let _ = ctrl.plan_image_release();
    assert!(
        !ctrl.can_preview_image(&ctrl.pane().entries[second_idx]),
        "must not authorize fresh decode of unverified replacement before re-probe completes"
    );

    assert!(ctrl.apply_image_probe_result(reprobe.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));
}

#[test]
fn showing_a_hidden_file_selects_it_without_revealing_other_hidden_items() {
    let dir = temp_dir();
    let path = dir.path().join(".app.desktop");
    fs::write(&path, "entry").unwrap();
    fs::write(dir.path().join(".other"), "private").unwrap();
    let launcher = MockLauncher::ok();
    let (mut controller, init, _) = FilesController::new(
        dir.path().to_owned(),
        SavedState::default(),
        path.clone(),
        launcher.clone(),
    );
    assert!(controller.apply_initial_open(init.run()).0);
    assert_eq!(controller.pane().selected_entry().map(|e| &e.path), Some(&path));
    assert_eq!(controller.pane().entries.len(), 1);
    assert!(!controller.saved.show_hidden);
    assert!(launcher.calls().is_empty());
}

#[test]
fn refresh_before_initial_open_finishes_does_not_break_file_argument_startup() {
    let dir = temp_dir();
    let file = dir.path().join("target.txt");
    fs::write(&file, "hello").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        file.clone(),
        MockLauncher::ok(),
    );

    let reload = ctrl.reload_all(None);
    assert!(
        reload.pane_jobs.is_empty(),
        "refresh must not supersede startup's InitialOpenJob with a raw directory read"
    );
    drain_reload(&mut ctrl, reload);

    let (changed, follow_up) = ctrl.apply_initial_open(init.run());
    assert!(changed);
    assert!(follow_up.is_none());
    assert_eq!(ctrl.pane().location, Location::Directory(dir.path().to_path_buf()));
    assert_eq!(
        ctrl.pane().selected_entry().map(|e| e.path.as_path()),
        Some(file.as_path())
    );
    assert_eq!(ctrl.pane().error, None);

    let other = dir.path().join("other.txt");
    let hidden = dir.path().join(".secret.txt");
    fs::write(&other, "other").unwrap();
    fs::write(&hidden, "shh").unwrap();
    let (mut ctrl2, init2, _sidebar2) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        file.clone(),
        MockLauncher::ok(),
    );
    let (_saved, toggle_batch) = ctrl2.toggle_hidden();
    assert!(toggle_batch.pane_jobs.is_empty());
    let (changed2, follow_up2) = ctrl2.apply_initial_open(init2.run());
    assert!(changed2);
    let reload_job = follow_up2.expect("toggling hidden during startup must queue follow-up reload");
    let other_idx = ctrl2.pane().entries.iter().position(|e| e.path == other).unwrap();
    ctrl2.pane_mut().selected = Some(other_idx);
    assert!(ctrl2.apply_pane_load(reload_job.run()));
    assert!(
        ctrl2.pane().entries.iter().any(|e| e.name == ".secret.txt"),
        "follow-up reload must show hidden files enabled during startup"
    );
    assert_eq!(
        ctrl2.pane().selected_entry().map(|e| e.path.as_path()),
        Some(other.as_path()),
        "follow-up startup reload must preserve user selection changes made while reloading"
    );
}

#[test]
fn mutation_in_search_results_keeps_selection_on_renamed_item() {
    let dir = temp_dir();
    let nested = dir.path().join("sub");
    fs::create_dir(&nested).unwrap();
    let file = nested.join("report-old.txt");
    fs::write(&file, "data").unwrap();
    fs::write(nested.join("report-aaa.txt"), "other").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let search_job = ctrl.navigate_active(
        Location::Search {
            root: dir.path().to_path_buf(),
            query: "report".into(),
        },
        None,
    );
    assert!(ctrl.apply_pane_load(search_job.run()));
    ctrl.begin_prompt(PromptMode::Rename(file));
    let PromptSubmitAction::Mutation(rename_job) = ctrl.submit_prompt("report-new.txt".into()) else {
        panic!("expected Rename mutation");
    };
    let reload = ctrl.apply_mutation_result(rename_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);

    assert_eq!(
        ctrl.pane().selected_entry().map(|e| e.name.as_str()),
        Some("report-new.txt")
    );
}

#[test]
fn permanent_delete_refuses_replacement_item_with_different_identity() {
    let dir = temp_dir();
    let target = dir.path().join("important.txt");
    fs::write(&target, "original").unwrap();

    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        SavedState::default(),
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());
    let listed_entry = ctrl.pane().selected_entry().unwrap().clone();

    ctrl.show_confirm_delete(listed_entry.clone());
    let del_job = ctrl.start_delete_permanent(listed_entry).unwrap();
    fs::write(dir.path().join("important.txt.tmp"), "replacement").unwrap();
    fs::rename(dir.path().join("important.txt.tmp"), &target).unwrap();

    let reload = ctrl.apply_mutation_result(del_job.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(
        ctrl.error.as_deref().unwrap().contains("nothing was deleted"),
        "permanent delete must refuse an item replaced since listing"
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), "replacement");
}

#[test]
fn inspector_revalidates_over_budget_grid_image_on_context_menu_and_pane_switch() {
    let dir = temp_dir();
    let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
        let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
        buf.push(if animated { 0x02 } else { 0x00 });
        buf.extend_from_slice(&[0, 0, 0]);
        let wm1 = (w - 1).to_le_bytes();
        let hm1 = (h - 1).to_le_bytes();
        buf.extend_from_slice(&wm1[..3]);
        buf.extend_from_slice(&hm1[..3]);
        buf
    };

    let first = dir.path().join("01_first.webp");
    let second = dir.path().join("02_second.webp");
    fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
    fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

    let saved = SavedState {
        view_mode: ViewMode::Grid,
        show_inspector: true,
        ..Default::default()
    };
    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        saved,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let probe = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe.run()));
    let _ = ctrl.plan_image_release();
    assert!(ctrl.grid_thumbnails[0].contains(&first));
    assert!(!ctrl.grid_thumbnails[0].contains(&second));

    wait_for_a_later_time(&second);
    fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
    let second_idx = ctrl.pane().entries.iter().position(|e| e.path == second).unwrap();
    let second_entry = ctrl.pane().entries[second_idx].clone();
    ctrl.open_context_menu_for(0, second_idx, second_entry, AT);
    let reprobe = ctrl
        .sync_image_probe_job()
        .expect("right-clicking over-budget Grid tile must trigger re-probe for Inspector");
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));
    assert!(ctrl.apply_image_probe_result(reprobe.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.can_preview_image(&ctrl.pane().entries[second_idx]));

    wait_for_a_later_time(&second);
    fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();
    let reload = ctrl.reload_all(None);
    drain_reload(&mut ctrl, reload);
    let split_job = ctrl.toggle_split().unwrap();
    ctrl.apply_pane_load(split_job.run());
    ctrl.panes[0].selected = Some(0);
    ctrl.panes[1].selected = Some(second_idx);
    ctrl.activate_pane(0);
    let probe2 = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe2.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.grid_thumbnails[1].contains(&second));

    wait_for_a_later_time(&second);
    fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
    ctrl.activate_pane(1);
    let reprobe2 = ctrl
        .sync_image_probe_job()
        .expect("switching to split pane with off-budget Grid image selected must trigger re-probe");
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.can_preview_image(&ctrl.panes[1].entries[second_idx]));
    assert!(ctrl.apply_image_probe_result(reprobe2.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.can_preview_image(&ctrl.panes[1].entries[second_idx]));
}

#[test]
fn split_pane_search_revalidates_over_budget_grid_image_before_decoding_thumbnail() {
    let dir = temp_dir();
    let make_vp8x = |animated: bool, w: u32, h: u32| -> Vec<u8> {
        let mut buf = Vec::from(&b"RIFF\x18\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00"[..]);
        buf.push(if animated { 0x02 } else { 0x00 });
        buf.extend_from_slice(&[0, 0, 0]);
        let wm1 = (w - 1).to_le_bytes();
        let hm1 = (h - 1).to_le_bytes();
        buf.extend_from_slice(&wm1[..3]);
        buf.extend_from_slice(&hm1[..3]);
        buf
    };

    let first = dir.path().join("01_first.webp");
    let second = dir.path().join("02_second.webp");
    fs::write(&first, make_vp8x(false, 6000, 6000)).unwrap();
    fs::write(&second, make_vp8x(false, 6000, 6000)).unwrap();

    let saved = SavedState {
        view_mode: ViewMode::Grid,
        show_inspector: false,
        ..Default::default()
    };
    let (mut ctrl, init, _sidebar) = FilesController::new(
        dir.path().to_path_buf(),
        saved,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    ctrl.apply_initial_open(init.run());

    let probe = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(probe.run()));
    let _ = ctrl.plan_image_release();
    assert!(ctrl.grid_thumbnails[0].contains(&first));
    assert!(!ctrl.grid_thumbnails[0].contains(&second));

    wait_for_a_later_time(&second);
    fs::write(&second, make_vp8x(true, 64, 64)).unwrap();
    let split_job = ctrl.toggle_split().unwrap();
    ctrl.apply_pane_load(split_job.run());
    let search_job = ctrl.navigate_active(
        Location::Search {
            root: dir.path().to_path_buf(),
            query: "second".into(),
        },
        None,
    );
    assert!(ctrl.apply_pane_load(search_job.run()));

    let reprobe = ctrl
        .sync_image_probe_job()
        .expect("off-screen image newly loaded in pane 1 must be re-probed");
    let _ = ctrl.plan_image_release();
    assert!(
        !ctrl.grid_thumbnails[1].contains(&second),
        "stale verification from pane 0 must not authorize a fresh Grid decode in pane 1"
    );

    assert!(ctrl.apply_image_probe_result(reprobe.run()));
    let _ = ctrl.plan_image_release();
    assert!(!ctrl.grid_thumbnails[1].contains(&second));
}

#[test]
fn blocked_or_oversized_pin_state_surfaces_error_and_unpin_clears_stale_error() {
    let dir = temp_dir();

    let blocked_state = SavedState {
        persist_blocked: true,
        ..Default::default()
    };
    let (mut blocked_ctrl, _, _) = FilesController::new(
        dir.path().to_path_buf(),
        blocked_state,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    assert!(blocked_ctrl.error.is_some());
    assert!(
        blocked_ctrl
            .toggle_pin_current(Some(dir.path().to_path_buf()))
            .is_none()
    );
    assert!(blocked_ctrl.saved.pinned.is_empty());
    assert!(blocked_ctrl.status.is_none());

    let mut full_state = SavedState::default();
    for i in 0..3 {
        full_state
            .pinned
            .push(PathBuf::from(format!("/home/crowbar/projects/pinned-folder-{i:05}")));
    }
    let first_pin = full_state.pinned[0].clone();
    let (mut ctrl, _, _) = FilesController::new(
        dir.path().to_path_buf(),
        full_state,
        dir.path().to_path_buf(),
        MockLauncher::ok(),
    );
    assert!(ctrl.error.is_none());
    let huge = PathBuf::from(format!("/home/crowbar/{}", "a".repeat(256 * 1024)));
    assert!(ctrl.toggle_pin_current(Some(huge)).is_none());
    assert!(ctrl.error.is_some());
    assert!(ctrl.status.is_none());

    assert!(ctrl.toggle_pin_current(Some(first_pin)).is_some());
    assert!(
        ctrl.error.is_none(),
        "successful unpin must clear prior pin-limit error"
    );
    assert!(ctrl.status.as_deref().is_some_and(|s| s.starts_with("Unpinned")));
}

fn picture_browser() -> (
    tempfile::TempDir,
    FilesController,
    crowbar_actions::appearance::AppearancePaths,
) {
    let dir = temp_dir();
    let gallery = dir.path().join("photos");
    fs::create_dir(&gallery).unwrap();
    image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255]))
        .save(gallery.join("lake.png"))
        .unwrap();
    let saved = SavedState {
        show_inspector: true,
        ..Default::default()
    };
    let (mut ctrl, startup, _) = FilesController::new(dir.path().to_owned(), saved, gallery, MockLauncher::ok());
    ctrl.apply_initial_open(startup.run());
    ctrl.pane_mut().selected = Some(0);
    let paths =
        crowbar_actions::appearance::AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("themes"));
    (dir, ctrl, paths)
}

#[test]
fn wallpaper_requires_a_verified_single_image_outside_a_picker_or_trash() {
    let (_dir, mut ctrl, paths) = picture_browser();
    let source = Some(paths.theme_store().display_appearance().unwrap().wallpaper_status());
    assert!(ctrl.wallpaper_job(source, false, false).is_none());
    let job = ctrl.sync_image_probe_job().unwrap();
    assert!(ctrl.apply_image_probe_result(job.run()));
    assert!(ctrl.wallpaper_job(source, false, false).is_some());
    assert!(ctrl.wallpaper_job(source, true, false).is_none());
    assert!(ctrl.wallpaper_job(None, false, false).is_none());
    assert!(ctrl.wallpaper_job(source, false, true).is_none());
    ctrl.active_operation = Some("Moving…");
    assert!(ctrl.wallpaper_job(source, false, false).is_none());
    ctrl.active_operation = None;
    ctrl.pane_mut().location = Location::Trash;
    assert!(ctrl.wallpaper_job(source, false, false).is_none());
    let pinned = crowbar_theme::wallpaper::Status {
        revision: 5,
        origin: Some(crowbar_theme::wallpaper::Origin::Personal),
        keep: true,
        ..Default::default()
    };
    assert!(ctrl.wallpaper_job(Some(pinned), true, false).is_none());
    assert!(ctrl.wallpaper_job(Some(pinned), true, true).is_none());
}

#[test]
fn wallpaper_cannot_pin_different_pixels_after_an_in_place_edit_or_replacement() {
    for replace in [false, true] {
        let (dir, mut ctrl, paths) = picture_browser();
        let job = ctrl.sync_image_probe_job().unwrap();
        ctrl.apply_image_probe_result(job.run());
        let before = paths.theme_store().display_appearance().unwrap();
        let request = ctrl
            .wallpaper_job(Some(before.wallpaper_status()), false, false)
            .unwrap();
        let path = ctrl.pane().selected_entry().unwrap().path.clone();
        wait_for_a_later_time(&path);
        if replace {
            fs::rename(&path, dir.path().join("old.png")).unwrap();
        }
        image::RgbaImage::new(4, 7).save(&path).unwrap();
        assert!(request.run_in(&paths).is_err());
        assert_eq!(paths.theme_store().display_appearance().unwrap(), before);
    }
}

#[test]
fn wallpaper_actions_use_the_shown_revision_and_follow_even_after_the_file_disappears() {
    let (_dir, mut ctrl, paths) = picture_browser();
    let job = ctrl.sync_image_probe_job().unwrap();
    ctrl.apply_image_probe_result(job.run());
    let store = paths.theme_store();
    let initial = Some(store.display_appearance().unwrap().wallpaper_status());
    let pin = ctrl.wallpaper_job(initial, false, false).unwrap();
    let stale = ctrl.wallpaper_job(initial, false, false).unwrap();
    pin.run_in(&paths).unwrap();
    let pinned = store.display_appearance().unwrap();
    assert!(pinned.wallpaper_pinned());
    let bytes = pinned.wallpaper_bytes(&store).unwrap().unwrap();
    assert_eq!(
        crowbar_theme::wallpaper::decode(&bytes).unwrap().1,
        [10, 20, 30, 255].repeat(2)
    );
    assert!(stale.run_in(&paths).is_err());
    fs::remove_file(&ctrl.pane().selected_entry().unwrap().path).unwrap();
    let shown = Some(pinned.wallpaper_status());
    assert!(ctrl.wallpaper_job(shown, false, false).unwrap().run_in(&paths).is_err());
    assert_eq!(store.display_appearance().unwrap(), pinned);
    ctrl.wallpaper_job(shown, true, false).unwrap().run_in(&paths).unwrap();
    let back = store.display_appearance().unwrap();
    assert!(!back.wallpaper_pinned());
    assert_eq!(back.background(), Some("signal-feather.png"));
}

#[test]
fn a_wallpaper_request_belongs_to_one_selected_picture_and_revision() {
    let (dir, mut ctrl, paths) = picture_browser();
    let gallery = dir.path().join("photos");
    fs::copy(gallery.join("lake.png"), gallery.join("river.png")).unwrap();
    std::os::unix::fs::symlink("lake.png", gallery.join("stream.png")).unwrap();
    let batch = ctrl.reload_all(Some(gallery.join("lake.png")));
    drain_reload(&mut ctrl, batch);
    let source = paths.theme_store().display_appearance().unwrap().wallpaper_status();
    let job = ctrl.sync_image_probe_job().unwrap();
    ctrl.apply_image_probe_result(job.run());
    let shown = ctrl.wallpaper_job(Some(source), false, false).unwrap();
    let mut updated = source;
    updated.revision += 1;
    assert!(ctrl.wallpaper_job(Some(updated), false, false).as_ref() != Some(&shown));
    ctrl.pane_mut().select(1, false, true);
    assert_eq!(ctrl.pane().selected_entries().len(), 2);
    let job = ctrl.sync_image_probe_job().unwrap();
    ctrl.apply_image_probe_result(job.run());
    assert!(ctrl.wallpaper_job(Some(source), false, false).is_none());
    ctrl.pane_mut().select(1, false, false);
    assert!(ctrl.wallpaper_job(Some(source), false, false).unwrap() != shown);
    ctrl.pane_mut().select(2, false, false);
    assert!(ctrl.pane().selected_entry().unwrap().is_symlink);
    assert!(ctrl.wallpaper_job(Some(source), false, false).is_none());
    assert!(paths.theme_store().saved_appearance().unwrap().is_none());
}

#[test]
fn create_theme_uses_one_local_picture_even_without_a_wallpaper_or_preview() {
    let (dir, mut ctrl, paths) = picture_browser();
    let path = ctrl.pane().selected_entry().unwrap().path.clone();
    let request = ctrl.theme_picture(false).unwrap().launch_args().unwrap();
    assert_eq!(request.id, "com.crowbaros.ThemeStudio.desktop");
    assert_eq!(request.files, [path.to_str().unwrap()]);
    assert!(request.link.is_none() && request.start_for.is_none());
    assert!(ctrl.theme_picture(true).is_none());
    let mut other = ctrl.pane().entries[0].clone();
    other.path = dir.path().join("two.png");
    ctrl.pane_mut().entries.push(other);
    ctrl.pane_mut().select(0, false, false);
    ctrl.pane_mut().select(1, false, true);
    assert!(ctrl.theme_picture(false).is_none());
    ctrl.pane_mut().select(0, false, false);
    ctrl.active_operation = Some("Moving…");
    assert!(ctrl.theme_picture(false).is_none());
    ctrl.active_operation = None;
    ctrl.pane_mut().loading = true;
    assert!(ctrl.theme_picture(false).is_none());
    ctrl.pane_mut().loading = false;
    ctrl.pane_mut().entries[0].is_symlink = true;
    assert!(ctrl.theme_picture(false).is_none());
    ctrl.pane_mut().entries[0].is_symlink = false;
    ctrl.pane_mut().location = Location::Trash;
    assert!(ctrl.theme_picture(false).is_none());
    assert!(!paths.theme_store().active_path().exists());
}

#[test]
fn creating_a_theme_rechecks_the_picture_from_the_menu_before_launch() {
    for replace in [true, false] {
        let (dir, mut ctrl, _) = picture_browser();
        let original = ctrl.pane().selected_entry().unwrap().clone();
        ctrl.show_context_menu(original.clone(), AT);
        let menu = ctrl.theme_picture(false).unwrap();
        wait_for_a_later_time(&original.path);
        if replace {
            fs::rename(&original.path, dir.path().join("old.png")).unwrap();
        }
        image::RgbaImage::new(7, 5).save(&original.path).unwrap();
        assert!(menu.launch_args().is_err());
    }
}

#[test]
fn the_theme_job_uses_the_launcher_and_reports_a_refusal_without_changing_the_selection() {
    let (_dir, mut ctrl, _) = picture_browser();
    let selected = ctrl.pane().single_selection().unwrap().clone();
    let mock = MockLauncher::failing("Could not open Theme Studio.");
    ctrl.launcher = mock.clone();
    ctrl.show_context_menu(selected.clone(), AT);
    let picture = ctrl.theme_picture(false).unwrap();
    let job = ctrl.create_theme(picture);
    assert!(ctrl.overlay.is_none() && mock.calls().is_empty());
    ctrl.apply_launch_result(job.run());
    assert_eq!(
        mock.calls(),
        [LaunchCall::Theme(
            "com.crowbaros.ThemeStudio.desktop".into(),
            vec![selected.path.to_str().unwrap().into()]
        )]
    );
    assert_eq!(ctrl.error.as_deref(), Some("Could not open Theme Studio."));
    assert_eq!(ctrl.pane().single_selection(), Some(&selected));
}

#[test]
fn a_files_quote_names_the_selected_paths_without_opening_or_copying_content() {
    use crowbar_ui::quote::QuoteRequest;

    let dir = temp_dir();
    let first = dir.path().join("chapter.txt");
    let second = dir.path().join("notes.txt");
    fs::write(&first, "Private chapter").unwrap();
    fs::write(&second, "Private notes").unwrap();
    let launcher = MockLauncher::ok();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_owned(),
        SavedState::default(),
        dir.path().to_owned(),
        launcher.clone(),
    );
    assert!(ctrl.quote().is_err());
    assert!(ctrl.apply_initial_open(init.run()).0);
    let entry = ctrl.pane().entries[1].clone();
    ctrl.open_context_menu_for(0, 1, entry, AT);
    let QuoteRequest::Submit {
        text, images, metadata, ..
    } = ctrl.quote().unwrap();
    assert_eq!(text.as_deref(), second.to_str());
    assert_eq!(metadata.file_path, text);
    assert_eq!(metadata.app.as_deref(), Some("com.crowbaros.Files"));
    assert!(images.is_empty());
    ctrl.dismiss_overlay();
    ctrl.pane_mut().select(0, false, false);
    ctrl.pane_mut().select(1, false, true);
    let QuoteRequest::Submit { text, metadata, .. } = ctrl.quote().unwrap();
    assert_eq!(text.unwrap(), format!("{}\n{}", first.display(), second.display()));
    assert_eq!(metadata.file_path, None);
    ctrl.show_folder_menu(AT, false);
    let QuoteRequest::Submit { text, metadata, .. } = ctrl.quote_folder().unwrap();
    assert_eq!(text.as_deref(), dir.path().to_str());
    assert_eq!(metadata.file_path, text);
    assert!(launcher.calls().is_empty() && ctrl.visible_clipboard().is_empty());
}

#[test]
fn a_paste_goes_to_the_folder_of_the_active_pane() {
    let dir = temp_dir();
    let folders = ["Left", "Right"].map(|name| dir.path().join(name));
    for folder in &folders {
        fs::create_dir(folder).unwrap();
    }
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_owned(),
        SavedState::default(),
        dir.path().to_owned(),
        MockLauncher::ok(),
    );
    assert!(ctrl.apply_initial_open(init.run()).0);
    ctrl.pane_mut().selected = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt");
    assert!(ctrl.copy_selected());
    let split = ctrl.toggle_split().unwrap();
    ctrl.apply_pane_load(split.run());
    for (pane, folder) in folders.iter().enumerate() {
        ctrl.active_pane = pane;
        let nav = ctrl.navigate_active(Location::Directory(folder.clone()), None);
        ctrl.apply_pane_load(nav.run());
    }
    for (pane, holding) in [(1, [0, 1]), (0, [1, 1])] {
        ctrl.active_pane = pane;
        let paste = paste_selection(&mut ctrl, 0).unwrap();
        let reload = ctrl.apply_mutation_result(paste.run()).unwrap();
        drain_reload(&mut ctrl, reload);
        let found = folders.each_ref().map(|f| fs::read_dir(f).unwrap().count());
        assert_eq!(found, holding, "pane {pane}");
    }
}

#[test]
fn pasting_a_finished_or_dismissed_cut_says_why_nothing_moved() {
    let dir = temp_dir();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (mut ctrl, init, _) = FilesController::new(
        dir.path().to_owned(),
        SavedState::default(),
        dir.path().to_owned(),
        MockLauncher::ok(),
    );
    assert!(ctrl.apply_initial_open(init.run()).0);
    ctrl.pane_mut().selected = ctrl.pane().entries.iter().position(|e| e.name == "notes.txt");
    let refused = |ctrl: &mut FilesController| {
        assert!(paste_selection(ctrl, 0).is_none());
        assert_eq!(
            ctrl.error.as_deref(),
            Some("These files are no longer cut. Cut them again to move them.")
        );
    };
    assert!(ctrl.cut_selected());
    ctrl.dismiss_notice();
    refused(&mut ctrl);
    assert!(ctrl.cut_selected());
    let nav = ctrl.navigate_active(Location::Directory(dest.clone()), None);
    ctrl.apply_pane_load(nav.run());
    let paste = paste_selection(&mut ctrl, 0).unwrap();
    let reload = ctrl.apply_mutation_result(paste.run()).unwrap();
    drain_reload(&mut ctrl, reload);
    assert!(dest.join("notes.txt").exists());
    refused(&mut ctrl);
}
