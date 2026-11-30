//! The person's own launcher entries, and the icon every launcher entry names,
//! for the shell (ADR 0040).
//!
//! The shell runs as its own account and never reads the person's home (ADR
//! 0032), so the launcher, which runs as the person, reads the entries in
//! `~/.local/share/applications` for it. It also looks up the icon each entry
//! names, the person's and the system's, and draws it into a small square of
//! pixels, so no image decoder runs in the shell's account. The request takes
//! no argument: what is read is fixed here, and bounded in number and size.

use crate::sys::{self, Account};
use base64::Engine;
use resvg::{tiny_skia, usvg};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// The most of the person's entries one reply carries.
pub const MAX_ENTRIES: usize = 64;
/// The largest entry read, in bytes.
pub const MAX_ENTRY_BYTES: u64 = 64 << 10;
/// The most icons one reply carries, the person's entries' first.
pub const MAX_ICONS: usize = 128;
/// The largest icon file read, in bytes.
pub const MAX_ICON_FILE_BYTES: u64 = 256 << 10;
/// The largest PNG icon decoded, on either side.
const MAX_ICON_SOURCE_EDGE: u32 = 1024;
/// Each icon is drawn into a square this many pixels on a side.
pub const ICON_EDGE: u32 = 48;
/// The longest reply, newline included. The shell reads no more.
pub const MAX_REPLY_BYTES: usize = 4 << 20;
/// The longest `Icon=` value looked up.
const MAX_ICON_NAME: usize = 1024;
/// How many files are listed in a folder of entries, at most, before sorting.
const MAX_LISTED: usize = 4096;
/// PNG sizes in the hicolor theme, in the order they are looked for.
const PNG_SIZES: [u32; 9] = [64, 128, 48, 96, 256, 512, 32, 24, 16];

/// The folders the launcher reads. Tests give their own.
pub struct Places {
    /// The person's home.
    pub home: PathBuf,
    /// The person's user ID, who must own what is read in the home.
    pub uid: u32,
    /// Who owns the system's files: root.
    pub system_uid: u32,
    /// The system's folders of launcher entries, read only for the icons they name.
    pub system_applications: Vec<PathBuf>,
    /// The system's icon folders, each holding `hicolor/`.
    pub system_icons: Vec<PathBuf>,
    /// The system's folder of unthemed icons.
    pub pixmaps: PathBuf,
}

impl Places {
    /// Base's folders, as the shell's catalog reads them, for this person.
    pub fn for_person(person: &Account) -> Places {
        Places {
            home: person.dir.clone(),
            uid: person.uid,
            system_uid: 0,
            system_applications: vec!["/usr/local/share/applications".into(), "/usr/share/applications".into()],
            system_icons: vec!["/usr/local/share/icons".into(), "/usr/share/icons".into()],
            pixmaps: "/usr/share/pixmaps".into(),
        }
    }
}

/// The reply to `launcher_entries`: the person's entries, each with its text,
/// its full path, and whether its `TryExec` program is there, and the icons
/// they and the system's entries name, by the `Icon=` value that names each.
pub fn reply(places: &Places, path: &str) -> Result<Value, String> {
    let mut budget = MAX_REPLY_BYTES - 256;
    let mut omitted = 0;
    let mut entries = Vec::new();
    let mut names = Vec::new();
    for (id, text) in person_entries(places)? {
        let keys = desktop_keys(&text);
        let entry = json!({
            "id": id,
            "path": places.home.join(".local/share/applications").join(&id),
            "text": text,
            "available": keys.try_exec.is_none_or(|program| executable(program, path)),
        });
        let cost = entry.to_string().len() + 1;
        if entries.len() == MAX_ENTRIES || cost > budget {
            omitted += 1;
            continue;
        }
        budget -= cost;
        entries.push(entry);
        names.extend(keys.icon.map(str::to_string));
    }
    names.extend(system_icon_names(places));
    let mut icons = serde_json::Map::new();
    let mut seen = BTreeSet::new();
    for name in names {
        if icons.len() == MAX_ICONS || !seen.insert(name.clone()) {
            continue;
        }
        let Some(rgba) = icon(places, &name) else {
            continue;
        };
        let icon = json!({
            "width": ICON_EDGE,
            "height": ICON_EDGE,
            "rgba": base64::engine::general_purpose::STANDARD.encode(rgba),
        });
        let cost = icon.to_string().len() + name.len() * 6 + 4;
        if cost > budget {
            continue;
        }
        budget -= cost;
        icons.insert(name, icon);
    }
    Ok(json!({"ok": true, "entries": entries, "icons": icons, "omitted": omitted}))
}

