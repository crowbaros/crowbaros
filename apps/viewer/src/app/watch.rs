// SPDX-License-Identifier: MIT

use super::*;
use crowbar_fs::{
    FileTarget,
    dir_watcher::{ChangeSource, DirWatcher, SnapshotWatcher, Target, WatchHandle},
};
use std::{
    io,
    os::fd::{AsFd, BorrowedFd},
};

struct Changes(DirWatcher);

impl AsFd for Changes {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl ChangeSource for Changes {
    fn drain_changed(&mut self) -> io::Result<bool> {
        let events = self.0.drain();
        if let Some(failed) = events.unplaced.into_iter().next() {
            return Err(failed.error);
        }
        Ok(events.changed)
    }
}

struct Source {
    events: Changes,
    path: PathBuf,
    last: Option<FileTarget>,
}

impl Source {
    fn target(path: &Path) -> io::Result<Target> {
        Ok(Target {
            dir: path
                .parent()
                .ok_or_else(|| io::Error::other("No parent folder."))?
                .into(),
            filenames: path
                .file_name()
                .and_then(|name| name.to_str())
                .map(String::from)
                .into_iter()
                .collect(),
        })
    }

    fn snapshot(path: &Path) -> Option<FileTarget> {
        FileTarget::inspect(&path.canonicalize().ok()?).ok()
    }

    fn new(path: &Path) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let resolved = path.canonicalize()?;
        let mut targets = vec![Self::target(&path)?];
        if resolved != path {
            targets.push(Self::target(&resolved)?);
        }
        let (events, failed) = DirWatcher::replacing(
            targets,
            libc::IN_CLOSE_WRITE
                | libc::IN_MOVED_TO
                | libc::IN_MOVED_FROM
                | libc::IN_DELETE
                | libc::IN_MOVE_SELF
                | libc::IN_DELETE_SELF,
        )?;
        if let Some(failed) = failed.into_iter().next() {
            return Err(failed.error);
        }
        Ok(Self {
            events: Changes(events),
            last: Self::snapshot(&path),
            path,
        })
    }
}
impl SnapshotWatcher for Source {
    type Snapshot = ();
    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.events
    }
    fn capture_if_changed(&mut self) -> Option<()> {
        let current = Self::snapshot(&self.path);
        if current == self.last {
            return None;
        }
        self.last = current;
        Some(())
    }
}

pub(super) struct Subscription {
    handle: WatchHandle,
    updates: async_channel::Receiver<()>,
}
impl Subscription {
    pub(super) fn new(path: &Path) -> io::Result<Self> {
        let (tx, updates) = async_channel::bounded(1);
        let handle = Source::new(path)?.watch_in_thread("viewer-reload", move |()| tx.force_send(()).is_ok())?;
        Ok(Self { handle, updates })
    }

    pub(super) fn listen(self, generation: u64, cx: &mut Context<Viewer>) -> WatchHandle {
        let Self { handle, updates } = self;
        #[cfg(test)]
        if cx.is_test() {
            return handle;
        }
        Self::receive(updates, generation, cx);
        handle
    }

    fn receive(updates: async_channel::Receiver<()>, generation: u64, cx: &mut Context<Viewer>) {
        cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if !this
                    .update(cx, |s, cx| {
                        if s.generation != generation {
                            return false;
                        }
                        s.reload_current(cx);
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};
    #[test]
    fn coalesces_saves_and_follows_replacement_without_observing_neighbors() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image");
        let temp = dir.path().join("tmp");
        fs::write(&file, b"one").unwrap();
        let mut watch = Source::new(&file).unwrap();
        fs::write(&temp, b"two").unwrap();
        assert!(!watch.events.drain_changed().unwrap());
        fs::rename(&temp, &file).unwrap();
        assert_eq!(watch.wait_for_change(Duration::from_secs(2)).unwrap(), Some(()));
        fs::write(&file, b"new contents").unwrap();
        assert_eq!(watch.wait_for_change(Duration::from_secs(2)).unwrap(), Some(()));
        assert!(watch.capture_if_changed().is_none());
    }
    #[test]
    fn watches_both_a_linked_file_and_a_replaced_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("current");
        let other = tempfile::tempdir().unwrap();
        let file = other.path().join("source");
        fs::write(&file, b"one").unwrap();
        std::os::unix::fs::symlink(&file, &path).unwrap();
        let mut watch = Source::new(&path).unwrap();
        fs::write(&file, b"two versions").unwrap();
        assert_eq!(watch.wait_for_change(Duration::from_secs(2)).unwrap(), Some(()));
        let next = dir.path().join("next");
        fs::write(&next, b"replacement").unwrap();
        fs::rename(&next, &path).unwrap();
        assert_eq!(watch.wait_for_change(Duration::from_secs(2)).unwrap(), Some(()));
    }

