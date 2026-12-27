// SPDX-License-Identifier: MIT

use super::*;
use crate::appearance::{AppearancePaths, load_for_edit};
use crowbar_theme::wallpaper;
use image::{ImageFormat, Rgba, RgbaImage};
use proptest::prelude::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    pin::pin,
    sync::{
        Barrier,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    task::{Context, Poll, Wake, Waker},
    thread::{self, Thread},
    time::{Duration, Instant, SystemTime},
};

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn next<T>(arrivals: &mut ThumbnailArrivals<T>) -> Option<(ThumbnailRequest, T)> {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut arrival = pin!(arrivals.next());
    loop {
        if let Poll::Ready(value) = arrival.as_mut().poll(&mut Context::from_waker(&waker)) {
            return value;
        }
        assert!(Instant::now() < deadline, "no picture arrived");
        thread::park_timeout(Duration::from_secs(1));
    }
}

fn pending<T>(arrivals: &mut ThumbnailArrivals<T>) -> bool {
    pin!(arrivals.next())
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending()
}

fn request(file: impl Into<PathBuf>) -> ThumbnailRequest {
    ThumbnailRequest {
        file: file.into(),
        size: ThumbnailSize::Standard,
    }
}

fn thumbnails(folder: &Path) -> Thumbnails {
    Thumbnails::new(Some(folder.join("cache/thumbnails")))
}

fn cache(thumbnails: &Thumbnails) -> &Cache {
    thumbnails.cache.as_ref().unwrap()
}

fn key(request: &ThumbnailRequest) -> String {
    Stamp::of(&fs::metadata(&request.file).unwrap()).key(&request.file, request.size)
}

fn settle() {
    thread::sleep(Duration::from_millis(30));
}

fn drawing(width: u32, height: u32, seed: u32) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| {
        let value = (x.wrapping_mul(7) ^ y.wrapping_mul(13)).wrapping_mul(seed | 1);
        Rgba([
            value as u8,
            (value >> 8) as u8,
            (x + y) as u8,
            255 - (seed % 3) as u8 * 90,
        ])
    })
}

fn plain(width: u32, height: u32, value: u8) -> Thumbnail {
    Thumbnail {
        width,
        height,
        rgba: vec![value; (width * height * 4) as usize],
    }
}

fn entries(folder: &Path) -> Vec<(String, u64)> {
    let Ok(listed) = fs::read_dir(folder) else {
        return Vec::new();
    };
    listed
        .map(|entry| entry.unwrap())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                entry.metadata().unwrap().len(),
            )
        })
        .collect()
}

fn sealed(key: &str, content: &[u8]) -> Vec<u8> {
    let sum = Sha256::new().chain_update(key).chain_update(content).finalize();
    [sum.as_slice(), content].concat()
}

fn bounded(picture: &Thumbnail, size: ThumbnailSize) -> bool {
    let edge = size.pixels().0 * 2;
    (1..=edge).contains(&picture.width)
        && (1..=edge).contains(&picture.height)
        && picture.rgba.len() == (picture.width * picture.height * 4) as usize
}

