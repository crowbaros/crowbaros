use super::CatalogApp;
use crate::apps::draw_icon_file;
use std::path::Path;

impl CatalogApp {
    /// The app's icon, `<name>.svg` or `<name>.png` beside its recipe, drawn
    /// `edge` pixels on a side as [`draw_icon_at`](crate::apps::draw_icon_at)
    /// draws. None when there is none that can be drawn, or it is a link.
    pub fn draw_icon(&self, edge: u32) -> Option<Vec<u8>> {
        let folder = self.found.path.parent()?;
        ["svg", "png"].iter().find_map(|extension| {
            let file = format!("{}.{extension}", self.found.name);
            let file = Path::new(&file);
            draw_icon_file(file, edge, |most| {
                crowbar_fs::open_regular_beneath_nofollow(folder, file, Some(most))
            })
        })
    }
}
