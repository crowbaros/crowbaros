use super::CatalogApp;
use crate::apps::draw_file_beneath;
use std::path::Path;

impl CatalogApp {
    /// The app's icon, `<name>.svg` or `<name>.png` beside its recipe, drawn
    /// `edge` pixels on a side as [`draw_icon_at`](crate::apps::draw_icon_at)
    /// draws. None when there is none that can be drawn.
    pub fn draw_icon(&self, edge: u32) -> Option<Vec<u8>> {
        let folder = self.found.path.parent()?;
        ["svg", "png"].iter().find_map(|extension| {
            let file = format!("{}.{extension}", self.found.name);
            draw_file_beneath(folder, Path::new(&file), false, edge)
        })
    }
}
