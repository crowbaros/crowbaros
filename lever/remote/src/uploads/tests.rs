// SPDX-License-Identifier: MIT

use super::*;
use proptest::prelude::*;
use std::{fs, os::unix::fs::symlink};
use tempfile::TempDir;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01";
const LATER: Duration = Duration::from_mins(9);

fn open(dir: &TempDir, now: Instant) -> Arc<Uploads> {
    let path = dir.path().join("remote");
    let (store, _) = Store::open(&path).unwrap();
    Arc::new(Uploads::open(&path, &store, now).unwrap())
}

fn names(dir: &TempDir) -> BTreeSet<String> {
    let folder = dir.path().join("remote").join(FOLDER);
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn whole(uploads: &Uploads, device: &str, kind: UploadKind, data: &[u8], now: Instant) -> String {
    let id = uploads.begin(device, kind, "File", data.len() as u32, now).unwrap();
    assert_eq!(uploads.append(device, &id, 0, data, now), Ok(data.len() as u32));
    id
}

#[test]
fn sizes_names_and_kinds_are_checked_before_a_message_can_carry_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let long = "x".repeat(129);
    for (kind, name, bytes) in [
        (UploadKind::Image, "a", 0),
        (UploadKind::Image, "a", MAX_ATTACHMENT_PNG_BYTES as u32 + 1),
        (UploadKind::Document, "a", MAX_DOCUMENT_BYTES as u32 + 1),
        (UploadKind::Document, " ", 1),
        (UploadKind::Document, "a\nb", 1),
        (UploadKind::Document, &long, 1),
    ] {
        assert!(uploads.begin("phone", kind, name, bytes, now).is_err());
    }
    for other in [&b"\xff\xd8\xff\xe0 a JPEG image"[..], b"short", &PNG[..15]] {
        let id = uploads
            .begin("phone", UploadKind::Image, "a.png", other.len() as u32, now)
            .unwrap();
        assert!(uploads.append("phone", &id, 0, other, now).is_err());
        assert_eq!(uploads.append("phone", &id, 0, other, now), Err(UNAVAILABLE));
    }
    assert!(names(&dir).is_empty());
    whole(&uploads, "phone", UploadKind::Document, b"\xff\xd8\xff\xe0", now);
}

#[test]
fn another_device_an_unfinished_file_or_a_repeated_one_cannot_be_sent() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let id = whole(&uploads, "phone", UploadKind::Image, PNG, now);
    let part = uploads.begin("phone", UploadKind::Document, "b", 9, now).unwrap();
    assert_eq!(uploads.append("tablet", &part, 0, b"x", now), Err(UNAVAILABLE));
    assert_eq!(uploads.cancel("tablet", &id, now), Err(UNAVAILABLE));
    let claim = |device: &str, ids: &[&String]| {
        let ids: Vec<_> = ids.iter().map(|id| (*id).clone()).collect();
        uploads.claim(device, &ids, now)
    };
    assert!(claim("tablet", &[&id]).is_err());
    assert!(claim("phone", &[&id, &part]).is_err());
    assert!(claim("phone", &[&id, &id]).is_err());
    assert!(claim("phone", &[&"../auth.json".into()]).is_err());
    let more: Vec<_> = (0..MAX_SEND_IMAGES)
        .map(|_| whole(&uploads, "phone", UploadKind::Image, PNG, now))
        .collect();
    assert!(claim("phone", &more.iter().chain([&id]).collect::<Vec<_>>()).is_err());
    drop(claim("phone", &[&id]).unwrap());
    let first = claim("phone", &[&id]).unwrap();
    assert!(claim("phone", &[&id]).is_err());
    first.answered();
    assert!(!names(&dir).contains(&id));
}

#[test]
fn a_file_expires_when_idle_and_goes_with_its_device_unless_lever_may_still_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let devices = BTreeSet::from(["phone", "tablet"]);
    let idle = whole(&uploads, "phone", UploadKind::Document, b"idle", now);
    let active = uploads.begin("phone", UploadKind::Document, "a", 9, now).unwrap();
    let sent = whole(&uploads, "tablet", UploadKind::Document, b"sent", now);
    whole(&uploads, "tablet", UploadKind::Document, b"left", now);
    uploads.append("phone", &active, 0, b"a", now + LATER).unwrap();
    let mut claim = uploads
        .claim("tablet", std::slice::from_ref(&sent), now + LATER)
        .unwrap();
    claim.sending();
    drop(claim);
    uploads.expire(&BTreeSet::from(["phone"]), now + LATER);
    assert_eq!(names(&dir), [&idle, &active, &sent].map(Clone::clone).into());
    uploads.expire(&devices, now + IDLE);
    assert_eq!(names(&dir), [&active, &sent].map(Clone::clone).into());
    drop(uploads);
    let uploads = open(&dir, now + IDLE);
    uploads.expire(&devices, now + IDLE + LATER);
    assert_eq!(names(&dir).len(), 2);
    assert_eq!(uploads.append("phone", &active, 1, b"b", now + IDLE), Err(UNAVAILABLE));
    uploads.expire(&devices, now + IDLE + IDLE);
    assert!(names(&dir).is_empty());
}

