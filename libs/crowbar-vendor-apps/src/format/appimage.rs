//! An AppImage: one runnable file, a small ELF program, its runtime, with
//! the app's files after it in a squashfs image. The command keeps the file
//! whole, under a name with no version, and runs none of it: it reads the
//! launcher entry and the icons out of the squashfs itself, in this process.
//! So nothing the vendor wrote runs before the person starts the app, and
//! the install needs no FUSE, which the app needs only when it starts.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use backhand::{FilesystemReader, InnerNode, Node, SquashfsFileReader};
use crowbar_actions::apps::HICOLOR_PNG_SIZES;
use crowbar_ipc::package_use::UseSearch;

/// The largest icon taken from an AppImage.
pub(crate) const MAX_ICON_BYTES: usize = 1 << 20;
/// The most icons taken from one AppImage.
pub(crate) const MAX_ICONS: usize = 32;
/// Where an AppImage keeps its icons, in the hicolor theme.
const HICOLOR: &str = "/usr/share/icons/hicolor";
/// How many symbolic links inside the image are followed to reach a file.
const MAX_LINKS: usize = 8;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
/// The AppImage's name in the app's folder: the app's name, with no version,
/// so the app's own updater, which replaces the file it was started from,
/// keeps it where the launcher entry or its `[start]` script looks for it.
pub(crate) fn file_name(app: &str) -> String {
    format!("{app}.AppImage")
}

/// An AppImage opened for reading.
pub(crate) struct AppImage {
    fs: FilesystemReader<'static>,
    /// Each node's place in `fs.files()`, by its path in the image.
    index: HashMap<PathBuf, usize>,
}

/// An icon taken from an AppImage: the folder under `~/.local/share/icons`
/// it goes in, such as `hicolor/64x64/apps`, or none for its top, its kind,
/// and its bytes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Icon {
    pub(crate) folder: String,
    pub(crate) extension: &'static str,
    pub(crate) bytes: Vec<u8>,
}

/// Where the squashfs starts, from the runtime's first 64 bytes: past the
/// runtime's section headers, which end its ELF file, as the AppImage
/// runtime itself finds it.
fn payload_offset(head: &[u8]) -> Result<u64, String> {
    if head.len() < 64 || &head[..4] != b"\x7fELF" {
        return Err("the download is not an AppImage: it is not an ELF program".into());
    }
    if &head[8..11] != b"AI\x02" {
        return Err("the download is not an AppImage of type 2, the kind with a squashfs inside".into());
    }
    if head[4] != 2 || head[5] != 1 {
        return Err("the AppImage's runtime is not a 64-bit little-endian program".into());
    }
    let u16_at = |at: usize| u64::from(u16::from_le_bytes([head[at], head[at + 1]]));
    let shoff_bytes: [u8; 8] = head
        .get(0x28..0x30)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| "the AppImage's runtime has a broken header".to_string())?;
    let shoff = u64::from_le_bytes(shoff_bytes);
    shoff
        .checked_add(u16_at(0x3a) * u16_at(0x3c))
        .ok_or_else(|| "the AppImage's runtime has a broken header".to_string())
}

pub(crate) fn check_dwarfs(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::FileExt;
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0; 64];
    file.read_exact_at(&mut head, 0).map_err(|e| e.to_string())?;
    let mut magic = [0; 6];
    file.read_exact_at(&mut magic, payload_offset(&head)?)
        .map_err(|e| e.to_string())?;
    if &magic != b"DWARFS" {
        return Err("expected a DwarFS AppImage for the terminal launcher".into());
    }
    Ok(())
}

impl AppImage {
    pub(crate) fn open(path: &Path) -> Result<AppImage, String> {
        let mut file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut head = [0; 64];
        let read = file
            .read(&mut head)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let offset = payload_offset(&head[..read])?;
        let fs = FilesystemReader::from_reader_with_offset(BufReader::new(file), offset)
            .map_err(|e| format!("the AppImage's squashfs cannot be read: {e}"))?;
        let index = fs
            .files()
            .enumerate()
            .map(|(i, node)| (node.fullpath.clone(), i))
            .collect();
        Ok(AppImage { fs, index })
    }

    fn node(&self, path: &Path) -> Option<&Node<SquashfsFileReader>> {
        self.index.get(path).and_then(|&i| self.fs.files().nth(i))
    }