/// The `Icon` and `TryExec` keys of an entry's `[Desktop Entry]` group.
#[derive(Debug, Default, PartialEq)]
struct Keys<'a> {
    icon: Option<&'a str>,
    try_exec: Option<&'a str>,
}

fn desktop_keys(text: &str) -> Keys<'_> {
    let mut keys = Keys::default();
    let mut main = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            main = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| main && !line.starts_with('#')) else {
            continue;
        };
        let value = Some(value.trim()).filter(|v| !v.is_empty());
        match key.trim() {
            "Icon" => keys.icon = value,
            "TryExec" => keys.try_exec = value,
            _ => {}
        }
    }
    keys
}

/// Whether `program` is an executable file, by its full path or on the
/// person's `PATH`, as the launcher sees it.
fn executable(program: &str, path: &str) -> bool {
    let runs = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return Path::new(program).is_absolute() && runs(Path::new(program));
    }
    std::env::split_paths(path).any(|dir| dir.is_absolute() && runs(&dir.join(program)))
}

/// Opens a directory, then each part of `relative` beneath it with no
/// symbolic link followed, the last as a file that may be a FIFO without
/// waiting for its writer.
fn open_beneath(root: &Path, relative: &Path) -> io::Result<File> {
    let root = root
        .to_str()
        .ok_or_else(|| io::Error::other("The folder is not UTF-8"))?;
    let mut directory: OwnedFd = sys::open_at(libc::AT_FDCWD, root, libc::O_RDONLY | libc::O_DIRECTORY)?;
    let parts: Vec<&str> = relative
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str().ok_or_else(|| io::Error::other("A name is not UTF-8")),
            _ => Err(io::Error::other("Only plain names are opened")),
        })
        .collect::<io::Result<_>>()?;
    let Some((file, folders)) = parts.split_last() else {
        return Err(io::Error::other("No file to open"));
    };
    for name in folders {
        directory = sys::open_at(directory.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    }
    Ok(File::from(sys::open_at(
        directory.as_raw_fd(),
        file,
        libc::O_RDONLY | libc::O_NONBLOCK,
    )?))
}

/// Who may own a file that is read.
#[derive(Clone, Copy)]
enum Owner {
    /// The person, with the file's one link.
    Person,
    /// The system.
    System,
    /// Either.
    Either,
}

/// Reads at most `max` bytes of a regular file the `owner` owns.
fn read_owned(mut file: File, places: &Places, owner: Owner, max: u64) -> Result<Vec<u8>, String> {
    let info = file.metadata().map_err(|e| e.to_string())?;
    let persons = info.uid() == places.uid && info.nlink() == 1;
    let systems = info.uid() == places.system_uid;
    let owned = match owner {
        Owner::Person => persons,
        Owner::System => systems,
        Owner::Either => persons || systems,
    };
    if !info.file_type().is_file() || !owned {
        return Err("Not a regular file of the person's own or the system's".into());
    }
    if info.len() > max {
        return Err("The file is too large".into());
    }
    let mut data = Vec::new();
    (&mut file)
        .take(max + 1)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    if data.len() as u64 > max {
        return Err("The file is too large".into());
    }
    Ok(data)
}

/// The person's entries, `(file name, text)`, sorted by name. A folder that
/// is not there holds none. An entry that is no regular file of the person's,
/// with one link, at most 64 KiB of UTF-8, is left out.
fn person_entries(places: &Places) -> Result<Vec<(String, String)>, String> {
    let folder = match open_beneath(&places.home, Path::new(".local/share/applications")) {
        Ok(folder) => folder,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("The person's launcher entries cannot be read: {e}")),
    };
    let info = folder.metadata().map_err(|e| e.to_string())?;
    if !info.is_dir() || info.uid() != places.uid {
        return Err("The person's launcher entries are not in a folder of their own".into());
    }
    // The folder's own descriptor, so its listing is of the folder just opened.
    let listing = std::fs::read_dir(format!("/proc/self/fd/{}", folder.as_raw_fd())).map_err(|e| e.to_string())?;
    let mut names: Vec<String> = listing
        .take(MAX_LISTED)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".desktop") && !name.starts_with('.'))
        .collect();
    names.sort();
    Ok(names
        .into_iter()
        .filter_map(|name| {
            let file = open_beneath(&places.home, &Path::new(".local/share/applications").join(&name)).ok()?;
            let data = read_owned(file, places, Owner::Person, MAX_ENTRY_BYTES).ok()?;
            Some((name, String::from_utf8(data).ok()?))
        })
        .collect())
}