#[test]
fn files_left_in_a_folder_that_cannot_be_read_at_start_still_expire() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    whole(&open(&dir, now), "phone", UploadKind::Document, b"left", now);
    let folder = dir.path().join("remote").join(FOLDER);
    let mode = |bits| fs::set_permissions(&folder, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    let uploads = open(&dir, now);
    let devices = BTreeSet::from(["phone"]);
    uploads.expire(&devices, now);
    mode(0o700);
    let own = whole(&uploads, "phone", UploadKind::Document, b"own", now + LATER);
    uploads.expire(&devices, now + LATER);
    assert_eq!(names(&dir).len(), 2);
    uploads.append("phone", &own, 0, b"", now + LATER).unwrap();
    uploads.expire(&devices, now + LATER + LATER);
    assert_eq!(names(&dir).len(), 2);
    uploads.expire(&devices, now + LATER + IDLE);
    assert!(names(&dir).is_empty());
}

#[test]
fn files_not_yet_counted_after_a_start_still_count_toward_the_limit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    whole(&open(&dir, now), "phone", UploadKind::Document, b"left", now);
    let folder = dir.path().join("remote").join(FOLDER);
    let left = folder.join(names(&dir).first().unwrap());
    fs::File::options()
        .write(true)
        .open(left)
        .unwrap()
        .set_len(HOST_BYTES)
        .unwrap();
    let mode = |bits| fs::set_permissions(&folder, fs::Permissions::from_mode(bits)).unwrap();
    mode(0o500);
    let uploads = open(&dir, now);
    let begin = |now| uploads.begin("phone", UploadKind::Document, "a", 1, now);
    assert!(begin(now).is_err());
    mode(0o700);
    assert!(begin(now).is_err());
    uploads.expire(&BTreeSet::from(["phone"]), now + IDLE);
    assert!(begin(now + IDLE).is_ok());
}

#[test]
fn expiry_never_waits_for_a_file_being_written() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    whole(&uploads, "phone", UploadKind::Document, b"idle", now);
    let busy = uploads.held();
    std::thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel();
        let uploads = &uploads;
        scope.spawn(move || {
            uploads.expire(&BTreeSet::new(), now + IDLE);
            done.send(()).unwrap();
        });
        let swept = wait.recv_timeout(Duration::from_secs(3));
        drop(busy);
        swept.unwrap();
    });
    uploads.expire(&BTreeSet::new(), now + IDLE);
    assert!(names(&dir).is_empty());
}

#[test]
fn a_part_that_changes_nothing_or_comes_too_late_cannot_keep_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let id = whole(&uploads, "phone", UploadKind::Document, b"abc", now);
    assert_eq!(uploads.append("phone", &id, 0, b"abc", now + LATER), Ok(3));
    let late = now + IDLE;
    assert_eq!(uploads.append("phone", &id, 3, b"", late), Err(UNAVAILABLE));
    assert!(uploads.claim("phone", std::slice::from_ref(&id), late).is_err());
    uploads.expire(&BTreeSet::from(["phone"]), late);
    assert!(names(&dir).is_empty());
}

#[test]
fn a_file_that_was_replaced_or_whose_folder_is_open_to_others_never_reaches_lever() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let folder = dir.path().join("remote").join(FOLDER);
    let mode = |bits| fs::set_permissions(&folder, fs::Permissions::from_mode(bits)).unwrap();
    let other = dir.path().join("other");
    fs::write(&other, PNG).unwrap();
    for kind in [UploadKind::Image, UploadKind::Document] {
        let id = whole(&uploads, "phone", kind, PNG, now);
        let claim = uploads.claim("phone", std::slice::from_ref(&id), now).unwrap();
        assert!(claim.files().is_ok());
        mode(0o755);
        assert!(claim.files().is_err());
        mode(0o700);
        fs::write(folder.join(&id), "short").unwrap();
        assert!(claim.files().is_err());
        fs::remove_file(folder.join(&id)).unwrap();
        symlink(&other, folder.join(&id)).unwrap();
        assert!(claim.files().is_err());
    }
}

#[test]
fn a_folder_that_is_a_link_or_open_to_others_is_never_used() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let now = Instant::now();
    let uploads = open(&dir, now);
    let folder = dir.path().join("remote").join(FOLDER);
    let other = dir.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o700)).unwrap();
    symlink(&other, &folder).unwrap();
    assert!(uploads.begin("phone", UploadKind::Document, "a", 1, now).is_err());
    fs::remove_file(&folder).unwrap();
    whole(&uploads, "phone", UploadKind::Document, b"a", now);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(uploads.begin("phone", UploadKind::Document, "a", 1, now).is_err());
    assert_eq!(fs::read_dir(&other).unwrap().count(), 0);
}

