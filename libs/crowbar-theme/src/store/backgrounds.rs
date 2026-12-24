// SPDX-License-Identifier: MIT

use super::{SYSTEM_THEMES_DIR, ThemeStore, collection, contained, installed_root};
#[cfg(feature = "images")]
use crate::{ActiveTheme, wallpaper};
use crate::{Theme, artwork, is_builtin_id, preferences::Wallpaper, slugify, validate_filename, validate_slug};
use std::path::{Path, PathBuf};

const SUPPORTED_IMAGE_EXTS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

impl ThemeStore {
    #[cfg(feature = "test-support")]
    pub fn with_fixture_art(mut self, folder: PathBuf) -> Self {
        self.fixture_art = Some(folder);
        self
    }

    pub fn wallpaper_path(&self, wallpaper: Wallpaper) -> PathBuf {
        #[cfg(feature = "test-support")]
        if let Some(folder) = &self.fixture_art {
            return folder.join(wallpaper.background_filename());
        }
        shell_asset_path(wallpaper.asset_name())
    }

    fn shipped_background(&self, name: &str) -> Option<PathBuf> {
        #[cfg(feature = "test-support")]
        if let Some(folder) = &self.fixture_art {
            let path = folder.join(name);
            return path.is_file().then_some(path);
        }
        builtin_background_path(name, ShellAssetName::Shipped)
    }

    /// Names in this theme that resolve to the shell's own built-in artwork.
    pub fn shipped_backgrounds(&self, theme: &Theme) -> Vec<String> {
        Wallpaper::ALL
            .into_iter()
            .map(Wallpaper::background_filename)
            .filter(|name| theme.backgrounds.iter().any(|entry| entry == name))
            .filter(|name| {
                let Some(path) = self.resolve_background_path(theme, Some(name)) else {
                    return false;
                };
                let installed_copy = is_builtin_id(&theme.id)
                    && [self.system_dir.as_path(), Path::new(SYSTEM_THEMES_DIR)]
                        .iter()
                        .any(|root| path == root.join(&theme.id).join("backgrounds").join(name));
                installed_copy || self.shipped_background(name).as_ref() == Some(&path)
            })
            .map(str::to_owned)
            .collect()
    }

