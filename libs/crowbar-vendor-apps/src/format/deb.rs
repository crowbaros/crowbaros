//! A Debian package: an `ar` archive that holds its format's version, its
//! control files and scripts in `control.tar`, and its files in `data.tar`.
//! Only `data.tar` is unpacked, into the app's folder, under the tarball's
//! rules. None of the package's scripts run, and what it puts in `etc/` is
//! not kept: those set a system up as root, as the app installed in the
//! home does not need.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use flate2::read::MultiGzDecoder;

use super::tarball::{UNPACKED_LIMIT, unpack_tar};
use super::zstd;

const MAGIC: &[u8] = b"!<arch>\n";
/// The most a `debian-binary` format marker (e.g. `2.0\n`) may take.
const MAX_DEBIAN_BINARY_BYTES: u64 = 64;
/// The most memory liblzma may use decoding `data.tar.xz`: acts as a ceiling
/// covering xz's maximum 1.5 GiB dictionary (Google Chrome uses a 256 MiB
/// dictionary, needing 257 MiB).
const XZ_MEMORY_LIMIT: u64 = 2 << 30;

pub(crate) fn unpack(download: &Path, into: &Path) -> Result<(), String> {
    unpack_at_most(download, into, UNPACKED_LIMIT)
}

fn unpack_at_most(download: &Path, into: &Path, limit: u64) -> Result<(), String> {
    unpack_with_limits(download, into, limit, XZ_MEMORY_LIMIT)
}

fn unpack_with_limits(download: &Path, into: &Path, limit: u64, xz_memory_limit: u64) -> Result<(), String> {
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
                    let decoder = zstd::decoder(&mut body)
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
        // Two zstd frames of one raw block each, its size in two bytes less 256.
        let zst: Vec<u8> = files
            .chunks(files.len() / 2)
            .flat_map(|part| {
                let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x60];
                frame.extend_from_slice(&((part.len() - 256) as u16).to_le_bytes());
                let block = ((part.len() as u32) << 3) | 1;
                frame.extend_from_slice(&block.to_le_bytes()[..3]);
                frame.extend_from_slice(part);
                frame
            })
            .collect();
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
    fn an_oversized_debian_binary_and_an_etc_bomb_are_refused() {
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
        let err = unpack_with_limits(&path, &dir.path().join("tight"), UNPACKED_LIMIT, 256 << 20).unwrap_err();
        assert!(err.contains("decoder memory limit"), "{err}");

        let out = dir.path().join("ok");
        unpack(&path, &out).unwrap();
        assert_eq!(std::fs::read(out.join("opt/app/bin")).unwrap(), b"ok");
    }
}
