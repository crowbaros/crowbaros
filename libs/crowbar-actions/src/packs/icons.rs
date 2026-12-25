// SPDX-License-Identifier: MIT

use super::{
    Pack, Packs,
    store::{self, APPS, INDEX, Piece},
};
use crate::apps::IconFolders;
use crowbar_theme::icons::PackName;
use serde::{Deserialize, Serialize};
use std::path::Path;

const LEAST_ICONS: usize = 24;
const MOST_PACKS: usize = 64;

/// An icon pack that is installed, for the icons of apps that are not CrowbarOS's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconPack {
    /// What `appearance set --app-icons` takes: the pack's folder name.
    pub id: String,
    pub name: String,
    /// The catalog's ID, for a pack an install put here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
}

impl IconPack {
    pub fn choice(&self) -> Option<PackName> {
        PackName::new(&self.id).ok()
    }
}

pub(super) fn describe(pack: &Pack) -> Piece {
    let index = format!(
        "[Icon Theme]\nName={}\nComment=App icons from {}\nInherits={}\nDirectories={APPS}\n\n\
         [{APPS}]\nContext=Applications\nType=Scalable\nSize=48\nMinSize=8\nMaxSize=512\n",
        pack.name,
        pack.site,
        PackName::FALLBACK
    );
    Piece::new(INDEX, index.into_bytes())
}

fn has_icons(folder: &Path) -> bool {
    let named = |name: &std::ffi::OsStr| {
        Path::new(name)
            .extension()
            .is_some_and(|kind| kind == "svg" || kind == "png")
    };
    folder.read_dir().is_ok_and(|entries| {
        entries
            .flatten()
            .filter(|entry| named(&entry.file_name()))
            .nth(LEAST_ICONS - 1)
            .is_some()
    })
}

impl Packs {
    pub fn icon_folders(&self) -> IconFolders {
        IconFolders::for_person(self.home.clone())
    }

    /// The icon pack an install of this catalog entry makes.
    pub fn icons_of(pack: &Pack) -> Option<PackName> {
        PackName::new(&store::folder_name(pack.id)).ok()
    }

    /// The icon packs installed on this machine, by name.
    pub fn icon_packs(&self) -> Vec<IconPack> {
        self.icon_packs_in(&self.icon_folders())
    }

    pub(super) fn icon_packs_in(&self, folders: &IconFolders) -> Vec<IconPack> {
        let mut names: Vec<PackName> = folders
            .themed()
            .iter()
            .filter_map(|(folder, _)| folder.read_dir().ok())
            .flat_map(|entries| entries.flatten().take(1024))
            .filter_map(|entry| PackName::new(entry.file_name().to_str()?).ok())
            .collect();
        names.sort_unstable();
        names.dedup();
        let mut packs: Vec<_> = names
            .into_iter()
            .filter_map(|id| {
                let found = folders.theme(id)?;
                let theme = &found.theme;
                let filled = |folder| found.places.iter().any(|(place, _)| has_icons(&place.join(folder)));
                if theme.hidden || !theme.folders.iter().any(filled) {
                    return None;
                }
                let own = super::PACKS
                    .iter()
                    .find(|pack| !pack.is_font() && Self::icons_of(pack) == Some(id) && self.has(pack));
                Some(IconPack {
                    id: id.to_string(),
                    name: if theme.name.is_empty() {
                        id.to_string()
                    } else {
                        theme.name.clone()
                    },
                    pack: own.map(|pack| pack.id.into()),
                })
            })
            .take(MOST_PACKS)
            .collect();
        packs.sort_by_key(|pack| pack.name.to_lowercase());
        packs
    }
}