    /// The original family eligible for native rendering of this installed artwork.
    pub fn collection_family<'a>(&self, theme: &'a Theme, file: &str) -> Option<&'a str> {
        let root = installed_root(theme)?;
        let own = |folder: &PathBuf| folder.join("backgrounds").join(file).exists();
        if root.parent()? != self.system_dir.join(collection::DIRECTORY)
            || !theme.backgrounds.iter().any(|entry| entry == file)
            || (!theme.builtin && theme.root_dir.as_ref().is_some_and(own))
        {
            return None;
        }
        root.file_name()?.to_str().filter(|id| collection::is_original(id))
    }

    /// Match a bundled wallpaper to its installed original, including the published pixels.
    #[cfg(feature = "images")]
    pub fn original_family(&self, active: &ActiveTheme, info: &wallpaper::Info, rgba: &[u8]) -> Option<String> {
        if info.origin != wallpaper::Origin::Bundled || active.background_revision.as_ref() != Some(&info.revision) {
            return None;
        }
        let file = active.background.as_deref()?;
        let theme = self.get_theme(&active.theme_id)?;
        let family = self.collection_family(&theme, file)?;
        let path = self.resolve_background_path(&theme, Some(file))?;
        if active.background_path.as_ref() != Some(&path) {
            return None;
        }
        let image = crate::images::load(&path).ok()?;
        if image.dimensions() != (info.width, info.height) || image.as_raw() != rgba {
            return None;
        }
        Some(family.to_owned())
    }

    /// Name a picture to add to the theme `id`, after the file it came from. `taken` is the
    /// theme's list so far. A name that a file in the person's folder for the theme has is not
    /// used either, because one edit can drop a picture and add another of the same name.
    pub fn background_name(&self, source: &Path, id: Option<&str>, taken: &[String]) -> Result<String, String> {
        let extension = source
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or_default(str::to_ascii_lowercase);
        let stem = slugify(source.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default());
        let stem = if stem.is_empty() { "background" } else { &stem };
        let own = id
            .filter(|id| validate_slug(id).is_ok())
            .map(|id| self.user_themes_dir().join(id).join("backgrounds"));
        let on_disk = |name: &str| {
            own.as_ref()
                .is_some_and(|dir| dir.join(name).symlink_metadata().is_ok())
        };
        let name = (1..)
            .map(|count| match count {
                1 => format!("{stem}.{extension}"),
                _ => format!("{stem}-{count}.{extension}"),
            })
            .find(|name| !taken.contains(name) && !on_disk(name))
            .filter(|name| is_background_name(name));
        name.ok_or_else(|| "Choose a png, jpg, jpeg, webp, bmp, gif, tif, or tiff picture.".to_owned())
    }

    /// Resolve a background filename for `theme` to an existing file on disk, if available.
    ///
    /// Search order:
    /// 1. `theme.root_dir/backgrounds/<bg>` or the installed family's shared `wallpapers/<bg>`,
    ///    and for an edited theme the same places of its original
    /// 2. `<system_dir>/<theme.id>/backgrounds/<bg>`
    /// 3. `/usr/share/crowbaros/themes/<theme.id>/backgrounds/<bg>`
    /// 4. In a checkout, the embedded theme’s bundle under Base
    /// 5. Where [`builtin_background_path`] finds it, under either of its names
    pub fn resolve_background_path(&self, theme: &Theme, bg: Option<&str>) -> Option<PathBuf> {
        validate_slug(&theme.id).ok()?;
        let filename = match bg {
            Some(name) => {
                validate_filename(name).ok()?;
                name
            }
            None => theme.backgrounds.first().map(String::as_str)?,
        };
        if validate_filename(filename).is_err() {
            return None;
        }

        let inside = |root: &Path| {
            let candidate = root.join("backgrounds").join(filename);
            (candidate.is_file() && contained(&candidate, root)).then_some(candidate)
        };
        let mut installed = theme.root_dir.as_ref();
        if !theme.builtin {
            if let Some(own) = installed.and_then(|root| inside(root)) {
                return Some(own);
            }
            installed = theme.original.as_ref();
        }
        if let Some(root) = installed {
            let releases = self.releases_dir();
            let released = root.starts_with(&releases);
            let shared = root.parent() == Some(&self.system_dir.join(collection::DIRECTORY));
            if (released || shared) && !theme.backgrounds.iter().any(|name| name == filename) {
                return None;
            }
            if released {
                return super::releases::picture(&releases, root, filename);
            }
            if shared {
                return collection::picture(root, filename);
            }
            if let Some(found) = inside(root) {
                return Some(found);
            }
        }

        let sys_candidate = self.system_dir.join(&theme.id).join("backgrounds").join(filename);
        if sys_candidate.is_file() {
            return Some(sys_candidate);
        }

        #[cfg(feature = "test-support")]
        if self.fixture_art.is_some() {
            return self.shipped_background(filename);
        }

        let installed_theme_bg = PathBuf::from(SYSTEM_THEMES_DIR)
            .join(&theme.id)
            .join("backgrounds")
            .join(filename);
        if installed_theme_bg.is_file() {
            return Some(installed_theme_bg);
        }

        if is_builtin_id(&theme.id) {
            let bundle = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../base/desktop/themes")
                .join(&theme.id);
            let candidate = bundle.join("backgrounds").join(filename);
            if candidate.is_file() && contained(&candidate, &bundle) {
                return Some(candidate);
            }
        }

        builtin_background_path(filename, ShellAssetName::OwnThenShipped)
    }
}

/// Which of a built-in background's names the shell's asset folders are searched for.
///
/// The shell ships `signal-feather.png` as `wallpaper.png`, and every other
/// built-in background under its own name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellAssetName {
    /// The background's own name, then the name the shell ships it under.
    OwnThenShipped,
    /// Only the name the shell ships it under.
    Shipped,
}

/// The folder the shell's assets and the built-in backgrounds are installed in.
pub const SHELL_ASSETS_DIR: &str = "/usr/share/crowbaros-shell";

/// Resolve the exact installed or checkout asset the shell draws.
pub fn shell_asset_path(name: &str) -> PathBuf {
    let installed = Path::new(SHELL_ASSETS_DIR).join(name);
    if installed.exists() {
        installed
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/shell/assets")
            .join(name)
    }
}

