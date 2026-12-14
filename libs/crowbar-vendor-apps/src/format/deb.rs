//! A Debian package: an `ar` archive that holds its format's version, its
//! control files and scripts in `control.tar`, and its files in `data.tar`.
//! Only `data.tar` is unpacked, into the app's folder, under the tarball's
//! rules. None of the package's scripts run, and what it puts in `etc/` is
//! not kept: those set a system up as root, as the app installed in the
//! home does not need. The app's launcher entry and icons are read from the
//! files unpacked, the entry from `usr/share/applications`.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use crowbar_actions::apps::HICOLOR_PNG_SIZES;
use flate2::read::MultiGzDecoder;

use super::appimage::{Icon, MAX_ICON_BYTES, MAX_ICONS, is_kind, png_at_its_size, png_square_edge};
use super::tarball::{UNPACKED_LIMIT, unpack_tar};
use crate::desktop_entry;

const MAGIC: &[u8] = b"!<arch>\n";
/// The most a `debian-binary` format marker (e.g. `2.0\n`) may take.
const MAX_DEBIAN_BINARY_BYTES: u64 = 64;
/// The most memory liblzma may use decoding `data.tar.xz`: acts as a ceiling
/// covering xz's maximum 1.5 GiB dictionary (Google Chrome uses a 256 MiB
/// dictionary, needing 257 MiB).
const XZ_MEMORY_LIMIT: u64 = 2 << 30;
/// The largest zstd window accepted when decoding `data.tar.zst` (128 MiB,
/// matching zstd's standard maximum window size), checked before `ruzstd`
/// allocates its scratch buffer.
const ZSTD_WINDOW_LIMIT: u64 = 128 << 20;
/// Where a package keeps its launcher entries.
pub(crate) const APPLICATIONS: &str = "usr/share/applications";
/// Where a package keeps its icons, in the hicolor theme.
const HICOLOR: &str = "usr/share/icons/hicolor";

pub(crate) fn unpack(download: &Path, into: &Path) -> Result<(), String> {
    unpack_at_most(download, into, UNPACKED_LIMIT)
}

fn unpack_at_most(download: &Path, into: &Path, limit: u64) -> Result<(), String> {
    unpack_with_limits(download, into, limit, XZ_MEMORY_LIMIT, ZSTD_WINDOW_LIMIT)
}

fn unpack_with_limits(
    download: &Path,
    into: &Path,
    limit: u64,
    xz_memory_limit: u64,
    zstd_window_limit: u64,
) -> Result<(), String> {
    let file = File::open(download).map_err(|e| format!("cannot open {}: {e}", download.display()))?;
    let mut reader = BufReader::new(file);
    let mut magic = [0u8; MAGIC.len()];
    reader
        .read_exact(&mut magic)
        .map_err(|_| "the download is not a Debian package".to_string())?;
    if magic != MAGIC {
        return Err("the download is not a Debian package: it is not an ar archive".into());
    }
    let mut first = true;
    loop {
        let Some((name, size)) = member(&mut reader)? else {
            return Err("the Debian package holds no data.tar".into());
        };
        let mut body = (&mut reader).take(size);
        if first {
            if name != "debian-binary" || size > MAX_DEBIAN_BINARY_BYTES {
                return Err("the Debian package is not of format 2, the one dpkg writes".into());
            }
            let mut version = Vec::with_capacity(size as usize);
            body.read_to_end(&mut version)
                .map_err(|e| format!("the Debian package cannot be read: {e}"))?;
            if body.limit() > 0 {
                return Err("the Debian package ends partway through debian-binary".into());
            }
            if !version.starts_with(b"2.") {
                return Err("the Debian package is not of format 2, the one dpkg writes".into());
            }
            first = false;
        } else if let Some(compression) = name.strip_prefix("data.tar") {
            // Exclude /etc entries (e.g. vendor apt repo configs) when unpacking a .deb.
            let keep = |path: &Path| !path.starts_with("etc");
            match compression {
                ".xz" => {
                    let stream =
                        liblzma::stream::Stream::new_stream_decoder(xz_memory_limit, liblzma::stream::CONCATENATED)
                            .map_err(|e| format!("the Debian package's data.tar.xz cannot be decoded: {e}"))?;
                    unpack_tar(
                        liblzma::read::XzDecoder::new_stream(&mut body, stream),
                        into,
                        limit,
                        &keep,
                    )
                    .map_err(|e| {
                        if e.contains("memory limit") {
                            "the Debian package's data.tar.xz exceeds the decoder memory limit".into()
                        } else {
                            e
                        }
                    })?;
                }
                ".gz" => unpack_tar(MultiGzDecoder::new(&mut body), into, limit, &keep)?,
                ".zst" => {
                    let header = peek_zstd_window(&mut body, zstd_window_limit)?;
                    let chained = std::io::Cursor::new(header).chain(&mut body);
                    let decoder = ruzstd::decoding::StreamingDecoder::new(chained)
                        .map_err(|e| format!("the Debian package's data.tar.zst cannot be read: {e}"))?;
                    unpack_tar(decoder, into, limit, &keep)?;
                }
                "" => unpack_tar(&mut body, into, limit, &keep)?,
                other => {
                    return Err(format!(
                        "the Debian package's data.tar{other} is compressed in a way not read"
                    ));
                }
            }
            std::io::copy(&mut body, &mut std::io::sink())
                .map_err(|e| format!("the Debian package cannot be read: {e}"))?;
            if body.limit() > 0 {
                return Err("the Debian package ends partway through data.tar".into());
            }
            return Ok(());
        } else {
            std::io::copy(&mut body, &mut std::io::sink())
                .map_err(|e| format!("the Debian package cannot be read: {e}"))?;
            if body.limit() > 0 {
                return Err("the Debian package ends partway through a member".into());
            }
        }
        // Each member starts on an even byte.
        if size % 2 == 1 {
            let mut pad = [0u8; 1];
            reader
                .read_exact(&mut pad)
                .map_err(|e| format!("the Debian package cannot be read: {e}"))?;
        }
    }
}

