// SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs, io,
    io::Read,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) const RESUME_THRESHOLD_MS: u64 = 5 * 60 * 1000;
const MAX_ENTRIES: usize = 128;
const LOCK_WAIT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Preferences {
    pub(crate) volume: Option<f64>,
    pub(crate) audio_language: Option<String>,
    pub(crate) subtitle_language: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct ResumeEntry {
    pub(crate) position_ms: u64,
    #[serde(default)]
    pub(crate) touched_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    positions: BTreeMap<String, ResumeEntry>,
    #[serde(default)]
    preferences: Preferences,
}

#[derive(Clone, Debug)]
pub(crate) struct PlaybackState {
    key: String,
    position_ms: Option<u64>,
    preferences: Preferences,
    state_path: PathBuf,
    lock_wait: Duration,
}

fn state_path() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|root| {
            root.join(crowbar_actions::viewer::VIEWER_PROGRAM)
                .join("positions.json")
        })
}

struct Snapshot {
    duration_ms: u64,
    position_ms: u64,
    preferences: Preferences,
}

pub(crate) struct Writer {
    key: String,
    pending: async_channel::Sender<Snapshot>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Writer {
    pub(crate) fn save(&self, duration_ms: u64, position_ms: u64, preferences: Preferences) {
        let _ = self.pending.force_send(Snapshot {
            duration_ms,
            position_ms,
            preferences,
        });
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.pending.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn read_state(path: &Path) -> StateFile {
    let read = || {
        let (file, _) =
            crowbar_fs::open_regular_beneath_nofollow(path.parent()?, Path::new(path.file_name()?), Some(128 << 10))
                .ok()?;
        let mut bytes = Vec::new();
        file.take((128 << 10) + 1).read_to_end(&mut bytes).ok()?;
        serde_json::from_slice(&bytes).ok()
    };
    let mut file: StateFile = read().unwrap_or_default();
    file.positions
        .retain(|key, _| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()));
    trim(&mut file.positions);
    file.preferences.sanitize();
    file
}

impl Preferences {
    fn sanitize(&mut self) {
        self.volume = self.volume.filter(|v| v.is_finite()).map(|v| v.clamp(0., 150.));
        for language in [&mut self.audio_language, &mut self.subtitle_language] {
            *language = language.take().filter(|tag| {
                (2..=32).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-' || b == b'_')
            });
        }
    }
}

pub(crate) fn media_key(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let mut hasher = Sha256::new();
    hasher.update(path.as_os_str().as_encoded_bytes());
    hasher.update(metadata.len().to_le_bytes());
    hasher.update(modified.to_le_bytes());
    Ok(format!("{:x}", hasher.finalize()))
}

impl PlaybackState {
    pub(crate) fn open(path: &Path) -> Self {
        Self::open_at(path, state_path().unwrap_or_default())
    }

    fn open_at(path: &Path, state_path: PathBuf) -> Self {
        let file = read_state(&state_path);
        let key = media_key(path).unwrap_or_default();
        let position_ms = file.positions.get(&key).map(|entry| entry.position_ms);
        Self {
            key,
            position_ms,
            preferences: file.preferences,
            state_path,
            lock_wait: LOCK_WAIT,
        }
    }

    pub(crate) fn resume_ms(&self, duration_ms: u64) -> Option<u64> {
        self.position_ms.filter(|&position| resumable(duration_ms, position))
    }

    pub(crate) fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub(crate) fn continuing(&mut self, writer: &Writer, position_ms: u64, preferences: &Preferences) {
        if !self.key.is_empty() && self.key == writer.key {
            self.position_ms = Some(position_ms);
        }
        self.preferences.clone_from(preferences);
    }

    pub(crate) fn writer(mut self) -> Writer {
        let key = self.key.clone();
        let (pending, receiver) = async_channel::bounded::<Snapshot>(1);
        let worker = thread::Builder::new()
            .name("viewer-positions".into())
            .spawn(move || {
                while let Ok(update) = receiver.recv_blocking() {
                    let _ = self.save(update.duration_ms, update.position_ms, update.preferences);
                }
            })
            .ok();
        Writer { key, pending, worker }
    }

    fn save(&mut self, duration_ms: u64, position_ms: u64, mut preferences: Preferences) -> io::Result<()> {
        let Some(parent) = self.state_path.parent().filter(|_| !self.key.is_empty()) else {
            return Ok(());
        };
        crowbar_fs::ensure_dir(parent, 0o700)?;
        with_state_lock(fs::File::open(parent)?, self.lock_wait, || {
            let mut file = read_state(&self.state_path);
            preferences.sanitize();
            if preferences.volume != self.preferences.volume {
                file.preferences.volume = preferences.volume;
            }
            if preferences.audio_language != self.preferences.audio_language {
                file.preferences.audio_language.clone_from(&preferences.audio_language);
            }
            if preferences.subtitle_language != self.preferences.subtitle_language {
                file.preferences
                    .subtitle_language
                    .clone_from(&preferences.subtitle_language);
            }
            if resumable(duration_ms, position_ms) {
                file.positions.insert(
                    self.key.clone(),
                    ResumeEntry {
                        position_ms,
                        touched_ms: now_ms(),
                    },
                );
                trim(&mut file.positions);
            } else {
                file.positions.remove(&self.key);
            }
            crowbar_fs::write_private_atomic(&self.state_path, &serde_json::to_vec(&file)?)?;
            self.position_ms = file.positions.get(&self.key).map(|entry| entry.position_ms);
            self.preferences = preferences;
            Ok(())
        })
    }
}

fn resumable(duration_ms: u64, position_ms: u64) -> bool {
    duration_ms > RESUME_THRESHOLD_MS && position_ms > 0 && position_ms < duration_ms.saturating_sub(1000)
}

fn with_state_lock(directory: fs::File, wait: Duration, update: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let deadline = Instant::now() + wait;
    loop {
        match directory.try_lock() {
            Ok(()) => return update().and(directory.unlock()),
            Err(fs::TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(Duration::from_millis(5)),
            Err(error) => return Err(error.into()),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().try_into().unwrap_or(u64::MAX))
}

fn trim(entries: &mut BTreeMap<String, ResumeEntry>) {
    while entries.len() > MAX_ENTRIES {
        if let Some(key) = entries
            .iter()
            .min_by_key(|(_, entry)| entry.touched_ms)
            .map(|(key, _)| key.clone())
        {
            entries.remove(&key);
        } else {
            break;
        }
    }
}

const SUBTITLE_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone)]
pub(crate) struct SubtitleFile {
    pub(crate) demuxer: &'static str,
    pub(crate) file: std::sync::Arc<fs::File>,
    pub(crate) language: Option<String>,
}

impl SubtitleFile {
    pub(crate) fn is_regular_and_bounded(&self) -> bool {
        self.file
            .metadata()
            .is_ok_and(|m| m.is_file() && (1..=SUBTITLE_BYTES).contains(&m.len()))
    }
}

pub(crate) fn sibling_subtitles(path: &Path) -> Vec<SubtitleFile> {
    let Some(parent) = path.parent() else { return Vec::new() };
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let mut candidates = fs::read_dir(parent)
        .ok()
        .into_iter()
        .flatten()
        .take(10_000)
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let candidate = entry.path();
            let ext = candidate.extension()?.to_str()?.to_ascii_lowercase();
            let demuxer = match ext.as_str() {
                "srt" => "srt",
                "vtt" => "webvtt",
                "ass" => "ass",
                _ => return None,
            };
            let suffix = candidate.file_stem()?.to_str()?.strip_prefix(stem)?;
            let language = if suffix.is_empty() {
                None
            } else {
                Some(language_code(suffix.strip_prefix(['.', '_', '-'])?)?)
            };
            Some((candidate, language, demuxer))
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    candidates
        .into_iter()
        .filter_map(|(candidate, language, demuxer)| {
            let (file, _) = crowbar_fs::open_regular_beneath_nofollow(
                parent,
                Path::new(candidate.file_name()?),
                Some(SUBTITLE_BYTES),
            )
            .ok()?;
            Some(SubtitleFile {
                demuxer,
                file: std::sync::Arc::new(file),
                language,
            })
        })
        .take(32)
        .collect()
}

pub(crate) fn desktop_language() -> Option<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|name| env::var(name).ok())
        .find(|value| !value.is_empty())
        .and_then(|value| language_code(&value))
}