fn sizes() -> impl Strategy<Value = ThumbnailSize> {
    prop_oneof![Just(ThumbnailSize::Standard), Just(ThumbnailSize::Dense)]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn a_kept_answer_equals_a_fresh_one(
        (width, height) in (1_u32..1000, 1_u32..500),
        seed: u32,
        size in sizes(),
        format in prop_oneof![Just(ImageFormat::Png), Just(ImageFormat::WebP), Just(ImageFormat::Bmp)],
    ) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("picture");
        drawing(width, height, seed).save_with_format(&file, format).unwrap();
        settle();
        let wanted = ThumbnailRequest { file, size };
        let kept = thumbnails(dir.path());
        let fresh = Thumbnails::new(None).get(&wanted).unwrap();
        prop_assert!(bounded(&fresh, size));
        prop_assert_eq!(&kept.get(&wanted).unwrap(), &fresh);
        prop_assert_eq!(cache(&kept).load(&key(&wanted), size), Some(fresh.clone()));
        prop_assert_eq!(&kept.get(&wanted).unwrap(), &fresh);
    }

    #[test]
    fn saved_pixels_are_shown_only_as_they_were_saved(
        size in sizes(),
        at: proptest::sample::Index,
        change in 1_u8..,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let kept = thumbnails(dir.path());
        let mut bytes = wallpaper::encode(40, 20, [7; 16], drawing(40, 20, 9).as_raw()).unwrap();
        let name = format!("wallpaper-{:x}.rgba", Sha256::digest(&bytes));
        let wanted = ThumbnailRequest { file: dir.path().join(name), size };
        fs::write(&wanted.file, &bytes).unwrap();
        settle();
        prop_assert!(kept.get(&wanted).is_ok());
        let at = at.index(bytes.len());
        bytes[at] ^= change;
        fs::write(&wanted.file, &bytes).unwrap();
        prop_assert!(kept.get(&wanted).is_err(), "byte {at}");
    }

    #[test]
    fn any_bytes_in_an_entry_are_refused_or_give_a_bounded_picture(
        content in proptest::collection::vec(any::<u8>(), 0..400),
        (at, bit) in (any::<prop::sample::Index>(), 0_u8..8),
        size in sizes(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_owned(), cache::LIMIT);
        let picture = plain(9, 5, 77);
        cache.store("key", &picture).unwrap();
        let good = fs::read(cache.entry("key")).unwrap();
        let mut flipped = good.clone();
        flipped[at.index(good.len())] ^= 1_u8 << bit;
        let mut signed = good[32..].to_vec();
        signed[at.index(good.len() - 32)] ^= 1_u8 << bit;
        let cut = &good[..at.index(good.len())];
        for refused in [&content, &flipped, cut] {
            fs::write(cache.entry("key"), refused).unwrap();
            prop_assert_eq!(cache.load("key", size), None);
        }
        for foreign in [sealed("key", &content), sealed("key", &signed)] {
            fs::write(cache.entry("key"), foreign).unwrap();
            prop_assert!(cache.load("key", size).is_none_or(|picture| bounded(&picture, size)));
        }
        fs::write(cache.entry("other"), &good).unwrap();
        prop_assert_eq!(cache.load("other", size), None);
    }

    #[test]
    fn the_folder_stays_within_its_limit_after_any_sequence(
        limit in 200_u64..6_000,
        steps in proptest::collection::vec((0_u8..12, 1_u32..40, 1_u32..40), 1..30),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_owned(), limit);
        let foreign = vec![1; 9_000];
        fs::write(dir.path().join("notes.txt"), &foreign).unwrap();
        for (key, width, height) in steps {
            let picture = Thumbnail { width, height, rgba: drawing(width, height, key.into()).into_raw() };
            cache.store(&key.to_string(), &picture).unwrap();
            let kept: u64 = entries(dir.path()).iter().filter(|(name, _)| name != "notes.txt").map(|(_, len)| len).sum();
            prop_assert!(kept <= limit);
            prop_assert!(cache.load(&key.to_string(), ThumbnailSize::Standard).is_none_or(|kept| kept == picture));
        }
        prop_assert_eq!(fs::read(dir.path().join("notes.txt")).unwrap(), foreign);
    }
}

#[test]
fn the_pictures_used_longest_ago_go_first() {
    let dir = tempfile::tempdir().unwrap();
    let wide = Cache::new(dir.path().to_owned(), u64::MAX);
    let picture = plain(8, 8, 3);
    let age = |key: &str, hours: u64| {
        let file = fs::File::open(wide.entry(key)).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))
            .unwrap();
    };
    for (key, hours) in [("a", 50), ("b", 40), ("c", 30)] {
        wide.store(key, &picture).unwrap();
        age(key, hours);
    }
    assert!(wide.load("a", ThumbnailSize::Standard).is_some());
    let one = fs::metadata(wide.entry("a")).unwrap().len();
    Cache::new(dir.path().to_owned(), one * 3).store("d", &picture).unwrap();
    let kept = |key: &str| wide.entry(key).exists();
    assert_eq!(["a", "b", "c", "d"].map(kept), [true, false, true, true]);
}

