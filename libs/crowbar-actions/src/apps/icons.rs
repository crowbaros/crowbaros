// SPDX-License-Identifier: MIT

use super::PERSONAL_ICONS;
use super::desktop_entry::HICOLOR_PNG_SIZES;
#[cfg(feature = "icons")]
use super::draw_icon_at;
use super::icon_theme::{self, FoundTheme};
use crowbar_protocol::launcher::ICON_EDGE;
use crowbar_theme::icons::PackName;
#[cfg(feature = "icons")]
use std::io::Read;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

/// The largest PNG icon file read, in bytes.
pub const MAX_PNG_ICON_BYTES: u64 = 1 << 20;
/// The largest SVG icon file read, in bytes.
pub const MAX_SVG_ICON_BYTES: u64 = 256 << 10;
/// The longest `Icon=` value looked up.
const MAX_ICON_NAME: usize = 1024;
const MAX_ALIASES: usize = 4;

/// The hicolor theme's PNG sizes, in the order they are looked for: the
/// drawn size and up, then larger, then smaller.
pub fn hicolor_png_sizes() -> impl Iterator<Item = u32> {
    png_sizes_for(ICON_EDGE)
}

fn png_sizes_for(edge: u32) -> impl Iterator<Item = u32> {
    let sizes = HICOLOR_PNG_SIZES.iter().copied();
    sizes
        .clone()
        .filter(move |size| *size >= edge)
        .chain(sizes.rev().filter(move |size| *size < edge))
}

/// The folders an icon is looked for in.
#[derive(Clone, Debug)]
pub struct IconFolders {
    /// The person's home, which holds their icon folder.
    pub home: PathBuf,
    /// The system's icon folders, each holding `hicolor/`.
    pub system: Vec<PathBuf>,
    /// The system's folder of unthemed icons.
    pub pixmaps: PathBuf,
    pack: Vec<(PathBuf, bool)>,
}

impl IconFolders {
    /// Base's icon folders, with the ones in the home `home`.
    pub fn for_person(home: PathBuf) -> Self {
        let system = vec!["/usr/local/share/icons".into(), "/usr/share/icons".into()];
        Self::in_places(home, system, "/usr/share/pixmaps".into())
    }

    /// The icon folders of the home `home` and these of a system.
    pub fn in_places(home: PathBuf, system: Vec<PathBuf>, pixmaps: PathBuf) -> Self {
        Self {
            home,
            system,
            pixmaps,
            pack: Vec::new(),
        }
    }

    /// Look in this icon pack first, and in the usual places for what it lacks.
    pub fn with_pack(mut self, pack: Option<PackName>) -> Self {
        self.pack = pack.map_or_else(Vec::new, |name| icon_theme::app_folders(&self.themed(), name));
        self
    }

    /// The icon theme with this folder name, if one of the icon folders has it.
    pub fn theme(&self, name: PackName) -> Option<FoundTheme> {
        icon_theme::find(&self.themed(), name)
    }

    /// Every folder a name is looked for in, which change when an icon is added or removed.
    pub fn searched(&self) -> Vec<PathBuf> {
        let mut folders: Vec<_> = self.pack.iter().map(|(folder, _)| folder.clone()).collect();
        for root in self
            .themed()
            .into_iter()
            .map(|(folder, _)| folder)
            .chain([self.pixmaps.clone()])
        {
            folders.push(root.join("hicolor/scalable/apps"));
            folders.extend(hicolor_png_sizes().map(|size| root.join(format!("hicolor/{size}x{size}/apps"))));
            folders.push(root);
        }
        folders
    }

    /// The icon folders, each with whether only root may change it.
    pub fn themed(&self) -> Vec<(PathBuf, bool)> {
        std::iter::once((self.home.join(PERSONAL_ICONS), false))
            .chain(self.system.iter().map(|folder| (folder.clone(), true)))
            .collect()
    }

    /// Whether a full path an `Icon=` gives is in the person's home or one
    /// of the system's icon folders, the only places one is read from. A path
    /// elsewhere might lead to a mount that hangs.
    fn may_hold(&self, path: &Path) -> bool {
        std::iter::once(&self.home)
            .chain(&self.system)
            .chain([&self.pixmaps])
            .any(|folder| folder.is_absolute() && path.starts_with(folder))
    }