pub(crate) fn language_code(tag: &str) -> Option<String> {
    let primary = tag.split(['.', '@', '_', '-']).next()?;
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let lower = primary.to_ascii_lowercase();
    Some(
        match lower.as_str() {
            "und" | "zxx" | "mul" => return None,
            "eng" => "en",
            "fra" | "fre" => "fr",
            "deu" | "ger" => "de",
            "spa" => "es",
            "ita" => "it",
            "por" => "pt",
            "rus" => "ru",
            "ukr" => "uk",
            "jpn" => "ja",
            "zho" | "chi" => "zh",
            "kor" => "ko",
            "ara" => "ar",
            "hin" => "hi",
            "ben" => "bn",
            "pol" => "pl",
            "nld" | "dut" => "nl",
            "swe" => "sv",
            "dan" => "da",
            "nor" => "no",
            "fin" => "fi",
            "tur" => "tr",
            "heb" => "he",
            "tha" => "th",
            "ind" => "id",
            "vie" => "vi",
            "ces" | "cze" => "cs",
            "hun" => "hu",
            "ell" | "gre" => "el",
            "ron" | "rum" => "ro",
            "fas" | "per" => "fa",
            "urd" => "ur",
            "tam" => "ta",
            "cat" => "ca",
            _ => return Some(lower),
        }
        .to_owned(),
    )
}

