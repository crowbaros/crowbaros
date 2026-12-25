// SPDX-License-Identifier: MIT
//! Whether CrowbarOS suggests a time zone when the machine joins a network in
//! another one (`zone-suggestions get`, `zone-suggestions set`), and the
//! lookup a suggestion comes from.
//!
//! The setting is the person's, in `~/.config/crowbaros`, and starts
//! on. [`ZoneSuggestionsWatcher`](crate::watch::ZoneSuggestionsWatcher)
//! follows it. Base's zone suggestion service is the only caller of
//! [`look_up`], and makes none while the setting is off or cannot be read.

use crate::curl::{self, Curl, Failure, Request};
use crate::error::ActionError;
use crate::settings_store::{self, StoreSpec};
use crate::time_zone::TimeZonePaths;
use crowbar_ipc::time_zone::MAX_ZONE_BYTES;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Name of the saved setting's file in `~/.config/crowbaros`.
pub const ZONE_SUGGESTIONS_FILE_NAME: &str = "zone-suggestions.json";

/// Where a network's time zone is looked up. It answers with the zone's name
/// alone, from the public address the request comes from.
pub const LOOKUP_URL: &str = "https://ipapi.co/timezone/";

/// The service at [`LOOKUP_URL`], as a person is told of it.
pub const LOOKUP_SERVICE: &str = "ipapi.co";

const STORE: StoreSpec = StoreSpec {
    title: "Zone suggestion settings",
    noun: "zone suggestion settings",
    temp_prefix: "zone-suggestions",
    max_bytes: 4 * 1024,
    expected_schema: 1,
    write_denied_hint: None,
    save_failed_hint: None,
    lock_conflict_msg: "Another save of the zone suggestion settings is in progress. Try again.",
};

/// Where the setting is kept.
#[derive(Clone, Debug)]
pub struct ZoneSuggestionsPaths {
    dir: PathBuf,
}

impl ZoneSuggestionsPaths {
    pub fn for_user() -> Result<Self, ActionError> {
        Ok(Self::in_dir(settings_store::home_crowbar_config_dir()?))
    }

    pub fn in_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn config_dir(&self) -> &Path {
        &self.dir
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    schema_version: u32,
    enabled: bool,
}

/// Whether a network in another time zone is looked up and suggested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneSuggestions {
    pub enabled: bool,
}

/// Empty arguments object for `zone-suggestions get`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneSuggestionsGetArgs {}

/// Arguments for `zone-suggestions set`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneSuggestionsSetArgs {
    pub enabled: bool,
}

/// Reads the setting (`zone-suggestions get`). It is on until it is saved.
pub fn get(paths: &ZoneSuggestionsPaths) -> Result<ZoneSuggestions, ActionError> {
    let saved = settings_store::load_bounded_json(
        &STORE,
        &paths.dir.join(ZONE_SUGGESTIONS_FILE_NAME),
        |saved: &Saved| saved.schema_version,
        |_| Ok(()),
    )?;
    Ok(ZoneSuggestions {
        enabled: saved.is_none_or(|saved| saved.enabled),
    })
}

/// Saves the setting (`zone-suggestions set`). A file that cannot be read is
/// replaced, since it holds nothing else.
pub fn set(paths: &ZoneSuggestionsPaths, args: &ZoneSuggestionsSetArgs) -> Result<ZoneSuggestions, ActionError> {
    let bytes = serde_json::to_vec(&Saved {
        schema_version: STORE.expected_schema,
        enabled: args.enabled,
    })
    .map_err(|e| ActionError::internal(e.to_string()))?;
    crowbar_fs::ensure_dir(&paths.dir, 0o700)
        .and_then(|()| crowbar_fs::write_private_atomic(&paths.dir.join(ZONE_SUGGESTIONS_FILE_NAME), &bytes))
        .map_err(|e| settings_store::write_error(&STORE, &paths.dir, e))?;
    Ok(ZoneSuggestions { enabled: args.enabled })
}

/// Asks [`LOOKUP_URL`] for the time zone of the network this machine is on,
/// and gives it only if the system has it. The request carries no name or
/// mark of the person, the machine or CrowbarOS. None is made while the
/// setting in `settings` is off or cannot be read. One under way ends within
/// 50 ms of the setting going off or `cancelled` saying so.
pub fn look_up(
    settings: &ZoneSuggestionsPaths,
    zones: &TimeZonePaths,
    cancelled: impl Fn() -> bool,
) -> Result<String, ActionError> {
    look_up_with(&Curl::default(), settings, zones, cancelled)
}

