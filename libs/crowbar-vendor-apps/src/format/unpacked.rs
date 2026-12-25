use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crowbar_actions::apps::HICOLOR_PNG_SIZES;

use super::appimage::{Icon, MAX_ICON_BYTES, MAX_ICONS, is_kind, png_at_its_size, png_square_edge};
use crate::desktop_entry;

/// Where a package keeps its launcher entries.
const APPLICATIONS: &str = "usr/share/applications";
/// Where a package keeps its icons, in the hicolor theme.
const HICOLOR: &str = "usr/share/icons/hicolor";

/// The launcher entry the app holds: the one at `named` in its folder, or
/// the only one in `usr/share/applications`. Its name and its text.
pub(crate) fn entry(app: &Path, named: Option<&Path>) -> Result<(String, String), String> {
    let path = match named {
        Some(path) => path.to_path_buf(),
        None => Path::new(APPLICATIONS).join(only_entry(app)?),
    };
    let name = path.display().to_string();
    let bytes = read_inside(app, &path, desktop_entry::MAX_BYTES)
        .ok_or_else(|| format!("the app's launcher entry {name} cannot be read, or is too large"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("the app's launcher entry {name} is not UTF-8"))?;
    Ok((name, text))
}

pub(crate) fn package_entry(named: &str) -> PathBuf {
    if named.contains('/') {
        PathBuf::from(named)
    } else {
        Path::new(APPLICATIONS).join(named)
    }
}

fn only_entry(app: &Path) -> Result<String, String> {
    let mut names: Vec<String> = crate::beneath::dir(app, Path::new(APPLICATIONS), false)?
        .map(|dir| dir.entry_names())
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name.ends_with(".desktop"))
        .collect();
    names.sort();
    match names.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "the package holds no launcher entry in {APPLICATIONS}, so the recipe must give one's path in `desktop.entry`"
        )),
        more => Err(format!(
            "the package holds more than one launcher entry ({}), so the recipe must name one in `desktop.entry`",
            more.join(", ")
        )),
    }
}

/// The icons the app holds for the icon its entry names: each size in its
/// hicolor theme (when `icon` is a plain theme name), or else each size
/// `pattern` names, where `{size}` stands for the edge, or else the one file
/// `icon` names, by its name in `usr/share/pixmaps` or by its full path, which
/// stands in the app's folder as it would at `/`.
pub(crate) fn icons(app: &Path, icon: Option<&str>, pattern: Option<&str>) -> Vec<Icon> {
    let mut icons = Vec::new();
    let name = icon.filter(|s| !s.is_empty() && !s.contains('/') && !s.starts_with('.'));
    if let Some(icon) = name {
        for edge in HICOLOR_PNG_SIZES {
            let path = PathBuf::from(format!("{HICOLOR}/{edge}x{edge}/apps/{icon}.png"));
            if let Some(bytes) = read_inside(app, &path, MAX_ICON_BYTES).filter(|b| is_kind(b, "png")) {
                icons.push(png_at_its_size(Some(*edge), bytes));
            }
        }
        let scalable = PathBuf::from(format!("{HICOLOR}/scalable/apps/{icon}.svg"));
        if let Some(bytes) = read_inside(app, &scalable, MAX_ICON_BYTES).filter(|b| is_kind(b, "svg")) {
            icons.push(scalable_svg(bytes));
        }
    }
    if icons.is_empty()
        && let Some(pattern) = pattern
    {
        for edge in HICOLOR_PNG_SIZES {
            let path = PathBuf::from(pattern.replace("{size}", &edge.to_string()));
            if let Some(bytes) = read_inside(app, &path, MAX_ICON_BYTES).filter(|b| is_kind(b, "png")) {
                icons.push(png_at_its_size(Some(*edge), bytes));
            }
        }
    }
    let one = match (name, icon.filter(|icon| icon.starts_with('/'))) {
        (Some(name), _) => Some(format!("usr/share/pixmaps/{name}.png")),
        (None, path) => path.map(|path| path.trim_start_matches('/').to_string()),
    };
    if icons.is_empty()
        && let Some(bytes) = one.and_then(|path| read_inside(app, Path::new(&path), MAX_ICON_BYTES))
        && let Some(icon) = whole(bytes)
    {
        icons.push(icon);
    }
    icons.truncate(MAX_ICONS);
    icons
}

