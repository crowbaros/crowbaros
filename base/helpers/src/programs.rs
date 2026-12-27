use crate::root_helper::is_beside;
use crowbar_ipc::frames;
use crowbar_ipc::identity_check::Action;
use crowbar_ipc::root_helper::{SYSTEM_FILES_DIR, SystemFilesRule};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::ffi::OsStr;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

const HANDSHAKE_WAIT: Duration = Duration::from_secs(5);
const AGAIN_AFTER: Duration = Duration::from_millis(500);
const MAX_COMPOSITOR_MESSAGE: usize = 4096;
const REPLACED: &[u8] = b" (deleted)";

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ToCompositor {
    TellPrograms,
    Program { person_only: bool },
}

#[derive(Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
enum FromCompositor {
    Process { pid: u32 },
    Error { message: String },
}

#[derive(Debug)]
enum File {
    Is(u64, u64),
    OneRootMayNotLookAt,
    Unknown,
}

#[derive(Debug)]
pub(crate) struct Runs {
    file: File,
    link: Option<PathBuf>,
}

impl Runs {
    fn told_by(file: io::Result<(u64, u64)>, link: io::Result<PathBuf>) -> Self {
        let file = match file {
            Ok((device, inode)) => File::Is(device, inode),
            Err(error) if error.kind() == ErrorKind::PermissionDenied && link.is_ok() => File::OneRootMayNotLookAt,
            Err(_) => File::Unknown,
        };
        Self { file, link: link.ok() }
    }

    pub(crate) fn of(pid: u32) -> Self {
        let exe = PathBuf::from(format!("/proc/{pid}/exe"));
        Self::told_by(file_at(&exe), std::fs::read_link(&exe))
    }

    pub(crate) fn may_be_one_of<'a>(&self, mut programs: impl Iterator<Item = &'a Path>) -> bool {
        let is_named = |program| self.link.as_deref().is_some_and(|link| names(link, program));
        match self.file {
            File::Is(device, inode) => {
                programs.any(|program| is_named(program) || file_at(program).is_ok_and(|file| file == (device, inode)))
            }
            File::OneRootMayNotLookAt => programs.any(is_named),
            File::Unknown => true,
        }
    }
}

fn names(link: &Path, program: &Path) -> bool {
    let link = link.as_os_str().as_bytes();
    let ran = Path::new(OsStr::from_bytes(link.strip_suffix(REPLACED).unwrap_or(link)));
    ran == program || is_beside(ran, program)
}

fn file_at(path: &Path) -> io::Result<(u64, u64)> {
    std::fs::metadata(path).map(|file| (file.dev(), file.ino()))
}

fn program_of(rules: &Path, action: Action) -> Option<PathBuf> {
    let rule = SystemFilesRule::read(rules, action.system_files()).ok()??;
    Some(Path::new(&rule.folder).join(action.program()))
}

fn is_person_only(pid: u32) -> bool {
    let programs: Vec<PathBuf> = Action::ALL
        .into_iter()
        .filter_map(|action| program_of(Path::new(SYSTEM_FILES_DIR), action))
        .collect();
    Runs::of(pid).may_be_one_of(programs.iter().map(PathBuf::as_path))
}

fn tell(compositor: &Path, is_person_only: impl Fn(u32) -> bool) -> Result<Infallible, String> {
    let said = |error: std::io::Error| error.to_string();
    let mut stream = UnixStream::connect(compositor).map_err(said)?;
    stream.set_write_timeout(Some(HANDSHAKE_WAIT)).map_err(said)?;
    stream.set_read_timeout(Some(HANDSHAKE_WAIT)).map_err(said)?;
    frames::state_version(&mut stream, frames::VERSION_1, MAX_COMPOSITOR_MESSAGE).map_err(|error| error.to_string())?;
    stream.set_read_timeout(None).map_err(said)?;
    let mut message = ToCompositor::TellPrograms;
    loop {
        frames::write_frame(&mut stream, &message).map_err(said)?;
        let reply = frames::read_frame(&mut stream, MAX_COMPOSITOR_MESSAGE).map_err(|error| error.to_string())?;
        message = match reply {
            FromCompositor::Process { pid } => ToCompositor::Program {
                person_only: is_person_only(pid),
            },
            FromCompositor::Error { message } => return Err(message),
        };
    }
}