    /// Where an icon named by `Icon=` may be, in the order it is looked for, as
    /// `(folder, path beneath it, whether only root may change the folder)`. A
    /// full path is the one file it names, if it is in the person's home or one
    /// of the system's icon folders. A name is looked for in the chosen icon
    /// pack, then in the person's icon folder, then the system's, in the hicolor theme, then as a file of
    /// its own, then among the system's unthemed icons.
    pub fn candidates(&self, value: &str) -> Vec<(PathBuf, PathBuf, bool)> {
        self.candidates_for(value, ICON_EDGE)
    }

    fn candidates_for(&self, value: &str, edge: u32) -> Vec<(PathBuf, PathBuf, bool)> {
        let image = |name: &str| {
            Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png") || e.eq_ignore_ascii_case("svg"))
        };
        if value.len() > MAX_ICON_NAME || value.contains('\0') {
            return Vec::new();
        }
        if let Some(relative) = value.strip_prefix('/') {
            if !image(value) || !self.may_hold(Path::new(value)) {
                return Vec::new();
            }
            return vec![("/".into(), relative.into(), false)];
        }
        if value.contains('/') || value.is_empty() || value.starts_with('.') {
            return Vec::new();
        }
        let folders = self.themed();
        let pixmaps = (self.pixmaps.clone(), true);
        let mut found = Vec::new();
        if image(value) {
            for (folder, system) in folders.into_iter().chain([pixmaps]) {
                found.push((folder, value.into(), system));
            }
            return found;
        }
        for (folder, system) in &self.pack {
            for extension in ["svg", "png"] {
                found.push((folder.clone(), format!("{value}.{extension}").into(), *system));
            }
        }
        for (folder, system) in &folders {
            found.push((
                folder.clone(),
                format!("hicolor/scalable/apps/{value}.svg").into(),
                *system,
            ));
            for size in png_sizes_for(edge) {
                found.push((
                    folder.clone(),
                    format!("hicolor/{size}x{size}/apps/{value}.png").into(),
                    *system,
                ));
            }
        }
        for (folder, system) in folders.into_iter().chain([pixmaps]) {
            for extension in ["svg", "png"] {
                found.push((folder.clone(), format!("{value}.{extension}").into(), system));
            }
        }
        found
    }

    /// Open a file [`candidates`](Self::candidates) named. In a system folder, which only root may
    /// change, any link is followed. In the person's only a link to another drawing in the same folder
    /// is, and on a full path none.
    pub fn open(
        folder: &Path,
        relative: &Path,
        system: bool,
        most: Option<u64>,
    ) -> Result<(fs::File, fs::Metadata), crowbar_fs::ReadError> {
        if system {
            return crowbar_fs::open_regular_nonblock(&folder.join(relative), most);
        }
        let mut relative = relative.to_owned();
        let aliases = if folder == Path::new("/") { 0 } else { MAX_ALIASES };
        for _ in 0..aliases {
            let Ok(target) = fs::read_link(folder.join(&relative)) else {
                break;
            };
            let mut parts = target.components();
            let (Some(Component::Normal(name)), None) = (parts.next(), parts.next()) else {
                break;
            };
            relative.set_file_name(name);
        }
        crowbar_fs::open_regular_beneath_nofollow(folder, &relative, most)
    }

    /// The icon named by `Icon=`, drawn by [`draw_icon`](super::draw_icon) from the first file
    /// that is small enough and can be drawn, opened as [`open`](Self::open) says.
    #[cfg(feature = "icons")]
    pub fn draw(&self, value: &str) -> Option<Vec<u8>> {
        self.draw_at(value, ICON_EDGE)
    }

    /// The icon as [`draw`](Self::draw) finds it, drawn `edge` pixels on a side.
    #[cfg(feature = "icons")]
    pub fn draw_at(&self, value: &str, edge: u32) -> Option<Vec<u8>> {
        self.candidates_for(value, edge)
            .into_iter()
            .find_map(|(folder, relative, system)| {
                draw_icon_file(&relative, edge, |most| {
                    Self::open(&folder, &relative, system, Some(most))
                })
            })
    }
}

/// The icon file at `path`, drawn `edge` pixels on a side as
/// [`draw_icon_at`] draws. None for a link, for one too large to read, and for
/// one that cannot be drawn.
#[cfg(feature = "icons")]
pub fn draw_icon_at_path(path: &Path, edge: u32) -> Option<Vec<u8>> {
    let (folder, file) = path.parent().zip(path.file_name())?;
    let file = Path::new(file);
    draw_icon_file(file, edge, |most| {
        crowbar_fs::open_regular_beneath_nofollow(folder, file, Some(most))
    })
}

