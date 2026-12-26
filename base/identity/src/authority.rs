use crowbar_ipc::identity_check::{Action, CheckReply, CheckRequest, MAX_SAYS, is_installed};
use crowbar_ipc::line::line_exchange_with_timeouts;
use crowbar_person::account::{PERSON_UID, account_by_uid};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::blocking::fdo::DBusProxy;
use zbus::names::BusName;
use zvariant::{OwnedValue, Type};

pub(crate) const NAME: &str = "org.freedesktop.PolicyKit1";
pub(crate) const PATH: &str = "/org/freedesktop/PolicyKit1/Authority";

const MAY_ASK_THE_PERSON: u32 = 1;
const AUTHENTICATION_REQUIRED: u32 = 1;
const OWNER: &str = "org.freedesktop.policykit.owner";
const MESSAGE: &str = "polkit.message";
const DISMISSED: &str = "polkit.dismissed";
const MOST_WAITING: usize = 8;
const REQUEST_WAIT: Duration = Duration::from_secs(5);
const MAX_REPLY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Caller {
    pub(crate) uid: u32,
    pub(crate) pid: u32,
}

type CallerOf = Arc<dyn Fn(String) -> Option<Caller> + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Type)]
struct AuthorizationResult {
    is_authorized: bool,
    is_challenge: bool,
    details: HashMap<String, String>,
}

impl From<CheckReply> for AuthorizationResult {
    fn from(reply: CheckReply) -> Self {
        Self {
            is_authorized: reply == CheckReply::Passed,
            is_challenge: false,
            details: (reply == CheckReply::Cancelled)
                .then(|| (DISMISSED.to_string(), "true".to_string()))
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
struct ActionDescription {
    action_id: &'static str,
    description: &'static str,
    message: &'static str,
    vendor_name: &'static str,
    vendor_url: &'static str,
    icon_name: &'static str,
    implicit_any: u32,
    implicit_inactive: u32,
    implicit_active: u32,
    annotations: HashMap<&'static str, String>,
}

struct Asked {
    subject: (String, HashMap<String, OwnedValue>),
    action: String,
    details: HashMap<String, String>,
    flags: u32,
}

#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Ask(CheckRequest),
    Challenge,
    No,
}

impl Asked {
    fn heard(&self, caller: Option<Caller>, is_installed: impl Fn(Action) -> bool) -> Heard {
        let Some(action) = Action::named(&self.action).filter(|action| is_installed(*action)) else {
            return Heard::No;
        };
        let (kind, about) = &self.subject;
        let pid = about.get("pid").and_then(|pid| u32::try_from(pid).ok());
        let own = caller.filter(|caller| caller.uid == PERSON_UID && kind == "unix-process" && pid == Some(caller.pid));
        let Some(caller) = own else {
            return Heard::No;
        };
        if self.flags & MAY_ASK_THE_PERSON == 0 {
            return Heard::Challenge;
        }
        let says = self.details.get(MESSAGE).filter(|says| !says.trim().is_empty());
        Heard::Ask(CheckRequest {
            action,
            pid: caller.pid,
            says: says.map(|says| says.chars().take(MAX_SAYS).collect()),
        })
    }
}

pub(crate) struct Authority {
    unlock_helper: PathBuf,
    caller_of: CallerOf,
    is_installed: fn(Action) -> bool,
    waiting: Arc<AtomicUsize>,
}

struct Waits(Arc<AtomicUsize>);

impl Waits {
    fn one_more(waiting: &Arc<AtomicUsize>) -> Option<Self> {
        waiting
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MOST_WAITING).then_some(count + 1)
            })
            .is_ok()
            .then(|| Self(Arc::clone(waiting)))
    }
}

