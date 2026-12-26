use super::{CatalogApp, void_apps};
#[cfg(feature = "icons")]
use crate::apps::draw_icon_at_path;
use std::path::{Path, PathBuf};

impl CatalogApp {
    /// The app's icon file: `<name>.svg` or `<name>.png` beside its recipe, or
    /// else the one Base has of the Void package that is the app. A link counts
    /// as none, as when the icon is drawn.
    pub fn icon_file(&self) -> Option<PathBuf> {
        self.icon_file_with(&void_apps::folder())
    }

    pub(super) fn icon_file_with(&self, void_apps: &Path) -> Option<PathBuf> {
        self.icon_files(void_apps)
            .find(|file| file.symlink_metadata().is_ok_and(|there| there.is_file()))
    }

    /// The app's icon, drawn `edge` pixels on a side as
    /// [`draw_icon_at`](crate::apps::draw_icon_at) draws. None when there is
    /// none that can be drawn, or it is a link.
    #[cfg(feature = "icons")]
    pub fn draw_icon(&self, edge: u32) -> Option<Vec<u8>> {
        self.icon_files(&void_apps::folder())
            .find_map(|file| draw_icon_at_path(&file, edge))
    }

    fn icon_files(&self, void_apps: &Path) -> impl Iterator<Item = PathBuf> {
        let beside = |extension| {
            self.found
                .path
                .with_file_name(format!("{}.{extension}", self.found.name))
        };
        let app = self.found.entry.void();
        let of_its_package = app.map(|app| void_apps::icon_file(void_apps, app.package()));
        ["svg", "png"].map(beside).into_iter().chain(of_its_package)
    }
}