#[test]
fn an_entry_that_claims_a_huge_picture_is_refused_before_its_pixels_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path().to_owned(), cache::LIMIT);
    for (width, height) in [(1537, 1), (1, 1537), (4000, 4000)] {
        cache.store("key", &plain(width, height, 0)).unwrap();
        assert_eq!(cache.load("key", ThumbnailSize::Dense), None);
    }
    cache.store("key", &plain(769, 1, 0)).unwrap();
    assert_eq!(cache.load("key", ThumbnailSize::Standard), None);
    assert!(cache.load("key", ThumbnailSize::Dense).is_some());
}

#[test]
fn a_damaged_entry_is_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.png");
    drawing(500, 300, 5).save(&file).unwrap();
    settle();
    let (wanted, kept) = (request(file), thumbnails(dir.path()));
    let picture = kept.get(&wanted).unwrap();
    let entry = cache(&kept).entry(&key(&wanted));
    let good = fs::read(&entry).unwrap();
    fs::write(&entry, b"damaged").unwrap();
    assert_eq!(kept.get(&wanted).unwrap(), picture);
    assert_eq!(fs::read(&entry).unwrap(), good);
}

#[test]
fn a_file_that_changes_at_the_same_path_is_never_shown_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (wanted, kept) = (request(dir.path().join("a.bmp")), thumbnails(dir.path()));
    let mut lengths = std::collections::HashSet::new();
    for round in 0..60_u8 {
        RgbaImage::from_pixel(6, 4, Rgba([round, 2, 3, 255]))
            .save(&wanted.file)
            .unwrap();
        if round % 20 == 0 {
            settle();
        }
        lengths.insert(fs::metadata(&wanted.file).unwrap().len());
        for _ in 0..2 {
            assert_eq!(kept.get(&wanted).unwrap().rgba[0], round);
        }
    }
    assert_eq!(lengths.len(), 1);
}

#[test]
fn a_cache_that_cannot_be_written_still_gives_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.png");
    drawing(500, 300, 5).save(&file).unwrap();
    settle();
    let wanted = request(file);
    let fresh = Thumbnails::new(None).get(&wanted).unwrap();
    fs::write(dir.path().join("cache"), b"a file in the way").unwrap();
    assert_eq!(thumbnails(dir.path()).get(&wanted).unwrap(), fresh);
}

#[test]
fn only_the_person_can_read_the_kept_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("cache/thumbnails");
    let cache = Cache::new(folder.clone(), cache::LIMIT);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    cache.store("a", &plain(2, 2, 1)).unwrap();
    assert_eq!((mode(&folder), mode(&cache.entry("a"))), (0o700, 0o600));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    cache.store("b", &plain(2, 2, 1)).unwrap();
    assert_eq!(mode(&folder), 0o700);
}

#[test]
fn two_programs_share_a_folder_and_never_see_half_a_picture() {
    let dir = tempfile::tempdir().unwrap();
    let limit = 12_000;
    let programs = [(); 2].map(|()| Cache::new(dir.path().to_owned(), limit));
    let picture = |key: u32| Thumbnail {
        width: 20,
        height: 20,
        rgba: drawing(20, 20, key).into_raw(),
    };
    thread::scope(|scope| {
        for worker in 0..8_u32 {
            let cache = &programs[(worker % 2) as usize];
            scope.spawn(move || {
                for step in 0..60 {
                    let key = (step * 5 + worker) % 16;
                    let _ = cache.store(&key.to_string(), &picture(key));
                    for key in 0..16 {
                        let kept = cache.load(&key.to_string(), ThumbnailSize::Standard);
                        assert!(kept.is_none_or(|kept| kept == picture(key)));
                    }
                }
            });
        }
    });
    let kept = entries(dir.path());
    assert!(!kept.is_empty() && kept.iter().all(|(name, _)| name.ends_with(".thumbnail")));
    assert!(kept.iter().map(|(_, len)| len).sum::<u64>() <= limit);
}

