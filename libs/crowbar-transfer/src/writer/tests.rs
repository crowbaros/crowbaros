// SPDX-License-Identifier: MIT

use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Barrier;

#[test]
fn every_unsafe_component_is_refused_at_every_position() {
    let controls = (0..=0x9f)
        .filter_map(char::from_u32)
        .filter(|c| c.is_control())
        .map(|c| format!("a{c}z"));
    let unsafe_parts = ["", ".", "..", "C:", "D:relative", "a\\b", "\\\\server"]
        .into_iter()
        .map(str::to_owned);
    for part in controls.chain(unsafe_parts).chain(["x".repeat(256)]) {
        for prefix in ["", "one/", "one/two/"] {
            for suffix in ["", "/three"] {
                let path = format!("{prefix}{part}{suffix}");
                assert!(sanitize_relative_path(Path::new(&path)).is_err(), "{path:?}");
            }
        }
    }
    let name = "Pictures/.hidden/photo 雪.jpg";
    assert_eq!(sanitize_relative_path(Path::new(name)).unwrap(), Path::new(name));
}

#[test]
fn no_directories_or_files_are_created_through_a_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let writer = SafeWriter::new(dir.path()).unwrap();
    let link = dir.path().join("link");
    symlink(outside.path(), &link).unwrap();
    assert!(SafeWriter::new(link.join("deeper")).is_err());
    for name in ["link", "link/file", "link/folder/file"] {
        assert!(writer.write_exact(Path::new(name), io::empty(), 0).is_err());
    }
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn only_a_complete_body_with_the_offered_hash_is_published() {
    let dir = tempfile::tempdir().unwrap();
    let writer = SafeWriter::new(dir.path()).unwrap();
    let name = Path::new("report");
    let data = b"received";
    for size in [0, 1, 7, 9, u64::MAX] {
        assert!(matches!(
            writer.write_exact(name, &data[..], size),
            Err(WriterError::LengthMismatch)
        ));
    }
    assert!(matches!(
        writer.write_verified(name, &data[..], 8, Some(&"f".repeat(64))),
        Err(WriterError::ChecksumMismatch)
    ));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    let hash = format!("{:X}", Sha256::digest(data));
    let path = writer.write_verified(name, &data[..], 8, Some(&hash)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

struct Interrupted<'a>(&'a Path);

impl Read for Interrupted<'_> {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        let names: Vec<_> = fs::read_dir(self.0)?.map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1);
        assert!(names[0].to_str().unwrap().ends_with(".partial"));
        Err(io::Error::other("Transfer cancelled"))
    }
}

#[test]
fn interruption_removes_the_staging_file_from_the_destination_directory() {
    let dir = tempfile::tempdir().unwrap();
    let writer = SafeWriter::new(dir.path()).unwrap();
    let sub = dir.path().join("sub");
    let input = io::repeat(3).take(2 * 1024 * 1024).chain(Interrupted(&sub));
    assert!(
        writer
            .write_exact(Path::new("sub/name"), input, 3 * 1024 * 1024)
            .is_err()
    );
    assert_eq!(fs::read_dir(sub).unwrap().count(), 0);
}

#[test]
fn simultaneous_collisions_keep_every_body_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let writer = SafeWriter::new(dir.path()).unwrap();
    let name = Path::new("album/photo.jpg");
    let first = writer.write_exact(name, &b"old"[..], 3).unwrap();
    let barrier = Barrier::new(8);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0_u8..8)
            .map(|i| {
                let writer = &writer;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    let path = writer.write_exact(name, &[i][..], 1).unwrap();
                    assert_eq!(fs::read(path).unwrap(), [i]);
                })
            })
            .collect();
        for job in jobs {
            job.join().unwrap();
        }
    });
    assert_eq!(fs::read(first).unwrap(), b"old");
    let album = dir.path().join("album");
    for index in 2..=9 {
        assert!(album.join(format!("photo ({index}).jpg")).is_file());
    }
    assert_eq!(fs::read_dir(album).unwrap().count(), 9);
}

#[test]
fn suffixes_fit_every_extension_length_utf8_width_and_decimal_width() {
    for symbol in ["a", "ø", "雪", "🌒"] {
        for extension_len in 0..=254 {
            let mut name = symbol.repeat((255 - extension_len) / symbol.len());
            name.push_str(&"x".repeat(255 - extension_len - name.len()));
            if extension_len != 0 {
                name.push('.');
                name.push_str(&"e".repeat(extension_len - 1));
            }
            assert_eq!(name.len(), 255);
            for digits in 1..=10 {
                let index = 10_u32.saturating_pow(digits).saturating_sub(1);
                let candidate = collision_name(&name, index).unwrap();
                assert!(candidate.len() <= 255);
                assert!(candidate.contains(&format!(" ({index})")));
                assert!(sanitize_relative_path(Path::new(&candidate)).is_ok());
            }
        }
    }
}

#[test]
fn collision_suffixes_fit_a_full_length_utf8_name_even_with_a_long_extension() {
    let dir = tempfile::tempdir().unwrap();
    let writer = SafeWriter::new(dir.path()).unwrap();
    for name in [
        "雪".repeat(85),
        format!("a.{}", "x".repeat(253)),
        format!("{}.jpg", "雪".repeat(83)),
    ] {
        let initial = writer.write_exact(Path::new(&name), &b"initial"[..], 7).unwrap();
        let second = writer.write_exact(Path::new(&name), &b"second"[..], 6).unwrap();
        assert_eq!(std::fs::read(initial).unwrap(), b"initial");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        let second = second.file_name().unwrap().to_str().unwrap();
        assert!(second.len() <= 255 && second.contains(" (2)"));
        if name.ends_with(".jpg") {
            assert!(second.ends_with(" (2).jpg"));
        }
    }
}