    /// The file at `path` in the image, following links that stay inside
    /// it, or None when there is no file there or it is larger than `limit`.
    fn read(&self, path: &Path, limit: usize) -> Option<Vec<u8>> {
        let mut path = path.to_path_buf();
        for _ in 0..=MAX_LINKS {
            match &self.node(&path)?.inner {
                InnerNode::File(file) => {
                    if file.file_len() > limit {
                        return None;
                    }
                    let mut bytes = Vec::with_capacity(file.file_len());
                    self.fs.file(file).reader().read_to_end(&mut bytes).ok()?;
                    return Some(bytes);
                }
                InnerNode::Symlink(link) => path = resolve(&path, &link.link),
                _ => return None,
            }
        }
        None
    }

    pub(crate) fn search(&self, search: &mut UseSearch<'_>) -> Result<(), String> {
        for node in self.fs.files() {
            match &node.inner {
                InnerNode::File(file) => search.read("", self.fs.file(file).reader()),
                InnerNode::Symlink(link) => search.read("", link.link.as_os_str().as_bytes()),
                _ => Ok(()),
            }
            .map_err(|e| format!("{} in the AppImage: {e}", node.fullpath.display()))?;
        }
        Ok(())
    }

    /// The launcher entry at the image's top: its file name and its text.
    /// `named` picks one where there are more.
    pub(crate) fn entry(&self, named: Option<&str>) -> Result<(String, String), String> {
        let at_top: Vec<String> = self
            .fs
            .files()
            .filter(|node| node.fullpath.parent() == Some(Path::new("/")))
            .filter_map(|node| node.fullpath.file_name()?.to_str().map(String::from))
            .filter(|name| name.ends_with(".desktop"))
            .collect();
        let name = match (named, at_top.as_slice()) {
            (Some(named), _) if at_top.iter().any(|n| n == named) => named.to_string(),
            (Some(named), _) => return Err(format!("the AppImage holds no launcher entry {named}")),
            (None, [one]) => one.clone(),
            (None, []) => return Err("the AppImage holds no launcher entry".into()),
            (None, more) => {
                return Err(format!(
                    "the AppImage holds {} launcher entries, so the recipe must name one in `desktop.entry`",
                    more.len()
                ));
            }
        };
        let bytes = self
            .read(&Path::new("/").join(&name), crate::desktop_entry::MAX_BYTES)
            .ok_or_else(|| format!("the AppImage's launcher entry {name} cannot be read, or is too large"))?;
        let text =
            String::from_utf8(bytes).map_err(|_| format!("the AppImage's launcher entry {name} is not UTF-8"))?;
        Ok((name, text))
    }

    /// The icons the image holds for the icon its entry names: each size in
    /// its hicolor theme, or else the icon at its top, or its `.DirIcon`.
    pub(crate) fn icons(&self, icon: &str) -> Vec<Icon> {
        if icon.is_empty() || icon.contains('/') || icon.starts_with('.') {
            return Vec::new();
        }
        let mut icons = Vec::new();
        // The largest PNG of a size hicolor has no folder for.
        let mut odd: Option<(u32, Vec<u8>)> = None;
        let mut paths: Vec<&PathBuf> = self.index.keys().collect();
        paths.sort();
        for path in paths {
            let Ok(rest) = path.strip_prefix(HICOLOR) else {
                continue;
            };
            let parts: Vec<&str> = rest.iter().filter_map(|p| p.to_str()).collect();
            let [size, "apps", file] = parts.as_slice() else {
                continue;
            };
            let extension = match file.strip_prefix(icon) {
                Some(".png") if square_size(size).is_some() => "png",
                Some(".svg") if *size == "scalable" => "svg",
                _ => continue,
            };
            if let Some(edge) = square_size(size).filter(|edge| !HICOLOR_PNG_SIZES.contains(edge)) {
                if odd.as_ref().is_none_or(|(had, _)| edge > *had)
                    && let Some(bytes) = self.read(path, MAX_ICON_BYTES).filter(|b| is_kind(b, "png"))
                {
                    odd = Some((edge, bytes));
                }
                continue;
            }
            if let Some(bytes) = self.read(path, MAX_ICON_BYTES).filter(|b| is_kind(b, extension)) {
                icons.push(Icon {
                    folder: format!("hicolor/{size}/apps"),
                    extension,
                    bytes,
                });
            }
            if icons.len() == MAX_ICONS {
                break;
            }
        }
        if let Some((_, bytes)) = odd
            && icons.len() < MAX_ICONS
        {
            icons.push(png_at_its_size(None, bytes));
        }
        if !icons.is_empty() {
            return icons;
        }
        let top = [format!("/{icon}.svg"), format!("/{icon}.png"), "/.DirIcon".into()];
        for path in top {
            let Some(bytes) = self.read(Path::new(&path), MAX_ICON_BYTES) else {
                continue;
            };
            if is_kind(&bytes, "svg") {
                return vec![Icon {
                    folder: "hicolor/scalable/apps".into(),
                    extension: "svg",
                    bytes,
                }];
            }
            if let Some(edge) = png_square_edge(&bytes) {
                return vec![png_at_its_size(Some(edge), bytes)];
            }
        }
        Vec::new()
    }
}