fn look_up_with(
    curl: &Curl,
    settings: &ZoneSuggestionsPaths,
    zones: &TimeZonePaths,
    cancelled: impl Fn() -> bool,
) -> Result<String, ActionError> {
    let failed = |why: &str| ActionError::unavailable(format!("The network's time zone was not found: {why}"));
    let check = |_| {
        let on = get(settings).is_ok_and(|setting| setting.enabled);
        if on && !cancelled() { Ok(()) } else { Err(()) }
    };
    let body = curl::read_https(curl, lookup_request(), check).map_err(|failure| match failure {
        Failure::Stopped(()) => failed("the lookup was stopped."),
        Failure::TooLong => failed("the answer is too long to be a time zone."),
        Failure::Refused(status) => failed(&format!("the service answered with status {status}.")),
        Failure::Unavailable => failed("the service could not be reached."),
    })?;
    zone_in(&body, zones).ok_or_else(|| failed("the answer is no time zone this system has."))
}

fn lookup_request() -> Request<'static> {
    Request {
        url: LOOKUP_URL,
        accept: "Accept: text/plain",
        user_agent: "curl",
        limit: MAX_ZONE_BYTES as u64 + 2,
        connect_secs: 10,
        total_secs: 20,
        ipv4_only: true,
        redirects: false,
        compressed: false,
    }
}