fn whole(bytes: Vec<u8>) -> Option<Icon> {
    match png_square_edge(&bytes) {
        Some(edge) => Some(png_at_its_size(Some(edge), bytes)),
        None => is_kind(&bytes, "svg").then(|| scalable_svg(bytes)),
    }
}

fn scalable_svg(bytes: Vec<u8>) -> Icon {
    Icon {
        folder: "hicolor/scalable/apps".into(),
        extension: "svg",
        bytes,
    }
}

/// The file at `relative` in the app's folder, if it is a file there, no
/// larger than `limit`. A link that leads out of the folder is not read.
fn read_inside(app: &Path, relative: &Path, limit: usize) -> Option<Vec<u8>> {
    let folder = app.canonicalize().ok()?;
    let path = app.join(relative).canonicalize().ok()?;
    if !path.starts_with(&folder) || !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn the_entry_is_the_one_named_or_the_only_one() {
        let dir = TempDir::new().unwrap();
        let app = dir.path();
        let folder = app.join(APPLICATIONS);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("app.desktop"), "[Desktop Entry]\nName=App\n").unwrap();
        assert_eq!(entry(app, None).unwrap().0, "usr/share/applications/app.desktop");
        std::fs::write(folder.join("com.vendor.App.desktop"), "[Desktop Entry]\n").unwrap();
        assert!(entry(app, None).unwrap_err().contains("`desktop.entry`"));
        let named = |name: &str| entry(app, Some(&package_entry(name)));
        assert_eq!(named("app.desktop").unwrap().1, "[Desktop Entry]\nName=App\n");
        assert!(named("none.desktop").is_err());
        let beside = app.join("usr/share/vendor");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::write(beside.join("vendor.desktop"), "[Desktop Entry]\nName=Beside\n").unwrap();
        let (name, text) = named("usr/share/vendor/vendor.desktop").unwrap();
        assert_eq!(name, "usr/share/vendor/vendor.desktop");
        assert_eq!(text, "[Desktop Entry]\nName=Beside\n");
        std::os::unix::fs::symlink("/etc/hostname", folder.join("out.desktop")).unwrap();
        assert!(named("out.desktop").is_err(), "a link out of the folder is not read");
    }

    #[test]
    fn a_folder_of_entries_that_links_elsewhere_is_refused_and_an_empty_one_asks_for_a_path() {
        let dir = TempDir::new().unwrap();
        let app = dir.path();
        assert!(
            entry(app, None)
                .unwrap_err()
                .contains("must give one's path in `desktop.entry`")
        );
        std::fs::create_dir_all(app.join("usr/share")).unwrap();
        std::os::unix::fs::symlink("/etc", app.join(APPLICATIONS)).unwrap();
        assert!(entry(app, None).unwrap_err().contains("is a symbolic link"));
    }

    #[test]
    fn an_icon_named_by_its_full_path_is_read_in_the_app_s_folder_and_nowhere_else() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("app");
        std::fs::create_dir_all(app.join("usr/share/vendor")).unwrap();
        std::fs::write(app.join("usr/share/vendor/logo.png"), png(512)).unwrap();
        std::fs::write(app.join("usr/share/vendor/logo.svg"), "<svg/>").unwrap();
        std::fs::write(app.join("usr/share/vendor/logo.xpm"), "XPM").unwrap();
        std::fs::write(dir.path().join("outside.png"), png(512)).unwrap();
        let taken =
            |icon: &str| -> Vec<String> { icons(&app, Some(icon), None).into_iter().map(|i| i.folder).collect() };
        assert_eq!(taken("/usr/share/vendor/logo.png"), ["hicolor/512x512/apps"]);
        assert_eq!(taken("/usr/share/vendor/logo.svg"), ["hicolor/scalable/apps"]);
        for slashes in ["//", "///"] {
            let icon = format!("{slashes}usr/share//vendor/logo.png");
            assert_eq!(taken(&icon), ["hicolor/512x512/apps"], "{icon}");
        }
        let outside = dir.path().join("outside.png");
        for none in [
            "/usr/share/vendor/logo.xpm",
            "/../outside.png",
            "//../outside.png",
            "//",
            outside.to_str().unwrap(),
        ] {
            assert!(taken(none).is_empty(), "{none}");
        }
    }

    fn png(edge: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&edge.to_be_bytes());
        bytes.extend_from_slice(&edge.to_be_bytes());
        bytes
    }

    #[test]
    fn icons_come_from_hicolor_or_else_from_the_recipe_s_pattern() {
        let dir = TempDir::new().unwrap();
        let app = dir.path();
        let logos = app.join("opt/vendor");
        std::fs::create_dir_all(&logos).unwrap();
        for edge in [16, 48, 256, 100] {
            std::fs::write(logos.join(format!("logo_{edge}.png")), png(edge)).unwrap();
        }
        let pattern = Some("opt/vendor/logo_{size}.png");
        for icon in [Some("vendor-app"), Some("/opt/vendor/logo.png"), None] {
            let found = icons(app, icon, pattern);
            let folders: Vec<&str> = found.iter().map(|i| i.folder.as_str()).collect();
            assert_eq!(
                folders,
                ["hicolor/16x16/apps", "hicolor/48x48/apps", "hicolor/256x256/apps"],
                "icon={icon:?}"
            );
        }
        assert!(icons(app, Some("vendor-app"), None).is_empty());
        assert!(icons(app, Some("../x"), None).is_empty());

        let themed = app.join(HICOLOR).join("64x64/apps");
        std::fs::create_dir_all(&themed).unwrap();
        std::fs::write(themed.join("vendor-app.png"), png(64)).unwrap();
        let found = icons(app, Some("vendor-app"), pattern);
        assert_eq!(found.len(), 1, "hicolor's own come first, and alone");
        assert_eq!(found[0].folder, "hicolor/64x64/apps");
    }

    #[test]
    fn icons_are_taken_smallest_first_at_each_size_hicolor_has_a_folder_for() {
        let folders: Vec<String> = [16, 22, 24, 32, 36, 48, 64, 72, 96, 128, 192, 256, 512, 1024]
            .iter()
            .map(|edge| format!("hicolor/{edge}x{edge}/apps"))
            .collect();
        let taken = |found: Vec<Icon>| found.into_iter().map(|i| i.folder).collect::<Vec<String>>();

        let dir = TempDir::new().unwrap();
        let app = dir.path();
        let logos = app.join("opt/vendor");
        std::fs::create_dir_all(&logos).unwrap();
        for edge in [1024, 512, 256, 192, 128, 100, 96, 72, 64, 48, 36, 32, 24, 22, 16, 8] {
            std::fs::write(logos.join(format!("logo_{edge}.png")), png(edge)).unwrap();
        }
        assert_eq!(
            taken(icons(app, Some("vendor-app"), Some("opt/vendor/logo_{size}.png"))),
            folders
        );

        for edge in [1024, 512, 256, 192, 128, 100, 96, 72, 64, 48, 36, 32, 24, 22, 16, 8] {
            let themed = app.join(HICOLOR).join(format!("{edge}x{edge}/apps"));
            std::fs::create_dir_all(&themed).unwrap();
            std::fs::write(themed.join("vendor-app.png"), png(edge)).unwrap();
        }
        assert_eq!(taken(icons(app, Some("vendor-app"), None)), folders);
    }
}