/// Find the image of the built-in background `filename` on disk, if it is there.
///
/// Search order:
/// 1. `/usr/share/crowbaros-shell/`, under the names `shell_asset` asks for
/// 2. In a checkout, `apps/shell/assets/`, under the same names
/// 3. In a checkout, the brand kit's wallpapers, where `quiet-signal.png` is
///    `quiet-signal-4k.png`
pub fn builtin_background_path(filename: &str, shell_asset: ShellAssetName) -> Option<PathBuf> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let folders = BuiltinFolders {
        installed: PathBuf::from(SHELL_ASSETS_DIR),
        checkout_shell_assets: manifest_dir.join("../../apps/shell/assets"),
        brand_kit: manifest_dir.join("../../docs/branding/crowbaros-brand-kit/wallpapers"),
    };
    folders
        .candidates(filename, shell_asset)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

struct BuiltinFolders {
    installed: PathBuf,
    checkout_shell_assets: PathBuf,
    brand_kit: PathBuf,
}

impl BuiltinFolders {
    fn candidates(&self, filename: &str, shell_asset: ShellAssetName) -> Vec<PathBuf> {
        if validate_filename(filename).is_err() {
            return Vec::new();
        }
        let shipped = match filename {
            "signal-feather.png" => "wallpaper.png",
            other => other,
        };
        let own = (shell_asset == ShellAssetName::OwnThenShipped && shipped != filename).then_some(filename);
        let brand = match filename {
            "quiet-signal.png" => "quiet-signal-4k.png",
            other => other,
        };
        [&self.installed, &self.checkout_shell_assets]
            .into_iter()
            .flat_map(|folder| own.into_iter().chain([shipped]).map(|name| folder.join(name)))
            .chain([self.brand_kit.join(brand)])
            .collect()
    }
}

/// Read a bounded wallpaper recipe without following links for parsing or a digest comparison.
pub fn read_recipe(path: &Path) -> Result<Vec<u8>, String> {
    let invalid = || "Choose a local wallpaper recipe of at most 1 KiB without links.".to_owned();
    let root = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().ok_or_else(invalid)?;
    crowbar_fs::refuse_symlink_ancestors(root).map_err(|_| invalid())?;
    super::read_bundle_file(root, Path::new(name), artwork::MAX_RECIPE_BYTES).map_err(|_| invalid())
}