pub(crate) fn start(compositor: &Path) -> Result<(), String> {
    let compositor = compositor.to_path_buf();
    std::thread::Builder::new()
        .name("programs".into())
        .spawn(move || {
            let mut logged = String::new();
            loop {
                let Err(error) = tell(&compositor, is_person_only);
                if error != logged {
                    println!("PROGRAMS the compositor is not told of them now: {error}");
                    logged = error;
                }
                std::thread::sleep(AGAIN_AFTER);
            }
        })
        .map(drop)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::process::{Child, Command, Stdio};

    macro_rules! contract {
        ($message:literal) => {
            (
                concat!($message, ".json"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../compositor/tests/fixtures/unlock-authority/",
                    $message,
                    ".json"
                )),
            )
        };
    }

    fn value(message: &str) -> Value {
        serde_json::from_str(message).unwrap()
    }

    fn told(replies: &[Value], is_person_only: impl Fn(u32) -> bool) -> (Vec<Value>, String) {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("compositor");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::scope(|scope| {
            let heard = scope.spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let read = |stream: &mut UnixStream| frames::read_frame::<Value>(stream, 4096).unwrap();
                assert_eq!(read(&mut stream), json!({"version": 1}));
                frames::write_frame(&mut stream, &json!({"version": 1})).unwrap();
                let mut heard = vec![read(&mut stream)];
                for reply in replies {
                    frames::write_frame(&mut stream, reply).unwrap();
                    if reply["reply"] == "process" {
                        heard.push(read(&mut stream));
                    }
                }
                heard
            });
            let Err(ended) = tell(&path, is_person_only);
            (heard.join().unwrap(), ended)
        })
    }

    #[test]
    fn the_helper_tells_programs_in_the_messages_of_fulcrums_contract() {
        let files = [
            contract!("tell-programs.request"),
            contract!("tell-programs.reply"),
            contract!("program.request"),
            contract!("program.reply"),
        ];
        let of = |name: &str| value(files.iter().find(|(file, _)| *file == name).unwrap().1);
        let first = of("tell-programs.reply.json");
        let second = of("program.reply.json");
        let theirs = u32::try_from(first["pid"].as_u64().unwrap()).unwrap();
        let (heard, _) = told(&[first, second], |pid| pid == theirs);
        assert_eq!(
            heard,
            [
                of("tell-programs.request.json"),
                of("program.request.json"),
                json!({"op": "program", "person_only": false}),
            ]
        );
        let held: BTreeSet<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/unlock-authority/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file.contains("program"))
        .collect();
        assert_eq!(held, files.iter().map(|(file, _)| (*file).to_string()).collect());
    }

    #[test]
    fn a_refusal_or_a_compositor_that_leaves_ends_the_connection() {
        let refusal = json!({"reply": "error", "message": "no program was asked about"});
        assert_eq!(told(&[refusal], |_| false).1, "no program was asked about");
        assert!(!told(&[], |_| false).1.is_empty());
        assert!(tell(Path::new("/nonexistent/compositor"), |_| false).is_err());
    }

    pub(crate) struct Running(Child);

    impl Running {
        pub(crate) fn start(program: &Path) -> Self {
            loop {
                match Command::new(program)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                {
                    Err(error) if error.kind() == ErrorKind::ExecutableFileBusy => std::thread::yield_now(),
                    started => return Self(started.unwrap()).once_it_answers(),
                }
            }
        }

        pub(crate) fn runs(&self) -> Runs {
            Runs::of(self.0.id())
        }

        fn once_it_answers(mut self) -> Self {
            self.0.stdin.as_mut().unwrap().write_all(b"?").unwrap();
            self.0.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
            self
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_process_is_told_by_the_file_it_runs_whatever_name_it_was_started_by() {
        let dir = tempfile::TempDir::new().unwrap();
        let [keeper, link, copy, missing] = ["keeper", "link", "copy", "missing"].map(|name| dir.path().join(name));
        std::fs::copy("/bin/cat", &keeper).unwrap();
        std::fs::copy("/bin/cat", &copy).unwrap();
        std::os::unix::fs::symlink(&keeper, &link).unwrap();
        for (started, listed, expected) in [
            (&keeper, vec![&keeper], true),
            (&link, vec![&missing, &keeper], true),
            (&copy, vec![&keeper], false),
            (&keeper, vec![&missing], false),
            (&keeper, vec![], false),
        ] {
            let running = Running::start(started);
            let listed: Vec<&Path> = listed.into_iter().map(std::path::PathBuf::as_path).collect();
            assert_eq!(
                running.runs().may_be_one_of(listed.into_iter()),
                expected,
                "{started:?}"
            );
        }
    }

    #[test]
    fn every_program_that_has_the_person_checked_is_where_its_shipped_rule_puts_it() {
        let shipped = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../libs/crowbar-actions/system-files"
        ));
        for action in Action::ALL {
            assert_eq!(program_of(shipped, action), Some("/opt/1Password/1password".into()));
        }
    }

    #[test]
    fn a_process_whose_program_cannot_be_read_counts_as_one() {
        let mut gone = Running::start(Path::new("/bin/cat"));
        gone.0.kill().unwrap();
        gone.0.wait().unwrap();
        assert!(is_person_only(gone.0.id()));
        assert!(is_person_only(0));
        assert!(!is_person_only(std::process::id()));
    }

    #[test]
    fn a_program_that_was_replaced_or_removed_while_it_runs_is_still_that_program() {
        let dir = tempfile::TempDir::new().unwrap();
        let [keeper, newer, other] = ["keeper", "newer", "other"].map(|name| dir.path().join(name));
        for program in [&keeper, &newer, &other] {
            std::fs::copy("/bin/cat", program).unwrap();
        }
        let old = Running::start(&keeper);
        let is_keeper = |running: &Running| running.runs().may_be_one_of([keeper.as_path()].into_iter());
        std::fs::rename(&newer, &keeper).unwrap();
        assert!(is_keeper(&old));
        assert!(is_keeper(&Running::start(&keeper)));
        assert!(!is_keeper(&Running::start(&other)));
        std::fs::remove_file(&keeper).unwrap();
        assert!(is_keeper(&old));
    }

    #[test]
    fn a_program_in_the_folder_an_update_puts_beside_its_own_is_that_program_and_no_other_is() {
        let refused = || Err(io::Error::from(ErrorKind::PermissionDenied));
        for (link, expected) in [
            ("/opt/App/bin/app", true),
            ("/opt/.crowbar-any/bin/app", true),
            ("/opt/.crowbar-any/bin/app (deleted)", true),
            ("/opt/.crowbar-any/bin/helper", false),
            ("/opt/.crowbar-any/app", false),
            ("/opt/.crowbar-any/bin/app/app", false),
            ("/opt/.crowbar-any", false),
            ("/opt/App/bin/.crowbar-any", false),
            ("/opt/Other/bin/app", false),
            ("/home/.crowbar-any/bin/app", false),
            ("/home/opt/.crowbar-any/bin/app", false),
        ] {
            let runs = Runs::told_by(refused(), Ok(PathBuf::from(link)));
            assert_eq!(
                runs.may_be_one_of([Path::new("/opt/App/bin/app")].into_iter()),
                expected,
                "{link}"
            );
        }
    }

    #[test]
    fn a_program_root_may_not_look_at_is_another_and_one_that_is_gone_counts_as_one() {
        let refused = || Err(io::Error::from(ErrorKind::PermissionDenied));
        let gone = || Err(io::Error::from(ErrorKind::NotFound));
        let link = || Ok(PathBuf::from("/tmp/.mount_app/usr/bin/app"));
        let no_link = |kind: ErrorKind| Err(io::Error::from(kind));
        for (file, link, expected) in [
            (refused(), link(), false),
            (refused(), Ok(PathBuf::from("/bin/cat (deleted)")), true),
            (refused(), no_link(ErrorKind::PermissionDenied), true),
            (refused(), no_link(ErrorKind::NotFound), true),
            (gone(), link(), true),
            (gone(), no_link(ErrorKind::NotFound), true),
        ] {
            let runs = Runs::told_by(file, link);
            assert_eq!(
                runs.may_be_one_of([Path::new("/bin/cat")].into_iter()),
                expected,
                "{runs:?}"
            );
        }
    }
}