impl Drop for Waits {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Authority {
    pub(crate) fn new(
        unlock_helper: &Path,
        caller_of: impl Fn(String) -> Option<Caller> + Send + Sync + 'static,
    ) -> Self {
        Self {
            unlock_helper: unlock_helper.to_path_buf(),
            caller_of: Arc::new(caller_of),
            is_installed,
            waiting: Arc::default(),
        }
    }
}

pub(crate) fn caller_on_the_bus(connection: &Connection, sender: String) -> Option<Caller> {
    let bus = DBusProxy::new(connection).ok()?;
    let credentials = bus.get_connection_credentials(BusName::try_from(sender).ok()?).ok()?;
    Some(Caller {
        uid: credentials.unix_user_id()?,
        pid: credentials.process_id()?,
    })
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.Authority")]
impl Authority {
    fn enumerate_actions(&self, _locale: String) -> Vec<ActionDescription> {
        let Some(person) = account_by_uid(PERSON_UID).ok().flatten() else {
            return Vec::new();
        };
        let owner = format!("unix-user:{}", person.name);
        Action::ALL
            .into_iter()
            .filter(|action| (self.is_installed)(*action))
            .map(|action| describe(action, &owner))
            .collect()
    }

    async fn check_authorization(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
        subject: (String, HashMap<String, OwnedValue>),
        action_id: String,
        details: HashMap<String, String>,
        flags: u32,
        _cancellation_id: String,
    ) -> (AuthorizationResult,) {
        let no = || (AuthorizationResult::default(),);
        let Some(waits) = Waits::one_more(&self.waiting) else {
            return no();
        };
        let asked = Asked {
            subject,
            action: action_id,
            details,
            flags,
        };
        let sender = header.sender().map_or_default(ToString::to_string);
        let (caller_of, is_installed) = (Arc::clone(&self.caller_of), self.is_installed);
        let socket = self.unlock_helper.clone();
        let (answer, answered) = async_channel::bounded(1);
        let started = std::thread::Builder::new().name("check".into()).spawn(move || {
            let _waits = waits;
            let result = match asked.heard(caller_of(sender), is_installed) {
                Heard::Ask(request) => {
                    match line_exchange_with_timeouts::<_, CheckReply>(&socket, &request, MAX_REPLY, None, REQUEST_WAIT)
                    {
                        Ok(reply) => reply.into(),
                        Err(error) => {
                            println!("IDENTITY the unlock helper gave no answer: {error}");
                            AuthorizationResult::default()
                        }
                    }
                }
                Heard::Challenge => AuthorizationResult {
                    is_challenge: true,
                    ..Default::default()
                },
                Heard::No => AuthorizationResult::default(),
            };
            let _ = answer.send_blocking(result);
        });
        if started.is_err() {
            return no();
        }
        answered.recv().await.map_or_else(|_| no(), |result| (result,))
    }
}

fn describe(action: Action, owner: &str) -> ActionDescription {
    ActionDescription {
        action_id: action.id(),
        description: action.sentence(),
        message: action.sentence(),
        vendor_name: action.app(),
        vendor_url: "",
        icon_name: "",
        implicit_any: AUTHENTICATION_REQUIRED,
        implicit_inactive: AUTHENTICATION_REQUIRED,
        implicit_active: AUTHENTICATION_REQUIRED,
        annotations: HashMap::from([(OWNER, owner.to_string())]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use zbus::blocking::connection::Builder;

    const PERSONS: Caller = Caller {
        uid: PERSON_UID,
        pid: 812,
    };

    fn subject(kind: &str, pid: u32) -> (String, HashMap<String, OwnedValue>) {
        (kind.into(), HashMap::from([("pid".into(), OwnedValue::from(pid))]))
    }

    proptest! {
        #[test]
        fn the_person_is_asked_only_for_a_known_action_their_own_program_asks_about_itself(
            action in prop_oneof![
                proptest::sample::select(Action::ALL.to_vec()).prop_map(|action| action.id().to_string()),
                Just("org.freedesktop.policykit.exec".to_string()),
                "[a-zA-Z.]{0,20}",
            ],
            uid in prop_oneof![3 => Just(PERSON_UID), 1 => any::<u32>()],
            caller_pid in 1_u32..4,
            subject_pid in 1_u32..4,
            kind in prop_oneof![
                3 => Just("unix-process"),
                1 => Just("unix-session"),
                1 => Just("system-bus-name"),
            ],
            known_caller in proptest::bool::weighted(0.9),
            installed in proptest::bool::weighted(0.8),
            flags in 0_u32..4,
            says in proptest::option::of("(?s).{0,400}"),
        ) {
            let asked = Asked {
                subject: subject(kind, subject_pid),
                action: action.clone(),
                details: says.iter().map(|says| (MESSAGE.to_string(), says.clone())).collect(),
                flags,
            };
            let caller = known_caller.then_some(Caller { uid, pid: caller_pid });
            let own = known_caller && uid == PERSON_UID && kind == "unix-process" && caller_pid == subject_pid;
            let expected = match Action::named(&action) {
                Some(action) if own && installed && flags & 1 == 1 => {
                    let says = says.map(|says| says.chars().take(MAX_SAYS).collect::<String>());
                    let blank = says.as_ref().is_none_or(|says| says.trim().is_empty());
                    let heard = asked.heard(caller, |_| installed);
                    let Heard::Ask(request) = heard else {
                        return Err(TestCaseError::fail(format!("{heard:?}")));
                    };
                    prop_assert_eq!((request.action, request.pid), (action, caller_pid));
                    if !blank {
                        prop_assert_eq!(request.says, says);
                    }
                    return Ok(());
                }
                Some(_) if own && installed => Heard::Challenge,
                _ => Heard::No,
            };
            prop_assert_eq!(asked.heard(caller, |_| installed), expected);
        }
    }

    fn states_signature(message: &zbus::Message, signature: &str) -> bool {
        let mut stated = vec![u8::try_from(signature.len()).unwrap()];
        stated.extend_from_slice(signature.as_bytes());
        stated.push(0);
        message
            .data()
            .bytes()
            .windows(stated.len())
            .any(|bytes| bytes == stated)
    }

    struct Rig {
        dir: tempfile::TempDir,
        app: zbus::blocking::Connection,
        _service: zbus::blocking::Connection,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::TempDir::new().unwrap();
            let authority = Authority {
                is_installed: |_| true,
                ..Authority::new(&dir.path().join("unlock"), |_| Some(PERSONS))
            };
            let (ours, theirs) = UnixStream::pair().unwrap();
            let guid = zbus::Guid::generate();
            let serving = std::thread::spawn(move || {
                Builder::async_io_unix_stream(ours)
                    .server(guid)
                    .unwrap()
                    .p2p()
                    .serve_at(PATH, authority)
                    .unwrap()
                    .build()
                    .unwrap()
            });
            let app = Builder::async_io_unix_stream(theirs).p2p().build().unwrap();
            Self {
                dir,
                app,
                _service: serving.join().unwrap(),
            }
        }

        fn unlock_helper(&self, replies: Vec<&'static str>) -> std::thread::JoinHandle<Vec<String>> {
            let listener = UnixListener::bind(self.dir.path().join("unlock")).unwrap();
            std::thread::spawn(move || {
                replies
                    .into_iter()
                    .map(|reply| {
                        let (stream, _) = listener.accept().unwrap();
                        let mut line = String::new();
                        BufReader::new(&stream).read_line(&mut line).unwrap();
                        (&stream).write_all(reply.as_bytes()).unwrap();
                        line
                    })
                    .collect()
            })
        }

        fn check(&self, action: &str, flags: u32) -> (bool, bool, HashMap<String, String>) {
            let details = HashMap::from([(MESSAGE, "Foot wants to use your passwords")]);
            let reply = self
                .app
                .call_method(
                    None::<&str>,
                    PATH,
                    Some("org.freedesktop.PolicyKit1.Authority"),
                    "CheckAuthorization",
                    &(subject("unix-process", PERSONS.pid), action, details, flags, ""),
                )
                .unwrap();
            assert!(states_signature(&reply, "(bba{ss})"));
            let (result,): ((bool, bool, HashMap<String, String>),) = reply.body().deserialize().unwrap();
            result
        }
    }

    #[test]
    fn a_check_is_answered_as_polkit_answers_with_what_the_unlock_helper_said() {
        let rig = Rig::new();
        let helper = rig.unlock_helper(vec![
            "{\"answer\":\"passed\"}\n",
            "{\"answer\":\"cancelled\"}\n",
            "{\"answer\":\"refused\"}\n",
            "{\"answer\":\"yes\"}\n",
        ]);
        let unlock = Action::OnePasswordUnlock.id();
        assert_eq!(rig.check(unlock, 1), (true, false, HashMap::new()));
        let dismissed = HashMap::from([(DISMISSED.to_string(), "true".to_string())]);
        assert_eq!(rig.check(unlock, 1), (false, false, dismissed));
        assert_eq!(rig.check(unlock, 1), (false, false, HashMap::new()));
        assert_eq!(rig.check(unlock, 1), (false, false, HashMap::new()));
        let asked = helper.join().unwrap();
        assert_eq!(
            asked[0],
            "{\"action\":\"com.1password.1Password.unlock\",\"pid\":812,\"says\":\"Foot wants to use your passwords\"}\n"
        );
        assert_eq!(
            rig.check(unlock, 1),
            (false, false, HashMap::new()),
            "with no unlock helper"
        );
        assert_eq!(rig.check(unlock, 0), (false, true, HashMap::new()));
        assert_eq!(
            rig.check("org.freedesktop.policykit.exec", 1),
            (false, false, HashMap::new())
        );
    }

    #[test]
    fn the_service_answers_while_a_check_waits_and_holds_a_flood_back() {
        let rig = Rig::new();
        let listener = UnixListener::bind(rig.dir.path().join("unlock")).unwrap();
        std::thread::scope(|scope| {
            let waiting: Vec<_> = (0..MOST_WAITING)
                .map(|_| scope.spawn(|| rig.check(Action::OnePasswordUnlock.id(), 1)))
                .collect();
            let held: Vec<UnixStream> = (0..MOST_WAITING).map(|_| listener.accept().unwrap().0).collect();
            assert!(!rig.check(Action::OnePasswordUnlock.id(), 1).0);
            drop(held);
            for check in waiting {
                assert!(!check.join().unwrap().0);
            }
        });
    }

    #[test]
    fn each_action_is_described_with_the_person_as_its_owner() {
        let described = describe(Action::OnePasswordUnlock, "unix-user:person");
        assert_eq!(ActionDescription::SIGNATURE.to_string(), "(ssssssuuua{ss})");
        assert_eq!(described.annotations[OWNER], "unix-user:person");
        assert_eq!(
            [
                described.implicit_any,
                described.implicit_inactive,
                described.implicit_active
            ],
            [AUTHENTICATION_REQUIRED; 3]
        );
        let rig = Rig::new();
        let reply = rig
            .app
            .call_method(
                None::<&str>,
                PATH,
                Some("org.freedesktop.PolicyKit1.Authority"),
                "EnumerateActions",
                &"",
            )
            .unwrap();
        assert!(states_signature(&reply, "a(ssssssuuua{ss})"));
    }

    #[test]
    fn the_service_holds_the_name_its_interface_is_under() {
        assert_eq!(
            <Authority as zbus::object_server::Interface>::name().as_str(),
            format!("{NAME}.Authority")
        );
    }
}
