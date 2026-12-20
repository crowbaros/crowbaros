// SPDX-License-Identifier: MIT

use crate::app::*;
use crowbar_fs::FileTarget;

struct Removed {
    entry: FileTarget,
    original: PathBuf,
    indices: Vec<usize>,
    from_grid: bool,
}

pub(crate) struct Trash {
    pub(in crate::app) root: Result<PathBuf, String>,
    undo: Option<Removed>,
}

impl Default for Trash {
    fn default() -> Self {
        Self {
            root: crowbar_fs::trash::trash_root(),
            undo: None,
        }
    }
}

impl Trash {
    pub(in crate::app) fn clear(&mut self) {
        self.undo = None;
    }
    pub(crate) fn can_undo(&self) -> bool {
        self.undo.is_some()
    }
}

fn move_file(path: &Path, expected: FileTarget, root: &Path) -> Result<FileTarget, String> {
    let target = FileTarget::inspect(path).map_err(|e| e.to_string())?;
    if !target.exists() || expected != target {
        return Err("The file changed. Reopen it before moving it to Trash.".into());
    }
    let trashed = crowbar_fs::trash::move_file_to_trash_in(&target, root)?;
    FileTarget::inspect(&trashed).map_err(|e| format!("Moved to Trash. Restore it in Files. {e}"))
}

