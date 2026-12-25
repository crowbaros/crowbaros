//! One bare program, plain or compressed with zstd. It goes in the app's
//! folder under the name of the file it came as, without `.zst`: Claude
//! Code's `claude.zst` becomes `claude`. A file whose name ends in `.zst`
//! is decompressed here, in this process, since Base has no `zstd` command.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::zstd::{self, SUFFIX};
use crowbar_actions::vendor_apps::catalog::INSTALL_RECORD;

/// The name the program has in the app's folder, from the name of the
/// file it came as, which may be a path on a vendor's site.
pub(crate) fn program_name(asset: &str) -> Result<&str, String> {
    let file = asset.rsplit('/').next().unwrap_or(asset);
    let name = file.strip_suffix(SUFFIX).unwrap_or(file);
    if name.is_empty() || name == "." || name == ".." || name == INSTALL_RECORD {
        return Err(format!("{asset} cannot be a program's name"));
    }
    Ok(name)
}

pub(crate) fn unpack(download: &Path, asset: &str, into: &Path) -> Result<(), String> {
    let name = program_name(asset)?;
    fs::create_dir_all(into).map_err(|e| format!("cannot make {}: {e}", into.display()))?;
    let program = into.join(name);
    if asset.ends_with(SUFFIX) {
        decompress(download, &program, super::tarball::UNPACKED_LIMIT)?;
        fs::remove_file(download).map_err(|e| format!("cannot remove the download: {e}"))?;
    } else {
        fs::rename(download, &program).map_err(|e| format!("cannot move the download: {e}"))?;
    }
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot make {name} runnable: {e}"))
}

/// Decompresses `from` into a new file `to`, refusing more than `limit`
/// bytes, the same limit as a tarball's, with nothing of `to` left.
fn decompress(from: &Path, to: &Path, limit: u64) -> Result<(), String> {
    let file = File::open(from).map_err(|e| format!("cannot open {}: {e}", from.display()))?;
    let decoder =
        zstd::decoder(BufReader::new(file)).map_err(|e| format!("the download cannot be decompressed: {e}"))?;
    let out = File::create_new(to).map_err(|e| format!("cannot make {}: {e}", to.display()))?;
    let mut out = BufWriter::new(out);
    let written = std::io::copy(&mut decoder.take(limit + 1), &mut out)
        .map_err(|e| format!("the download cannot be decompressed: {e}"))
        .and_then(|n| {
            if n > limit {
                Err(format!(
                    "the download decompresses to more than {limit} bytes, so it is refused"
                ))
            } else {
                Ok(())
            }
        })
        .and_then(|()| {
            out.into_inner()
                .map_err(|e| e.into_error().to_string())
                .and_then(|file| file.sync_all().map_err(|e| e.to_string()))
                .map_err(|e| format!("cannot write {}: {e}", to.display()))
        });
    if written.is_err() {
        let _ = fs::remove_file(to);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};
    use tempfile::TempDir;

    #[test]
    fn a_program_that_decompresses_to_more_than_the_limit_is_refused_and_nothing_left() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        fs::write(&download, compress_to_vec(&[7u8; 5000][..], CompressionLevel::Fastest)).unwrap();
        let to = dir.path().join("tool");
        let error = decompress(&download, &to, 1000).unwrap_err();
        assert!(error.contains("more than 1000 bytes"), "{error}");
        assert!(!to.exists());
        decompress(&download, &to, 5000).unwrap();
        assert_eq!(fs::read(&to).unwrap().len(), 5000);
        let of_600 = compress_to_vec(&[7u8; 600][..], CompressionLevel::Fastest);
        fs::write(&download, [of_600.clone(), of_600].concat()).unwrap();
        let to = dir.path().join("two");
        let error = decompress(&download, &to, 1000).unwrap_err();
        assert!(
            error.contains("more than 1000 bytes"),
            "one limit for both frames: {error}"
        );
        assert!(!to.exists());
    }

    #[test]
    fn a_program_compressed_with_zstd_is_decompressed_and_runnable() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        let program = b"#!/bin/sh\necho 'tool 1.0.0'\n".repeat(100);
        let (start, end) = program.split_at(1000);
        let frames = [start, end].map(|part| compress_to_vec(part, CompressionLevel::Fastest));
        fs::write(&download, frames.concat()).unwrap();
        let into = dir.path().join("app");
        unpack(&download, "1.0.0/linux-x64/tool.zst", &into).unwrap();
        assert_eq!(fs::read(into.join("tool")).unwrap(), program);
        let mode = fs::metadata(into.join("tool")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!download.exists());
    }

    #[test]
    fn a_plain_program_is_moved_in_place() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        fs::write(&download, b"\x7fELF").unwrap();
        let into = dir.path().join("app");
        unpack(&download, "tool", &into).unwrap();
        assert_eq!(fs::read(into.join("tool")).unwrap(), b"\x7fELF");
        assert!(!download.exists());
    }

    #[test]
    fn a_file_that_is_not_zstd_or_a_name_the_command_keeps_is_refused() {
        let dir = TempDir::new().unwrap();
        let download = dir.path().join("download");
        fs::write(&download, b"not zstd at all").unwrap();
        let error = unpack(&download, "tool.zst", &dir.path().join("app")).unwrap_err();
        assert!(error.contains("not compressed with zstd"), "{error}");
        assert!(program_name(&format!("{INSTALL_RECORD}.zst")).is_err());
        assert!(program_name("1.0/.zst").is_err());
        assert_eq!(program_name("2.1.0/linux-x64/claude.zst").unwrap(), "claude");
    }
}