    #[gpui::test]
    fn a_reload_refits_new_dimensions_but_respects_manual_zoom(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.png");
        image::RgbaImage::new(40, 30).save(&path).unwrap();
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        win.simulate_resize(size(px(840.), px(620.)));
        win.run_until_parked();
        for (scale, width) in [
            (ImageScale::ShrinkToFit, 1200),
            (ImageScale::Fit, 500),
            (ImageScale::Manual, 80),
        ] {
            let expected = win.update(|_, cx| {
                viewer.update(cx, |s, _| {
                    s.scale = scale;
                    s.view.zoom = 2.;
                    s.fit_image();
                    let mut view = s.view;
                    if scale != ImageScale::Manual {
                        view.fit(
                            (width, 30),
                            (
                                840. - 2. * CANVAS_PADDING,
                                620. - crowbar_ui::TITLEBAR_HEIGHT - FOOTER_HEIGHT - 2. * CANVAS_PADDING,
                            ),
                        );
                    }
                    view
                })
            });
            image::RgbaImage::new(width, 30).save(&path).unwrap();
            win.update(|_, cx| viewer.update(cx, Viewer::reload_current));
            win.run_until_parked();
            win.update(|_, cx| assert_eq!(viewer.read(cx).view, expected));
        }
    }

    #[gpui::test]
    fn a_save_during_reload_is_replayed_without_replacing_the_last_distinct_snapshot(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("picture.png");
        let save = |width| image::RgbaImage::new(width, 5).save(&path).unwrap();
        save(11);
        cx.update(init);
        let (viewer, win) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        win.run_until_parked();
        save(22);
        let collection = win.update(|_, cx| viewer.read(cx).collection.clone());
        let Outcome::Document(_, Ok(first), _) = Request::Reload(collection, 0, 0).run(840., 1., || false).unwrap()
        else {
            panic!("Expected the first reload to open a picture");
        };
        save(33);
        win.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                s.busy = true;
                s.reload_current(cx);
                assert!(s.pending_reload);
                s.busy = false;
                s.install(*first, true, cx);
                cx.notify();
            });
        });
        win.run_until_parked();
        for _ in 0..2 {
            win.update(|_, cx| {
                let s = viewer.read(cx);
                assert_eq!(s.raster.as_ref().unwrap().width, 33);
                assert_eq!(s.previous.as_ref().unwrap().raster.width, 22);
                assert!(!s.pending_reload && !s.busy);
            });
            win.update(|_, cx| viewer.update(cx, Viewer::reload_current));
            win.run_until_parked();
        }
    }

    #[gpui::test]
    fn reload_is_transactional_and_compare_tracks_only_the_last_success(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        image::RgbaImage::new(8, 5).save(&path).unwrap();
        cx.update(init);
        let (viewer, cx) = cx.add_window_view(|w, cx| Viewer::new(Some(path.clone()), w, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-= ctrl-r");
        cx.run_until_parked();
        let (tx, rx) = async_channel::bounded(1);
        let (before, state) = cx.update(|_, cx| {
            viewer.update(cx, |s, cx| {
                Subscription::receive(rx, s.generation, cx);
                (s.raster.as_ref().unwrap().image.clone(), s.view)
            })
        });
        fs::write(&path, b"incomplete").unwrap();
        tx.try_send(()).unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.status.contains("Could not reload"));
            assert!(s.previous.is_none());
            assert!(Arc::ptr_eq(&before, &s.raster.as_ref().unwrap().image));
        });
        image::RgbaImage::new(10, 7).save(&path).unwrap();
        tx.try_send(()).unwrap();
        cx.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(cx);
        assert!(tree.find(gpui::Role::Button, "Updated · Compare").is_some());
        cx.simulate_keystrokes("ctrl-shift-d");
        cx.run_until_parked();
        let second = cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.lightbox.is_some());
            assert!(Arc::ptr_eq(&before, &s.previous.as_ref().unwrap().raster.image));
            assert_eq!(s.view, state);
            let r = s.raster.as_ref().unwrap();
            assert_eq!((r.width, r.height), (7, 10));
            r.image.clone()
        });
        tx.try_send(()).unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| assert!(viewer.read(cx).lightbox.is_some()));
        image::RgbaImage::new(11, 8).save(&path).unwrap();
        cx.update(|_, cx| viewer.update(cx, Viewer::reload_current));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.lightbox.is_some() && s.pending_reload);
            assert!(Arc::ptr_eq(&second, &s.raster.as_ref().unwrap().image));
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| {
            let s = viewer.read(cx);
            assert!(s.lightbox.is_none());
            assert!(Arc::ptr_eq(&second, &s.previous.as_ref().unwrap().raster.image));
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|_, cx| assert!(viewer.read(cx).previous.is_none()));
    }
}