pub(super) fn is_background_name(name: &str) -> bool {
    let extension = Path::new(name).extension().and_then(|ext| ext.to_str());
    validate_filename(name).is_ok()
        && extension.is_some_and(|ext| SUPPORTED_IMAGE_EXTS.contains(&ext) || ext == artwork::EXTENSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Layout {
        root: PathBuf,
        folders: BuiltinFolders,
    }

    impl Layout {
        fn new(files: &[&str]) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let root = std::env::temp_dir().join(format!(
                "crowbar-theme-builtin-backgrounds-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            for file in files {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"image").unwrap();
            }
            let folders = BuiltinFolders {
                installed: root.join("installed"),
                checkout_shell_assets: root.join("assets"),
                brand_kit: root.join("brand"),
            };
            Self { root, folders }
        }

        fn installed() -> Self {
            Self::new(&[
                "installed/wallpaper.png",
                "installed/nightwatch.png",
                "installed/mark.png",
                "installed/quiet-signal.png",
            ])
        }

        fn checkout() -> Self {
            Self::new(&[
                "assets/wallpaper.png",
                "assets/nightwatch.png",
                "assets/mark.png",
                "assets/quiet-signal.png",
                "brand/signal-feather.png",
                "brand/nightwatch.png",
                "brand/quiet-signal-4k.png",
            ])
        }

        fn candidates(&self, filename: &str, shell_asset: ShellAssetName) -> Vec<String> {
            self.folders
                .candidates(filename, shell_asset)
                .iter()
                .map(|path| path.strip_prefix(&self.root).unwrap().to_str().unwrap().to_owned())
                .collect()
        }

        fn found(&self, filename: &str, shell_asset: ShellAssetName) -> Option<String> {
            self.folders
                .candidates(filename, shell_asset)
                .into_iter()
                .find(|candidate| candidate.is_file())
                .map(|path| path.strip_prefix(&self.root).unwrap().to_str().unwrap().to_owned())
        }
    }

    impl Drop for Layout {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const BOTH: [ShellAssetName; 2] = [ShellAssetName::OwnThenShipped, ShellAssetName::Shipped];

    #[test]
    fn a_built_in_background_is_looked_for_in_the_shells_folders_and_then_the_brand_kit() {
        let layout = Layout::new(&[]);
        for (filename, candidates) in [
            (
                "nightwatch.png",
                [
                    "installed/nightwatch.png",
                    "assets/nightwatch.png",
                    "brand/nightwatch.png",
                ],
            ),
            (
                "quiet-signal.png",
                [
                    "installed/quiet-signal.png",
                    "assets/quiet-signal.png",
                    "brand/quiet-signal-4k.png",
                ],
            ),
            (
                "wallpaper.png",
                ["installed/wallpaper.png", "assets/wallpaper.png", "brand/wallpaper.png"],
            ),
            (
                "ocean-wave.png",
                [
                    "installed/ocean-wave.png",
                    "assets/ocean-wave.png",
                    "brand/ocean-wave.png",
                ],
            ),
        ] {
            for shell_asset in BOTH {
                assert_eq!(layout.candidates(filename, shell_asset), candidates, "{filename}");
            }
        }
        assert_eq!(
            layout.candidates("signal-feather.png", ShellAssetName::OwnThenShipped),
            [
                "installed/signal-feather.png",
                "installed/wallpaper.png",
                "assets/signal-feather.png",
                "assets/wallpaper.png",
                "brand/signal-feather.png",
            ]
        );
        assert_eq!(
            layout.candidates("signal-feather.png", ShellAssetName::Shipped),
            [
                "installed/wallpaper.png",
                "assets/wallpaper.png",
                "brand/signal-feather.png"
            ]
        );
        for filename in ["", ".", "..", "../wallpaper.png", "a/b.png", ".hidden.png"] {
            for shell_asset in BOTH {
                assert_eq!(layout.candidates(filename, shell_asset), [""; 0], "{filename:?}");
            }
        }
    }

    #[test]
    fn the_built_in_backgrounds_resolve_where_the_shell_is_installed_and_in_a_checkout() {
        for (layout, folder) in [(Layout::installed(), "installed"), (Layout::checkout(), "assets")] {
            for shell_asset in BOTH {
                for (filename, found) in [
                    ("signal-feather.png", Some("wallpaper.png")),
                    ("nightwatch.png", Some("nightwatch.png")),
                    ("quiet-signal.png", Some("quiet-signal.png")),
                    ("wallpaper.png", Some("wallpaper.png")),
                    ("ocean-wave.png", None),
                ] {
                    assert_eq!(
                        layout.found(filename, shell_asset),
                        found.map(|name| format!("{folder}/{name}")),
                        "{filename} in {folder}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_brand_kit_is_the_last_place_a_built_in_background_is_looked_for() {
        let layout = Layout::new(&[
            "brand/signal-feather.png",
            "brand/nightwatch.png",
            "brand/quiet-signal-4k.png",
        ]);
        for shell_asset in BOTH {
            for (filename, found) in [
                ("signal-feather.png", Some("brand/signal-feather.png")),
                ("nightwatch.png", Some("brand/nightwatch.png")),
                ("quiet-signal.png", Some("brand/quiet-signal-4k.png")),
                ("wallpaper.png", None),
            ] {
                assert_eq!(layout.found(filename, shell_asset).as_deref(), found, "{filename}");
            }
        }
    }

    #[test]
    fn only_a_search_under_both_names_finds_signal_feather_under_its_own_name_in_a_shell_folder() {
        let layout = Layout::new(&[
            "installed/signal-feather.png",
            "installed/wallpaper.png",
            "assets/signal-feather.png",
        ]);
        assert_eq!(
            layout
                .found("signal-feather.png", ShellAssetName::OwnThenShipped)
                .as_deref(),
            Some("installed/signal-feather.png")
        );
        assert_eq!(
            layout.found("signal-feather.png", ShellAssetName::Shipped).as_deref(),
            Some("installed/wallpaper.png")
        );
        let checkout = Layout::new(&["assets/signal-feather.png", "brand/signal-feather.png"]);
        assert_eq!(
            checkout
                .found("signal-feather.png", ShellAssetName::OwnThenShipped)
                .as_deref(),
            Some("assets/signal-feather.png")
        );
        assert_eq!(
            checkout.found("signal-feather.png", ShellAssetName::Shipped).as_deref(),
            Some("brand/signal-feather.png")
        );
    }
}