/// The icon file named `name`, which `open` opens when it is no larger than
/// the size it is given, drawn `edge` pixels on a side. None for one too
/// large to read or that cannot be drawn.
#[cfg(feature = "icons")]
fn draw_icon_file(
    name: &Path,
    edge: u32,
    open: impl FnOnce(u64) -> Result<(fs::File, fs::Metadata), crowbar_fs::ReadError>,
) -> Option<Vec<u8>> {
    let svg = name.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let most = if svg { MAX_SVG_ICON_BYTES } else { MAX_PNG_ICON_BYTES };
    let (file, _) = open(most).ok()?;
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > most {
        return None;
    }
    draw_icon_at(&bytes, svg, edge)
}

#[cfg(test)]
#[cfg(feature = "icons")]
mod tests {
    use super::*;
    use crate::apps::MAX_ICON_SOURCE_EDGE;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    struct Icons {
        dir: TempDir,
        folders: IconFolders,
    }

    impl Icons {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folders = IconFolders {
                home: dir.path().join("home"),
                system: vec![dir.path().join("icons")],
                pixmaps: dir.path().join("pixmaps"),
                pack: Vec::new(),
            };
            Self { dir, folders }
        }

        fn at(&self, file: &str) -> PathBuf {
            let path = self.dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            path
        }

        fn own(&self, file: &str) -> PathBuf {
            self.at(&format!("home/{PERSONAL_ICONS}/{file}"))
        }