pub(crate) fn choose_language<'a>(
    languages: impl IntoIterator<Item = Option<&'a str>>,
    preferred: Option<&str>,
) -> Option<usize> {
    let wanted = language_code(preferred?)?;
    languages
        .into_iter()
        .position(|language| language.and_then(language_code).as_ref() == Some(&wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn patient(path: &Path, state_path: PathBuf) -> PlaybackState {
        PlaybackState {
            lock_wait: Duration::from_secs(30),
            ..PlaybackState::open_at(path, state_path)
        }
    }

    #[test]
    fn state_writes_release_the_lock_even_if_another_process_inherits_the_directory() {
        let root = tempfile::tempdir().unwrap();
        for fail in [false, true] {
            let directory = fs::File::open(root.path()).unwrap();
            let inherited = directory.try_clone().unwrap();
            let next = fs::File::open(root.path()).unwrap();
            let result = with_state_lock(directory, LOCK_WAIT, || {
                assert!(matches!(next.try_lock(), Err(fs::TryLockError::WouldBlock)));
                if fail {
                    Err(io::Error::other("write failed"))
                } else {
                    Ok(())
                }
            });
            assert_eq!(result.is_err(), fail);
            next.try_lock().unwrap();
            drop(inherited);
        }
    }

    proptest::proptest! {
        #[test]
        fn resume_excludes_short_clips_the_start_and_the_last_second(
            duration in proptest::prop_oneof![0..=u64::MAX, 299_999..=300_001_u64],
            position in 0..=u64::MAX,
        ) {
            for at in [0, 1, position, duration.saturating_sub(1001), duration.saturating_sub(1000), duration] {
                let eligible = duration > 300_000 && at > 0 && u128::from(at) + 1000 < u128::from(duration);
                proptest::prop_assert_eq!(resumable(duration, at), eligible);
            }
        }
    }

    #[test]
    fn resume_is_hashed_bounded_and_cleared_at_end() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("positions.json");
        let media = dir.path().join("my private movie.mp4");
        fs::write(&media, b"fixture").unwrap();
        let mut state = PlaybackState::open_at(&media, state_file.clone());
        state.save(600_000, 123_000, Preferences::default()).unwrap();
        assert_eq!(fs::metadata(&state_file).unwrap().permissions().mode() & 0o777, 0o600);
        let raw = fs::read_to_string(state_file).unwrap();
        assert!(!raw.contains("my private movie.mp4"));
        assert_eq!(state.resume_ms(600_000), Some(123_000));
        state.save(600_000, 0, Preferences::default()).unwrap();
        assert!(read_state(&state.state_path).positions.is_empty());
    }

    #[test]
    fn a_slow_checkpoint_in_another_window_does_not_lose_the_final_position() {
        const HELD: Duration = Duration::from_millis(160);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("positions.json");
        let media = dir.path().join("movie.mp4");
        fs::write(&media, b"fixture").unwrap();
        assert!(PlaybackState::open_at(&media, path.clone()).lock_wait > HELD);
        let open = || patient(&media, path.clone());
        let directory = fs::File::open(dir.path()).unwrap();
        directory.try_lock().unwrap();
        let writer = open().writer();
        writer.save(600_000, 456_000, Preferences::default());
        thread::sleep(HELD);
        directory.unlock().unwrap();
        drop(writer);
        assert_eq!(open().resume_ms(600_000), Some(456_000));
    }

    #[test]
    fn concurrent_windows_keep_each_others_positions_and_end_clears_the_last_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("positions.json");
        let open = |name| patient(&dir.path().join(name), path.clone());
        for name in ["first", "second"] {
            fs::write(dir.path().join(name), b"fixture").unwrap();
        }
        let first = open("first").writer();
        let second = open("second").writer();
        first.save(600_000, 123_000, Preferences::default());
        second.save(600_000, 456_000, Preferences::default());
        drop((first, second));
        assert_eq!(open("first").resume_ms(600_000), Some(123_000));
        assert_eq!(open("second").resume_ms(600_000), Some(456_000));
        let writer = open("first").writer();
        for i in 1..100 {
            writer.save(600_000, i, Preferences::default());
        }
        writer.save(600_000, 0, Preferences::default());
        drop(writer);
        assert_eq!(open("first").resume_ms(600_000), None);
        assert_eq!(open("second").resume_ms(600_000), Some(456_000));
    }

    #[test]
    fn checkpoints_merge_only_the_preferences_changed_in_each_window() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("positions.json");
        let open = |name| PlaybackState::open_at(&dir.path().join(name), file.clone());
        for name in ["first", "second"] {
            fs::write(dir.path().join(name), b"fixture").unwrap();
        }
        let mut first = open("first");
        let mut second = open("second");
        let mut a = Preferences {
            volume: Some(40.),
            subtitle_language: Some("fr".into()),
            ..Default::default()
        };
        let mut b = second.preferences().clone();
        first.save(600_000, 10_000, a.clone()).unwrap();
        for at in [2_000, 7_000] {
            second.save(600_000, at, b.clone()).unwrap();
            assert_eq!(open("second").preferences(), &a);
        }
        b.audio_language = Some("it".into());
        b.volume = Some(85.);
        second.save(600_000, 12_000, b.clone()).unwrap();
        first.save(600_000, 15_000, a.clone()).unwrap();
        assert_eq!(
            open("first").preferences(),
            &Preferences {
                subtitle_language: Some("fr".into()),
                ..b.clone()
            }
        );
        a.subtitle_language = None;
        first.save(600_000, 0, a).unwrap();
        second.save(600_000, 0, b.clone()).unwrap();
        assert_eq!(open("second").preferences(), &b);
    }

    #[test]
    fn invalid_state_cannot_redirect_a_write_or_store_a_filename() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("positions.json");
        let media = dir.path().join("sample.mp4");
        fs::write(&media, b"fixture").unwrap();
        std::os::unix::fs::symlink(&media, &path).unwrap();
        std::os::unix::fs::symlink(&media, dir.path().join("positions.json.tmp")).unwrap();
        let mut state = PlaybackState::open_at(&media, path.clone());
        let invalid = Preferences {
            audio_language: Some("sample.mp4".into()),
            ..Default::default()
        };
        state.save(600_000, u64::MAX, invalid).unwrap();
        assert_eq!(state.resume_ms(600_000), None);
        assert!(!fs::read_to_string(path).unwrap().contains("sample.mp4"));
        assert_eq!(fs::read(media).unwrap(), b"fixture");
    }

    #[test]
    fn short_media_never_gets_a_resume_position() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("positions.json");
        let media = dir.path().join("short.mp4");
        fs::write(&media, b"fixture").unwrap();
        let mut state = PlaybackState::open_at(&media, state_file.clone());
        state.save(299_999, 10_000, Preferences::default()).unwrap();
        assert_eq!(state.resume_ms(299_999), None);
    }

    #[test]
    fn resume_entries_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("positions.json");
        for index in 0_u64..130 {
            let media = dir.path().join(format!("fixture-{index}.mp4"));
            fs::write(&media, index.to_le_bytes()).unwrap();
            let mut state = PlaybackState::open_at(&media, state_file.clone());
            state.save(600_000, index, Preferences::default()).unwrap();
        }
        let bytes = fs::read(state_file).unwrap();
        let state: StateFile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(state.positions.len(), MAX_ENTRIES);
    }

    #[test]
    fn sibling_subtitles_and_language_selection_are_deterministic() {
        let dir = tempfile::tempdir().unwrap();
        let media = dir.path().join("clip.mkv");
        fs::write(&media, b"").unwrap();
        for name in [
            "clip.en.srt",
            "clip.fr.vtt",
            "clip.en.ass",
            "clip.srt",
            "other.de.srt",
            "clip-trailer.srt",
            "clip_2.srt",
            "clip..srt",
        ] {
            fs::write(dir.path().join(name), b"").unwrap();
        }
        std::os::unix::fs::symlink(&media, dir.path().join("clip.link.srt")).unwrap();
        fs::create_dir(dir.path().join("clip.dir.ass")).unwrap();
        let subtitles = sibling_subtitles(&media);
        assert_eq!(subtitles.len(), 4);
        assert_eq!(subtitles[3].language, None);
        assert_eq!(
            choose_language([Some("und"), Some("fre")], Some("fr_FR.UTF-8")),
            Some(1)
        );
        assert_eq!(choose_language([Some("en-US")], Some("eng")), Some(0));
        assert_eq!(choose_language([Some("und")], Some("und")), None);
        assert_eq!(
            choose_language(subtitles.iter().map(|s| s.language.as_deref()), Some("fr")),
            Some(2)
        );
        assert_eq!(choose_language([Some("en"), Some("fr")], Some("fr")), Some(1));
        assert_eq!(choose_language([Some("en")], None), None);
    }
}