fn zone_in(body: &[u8], paths: &TimeZonePaths) -> Option<String> {
    let zone = std::str::from_utf8(body).ok()?.trim_ascii();
    paths.utc_offset_minutes(zone, 0)?;
    Some(zone.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;
    use proptest::prelude::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    fn zones(dir: &Path) -> TimeZonePaths {
        const UTC_FILE: &[u8] = b"TZif2\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x04\0\0\0\0\0\0UTC\0TZif2\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x04\0\0\0\0\0\0UTC\0\nUTC0\n";
        std::fs::create_dir_all(dir.join("Europe")).unwrap();
        std::fs::write(dir.join("Europe/Paris"), UTC_FILE).unwrap();
        TimeZonePaths::at(dir, dir.join("localtime"))
    }

    /// What stands in for `curl`, once it can be started.
    fn stand_in(dir: &Path, script: &str) -> String {
        let path = dir.join("curl");
        std::fs::write(&path, format!("#!/bin/sh\n[ -z \"$PROBE\" ] || exit 0\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..100 {
            if std::process::Command::new(&path).env("PROBE", "1").output().is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        path.to_str().unwrap().to_owned()
    }

    struct Bench {
        dir: tempfile::TempDir,
        zones: TimeZonePaths,
        settings: ZoneSuggestionsPaths,
    }

    impl Bench {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                zones: zones(&dir.path().join("zones")),
                settings: ZoneSuggestionsPaths::in_dir(dir.path().join("settings")),
                dir,
            }
        }

        fn look_up(&self, script: &str, cancelled: impl Fn() -> bool) -> Result<String, ActionError> {
            let program = stand_in(self.dir.path(), script);
            look_up_with(&Curl::standing_in(program), &self.settings, &self.zones, cancelled)
        }

        fn turn(&self, enabled: bool) {
            set(&self.settings, &ZoneSuggestionsSetArgs { enabled }).unwrap();
        }

        fn pid_file(&self) -> PathBuf {
            self.dir.path().join("pid")
        }

        fn sleeper(&self) -> String {
            format!("echo $$ > '{}'; exec sleep 60", self.pid_file().display())
        }

        fn pid(&self) -> Option<u32> {
            std::fs::read_to_string(self.pid_file()).ok()?.trim().parse().ok()
        }
    }

    fn look_up_saying(script: &str) -> Result<String, ActionError> {
        Bench::new().look_up(script, || false)
    }

    #[test]
    fn suggestions_start_on_and_the_choice_is_saved_privately() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ZoneSuggestionsPaths::in_dir(dir.path().join("crowbaros"));
        assert!(get(&paths).unwrap().enabled);
        for enabled in [false, true] {
            let reply = set(&paths, &ZoneSuggestionsSetArgs { enabled }).unwrap();
            assert_eq!(reply, ZoneSuggestions { enabled });
            assert_eq!(get(&paths).unwrap(), reply);
        }
        let file = paths.config_dir().join(ZONE_SUGGESTIONS_FILE_NAME);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_setting_that_cannot_be_read_is_an_error_and_can_be_set_again() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ZoneSuggestionsPaths::in_dir(dir.path().to_path_buf());
        for text in ["{", r#"{"schema_version":2,"enabled":true}"#, r#"{"schema_version":1}"#] {
            std::fs::write(dir.path().join(ZONE_SUGGESTIONS_FILE_NAME), text).unwrap();
            assert_eq!(get(&paths).unwrap_err().kind, ErrorKind::CorruptState, "{text}");
        }
        set(&paths, &ZoneSuggestionsSetArgs { enabled: false }).unwrap();
        assert!(!get(&paths).unwrap().enabled);
    }

    #[test]
    fn the_request_names_neither_the_person_the_machine_nor_crowbaros() {
        let request = lookup_request();
        assert_eq!(request.url, "https://ipapi.co/timezone/");
        for text in [request.url, request.accept, request.user_agent] {
            assert!(!text.to_lowercase().contains("crowbar"), "{text}");
        }
        assert_eq!(request.user_agent, "curl");
        assert!(request.ipv4_only && request.limit < 100 && request.total_secs <= 30);
    }

    #[test]
    fn an_answer_is_used_only_when_it_is_a_zone_the_system_has() {
        assert_eq!(look_up_saying("printf 'Europe/Paris\\n200'").unwrap(), "Europe/Paris");
        for (script, why) in [
            ("printf 'Mars/Olympus200'", "no time zone this system has"),
            ("printf '../../etc/passwd200'", "no time zone this system has"),
            ("printf 'Europe200'", "no time zone this system has"),
            ("printf '{\"error\":true}200'", "no time zone this system has"),
            ("printf '\\377\\376200'", "no time zone this system has"),
            ("printf '200'", "no time zone this system has"),
            ("head -c 5000 /dev/zero; printf 200", "too long"),
            ("printf '429'; exit 22", "status 429"),
            ("printf 'Europe/Paris302'", "status 302"),
            ("printf '000'; exit 6", "could not be reached"),
            ("printf 'Europe/Paris200'; exit 28", "could not be reached"),
            ("exit 6", "could not be reached"),
        ] {
            let error = look_up_saying(script).unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unavailable, "{script}");
            assert!(error.message.contains(why), "{script}: {}", error.message);
        }
    }

    #[test]
    fn a_lookup_cancelled_or_turned_off_first_never_starts_the_program() {
        let bench = Bench::new();
        let started = bench.pid_file();
        let answers = format!("echo $$ > '{}'; printf 'Europe/Paris200'", started.display());
        let stopped = |result: Result<String, ActionError>, why: &str| {
            let error = result.unwrap_err();
            assert!(error.message.contains("stopped"), "{why}: {}", error.message);
            assert!(!started.exists(), "started though {why}");
        };
        let slowly = || {
            std::thread::sleep(Duration::from_millis(300));
            true
        };
        stopped(bench.look_up(&answers, slowly), "cancelled");
        bench.turn(false);
        stopped(bench.look_up(&answers, || false), "off");
        std::fs::write(bench.settings.config_dir().join(ZONE_SUGGESTIONS_FILE_NAME), "{").unwrap();
        stopped(bench.look_up(&answers, || false), "the setting cannot be read");
        bench.turn(true);
        assert_eq!(bench.look_up(&answers, || false).unwrap(), "Europe/Paris");
        assert!(started.exists());
    }

    #[test]
    fn a_lookup_under_way_ends_with_its_program_when_it_is_cancelled_or_turned_off() {
        for turned_off in [false, true] {
            let bench = Bench::new();
            let began = Instant::now();
            let error = bench
                .look_up(&bench.sleeper(), || {
                    let running = bench.pid().is_some();
                    if running && turned_off {
                        bench.turn(false);
                    }
                    running && !turned_off
                })
                .unwrap_err();
            assert!(error.message.contains("stopped"), "{}", error.message);
            assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
            let pid = bench.pid().expect("the program started");
            assert!(
                !Path::new(&format!("/proc/{pid}")).exists(),
                "the program is still there"
            );
        }
    }

    proptest! {
        #[test]
        fn whatever_the_service_says_only_a_shipped_zone_comes_of_it(body in prop::collection::vec(any::<u8>(), 0..70)) {
            let dir = tempfile::tempdir().unwrap();
            let zones = zones(dir.path());
            if let Some(zone) = zone_in(&body, &zones) {
                prop_assert_eq!(zone, "Europe/Paris");
            }
        }
    }
}