        fn drawn(&self, value: &str) -> Option<[u8; 4]> {
            let pixels = self.folders.draw(value)?;
            assert_eq!(pixels.len(), (ICON_EDGE * ICON_EDGE * 4) as usize);
            let centre = ((ICON_EDGE / 2 * ICON_EDGE + ICON_EDGE / 2) * 4) as usize;
            Some(pixels[centre..centre + 4].try_into().unwrap())
        }
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    const COMPRESSED_RED: &[u8] = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\xffu\x8c[\x0a\x80 \x10\x00\xaf\x22{\x00\xd7\x0a\xfa\x08\xf52i\xae`\x0fti;~\x8f\xff\xfe\x06f\x18\xdb\xce\xa4\xae\xb5l\xcd\x011\x1f\x13\xa2\x88h\x19\xf4^\x13\xf6\xc6\x18|\x0aP\x92\x03\x93\x83n\x04E1'\xe2\x8f\xbd\xadq\xe6\x1f\xa9\x96\x5c\x8a\x83\x1a\x03\xa0\xb7\xef\xc6\xdf\xe5\x1a\xdb\xban\x00\x00\x00";

    fn png(path: &Path, edge: u32, color: [u8; 4]) {
        image::RgbaImage::from_pixel(edge, edge, image::Rgba(color))
            .save(path)
            .unwrap();
    }

    fn svg(edge: u32, inside: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{edge}" height="{edge}">{inside}</svg>"#)
    }

    #[test]
    fn an_icon_is_the_first_file_that_can_be_drawn_and_only_the_systems_may_be_a_link() {
        let icons = Icons::new();
        assert_eq!(icons.drawn("x"), None);
        png(&icons.at("pixmaps/x.png"), 8, RED);
        assert_eq!(icons.drawn("x"), Some(RED));
        png(&icons.at("other.png"), 8, GREEN);
        symlink(icons.at("other.png"), icons.own("hicolor/48x48/apps/x.png")).unwrap();
        assert_eq!(icons.drawn("x"), Some(RED));
        symlink(icons.at("other.png"), icons.at("icons/hicolor/48x48/apps/x.png")).unwrap();
        assert_eq!(icons.drawn("x"), Some(GREEN));
        let full = icons.at("home/full.png");
        png(&full, 8, RED);
        assert_eq!(icons.drawn(full.to_str().unwrap()), Some(RED));
        assert_eq!(icons.drawn(icons.at("other.png").to_str().unwrap()), None);
    }

    #[test]
    fn a_full_path_follows_no_link_and_a_pack_kept_elsewhere_is_read_through_one() {
        let mut icons = Icons::new();
        png(&icons.at("home/real.png"), 8, RED);
        symlink("real.png", icons.at("home/alias.png")).unwrap();
        let full = |name: &str| icons.dir.path().join("home").join(name).display().to_string();
        assert_eq!(icons.drawn(&full("real.png")), Some(RED));
        assert_eq!(icons.drawn(&full("alias.png")), None);

        let index = "[Icon Theme]\nName=Kept\nDirectories=48/apps\n\n[48/apps]\nSize=48\nContext=Applications\n";
        fs::write(icons.at("home/dots/Kept/index.theme"), index).unwrap();
        png(&icons.at("home/dots/Kept/48/apps/x.png"), 8, GREEN);
        symlink("x.png", icons.at("home/dots/Kept/48/apps/y.png")).unwrap();
        symlink(icons.at("home/real.png"), icons.at("home/dots/Kept/48/apps/z.png")).unwrap();
        symlink(icons.at("home/dots/Kept"), icons.own("Kept")).unwrap();
        icons.folders = icons.folders.clone().with_pack(PackName::new("Kept").ok());
        assert_eq!(
            ["x", "y", "z"].map(|name| icons.drawn(name)),
            [Some(GREEN), Some(GREEN), None]
        );
    }

    #[test]
    fn a_folder_that_is_not_a_full_path_holds_no_icon() {
        let icons = Icons::new();
        let other = icons.at("other.png");
        png(&other, 8, RED);
        for folder in ["", "pixmaps"] {
            let folders = IconFolders {
                pixmaps: folder.into(),
                system: vec![folder.into()],
                ..icons.folders.clone()
            };
            assert!(folders.candidates(other.to_str().unwrap()).is_empty(), "{folder:?}");
        }
        let base = IconFolders::for_person(icons.folders.home.clone());
        assert!(base.candidates(other.to_str().unwrap()).is_empty());
        assert_eq!(base.candidates("/usr/share/pixmaps/x.png").len(), 1);
    }

    #[test]
    fn a_file_that_is_too_large_compressed_or_broken_gives_way_to_the_next() {
        let icons = Icons::new();
        png(&icons.at("pixmaps/x.png"), 8, GREEN);
        png(
            &icons.own("hicolor/1024x1024/apps/x.png"),
            MAX_ICON_SOURCE_EDGE + 1,
            RED,
        );
        let scalable = icons.own("hicolor/scalable/apps/x.svg");
        let red = svg(16, r#"<rect width="16" height="16" fill="red"/>"#);
        fs::write(&scalable, &red).unwrap();
        assert_eq!(icons.drawn("x"), Some(RED));
        let padding = " ".repeat(MAX_SVG_ICON_BYTES as usize);
        for refused in [format!("{red}{padding}").as_bytes(), b"<svg", COMPRESSED_RED] {
            fs::write(&scalable, refused).unwrap();
            assert_eq!(icons.drawn("x"), Some(GREEN));
        }
    }

    #[test]
    fn a_file_that_grows_past_the_limit_once_it_is_opened_is_not_drawn() {
        let icons = Icons::new();
        let path = icons.at("x.svg");
        let red = svg(16, r#"<rect width="16" height="16" fill="red"/>"#);
        for (length, drawn) in [(MAX_SVG_ICON_BYTES, true), (MAX_SVG_ICON_BYTES + 1, false)] {
            fs::write(&path, red.clone() + &" ".repeat(length as usize - red.len())).unwrap();
            let pixels = draw_icon_file(&path, ICON_EDGE, |_| crowbar_fs::open_regular_nonblock(&path, None));
            assert_eq!(pixels.is_some(), drawn, "{length}");
        }
    }

    #[test]
    fn an_svg_is_drawn_at_the_icons_size_whatever_it_declares_and_reads_nothing_it_links_to() {
        let icons = Icons::new();
        let drawing = icons.at("pixmaps/x.svg");
        for edge in [1, 4096, 1 << 24] {
            let rect = format!(r#"<rect width="{edge}" height="{edge}" fill="red"/>"#);
            fs::write(&drawing, svg(edge, &rect)).unwrap();
            assert_eq!(icons.drawn("x"), Some(RED), "{edge}");
        }
        let linked = icons.at("linked.png");
        png(&linked, 16, RED);
        let image = format!(r#"<image width="16" height="16" href="{}"/>"#, linked.display());
        fs::write(&drawing, svg(16, &image)).unwrap();
        assert_eq!(icons.drawn("x"), Some([0; 4]));
    }
}