#[test]
fn a_file_that_is_no_picture_gives_an_error_and_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let kept = thumbnails(dir.path());
    let broken = dir.path().join("broken.png");
    fs::write(&broken, b"\x89PNG\r\n\x1a\nnot really").unwrap();
    settle();
    for file in [broken, dir.path().join("missing.png"), dir.path().to_owned()] {
        assert!(kept.get(&request(file)).is_err());
    }
    assert!(entries(&dir.path().join("cache/thumbnails")).is_empty());
}

#[test]
fn saved_pixels_have_pictures_too() {
    let dir = tempfile::tempdir().unwrap();
    let kept = thumbnails(dir.path());
    let pixels = drawing(800, 400, 9);
    let file = dir.path().join("saved.rgba");
    fs::write(&file, wallpaper::encode(800, 400, [7; 16], pixels.as_raw()).unwrap()).unwrap();
    let image = dir.path().join("saved.png");
    pixels.save(&image).unwrap();
    let saved = kept.get(&request(file)).unwrap();
    assert_eq!((saved.width, saved.height), (432, 216));
    assert_eq!(saved, kept.get(&request(image)).unwrap());
}

#[test]
fn an_account_without_a_saved_picture_shows_the_built_in_one() {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppearancePaths::in_dir(dir.path().join("config"), dir.path().join("themes"));
    let (saved, _) = load_for_edit(&paths).unwrap();
    let file = saved.wallpaper_file(&paths);
    assert_eq!(
        file,
        Some(paths.theme_store().wallpaper_path(saved.choice().builtin_wallpaper()))
    );
    assert!(paths.thumbnails().cache.is_none());
    let kept = paths.with_cache_dir(dir.path().join("cache")).thumbnails();
    assert_eq!(cache(&kept).entry("k"), dir.path().join("cache/thumbnails/k.thumbnail"));
}

fn gated(
    workers: usize,
) -> (
    ThumbnailQueue<u64>,
    ThumbnailArrivals<u64>,
    mpsc::Receiver<PathBuf>,
    Arc<Barrier>,
) {
    let (begun, started) = mpsc::channel();
    let gate = Arc::new(Barrier::new(2));
    let (held, runs) = (gate.clone(), AtomicU64::new(0));
    let (queue, arrivals) = ThumbnailQueue::start(workers, move |request: &ThumbnailRequest, _| {
        begun.send(request.file.clone()).unwrap();
        held.wait();
        runs.fetch_add(1, Ordering::SeqCst)
    });
    (queue, arrivals, started, gate)
}

#[test]
fn the_latest_list_decides_what_is_made_and_in_which_order() {
    let (queue, mut arrivals, started, gate) = gated(1);
    let made = |file: &str| {
        assert_eq!(started.recv_timeout(Duration::from_secs(60)).unwrap(), Path::new(file));
    };
    queue.show(["a", "b", "c", "b"].map(request));
    made("a");
    queue.show(["d", "a", "c"].map(request));
    gate.wait();
    assert_eq!(next(&mut arrivals).unwrap().0, request("a"));
    made("d");
    queue.show(["c"].map(request));
    gate.wait();
    made("c");
    assert!(pending(&mut arrivals));
    gate.wait();
    assert_eq!(next(&mut arrivals).unwrap(), (request("c"), 2));
    assert!(pending(&mut arrivals));
}