impl Viewer {
    pub(crate) fn delete_current(&mut self, cx: &mut Context<Self>) {
        if !self.can_change_file() {
            return;
        }
        let index = if self.grid.visible {
            self.collection.selected
        } else if let Some(i) = self.collection.current {
            i
        } else {
            return;
        };
        let Some(path) = self.collection.paths.get(index).cloned() else {
            return;
        };
        let deleting_document = self.path.as_ref() == Some(&path);
        let expected = if self.grid.visible {
            self.grid.target(index)
        } else {
            self.target.as_ref()
        };
        let Some(target) = expected.cloned() else {
            self.report(
                "Wait for the preview or open a regular file before moving it to Trash.",
                cx,
            );
            cx.notify();
            return;
        };
        let original = target.path().to_owned();
        let root = self.trash.root.clone();
        self.busy = true;
        self.status = "Moving to Trash…".into();
        let task = cx
            .background_executor()
            .spawn(async move { move_file(&path, target, &root?) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Err(e) => s.report(e, cx),
                    Ok(entry) => {
                        let indices = s.collection.remove(index);
                        s.trash.undo = Some(Removed {
                            entry,
                            original,
                            indices,
                            from_grid: s.grid.visible,
                        });
                        s.reset_tiles();
                        let status = "Moved to Trash · Ctrl+Z to undo".to_string();
                        if s.grid.visible {
                            if deleting_document {
                                s.clear_document();
                                s.collection.current = None;
                            }
                            s.status = status;
                            s.reveal_tile();
                        } else {
                            s.open_after_mutation(status, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if !self.can_change_file() {
            return;
        }
        let Some(removed) = &self.trash.undo else {
            return;
        };
        let entry = removed.entry.clone();
        let original = removed.original.clone();
        let root = self.trash.root.clone();
        self.busy = true;
        self.status = "Restoring…".into();
        let task = cx
            .background_executor()
            .spawn(async move { crowbar_fs::trash::undo_move_in(&entry, &root?, &original) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Err(e) => s.report(e, cx),
                    Ok(path) => {
                        let Some(removed) = s.trash.undo.take() else {
                            return;
                        };
                        s.collection.restore(&removed.indices, path);
                        s.reset_tiles();
                        let status = "Restored from Trash.".to_string();
                        if s.grid.visible && (removed.from_grid || s.collection.paths.len() > removed.indices.len()) {
                            s.status = status;
                            s.reveal_tile();
                        } else {
                            s.collection.select(s.collection.selected);
                            s.open_after_mutation(status, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[gpui::test]
    fn a_broken_first_clip_keeps_the_rest_of_the_playlist_reachable(cx: &mut gpui::TestAppContext) {
        if !crate::media_view::tests::in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.mp4");
        let picture = dir.path().join("poster.png");
        fs::write(&broken, b"corrupt").unwrap();
        image::RgbaImage::new(4, 4).save(&picture).unwrap();
        cx.update(init);
        let paths = [broken, picture.clone()];
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(paths.clone(), w, cx));
        let start = std::time::Instant::now();
        loop {
            win.run_until_parked();
            if win.update(|_, cx| !viewer.read(cx).busy) {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(15));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        win.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.grid.visible, "{}", s.status);
            assert_eq!(s.collection.paths.as_slice(), paths);
            assert!(s.collection.current.is_none() && s.target.is_none());
        });
        win.simulate_keystrokes("right enter");
        win.run_until_parked();
        win.update(|_, cx| assert_eq!(viewer.read(cx).path.as_ref(), Some(&picture)));
    }

    #[gpui::test]
    fn a_failed_media_open_leaves_the_displayed_file_selected_and_a_playable_clip_can_be_trashed(
        cx: &mut gpui::TestAppContext,
    ) {
        if !crate::media_view::tests::in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("poster.png");
        image::RgbaImage::new(8, 4).save(&image).unwrap();
        let broken = dir.path().join("invalid.mp4");
        fs::write(&broken, b"unreadable").unwrap();
        let clip = media::tests::fixture(dir.path(), "mp4");
        let paths = vec![image.clone(), broken.clone(), clip.clone(), image.clone()];
        let trash = dir.path().join("Trash");
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(paths, w, cx));
        cx.run_until_parked();
        cx.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(trash.clone())));
        for index in [1, 2] {
            cx.update(|_, cx| viewer.update(cx, |s, cx| s.open_tile(index, cx)));
            let start = std::time::Instant::now();
            loop {
                cx.run_until_parked();
                if cx.update(|_, cx| !viewer.read(cx).busy) {
                    break;
                }
                assert!(start.elapsed() < std::time::Duration::from_secs(15));
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            cx.update(|_, cx| {
                let s = viewer.read(cx);
                let expected = if index == 1 { &image } else { &clip };
                assert_eq!(s.path.as_ref(), Some(expected), "{}", s.status);
                assert_eq!(&s.collection.paths[s.collection.current.unwrap()], expected);
                assert_eq!(s.target.as_ref().unwrap().path(), expected);
            });
        }
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        assert!(!clip.exists());
        assert!(trash.join("files/a clip.mp4").exists());
        assert!(image.exists() && broken.exists());
    }

    #[gpui::test]
    fn a_playback_failure_keeps_a_frozen_edit_but_leaves_no_delete_target(cx: &mut gpui::TestAppContext) {
        if !crate::media_view::tests::in_player_session() {
            return;
        }
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let clip = media::tests::fixture(dir.path(), "mp4");
        let copy = dir.path().join("frame.png");
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(clip.clone()), w, cx));
        let start = std::time::Instant::now();
        loop {
            win.run_until_parked();
            if win.update(|_, cx| !viewer.read(cx).busy) {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(15));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        win.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(dir.path().join("Trash"))));
        win.simulate_keystrokes("ctrl-e");
        win.run_until_parked();
        win.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                assert!(s.markup.is_some(), "{}", s.status);
                s.playback_failed("Playback stopped.".into(), cx);
                assert!(s.target.is_none() && s.collection.current.is_none() && s.path.is_none());
            });
        });
        win.simulate_keystrokes("ctrl-s");
        win.run_until_parked();
        assert!(win.did_prompt_for_new_path());
        win.simulate_new_path_selection(|_| Some(copy.clone()));
        win.run_until_parked();
        assert_eq!(image::image_dimensions(&copy).unwrap(), (96, 64));
        win.simulate_keystrokes("escape delete");
        win.run_until_parked();
        assert!(clip.exists());
    }

    #[gpui::test]
    fn ordered_playlist_trash_advance_and_restore_do_not_overwrite(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["z.png", "a.png", "m.png"].map(|name| dir.path().join(name));
        for path in &paths {
            image::RgbaImage::new(8, 4).save(path).unwrap();
        }
        let trash = dir.path().join("Trash");
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(paths.clone(), w, cx));
        cx.run_until_parked();
        cx.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(trash.clone())));
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(viewer.read(cx).path.as_ref(), Some(&paths[1])));
        cx.update(|w, cx| {
            viewer.update(cx, |s, cx| {
                s.delete_current(cx);
                assert!(s.busy);
                s.show_shortcuts(w, cx);
            });
        });
        cx.run_until_parked();
        assert!(!paths[1].exists());
        assert!(trash.join("files/a.png").exists());
        cx.update(|_, cx| assert_eq!(viewer.read(cx).path.as_ref(), Some(&paths[2])));
        fs::write(&paths[1], b"another file").unwrap();
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert_eq!(fs::read(&paths[1]).unwrap(), b"another file");
        assert!(!trash.join("files/a.png").exists());
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert_eq!(s.path, Some(dir.path().join("a (copy).png")));
            assert_eq!(s.position(), Some((1, 3)));
        });
        cx.simulate_keystrokes("ctrl-m home");
        cx.run_until_parked();
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        assert!(!paths[0].exists());
        assert!(dir.path().join("a (copy).png").exists());
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(paths[0].exists());
    }

    #[gpui::test]
    fn a_failed_open_preserves_the_folder_that_owns_undo(cx: &mut gpui::TestAppContext) {
        cx.update(init);
        for from_picture in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let paths = ["a.png", "b.png", "c.png"].map(|name| dir.path().join(name));
            for path in &paths {
                image::RgbaImage::new(4, 4).save(path).unwrap();
            }
            let original = fs::read(&paths[2]).unwrap();
            let elsewhere = tempfile::tempdir().unwrap();
            let broken = elsewhere.path().join("broken.png");
            fs::write(&broken, b"corrupt").unwrap();
            let start = if from_picture {
                paths[2].clone()
            } else {
                dir.path().to_owned()
            };
            let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(start), w, cx));
            win.run_until_parked();
            win.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(dir.path().join("Trash"))));
            if from_picture {
                win.simulate_keystrokes("ctrl-m");
                win.run_until_parked();
            }
            win.simulate_keystrokes("end delete");
            win.run_until_parked();
            assert!(!paths[2].exists());
            win.simulate_keystrokes("escape ctrl-o");
            win.simulate_path_prompt_response(|_| Some(vec![broken]));
            win.run_until_parked();
            win.update(|_, cx| assert!(viewer.read(cx).status.contains("Could not open")));
            win.simulate_keystrokes("ctrl-z");
            win.run_until_parked();
            assert_eq!(fs::read(&paths[2]).unwrap(), original);
            win.update(|_, cx| {
                let s = viewer.read(cx);
                assert_eq!(s.collection.folder.as_deref(), Some(dir.path()));
                assert_eq!(s.collection.paths.as_slice(), paths);
                assert_eq!(s.collection.selected, 2);
                assert!(!s.trash.can_undo());
            });
        }
    }

    #[gpui::test]
    fn last_item_can_be_restored_and_failed_undo_remains_available(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("one.png");
        image::RgbaImage::new(4, 4).save(&path).unwrap();
        let trash = dir.path().join("Trash");
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        cx.run_until_parked();
        cx.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(trash.clone())));
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(viewer.read(cx).document.is_none()));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(!viewer.read(cx).grid.visible));
        let info = trash.join("info/one.png.trashinfo");
        let backup = fs::read(&info).unwrap();
        fs::remove_file(&info).unwrap();
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(!path.exists());
        let other = dir.path().join("different.png");
        fs::write(
            &info,
            format!("[Trash Info]\nPath={}\n", crowbar_fs::percent_encode_path(&other)),
        )
        .unwrap();
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(!other.exists() && trash.join("files/one.png").exists());
        fs::write(info, backup).unwrap();
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(viewer.read(cx).path.as_ref(), Some(&path)));
    }

    #[gpui::test]
    fn grid_delete_refuses_a_replacement_and_undo_stays_in_the_folder(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        image::RgbaImage::new(4, 4).save(&path).unwrap();
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(dir.path().to_owned()), w, cx));
        cx.run_until_parked();
        cx.update(|_, cx| viewer.update(cx, |s, _| s.trash.root = Ok(dir.path().join("Trash"))));
        image::RgbaImage::new(5, 5).save(&path).unwrap();
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        assert!(path.exists());
        cx.update(|_, cx| assert!(viewer.read(cx).status.contains("changed")));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-m");
        cx.run_until_parked();
        cx.simulate_keystrokes("delete");
        cx.run_until_parked();
        assert!(!path.exists());
        cx.simulate_keystrokes("ctrl-z");
        cx.run_until_parked();
        assert!(path.exists());
        cx.update(|_, cx| assert!(viewer.read(cx).grid.visible));
    }
}