#[derive(Clone, Debug)]
enum Step {
    Begin(bool, u32),
    Append(usize, u32, Vec<u8>),
    Cancel(usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        (any::<bool>(), prop_oneof![1..40u32, 1..MAX_DOCUMENT_BYTES as u32 + 2])
            .prop_map(|(own, n)| Step::Begin(own, n)),
        (0..6usize, 0..30u32, prop::collection::vec(any::<u8>(), 0..30)).prop_map(|(i, o, d)| Step::Append(i, o, d)),
        (0..6usize).prop_map(Step::Cancel),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_order_of_parts_keeps_the_exact_bytes_within_the_declared_size_and_quota(steps in prop::collection::vec(step(), 0..60)) {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let uploads = open(&dir, now);
        let mut model: Vec<(&str, String, u32, Vec<u8>)> = Vec::new();
        for step in steps {
            match step {
                Step::Begin(own, bytes) => {
                    let device = if own { "phone" } else { "tablet" };
                    let mine = || model.iter().filter(|(owner, ..)| *owner == device);
                    let used: u64 = mine().map(|(_, _, bytes, _)| u64::from(*bytes)).sum();
                    let fits = u64::from(bytes) <= MAX_DOCUMENT_BYTES
                        && mine().count() < DEVICE_FILES
                        && used + u64::from(bytes) <= DEVICE_BYTES;
                    let begun = uploads.begin(device, UploadKind::Document, "a", bytes, now);
                    prop_assert_eq!(begun.is_ok(), fits);
                    model.extend(begun.map(|id| (device, id, bytes, Vec::new())));
                }
                Step::Append(index, offset, data) => {
                    let Some((device, id, bytes, held)) = model.get_mut(index) else { continue };
                    let reply = uploads.append(device, id, offset, &data, now);
                    if offset as usize == held.len() && held.len() + data.len() <= *bytes as usize {
                        held.extend(&data);
                    } else if offset as usize == held.len() {
                        prop_assert!(reply.is_err());
                        continue;
                    }
                    prop_assert_eq!(reply, Ok(held.len() as u32));
                }
                Step::Cancel(index) => {
                    if index < model.len() {
                        let (device, id, ..) = model.remove(index);
                        prop_assert_eq!(uploads.cancel(device, &id, now), Ok(()));
                    }
                }
            }
        }
        let folder = dir.path().join("remote").join(FOLDER);
        for (_, id, _, held) in &model {
            prop_assert_eq!(&fs::read(folder.join(id)).unwrap(), held);
        }
        if folder.exists() {
            prop_assert_eq!(names(&dir).len(), model.len());
        }
    }

    #[test]
    fn cleanup_removes_only_files_with_generated_names_inside_the_folder(
        strangers in prop::collection::btree_set("(upload-)?[a-zA-Z0-9._-]{1,60}", 0..12),
        ours in prop::collection::btree_set("upload-[a-zA-Z0-9_-]{43}", 0..6),
        links in prop::collection::btree_set("upload-[a-zA-Z0-9_-]{43}", 0..3),
        folders in prop::collection::btree_set("upload-[a-zA-Z0-9_-]{43}", 0..3),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        drop(open(&dir, now));
        let remote = dir.path().join("remote");
        let outside = remote.join(format!("{PREFIX}{}", "a".repeat(43)));
        fs::write(&outside, "outside").unwrap();
        let folder = remote.join(FOLDER);
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let mut kept = BTreeSet::new();
        for name in strangers.iter().filter(|name| !generated(name) && !matches!(name.as_str(), "." | "..")) {
            fs::write(folder.join(name), "theirs").unwrap();
            kept.insert(name.clone());
        }
        for name in &ours {
            fs::write(folder.join(name), "ours").unwrap();
        }
        for name in links.difference(&ours) {
            symlink(&outside, folder.join(name)).unwrap();
            kept.insert(name.clone());
        }
        for name in folders.iter().filter(|name| !ours.contains(*name) && !links.contains(*name)) {
            fs::create_dir(folder.join(name)).unwrap();
            fs::write(folder.join(name).join("inside"), "").unwrap();
            kept.insert(name.clone());
        }
        let uploads = open(&dir, now);
        uploads.expire(&BTreeSet::new(), now);
        prop_assert_eq!(names(&dir).len(), kept.len() + ours.len());
        uploads.expire(&BTreeSet::new(), now + IDLE);
        prop_assert_eq!(names(&dir), kept);
        prop_assert_eq!(fs::read(&outside).unwrap(), b"outside");
    }
}
