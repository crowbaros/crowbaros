use super::CatalogApp;
#[cfg(feature = "icons")]
use crate::apps::draw_icon_at_path;
use std::path::PathBuf;

impl CatalogApp {
    /// The app's icon file, `<name>.svg` or `<name>.png` beside its recipe.
    pub fn icon_file(&self) -> Option<PathBuf> {
        self.icon_files().find(|file| file.is_file())
    }

    /// The app's icon, drawn `edge` pixels on a side as
    /// [`draw_icon_at`](crate::apps::draw_icon_at) draws. None when there is
    /// none that can be drawn, or it is a link.
    #[cfg(feature = "icons")]
    pub fn draw_icon(&self, edge: u32) -> Option<Vec<u8>> {
        self.icon_files().find_map(|file| draw_icon_at_path(&file, edge))
    }

    fn icon_files(&self) -> impl Iterator<Item = PathBuf> {
        let beside = |extension| {
            self.found
                .path
                .with_file_name(format!("{}.{extension}", self.found.name))
        };
        ["svg", "png"].map(beside).into_iter()
    }
}