#[test]
fn a_restart_drops_what_was_read_before_it() {
    let (queue, mut arrivals, started, gate) = gated(2);
    queue.show([request("a")]);
    started.recv_timeout(Duration::from_secs(60)).unwrap();
    queue.restart();
    queue.show([request("a")]);
    gate.wait();
    started.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(pending(&mut arrivals));
    gate.wait();
    assert_eq!(next(&mut arrivals).unwrap(), (request("a"), 1));
    assert!(pending(&mut arrivals));
}

#[test]
fn arrivals_end_with_the_queue() {
    let (queue, mut arrivals) = ThumbnailQueue::start(1, |_: &ThumbnailRequest, _| ());
    let waiting = thread::spawn(move || next(&mut arrivals));
    drop(queue);
    assert_eq!(waiting.join().unwrap(), None);
}

#[test]
fn a_queue_never_runs_more_than_its_workers() {
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (running, peak) = (now.clone(), most.clone());
    let (queue, mut arrivals) = ThumbnailQueue::start(3, move |_: &ThumbnailRequest, _| {
        peak.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(1));
        running.fetch_sub(1, Ordering::SeqCst);
    });
    let mut wanted: Vec<_> = (0..60).map(|file| request(file.to_string())).collect();
    while !wanted.is_empty() {
        queue.show(wanted.iter().cloned());
        let (arrived, ()) = next(&mut arrivals).unwrap();
        wanted.retain(|request| *request != arrived);
    }
    assert!((1..=3).contains(&most.load(Ordering::SeqCst)));
}

#[test]
fn decoded_pictures_share_one_memory_limit_and_a_larger_one_runs_alone() {
    let budget = Budget::new(100);
    let (now, most) = (AtomicU64::new(0), AtomicU64::new(0));
    thread::scope(|scope| {
        for size in [30, 60, 100, 5000, 45, 10, 80, 25] {
            let (budget, now, most) = (&budget, &now, &most);
            scope.spawn(move || {
                for _ in 0..50 {
                    let admitted = budget.admit(size);
                    most.fetch_max(
                        now.fetch_add(size.min(100), Ordering::SeqCst) + size.min(100),
                        Ordering::SeqCst,
                    );
                    thread::yield_now();
                    now.fetch_sub(size.min(100), Ordering::SeqCst);
                    drop(admitted);
                }
            });
        }
    });
    assert!(most.load(Ordering::SeqCst) <= 100);
    assert_eq!(*budget.used.lock().unwrap(), 0);
}

#[test]
#[ignore = "measures every shipped wallpaper; run in a release build with --nocapture"]
fn measure_every_shipped_wallpaper() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folders = |parent: &str, inner: &str| {
        fs::read_dir(root.join(parent))
            .unwrap()
            .map(move |theme| theme.unwrap().path().join(inner))
            .collect::<Vec<_>>()
    };
    let mut folders = [
        folders("base/desktop/themes", "backgrounds"),
        folders("libs/crowbar-theme/collection", "wallpapers"),
    ]
    .concat();
    folders.sort();
    let files: Vec<_> = folders
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flat_map(|folder| folder.map(|file| file.unwrap().path()))
        .collect();
    for size in [ThumbnailSize::Standard, ThumbnailSize::Dense] {
        let dir = tempfile::tempdir().unwrap();
        let kept = thumbnails(dir.path());
        for run in ["made", "kept"] {
            let (queue, mut arrivals) = kept.queue(|picture| picture.unwrap());
            let start = Instant::now();
            queue.show(files.iter().cloned().map(|file| ThumbnailRequest { file, size }));
            let mut first = Duration::ZERO;
            for count in 0..files.len() {
                next(&mut arrivals).unwrap();
                if count == 11 {
                    first = start.elapsed();
                }
            }
            eprintln!(
                "{size:?}: {} {run} in {:.1?}, the first 12 in {first:.1?}",
                files.len(),
                start.elapsed()
            );
        }
        let bytes: u64 = entries(&dir.path().join("cache/thumbnails"))
            .iter()
            .map(|(_, len)| len)
            .sum();
        eprintln!("{size:?}: {} KiB kept", bytes / 1024);
    }
}