/// The `Icon=` values the system's entries name, sorted, from the folders and
/// one level of folders beneath them.
fn system_icon_names(places: &Places) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut files = Vec::new();
    for folder in &places.system_applications {
        let mut queue = vec![(folder.clone(), 0)];
        while let Some((dir, depth)) = queue.pop() {
            let Ok(listing) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in listing.take(MAX_LISTED).flatten() {
                let path = entry.path();
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() && depth == 0 => queue.push((path, 1)),
                    Ok(kind) if kind.is_file() && path.extension().is_some_and(|e| e == "desktop") => files.push(path),
                    _ => {}
                }
            }
        }
    }
    for path in files.into_iter().take(MAX_LISTED) {
        // Not waiting on a FIFO's writer.
        let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
        else {
            continue;
        };
        let Ok(data) = read_owned(file, places, Owner::System, MAX_ENTRY_BYTES) else {
            continue;
        };
        if let Some(name) = std::str::from_utf8(&data).ok().and_then(|text| desktop_keys(text).icon) {
            names.insert(name.to_string());
        }
    }
    names
}

/// Where an icon named by `Icon=` may be, in the order it is looked for, as
/// `(folder, path beneath it)`. A full path is the one file it names. A name is looked for in the person's icon
/// folder, then the system's, in the hicolor theme, then as a file of its
/// own, then among the system's unthemed icons.
fn icon_candidates(places: &Places, value: &str) -> Vec<(PathBuf, PathBuf)> {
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
        if !image(value) {
            return Vec::new();
        }
        return vec![("/".into(), relative.into())];
    }
    if value.contains('/') || value.is_empty() || value.starts_with('.') {
        return Vec::new();
    }
    let folders: Vec<PathBuf> = std::iter::once(places.home.join(".local/share/icons"))
        .chain(places.system_icons.iter().cloned())
        .collect();
    let mut found = Vec::new();
    if image(value) {
        for folder in folders.into_iter().chain([places.pixmaps.clone()]) {
            found.push((folder, value.into()));
        }
        return found;
    }
    for folder in &folders {
        found.push((folder.clone(), format!("hicolor/scalable/apps/{value}.svg").into()));
        for size in PNG_SIZES {
            found.push((folder.clone(), format!("hicolor/{size}x{size}/apps/{value}.png").into()));
        }
    }
    for folder in folders.into_iter().chain([places.pixmaps.clone()]) {
        for extension in ["svg", "png"] {
            found.push((folder.clone(), format!("{value}.{extension}").into()));
        }
    }
    found
}

/// What identifies one version of a file, so an icon is drawn again only
/// when its file changes.
type Stamp = (u64, u64, i64, i64, i64, i64, u64);

/// Icons already drawn, by their file and its version. Cleared when it holds
/// more than a few reply's worth.
static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);

/// Each icon file drawn, the version drawn, and its pixels, if it could be drawn.
type Drawn = HashMap<PathBuf, (Stamp, Option<Vec<u8>>)>;

/// The icon `Icon=` names, drawn into a square `ICON_EDGE` pixels on a side,
/// as straight RGBA, from the first file that is there and can be drawn. The
/// file must be the system's, or the person's alone.
fn icon(places: &Places, value: &str) -> Option<Vec<u8>> {
    icon_candidates(places, value)
        .into_iter()
        .find_map(|(folder, relative)| {
            let file = open_beneath(&folder, &relative).ok()?;
            let info = file.metadata().ok()?;
            let stamp = (
                info.dev(),
                info.ino(),
                info.mtime(),
                info.mtime_nsec(),
                info.ctime(),
                info.ctime_nsec(),
                info.len(),
            );
            let key = folder.join(&relative);
            if let Some((seen, drawn)) = DRAWN.lock().ok()?.get_or_insert_default().get(&key)
                && *seen == stamp
            {
                return drawn.clone();
            }
            let drawn = read_owned(file, places, Owner::Either, MAX_ICON_FILE_BYTES)
                .ok()
                .and_then(|bytes| draw(&bytes, &relative));
            let mut cache = DRAWN.lock().ok()?;
            let cache = cache.get_or_insert_default();
            if cache.len() > MAX_ICONS * 4 {
                cache.clear();
            }
            cache.insert(key, (stamp, drawn.clone()));
            drawn
        })
}