/// Reads a zstd frame header (RFC 8878 §3.1.1.1) and refuses any frame whose
/// window size exceeds `window_limit` before `ruzstd` allocates its scratch
/// buffer. Returns the header bytes so the caller can chain them back into
/// the decoder.
fn peek_zstd_window(reader: &mut impl Read, window_limit: u64) -> Result<Vec<u8>, String> {
    fn read_bytes<'a>(reader: &mut impl Read, header: &'a mut Vec<u8>, n: usize) -> Result<&'a [u8], String> {
        let start = header.len();
        header.resize(start + n, 0);
        reader
            .read_exact(&mut header[start..])
            .map_err(|e| format!("the Debian package's data.tar.zst cannot be read: {e}"))?;
        Ok(&header[start..])
    }
    let mut header = Vec::with_capacity(18);
    let magic_slice = read_bytes(reader, &mut header, 4)?;
    let magic = u32::from_le_bytes([magic_slice[0], magic_slice[1], magic_slice[2], magic_slice[3]]);
    if magic != 0xFD2F_B528 {
        return Err("the Debian package's data.tar.zst is not a zstd frame".into());
    }
    let desc = read_bytes(reader, &mut header, 1)?[0];
    if (desc & 0x08) != 0 {
        return Err("the Debian package's data.tar.zst has a reserved frame header bit set".into());
    }
    let single_segment = (desc & 0x20) != 0;
    let dict_id_len: usize = match desc & 0x03 {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let fcs_len: usize = match (desc >> 6, single_segment) {
        (0, true) => 1,
        (0, false) => 0,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let window_descriptor = if single_segment {
        None
    } else {
        Some(read_bytes(reader, &mut header, 1)?[0])
    };
    if dict_id_len > 0 {
        let _ = read_bytes(reader, &mut header, dict_id_len)?;
    }
    let fcs = if fcs_len > 0 {
        let bytes = read_bytes(reader, &mut header, fcs_len)?;
        let mut value = 0u64;
        for (i, &b) in bytes.iter().enumerate() {
            value |= u64::from(b) << (8 * i);
        }
        if fcs_len == 2 {
            value += 256;
        }
        value
    } else {
        0
    };
    let window_size = match window_descriptor {
        Some(wd) => {
            let exp = u32::from(wd >> 3);
            let mantissa = u64::from(wd & 0x07);
            let base = 1u64
                .checked_shl(10 + exp)
                .ok_or_else(|| "the Debian package's data.tar.zst window size overflows".to_string())?;
            base.saturating_add((base / 8).saturating_mul(mantissa))
        }
        None => fcs,
    };
    if window_size > window_limit {
        return Err(format!(
            "the Debian package's data.tar.zst asks for a {window_size}-byte window, past the {window_limit}-byte limit"
        ));
    }
    Ok(header)
}

/// The next member's name and size, from its 60-byte header, or None at
/// the archive's end.
fn member(reader: &mut impl Read) -> Result<Option<(String, u64)>, String> {
    let mut header = [0u8; 60];
    let mut got = 0;
    while got < header.len() {
        match reader.read(&mut header[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err("the Debian package ends partway through a member's header".into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("the Debian package cannot be read: {e}")),
        }
    }
    if &header[58..60] != b"`\n" {
        return Err("the Debian package has a broken member header".into());
    }
    let text = |range: std::ops::Range<usize>| String::from_utf8_lossy(&header[range]).trim_end().to_string();
    // GNU ar ends a name with `/`.
    let name = text(0..16).trim_end_matches('/').to_string();
    let size = text(48..58)
        .parse::<u64>()
        .map_err(|_| "the Debian package has a member of no size".to_string())?;
    Ok(Some((name, size)))
}

/// The launcher entry the package holds in `usr/share/applications`: the
/// one `named`, or its only one. Its name and its text.
pub(crate) fn entry(app: &Path, named: Option<&str>) -> Result<(String, String), String> {
    let name = match named {
        Some(name) => name.to_string(),
        None => {
            let mut names: Vec<String> = crate::beneath::dir(app, Path::new(APPLICATIONS), false)?
                .map(|dir| dir.entry_names())
                .transpose()?
                .unwrap_or_default()
                .into_iter()
                .filter(|name| name.ends_with(".desktop"))
                .collect();
            names.sort();
            match names.as_slice() {
                [one] => one.clone(),
                [] => return Err(format!("the package holds no launcher entry in {APPLICATIONS}")),
                more => {
                    return Err(format!(
                        "the package holds more than one launcher entry ({}), so the recipe must name one in `desktop.entry`",
                        more.join(", ")
                    ));
                }
            }
        }
    };
    let bytes = read_inside(app, &Path::new(APPLICATIONS).join(&name), desktop_entry::MAX_BYTES)
        .ok_or_else(|| format!("the package's launcher entry {name} cannot be read, or is too large"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("the package's launcher entry {name} is not UTF-8"))?;
    Ok((name, text))
}

/// The icons the package holds for the icon its entry names: each size in
/// its hicolor theme (when `icon` is a plain theme name), or else each size
/// `pattern` names, where `{size}` stands for the edge.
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
            icons.push(Icon {
                folder: "hicolor/scalable/apps".into(),
                extension: "svg",
                bytes,
            });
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
    if icons.is_empty()
        && let Some(icon) = name
        && let Some(bytes) = read_inside(
            app,
            &PathBuf::from(format!("usr/share/pixmaps/{icon}.png")),
            MAX_ICON_BYTES,
        )
        && let Some(edge) = png_square_edge(&bytes)
    {
        icons.push(png_at_its_size(Some(edge), bytes));
    }
    icons.truncate(MAX_ICONS);
    icons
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
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use tar::EntryType;
    use tempfile::TempDir;

    /// An ar archive of these members, as dpkg writes one.
    pub(crate) fn ar(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for (name, body) in members {
            out.extend(
                format!(
                    "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                    name,
                    0,
                    0,
                    0,
                    100644,
                    body.len()
                )
                .bytes(),
            );
            out.extend_from_slice(body);
            if body.len() % 2 == 1 {
                out.push(b'\n');
            }
        }
        out
    }

    /// A tar of `(path, mode, contents)`, with links as `(path, 0, target)`
    /// where the mode is 0.
    pub(crate) fn tar(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (path, mode, contents) in files {
            let mut header = tar::Header::new_gnu();
            if *mode == 0 {
                header.set_size(0);
                header.set_mode(0o777);
                header.set_entry_type(EntryType::Symlink);
                builder
                    .append_link(&mut header, path, std::str::from_utf8(contents).unwrap())
                    .unwrap();
            } else {
                header.set_size(contents.len() as u64);
                header.set_mode(*mode);
                header.set_entry_type(EntryType::Regular);
                builder.append_data(&mut header, path, *contents).unwrap();
            }
        }
        builder.into_inner().unwrap()
    }

    fn xz(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = liblzma::write::XzEncoder::new(Vec::new(), 1);
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    /// A package whose data.tar.xz holds these files.
    pub(crate) fn deb(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let control = tar(&[(
            "./postinst",
            0o755,
            b"#!/bin/sh\ntouch /tmp/crowbar-install-postinst-ran\n",
        )]);
        ar(&[
            ("debian-binary", b"2.0\n"),
            ("control.tar.xz", &xz(&control)),
            ("data.tar.xz", &xz(&tar(files))),
        ])
    }

    #[test]
    fn only_the_package_s_files_are_unpacked_and_not_what_it_puts_in_etc() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(
            &download,
            deb(&[
                ("./opt/vendor/app/app", 0o4755, b"#!/bin/sh\n"),
                ("./usr/bin/app", 0, b"/opt/vendor/app/app"),
                ("./etc/cron.daily/app", 0o755, b"#!/bin/sh\n"),
                ("./usr/share/applications/app.desktop", 0o644, b"[Desktop Entry]\n"),
            ]),
        )
        .unwrap();
        let into = dir.path().join("app");
        unpack(&download, &into).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(into.join("opt/vendor/app/app"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o755, "no setuid from a vendor's package");
        assert!(!into.join("etc").exists());
        assert!(!into.join("postinst").exists());
        assert!(into.join("usr/share/applications/app.desktop").is_file());
    }

    #[test]
    fn data_compressed_with_gzip_or_zstd_or_none_is_read() {
        let files = tar(&[("./bin/tool", 0o755, b"#!/bin/sh\n")]);
        let gz = {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(&files).unwrap();
            encoder.finish().unwrap()
        };
        // A zstd frame of one raw block, its size in two bytes less 256.
        let zst = {
            let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x60];
            frame.extend_from_slice(&((files.len() - 256) as u16).to_le_bytes());
            let block = ((files.len() as u32) << 3) | 1;
            frame.extend_from_slice(&block.to_le_bytes()[..3]);
            frame.extend_from_slice(&files);
            frame
        };
        for (name, data) in [("data.tar.gz", gz), ("data.tar", files.clone())] {
            let dir = TempDir::new().unwrap();
            let download = dir.path().join("download");
            std::fs::write(&download, ar(&[("debian-binary", b"2.0\n"), (name, &data)])).unwrap();
            unpack(&download, &dir.path().join("app")).unwrap();
            assert!(dir.path().join("app/bin/tool").is_file(), "{name}");
        }
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        std::fs::write(&download, ar(&[("debian-binary/", b"2.0\n"), ("data.tar.zst/", &zst)])).unwrap();
        unpack(&download, &dir.path().join("app")).unwrap();
        assert!(
            dir.path().join("app/bin/tool").is_file(),
            "data.tar.zst, its name as GNU ar ends it"
        );
    }

    #[test]
    fn what_is_not_a_package_or_breaks_the_tarball_s_rules_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        for (bytes, what) in [
            (b"not a package".to_vec(), "not a Debian package"),
            (ar(&[("debian-binary", b"3.0\n")]), "format 2"),
            (ar(&[("debian-binary", b"2.0\n")]), "no data.tar"),
            (ar(&[("debian-binary", b"2.0\n"), ("data.tar.lz4", b"x")]), "not read"),
            (deb(&[("./.crowbar-install.json", 0o644, b"{}")]), "keeps for itself"),
        ] {
            std::fs::write(&download, &bytes).unwrap();
            let error = unpack(&download, &dir.path().join("app")).unwrap_err();
            assert!(error.contains(what), "{what}: {error}");
        }
        std::fs::write(&download, deb(&[("./a", 0o644, &[1; 600]), ("./b", 0o644, &[2; 600])])).unwrap();
        let error = unpack_at_most(&download, &dir.path().join("big"), 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
    }

    #[test]
    fn the_entry_is_the_one_named_or_the_only_one() {
        let dir = TempDir::new().unwrap();
        let app = dir.path();
        let folder = app.join(APPLICATIONS);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("app.desktop"), "[Desktop Entry]\nName=App\n").unwrap();
        assert_eq!(entry(app, None).unwrap().0, "app.desktop");
        std::fs::write(folder.join("com.vendor.App.desktop"), "[Desktop Entry]\n").unwrap();
        assert!(entry(app, None).unwrap_err().contains("`desktop.entry`"));
        let (name, text) = entry(app, Some("app.desktop")).unwrap();
        assert_eq!(
            (name.as_str(), text.as_str()),
            ("app.desktop", "[Desktop Entry]\nName=App\n")
        );
        assert!(entry(app, Some("none.desktop")).is_err());
        std::os::unix::fs::symlink("/etc/hostname", folder.join("out.desktop")).unwrap();
        assert!(
            entry(app, Some("out.desktop")).is_err(),
            "a link out of the folder is not read"
        );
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

    #[test]
    fn oversized_debian_binary_and_etc_bomb_and_symlinked_applications_are_refused() {
        let dir = TempDir::new().unwrap();
        let mut fake = MAGIC.to_vec();
        fake.extend(
            format!(
                "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
                "debian-binary", 0, 0, 0, 100644, 100_000_000u64
            )
            .bytes(),
        );
        let download = dir.path().join("huge-marker.deb");
        std::fs::write(&download, fake).unwrap();
        assert!(
            unpack(&download, &dir.path().join("out1"))
                .unwrap_err()
                .contains("format 2")
        );

        let bomb_deb = deb(&[("./etc/bomb", 0o644, &[0u8; 2000])]);
        let bomb_path = dir.path().join("bomb.deb");
        std::fs::write(&bomb_path, bomb_deb).unwrap();
        let err = unpack_at_most(&bomb_path, &dir.path().join("out2"), 1000).unwrap_err();
        assert!(err.contains("more than 1000 bytes"), "{err}");

        let app = dir.path().join("symlinked-app");
        std::fs::create_dir_all(app.join("usr/share")).unwrap();
        std::os::unix::fs::symlink("/etc", app.join(APPLICATIONS)).unwrap();
        assert!(entry(&app, None).unwrap_err().contains("is a symbolic link"));
    }

    fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn xz_256mib_dictionary_unpacks_and_tight_limit_reports_memory_limit() {
        let dir = TempDir::new().unwrap();
        let mut compressed = xz(&tar(&[("./opt/app/bin", 0o755, b"ok")]));
        // Patch LZMA2 dict prop at offset 16 to 32 (256 MiB, matching Chrome) and recompute header CRC32.
        let header_len = (usize::from(compressed[12]) + 1) * 4;
        assert_eq!(compressed[14], 0x21, "expected LZMA2 filter id");
        assert_eq!(compressed[15], 0x01, "expected 1-byte LZMA2 properties");
        compressed[16] = 32;
        let crc = crc32_ieee(&compressed[12..12 + header_len - 4]);
        compressed[12 + header_len - 4..12 + header_len].copy_from_slice(&crc.to_le_bytes());

        let pkg = ar(&[("debian-binary", b"2.0\n"), ("data.tar.xz", &compressed)]);
        let path = dir.path().join("chrome-dict.deb");
        std::fs::write(&path, pkg).unwrap();

        // A 256 MiB cap fails cleanly (256 MiB dict needs ~257 MiB).
        let err = unpack_with_limits(
            &path,
            &dir.path().join("tight"),
            UNPACKED_LIMIT,
            256 << 20,
            ZSTD_WINDOW_LIMIT,
        )
        .unwrap_err();
        assert!(err.contains("decoder memory limit"), "{err}");

        let out = dir.path().join("ok");
        unpack(&path, &out).unwrap();
        assert_eq!(std::fs::read(out.join("opt/app/bin")).unwrap(), b"ok");
    }

    #[test]
    fn zstd_frames_declaring_oversized_windows_are_refused_before_decoding() {
        let dir = TempDir::new().unwrap();
        // Non-single-segment zstd frame with Window_Descriptor = 0xF0 (exp=30 -> 1 TiB).
        let huge_window = [0x28, 0xB5, 0x2F, 0xFD, 0x00, 0xF0];
        let pkg1 = ar(&[("debian-binary", b"2.0\n"), ("data.tar.zst", &huge_window)]);
        let p1 = dir.path().join("zst-win.deb");
        std::fs::write(&p1, pkg1).unwrap();
        let err = unpack(&p1, &dir.path().join("out1")).unwrap_err();
        assert!(err.contains("window"), "{err}");

        // Single-segment zstd frame declaring a 256 MiB frame content size.
        let mut huge_fcs = vec![0x28, 0xB5, 0x2F, 0xFD, 0xA0];
        huge_fcs.extend_from_slice(&(256u32 << 20).to_le_bytes());
        let pkg2 = ar(&[("debian-binary", b"2.0\n"), ("data.tar.zst", &huge_fcs)]);
        let p2 = dir.path().join("zst-fcs.deb");
        std::fs::write(&p2, pkg2).unwrap();
        let err = unpack(&p2, &dir.path().join("out2")).unwrap_err();
        assert!(err.contains("window"), "{err}");
    }
}
