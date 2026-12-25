// SPDX-License-Identifier: MIT
mod downloads;
mod editing;
mod files;
mod generation;
mod install;
mod layout;
mod library;
mod market;
mod sessions;
mod wallpapers;

use super::{Key, Root, Studio, init, library::RowId};
use crowbar_actions::appearance::{AppearancePaths, library::WorkingTheme};
use crowbar_theme::ThemeStore;
use crowbar_ui::{TreeReport, assert_window_tree};
use gpui::{AppContext, Entity, Role, TestAppContext, VisualTestContext, px, size};
use std::path::{Path, PathBuf};

struct Desk {
    dir: tempfile::TempDir,
    store: ThemeStore,
    paths: AppearancePaths,
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThemeStore::new(dir.path().join("config"), dir.path().join("system"));
        let paths = AppearancePaths::from(&store).with_curl("/nonexistent/curl".into());
        Self { dir, store, paths }
    }

    fn picture(&self, name: &str, color: [u8; 3]) -> PathBuf {
        let path = self.dir.path().join(name);
        image::RgbImage::from_pixel(32, 18, image::Rgb(color))
            .save(&path)
            .unwrap();
        path
    }

    fn save(&self, name: &str, pictures: &[PathBuf]) -> WorkingTheme {
        use crowbar_actions::appearance::library::{PictureUse, save_theme};
        let mut theme = WorkingTheme::blank();
        theme.name = name.into();
        for path in pictures {
            theme.picture(&self.paths, path, PictureUse::Add).unwrap();
        }
        save_theme(&self.paths, &theme).unwrap()
    }

    fn untouched(&self) {
        assert!(self.store.saved_appearance().unwrap().is_none());
    }

    fn open<'a>(&self, cx: &'a mut TestAppContext) -> (Entity<Studio>, &'a mut VisualTestContext) {
        self.launch(cx, None)
    }

    fn launch<'a>(
        &self,
        cx: &'a mut TestAppContext,
        first: Option<crate::Open>,
    ) -> (Entity<Studio>, &'a mut VisualTestContext) {
        cx.update(init);
        let mut studio = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| Studio::new(self.paths.clone(), first, w, cx));
            studio = Some(view.clone());
            Root::new(view, w, cx)
        });
        resize(cx, 1180., 780.);
        (studio.unwrap(), cx)
    }
}

fn resize(cx: &mut VisualTestContext, width: f32, height: f32) {
    cx.simulate_resize(size(px(width), px(height)));
    cx.run_until_parked();
}

fn keys(cx: &mut VisualTestContext, keys: &str) {
    cx.simulate_keystrokes(keys);
    cx.run_until_parked();
}

fn typed(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn tree(cx: &mut VisualTestContext) -> TreeReport {
    cx.run_until_parked();
    assert_window_tree(cx)
}

#[track_caller]
fn click(cx: &mut VisualTestContext, role: Role, name: &str) {
    let tree = tree(cx);
    tree.assert_visible(role, name).click(cx);
}

fn press(studio: &Entity<Studio>, cx: &mut VisualTestContext, key: Key) {
    cx.update(|w, cx| studio.update(cx, |s, cx| s.focus_on(key, w, cx)));
    keys(cx, "enter");
}

fn choose(studio: &Entity<Studio>, cx: &mut VisualTestContext, id: &str) {
    press(studio, cx, Key::Row(RowId::Theme(id.into())));
    read(studio, cx, |s| {
        assert_eq!(s.theme().and_then(WorkingTheme::id), Some(id));
    });
}

fn read<R>(studio: &Entity<Studio>, cx: &mut VisualTestContext, look: impl FnOnce(&Studio) -> R) -> R {
    cx.update(|_, cx| look(studio.read(cx)))
}

#[track_caller]
fn pick(cx: &mut VisualTestContext, file: Option<&Path>) {
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.multiple && !options.directories);
        file.map(|file| vec![file.to_owned()])
    });
    cx.run_until_parked();
}

#[track_caller]
fn says(cx: &mut VisualTestContext, words: &str) {
    let tree = tree(cx);
    assert!(
        tree.controls
            .iter()
            .any(|item| item.role == Role::Status && !item.hidden && item.name.contains(words)),
        "nothing says {words:?}: {:?}",
        tree.controls
            .iter()
            .filter(|item| item.role == Role::Status)
            .map(|item| &item.name)
            .collect::<Vec<_>>()
    );
}