/// Draws a PNG or an SVG into the icon square, centred, keeping its shape.
fn draw(bytes: &[u8], name: &Path) -> Option<Vec<u8>> {
    let svg = name.extension()?.to_str()?.eq_ignore_ascii_case("svg");
    if svg { draw_svg(bytes) } else { draw_png(bytes) }
}

fn draw_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut reader = image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_image_height = Some(MAX_ICON_SOURCE_EDGE);
    limits.max_alloc = Some(32 << 20);
    reader.limits(limits);
    let source = reader.decode().ok()?.into_rgba8();
    let (width, height) = source.dimensions();
    let scale = ICON_EDGE as f32 / width.max(height) as f32;
    let (w, h) = (
        ((width as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
        ((height as f32 * scale).round() as u32).clamp(1, ICON_EDGE),
    );
    let scaled = image::imageops::resize(&source, w, h, image::imageops::FilterType::Lanczos3);
    let mut square = image::RgbaImage::new(ICON_EDGE, ICON_EDGE);
    image::imageops::overlay(
        &mut square,
        &scaled,
        i64::from((ICON_EDGE - w) / 2),
        i64::from((ICON_EDGE - h) / 2),
    );
    Some(square.into_raw())
}

fn draw_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    // Text only, so no compressed SVG unpacks to more than was read.
    let text = std::str::from_utf8(bytes).ok()?;
    let options = usvg::Options {
        resources_dir: None,
        // An icon draws itself alone: no file, and no image, it links to.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &options).ok()?;
    let size = tree.size();
    let scale = ICON_EDGE as f32 / size.width().max(size.height());
    let offset = |side: f32| (ICON_EDGE as f32 - side * scale) / 2.;
    let mut pixmap = tiny_skia::Pixmap::new(ICON_EDGE, ICON_EDGE)?;
    let transform =
        tiny_skia::Transform::from_scale(scale, scale).post_translate(offset(size.width()), offset(size.height()));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::tests::TempDir;

    const PATH: &str = "/usr/bin:/bin";
    const RED_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#ff0000"/></svg>"##;

    struct Fixture {
        dir: TempDir,
    }

    impl Fixture {
        fn new() -> Fixture {
            let dir = TempDir::new();
            for folder in [
                "home/.local/share/applications",
                "system/applications",
                "system/icons",
                "pixmaps",
            ] {
                std::fs::create_dir_all(dir.0.join(folder)).unwrap();
            }
            Fixture { dir }
        }
        fn home(&self) -> PathBuf {
            self.dir.0.join("home")
        }
        fn places(&self) -> Places {
            Places {
                home: self.home(),
                uid: sys::uid(),
                system_uid: sys::uid(),
                system_applications: vec![self.dir.0.join("system/applications")],
                system_icons: vec![self.dir.0.join("system/icons")],
                pixmaps: self.dir.0.join("pixmaps"),
            }
        }
        fn write(&self, relative: &str, data: impl AsRef<[u8]>) -> PathBuf {
            let path = self.dir.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, data).unwrap();
            path
        }
        fn entry(&self, name: &str, extra: &str) -> PathBuf {
            self.write(
                &format!("home/.local/share/applications/{name}"),
                format!("[Desktop Entry]\nType=Application\nName={name}\nExec=true\n{extra}"),
            )
        }
        fn reply(&self) -> Value {
            reply(&self.places(), PATH).unwrap()
        }
    }

    fn png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(width, height, image::Rgba(rgba))
            .write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    fn pixels(reply: &Value, name: &str) -> Vec<u8> {
        let icon = &reply["icons"][name];
        assert_eq!(
            (icon["width"].as_u64(), icon["height"].as_u64()),
            (Some(48), Some(48)),
            "{name}"
        );
        base64::engine::general_purpose::STANDARD
            .decode(icon["rgba"].as_str().unwrap())
            .unwrap()
    }

    fn centre(rgba: &[u8]) -> [u8; 4] {
        let at = ((ICON_EDGE / 2) * ICON_EDGE + ICON_EDGE / 2) as usize * 4;
        rgba[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn an_entry_in_the_persons_folder_comes_back_with_its_text_path_and_icon() {
        let home = Fixture::new();
        let entry = home.entry("mine.desktop", "Icon=mine\n");
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/mine.png",
            png(64, 64, [0, 0, 255, 255]),
        );
        let reply = home.reply();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["omitted"], 0);
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"], "mine.desktop");
        assert_eq!(entries[0]["path"], entry.to_str().unwrap());
        assert_eq!(entries[0]["text"], std::fs::read_to_string(&entry).unwrap());
        assert_eq!(entries[0]["available"], true);
        let rgba = pixels(&reply, "mine");
        assert_eq!(rgba.len(), 48 * 48 * 4);
        assert_eq!(centre(&rgba), [0, 0, 255, 255]);
    }

    #[test]
    fn no_folder_of_entries_is_no_entries() {
        let home = Fixture::new();
        std::fs::remove_dir(home.home().join(".local/share/applications")).unwrap();
        assert_eq!(
            home.reply(),
            json!({"ok": true, "entries": [], "icons": {}, "omitted": 0})
        );
    }

    #[test]
    fn an_svg_is_drawn_into_the_square_keeping_its_shape() {
        let home = Fixture::new();
        home.entry("wide.desktop", "Icon=wide\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/wide.svg",
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"><rect width="32" height="16" fill="#00ff00"/></svg>"##,
        );
        let rgba = pixels(&home.reply(), "wide");
        assert_eq!(centre(&rgba), [0, 255, 0, 255]);
        // A wide icon leaves the top row clear.
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn an_icon_is_found_by_full_path_in_the_systems_folders_and_among_pixmaps() {
        let home = Fixture::new();
        let full = home.write("elsewhere/full.svg", RED_SVG);
        home.write(
            "system/icons/hicolor/48x48/apps/system.png",
            png(48, 48, [1, 2, 3, 255]),
        );
        home.write("pixmaps/legacy.png", png(32, 32, [4, 5, 6, 255]));
        home.write("pixmaps/named.svg", RED_SVG);
        home.entry("a.desktop", &format!("Icon={}\n", full.display()));
        home.entry("b.desktop", "Icon=system\n");
        home.entry("c.desktop", "Icon=legacy\n");
        home.entry("d.desktop", "Icon=named.svg\n");
        let reply = home.reply();
        assert_eq!(centre(&pixels(&reply, full.to_str().unwrap())), [255, 0, 0, 255]);
        assert_eq!(centre(&pixels(&reply, "system")), [1, 2, 3, 255]);
        assert_eq!(centre(&pixels(&reply, "legacy")), [4, 5, 6, 255]);
        assert_eq!(centre(&pixels(&reply, "named.svg")), [255, 0, 0, 255]);
    }

    #[test]
    fn the_persons_icon_comes_before_the_systems_and_scalable_before_png() {
        let home = Fixture::new();
        home.entry("x.desktop", "Icon=x\n");
        home.write("system/icons/hicolor/scalable/apps/x.svg", RED_SVG);
        home.write(
            "home/.local/share/icons/hicolor/128x128/apps/x.png",
            png(128, 128, [9, 9, 9, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "x")), [9, 9, 9, 255]);
        home.write("home/.local/share/icons/hicolor/scalable/apps/x.svg", RED_SVG);
        assert_eq!(centre(&pixels(&home.reply(), "x")), [255, 0, 0, 255]);
    }

    #[test]
    fn a_system_entrys_icon_comes_back_but_not_the_entry() {
        let home = Fixture::new();
        home.write(
            "system/applications/sub/viewer.desktop",
            "[Desktop Entry]\nType=Application\nName=Viewer\nExec=v\nIcon=viewer\n",
        );
        home.write("system/icons/hicolor/scalable/apps/viewer.svg", RED_SVG);
        let reply = home.reply();
        assert_eq!(reply["entries"], json!([]));
        assert_eq!(centre(&pixels(&reply, "viewer")), [255, 0, 0, 255]);
    }

    #[test]
    fn an_icon_that_is_missing_or_cannot_be_drawn_is_left_out() {
        let home = Fixture::new();
        home.entry("none.desktop", "");
        home.entry("missing.desktop", "Icon=missing\n");
        home.entry("broken.desktop", "Icon=broken\n");
        home.entry("fake.desktop", "Icon=fake\n");
        home.entry("relative.desktop", "Icon=../../etc/passwd.png\n");
        home.entry(
            "text.desktop",
            &format!("Icon={}\n", home.write("notes.txt", "hello").display()),
        );
        home.write("home/.local/share/icons/hicolor/scalable/apps/broken.svg", "<svg");
        home.write("home/.local/share/icons/hicolor/64x64/apps/fake.png", "not a png");
        let reply = home.reply();
        assert_eq!(reply["entries"].as_array().unwrap().len(), 6);
        assert_eq!(reply["icons"], json!({}));
    }

    #[test]
    fn an_svg_draws_no_file_or_image_it_links_to() {
        let home = Fixture::new();
        let red = home.write("red.png", png(16, 16, [255, 0, 0, 255]));
        home.entry("link.desktop", "Icon=link\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/link.svg",
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="16" height="16"><image width="16" height="16" xlink:href="{}"/></svg>"##,
                red.display()
            ),
        );
        assert_eq!(centre(&pixels(&home.reply(), "link")), [0, 0, 0, 0]);
    }

    #[test]
    fn a_compressed_svg_is_not_unpacked() {
        let home = Fixture::new();
        home.entry("z.desktop", "Icon=z\n");
        home.write(
            "home/.local/share/icons/hicolor/scalable/apps/z.svg",
            [0x1f, 0x8b, 8, 0, 0, 0, 0, 0],
        );
        assert_eq!(home.reply()["icons"], json!({}));
    }

    #[test]
    fn a_symlink_fifo_folder_hard_link_or_another_owners_entry_is_left_out() {
        let home = Fixture::new();
        let folder = home.home().join(".local/share/applications");
        let outside = home.write(
            "outside.desktop",
            "[Desktop Entry]\nType=Application\nName=Out\nExec=x\n",
        );
        std::os::unix::fs::symlink(&outside, folder.join("link.desktop")).unwrap();
        crate::sys::tests::mkfifo(&folder.join("pipe.desktop"));
        std::fs::create_dir(folder.join("dir.desktop")).unwrap();
        let linked = home.entry("linked.desktop", "");
        std::fs::hard_link(&linked, home.dir.0.join("second")).unwrap();
        home.write(
            "home/.local/share/applications/latin1.desktop",
            b"[Desktop Entry]\nName=\xe9\n",
        );
        home.write("home/.local/share/applications/notes.txt", "x");
        home.write("home/.local/share/applications/.hidden.desktop", "x");
        home.entry("good.desktop", "");
        let reply = home.reply();
        let ids: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect();
        assert_eq!(ids, [json!("good.desktop")]);
        let mut places = home.places();
        places.uid += 1;
        assert_eq!(
            reply_ids(&places),
            Err("The person's launcher entries are not in a folder of their own".into())
        );
    }

    fn reply_ids(places: &Places) -> Result<Vec<Value>, String> {
        Ok(reply(places, PATH)?["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect())
    }

    #[test]
    fn a_symlinked_folder_of_entries_or_icons_is_not_followed() {
        let home = Fixture::new();
        let share = home.home().join(".local/share");
        home.write(
            "moved/apps/mine.desktop",
            "[Desktop Entry]\nType=Application\nName=M\nExec=x\nIcon=mine\n",
        );
        std::fs::remove_dir(share.join("applications")).unwrap();
        std::os::unix::fs::symlink(home.dir.0.join("moved/apps"), share.join("applications")).unwrap();
        assert!(reply(&home.places(), PATH).is_err());
        std::fs::remove_file(share.join("applications")).unwrap();
        home.entry("mine.desktop", "Icon=mine\n");
        home.write("moved/icons/hicolor/scalable/apps/mine.svg", RED_SVG);
        std::os::unix::fs::symlink(home.dir.0.join("moved/icons"), share.join("icons")).unwrap();
        assert_eq!(home.reply()["icons"], json!({}));
    }

    #[test]
    fn an_oversized_entry_or_icon_is_left_out() {
        let home = Fixture::new();
        home.entry("big.desktop", &"#".repeat(MAX_ENTRY_BYTES as usize));
        home.entry("small.desktop", "Icon=big\n");
        let mut svg = RED_SVG.to_string();
        svg.insert_str(svg.len() - 6, &" ".repeat(MAX_ICON_FILE_BYTES as usize));
        home.write("home/.local/share/icons/hicolor/scalable/apps/big.svg", svg);
        let reply = home.reply();
        let ids: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["id"].clone())
            .collect();
        assert_eq!(ids, [json!("small.desktop")]);
        assert_eq!(reply["icons"], json!({}));
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/huge.png",
            png(MAX_ICON_SOURCE_EDGE + 1, 1, [0; 4]),
        );
        home.entry("huge.desktop", "Icon=huge\n");
        assert_eq!(home.reply()["icons"], json!({}));
    }

    #[test]
    fn the_reply_holds_at_most_its_number_of_entries_and_icons() {
        let home = Fixture::new();
        for n in 0..MAX_ENTRIES + 3 {
            home.entry(&format!("e{n:03}.desktop"), &format!("Icon=i{n:03}\n"));
            home.write(&format!("pixmaps/i{n:03}.svg"), RED_SVG);
        }
        for n in 0..MAX_ICONS {
            home.write(
                &format!("system/applications/s{n:03}.desktop"),
                format!("[Desktop Entry]\nIcon=s{n:03}\n"),
            );
            home.write(&format!("pixmaps/s{n:03}.svg"), RED_SVG);
        }
        let reply = home.reply();
        assert_eq!(reply["entries"].as_array().unwrap().len(), MAX_ENTRIES);
        assert_eq!(reply["omitted"], 3);
        let icons = reply["icons"].as_object().unwrap();
        assert_eq!(icons.len(), MAX_ICONS);
        // The person's entries' icons come first.
        assert!(icons.contains_key("i063") && !icons.contains_key("i064"));
        assert!(reply.to_string().len() < MAX_REPLY_BYTES);
    }

    #[test]
    fn the_largest_reply_fits_its_bound() {
        let home = Fixture::new();
        // Each entry as large as may be, of characters JSON spells as six.
        let text = "\u{1}".repeat(MAX_ENTRY_BYTES as usize - 100);
        for n in 0..MAX_ENTRIES {
            home.entry(&format!("e{n:03}.desktop"), &text);
        }
        for n in 0..MAX_ICONS {
            let name = format!("{n:03}{}", "\u{1}".repeat(200));
            home.write(
                &format!("system/applications/s{n:03}.desktop"),
                format!("[Desktop Entry]\nIcon={name}\n"),
            );
            home.write(&format!("pixmaps/{name}.svg"), RED_SVG);
        }
        let reply = home.reply();
        assert!(reply["omitted"].as_u64().unwrap() > 0);
        assert!(!reply["icons"].as_object().unwrap().is_empty());
        assert!(reply.to_string().len() < MAX_REPLY_BYTES);
    }

    #[test]
    fn an_entry_whose_try_exec_program_is_missing_is_marked_unavailable() {
        let home = Fixture::new();
        let program = home.write("bin/tool", "#!/bin/sh\n");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        home.entry("a.desktop", &format!("TryExec={}\n", program.display()));
        home.entry("b.desktop", "TryExec=tool\n");
        home.entry("c.desktop", "TryExec=no-such-crowbar-tool\n");
        home.entry("d.desktop", "TryExec=bin/tool\n");
        let path = format!("{}:/usr/bin", home.dir.0.join("bin").display());
        let reply = reply(&home.places(), &path).unwrap();
        let available: Vec<_> = reply["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["available"].clone())
            .collect();
        assert_eq!(available, [json!(true), json!(true), json!(false), json!(false)]);
    }

    #[test]
    fn only_the_main_groups_icon_and_try_exec_count() {
        assert_eq!(
            desktop_keys("[Desktop Entry]\nIcon = app \n# Icon=no\nTryExec=run\n[Desktop Action x]\nIcon=other\n"),
            Keys {
                icon: Some("app"),
                try_exec: Some("run"),
            }
        );
        assert_eq!(desktop_keys("Icon=outside\n[Desktop Entry]\nIcon=\n"), Keys::default());
    }

    #[test]
    fn an_icon_is_drawn_again_only_when_its_file_changes() {
        let home = Fixture::new();
        home.entry("c.desktop", "Icon=c\n");
        let file = home.write(
            "home/.local/share/icons/hicolor/64x64/apps/c.png",
            png(8, 8, [1, 1, 1, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "c")), [1, 1, 1, 255]);
        std::fs::remove_file(&file).unwrap();
        home.write(
            "home/.local/share/icons/hicolor/64x64/apps/c.png",
            png(8, 8, [2, 2, 2, 255]),
        );
        assert_eq!(centre(&pixels(&home.reply(), "c")), [2, 2, 2, 255]);
    }
}