/// The version the AppImage at `path` gives in its launcher entry,
/// `X-AppImage-Version`. Read from the file each time, so it is the version
/// of what the app's own updater last put there.
pub(crate) fn version(path: &Path, entry: &str) -> Result<String, String> {
    let (_, text) = AppImage::open(path)?.entry(Some(entry))?;
    crate::desktop_entry::value(&text, "X-AppImage-Version")
        .filter(|v| !v.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("its launcher entry {entry} gives no X-AppImage-Version"))
}

/// Where a link at `at` in the image leads, kept inside the image.
fn resolve(at: &Path, link: &Path) -> PathBuf {
    let mut out = PathBuf::from("/");
    let start = if link.is_absolute() {
        PathBuf::new()
    } else {
        at.parent().unwrap_or(Path::new("/")).to_path_buf()
    };
    for part in start.components().chain(link.components()) {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// A PNG icon where a launcher finds it: in hicolor's folder for its size,
/// when hicolor has one, else at the top of `~/.local/share/icons`.
pub(crate) fn png_at_its_size(edge: Option<u32>, bytes: Vec<u8>) -> Icon {
    let folder = match edge {
        Some(edge) if HICOLOR_PNG_SIZES.contains(&edge) => format!("hicolor/{edge}x{edge}/apps"),
        _ => String::new(),
    };
    Icon {
        folder,
        extension: "png",
        bytes,
    }
}

/// The edge of a hicolor size folder such as `64x64`.
fn square_size(folder: &str) -> Option<u32> {
    let (w, h) = folder.split_once('x')?;
    let edge = w.parse::<u32>().ok().filter(|e| (1..=1024).contains(e))?;
    (w == h).then_some(edge)
}

pub(crate) fn is_kind(bytes: &[u8], extension: &str) -> bool {
    match extension {
        "png" => bytes.starts_with(PNG),
        "svg" => std::str::from_utf8(bytes).is_ok_and(|text| text.contains("<svg")),
        _ => false,
    }
}

/// A PNG's edge, from its header, when it is square.
pub(super) fn png_square_edge(bytes: &[u8]) -> Option<u32> {
    if !bytes.starts_with(PNG) || bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width == height && (1..=1024).contains(&width)).then_some(width)
}

pub(crate) fn recipe_icon(recipe: &Path, name: &str) -> Result<Icon, String> {
    let folder = recipe.parent().ok_or("the recipe has no parent folder")?;
    let limit = MAX_ICON_BYTES as u64;
    let (file, _) = crowbar_fs::open_regular_beneath_nofollow(folder, Path::new(name), Some(limit))
        .map_err(|e| format!("cannot open launcher icon {name}: {e}"))?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read launcher icon {name}: {e}"))?;
    let edge = png_square_edge(&bytes)
        .filter(|_| bytes.len() <= MAX_ICON_BYTES)
        .ok_or_else(|| format!("launcher icon {name} must be a square PNG up to 1024 pixels and {limit} bytes"))?;
    Ok(png_at_its_size(Some(edge), bytes))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use backhand::compression::Compressor;
    use backhand::{FilesystemCompressor, FilesystemWriter, NodeHeader};
    use tempfile::TempDir;

    /// What goes in a test's AppImage: a file with its bytes, or a link.
    pub(crate) enum Part<'a> {
        File(&'a str, &'a [u8]),
        Link(&'a str, &'a str),
    }

    /// A small AppImage built for a test: a stand-in for the runtime, 64
    /// bytes of ELF header that say where the squashfs starts, and a
    /// squashfs holding `parts`. Nothing in it runs.
    pub(crate) fn appimage(parts: &[Part]) -> Vec<u8> {
        let mut writer = FilesystemWriter::default();
        writer.set_compressor(FilesystemCompressor::new(Compressor::Gzip, None).unwrap());
        let header = NodeHeader::new(0o755, 0, 0, 0);
        for part in parts {
            let path = match part {
                Part::File(path, _) | Part::Link(path, _) => Path::new(path),
            };
            if let Some(parent) = path.parent().filter(|p| *p != Path::new("/")) {
                writer.push_dir_all(parent, header).unwrap();
            }
            match part {
                Part::File(path, bytes) => writer.push_file(std::io::Cursor::new(*bytes), path, header).unwrap(),
                Part::Link(path, to) => writer.push_symlink(*to, path, header).unwrap(),
            }
        }
        let mut squashfs = std::io::Cursor::new(Vec::new());
        writer.write(&mut squashfs).unwrap();
        let mut file = runtime_header(64);
        file.extend(squashfs.into_inner());
        file
    }

    /// An ELF64 header with the AppImage's mark and no section headers but
    /// one at `end`, so the squashfs starts there.
    fn runtime_header(end: u64) -> Vec<u8> {
        let mut head = vec![0; 64];
        head[..4].copy_from_slice(b"\x7fELF");
        head[4] = 2;
        head[5] = 1;
        head[6] = 1;
        head[8..11].copy_from_slice(b"AI\x02");
        head[0x28..0x30].copy_from_slice(&end.to_le_bytes());
        head
    }

    /// A PNG's signature and header, enough to be told for one.
    fn png(edge: u32) -> Vec<u8> {
        let mut bytes = PNG.to_vec();
        bytes.extend([0, 0, 0, 13]);
        bytes.extend(b"IHDR");
        bytes.extend(edge.to_be_bytes());
        bytes.extend(edge.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0]);
        bytes
    }

    const ENTRY: &[u8] =
        b"[Desktop Entry]\nType=Application\nName=App\nExec=AppRun %U\nIcon=app\nX-AppImage-Version=1.2.3\n";

    fn open(parts: &[Part]) -> (TempDir, AppImage) {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("app.AppImage");
        std::fs::write(&path, appimage(parts)).unwrap();
        let image = AppImage::open(&path).unwrap();
        (dir, image)
    }

    #[test]
    fn the_squashfs_starts_past_the_runtime_s_section_headers() {
        let mut head = runtime_header(1000);
        head[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        head[0x3c..0x3e].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(payload_offset(&head).unwrap(), 1000 + 64 * 3);
        // The numbers T3 Code's AppImage of release v0.1.13 gives.
        let mut head = runtime_header(942_712);
        head[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        head[0x3c..0x3e].copy_from_slice(&30u16.to_le_bytes());
        assert_eq!(payload_offset(&head).unwrap(), 944_632);
    }

    #[test]
    fn a_file_that_is_not_an_appimage_of_type_2_is_refused() {
        assert!(payload_offset(b"#!/bin/sh\n").unwrap_err().contains("not an ELF"));
        let mut head = runtime_header(64);
        head[10] = 1;
        assert!(payload_offset(&head).unwrap_err().contains("type 2"));
        let mut head = runtime_header(64);
        head[4] = 1;
        assert!(payload_offset(&head).unwrap_err().contains("64-bit"));
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("broken.AppImage");
        let mut bytes = runtime_header(64);
        bytes.extend(b"not a squashfs");
        std::fs::write(&path, bytes).unwrap();
        assert!(AppImage::open(&path).err().unwrap().contains("squashfs"));
    }

    #[test]
    fn the_entry_and_its_version_are_read_from_inside_the_appimage() {
        let (dir, image) = open(&[Part::File("/app.desktop", ENTRY), Part::File("/AppRun", b"#!/bin/sh\n")]);
        let (name, text) = image.entry(None).unwrap();
        assert_eq!((name.as_str(), text.as_bytes()), ("app.desktop", ENTRY));
        assert_eq!(
            version(&dir.path().join("app.AppImage"), "app.desktop").unwrap(),
            "1.2.3"
        );
    }

    #[test]
    fn an_appimage_with_no_entry_or_several_needs_the_recipe_to_name_one() {
        let (_dir, image) = open(&[Part::File("/AppRun", b"#!/bin/sh\n")]);
        assert!(image.entry(None).unwrap_err().contains("no launcher entry"));
        let (_dir, image) = open(&[Part::File("/a.desktop", ENTRY), Part::File("/b.desktop", ENTRY)]);
        assert!(image.entry(None).unwrap_err().contains("`desktop.entry`"));
        assert_eq!(image.entry(Some("b.desktop")).unwrap().0, "b.desktop");
        assert!(
            image
                .entry(Some("c.desktop"))
                .unwrap_err()
                .contains("no launcher entry c.desktop")
        );
    }

    #[test]
    fn each_hicolor_size_is_taken_and_nothing_else() {
        let (png64, png128, svg) = (png(64), png(128), b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec());
        let (_dir, image) = open(&[
            Part::File("/app.desktop", ENTRY),
            Part::File("/usr/share/icons/hicolor/64x64/apps/app.png", &png64),
            Part::Link(
                "/usr/share/icons/hicolor/128x128/apps/app.png",
                "../../../../../../big.png",
            ),
            Part::File("/big.png", &png128),
            Part::File("/usr/share/icons/hicolor/scalable/apps/app.svg", &svg),
            Part::File("/usr/share/icons/hicolor/64x48/apps/app.png", &png64),
            Part::File("/usr/share/icons/hicolor/32x32/apps/other.png", &png64),
            Part::File("/usr/share/icons/hicolor/32x32/apps/app.png", b"not a png"),
            Part::File("/usr/share/icons/hicolor/48x48/apps/app.svg", &svg),
        ]);
        let icons = image.icons("app");
        let found: Vec<(&str, &str)> = icons.iter().map(|i| (i.folder.as_str(), i.extension)).collect();
        assert_eq!(
            found,
            [
                ("hicolor/128x128/apps", "png"),
                ("hicolor/64x64/apps", "png"),
                ("hicolor/scalable/apps", "svg")
            ]
        );
        assert_eq!(icons[0].bytes, png128);
        assert!(image.icons("../app").is_empty());
    }

    #[test]
    fn with_no_hicolor_icon_the_dir_icon_is_taken_at_its_own_size() {
        let icon = png(256);
        let (_dir, image) = open(&[
            Part::File("/app.desktop", ENTRY),
            Part::Link("/.DirIcon", "/../../icon.png"),
            Part::File("/icon.png", &icon),
        ]);
        assert_eq!(
            image.icons("app"),
            [Icon {
                folder: "hicolor/256x256/apps".into(),
                extension: "png",
                bytes: icon
            }]
        );
        let (_dir, image) = open(&[
            Part::File("/app.desktop", ENTRY),
            Part::File("/.DirIcon", &png(300)[..20]),
        ]);
        assert!(image.icons("app").is_empty());
    }

    #[test]
    fn a_png_of_a_size_hicolor_has_no_folder_for_goes_at_the_top_of_the_icons() {
        let (odd, small) = (png(200), png(150));
        let (_dir, image) = open(&[Part::File("/app.desktop", ENTRY), Part::File("/.DirIcon", &odd)]);
        assert_eq!(
            image.icons("app"),
            [Icon {
                folder: String::new(),
                extension: "png",
                bytes: odd.clone()
            }]
        );
        let png64 = png(64);
        let (_dir, image) = open(&[
            Part::File("/app.desktop", ENTRY),
            Part::File("/usr/share/icons/hicolor/64x64/apps/app.png", &png64),
            Part::File("/usr/share/icons/hicolor/200x200/apps/app.png", &odd),
            Part::File("/usr/share/icons/hicolor/150x150/apps/app.png", &small),
        ]);
        let found: Vec<_> = image.icons("app").into_iter().map(|i| (i.folder, i.bytes)).collect();
        assert_eq!(found, [("hicolor/64x64/apps".to_string(), png64), (String::new(), odd)]);
    }

    #[test]
    fn a_link_that_loops_leads_nowhere() {
        let (_dir, image) = open(&[
            Part::Link("/a.desktop", "b.desktop"),
            Part::Link("/b.desktop", "a.desktop"),
        ]);
        assert!(image.entry(Some("a.desktop")).unwrap_err().contains("cannot be read"));
    }

    #[test]
    fn a_link_cannot_lead_out_of_the_image() {
        assert_eq!(
            resolve(Path::new("/a/b"), Path::new("../../../../etc/passwd")),
            Path::new("/etc/passwd")
        );
        assert_eq!(resolve(Path::new("/a/b"), Path::new("/x/./y")), Path::new("/x/y"));
        assert_eq!(resolve(Path::new("/a/b"), Path::new("c")), Path::new("/a/c"));
    }
}
