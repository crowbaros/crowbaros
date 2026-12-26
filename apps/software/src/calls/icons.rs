// SPDX-License-Identifier: MIT

use crate::model::item::Picture;
use crowbar_actions::appearance::{self, AppearancePaths};
use crowbar_actions::apps::{IconFolders, draw_icon_at, draw_icon_at_path, entry_files, main_group_pairs};
use std::path::PathBuf;

/// Draws an app's icon `edge` pixels on a side as straight RGBA, or `None`
/// where it cannot be drawn and the app's symbol stands in. It reads files, so it
/// is not for the thread that draws.
pub fn draw(picture: &Picture, edge: u32) -> Option<Vec<u8>> {
    match picture {
        Picture::File { path, .. } => draw_icon_at_path(path, edge),
        Picture::Entry(id) => {
            let (_, text) = entry_files(id).into_iter().next()?;
            folders()?.draw_at(&named(&text)?, edge)
        }
        Picture::Read(png) => draw_icon_at(png, false, edge),
    }
}

fn named(entry: &str) -> Option<String> {
    let icons = main_group_pairs(entry).filter(|(key, _)| *key == "Icon");
    icons.last().map(|(_, icon)| icon.to_owned())
}

fn folders() -> Option<IconFolders> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let saved = AppearancePaths::for_user().and_then(|paths| appearance::get(&paths));
    let pack = saved.ok().and_then(|saved| saved.icons.apps.pack());
    Some(IconFolders::for_person(home).with_pack(pack))
}

#[cfg(test)]
mod tests {
    use super::named;

    #[test]
    fn an_entry_s_icon_is_the_last_one_its_own_group_names() {
        let entry = "[Desktop Entry]\nIcon=first\nIcon=krita\nActions=new\n[Desktop Action new]\nIcon=other\n";
        assert_eq!(named(entry).as_deref(), Some("krita"));
        assert_eq!(named("[Desktop Entry]\nName=Krita\n"), None);
    }
}
