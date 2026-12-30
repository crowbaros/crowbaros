//! The accessibility bus itself, through zbus's blocking API (#530).
//!
//! The bridge asks the session bus for the accessibility bus's address
//! (`org.a11y.Bus.GetAddress`), connects there as the person, and reads
//! each app's tree with plain method calls: AT-SPI's `Accessible`,
//! `Component`, `Action`, `Text`, and `Value` interfaces. A thread of its
//! own listens for AT-SPI's object events and says which app changed.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};

use crowbar_protocol::buses::{ACCESSIBILITY_BUS, ACCESSIBILITY_BUS_PATH};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator, connection::Builder},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue},
};

use super::{
    bridge::{Bus, NodeKey, ROLE_PASSWORD_TEXT, RawNode, Summary},
    vocab::AtspiStates,
    worker::Command,
};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
/// AT-SPI's window coordinates, as `Component.GetExtents` takes them.
const COORD_WINDOW: u32 = 1;
/// How long one call to an app may take: a hung app holds the bridge no
/// longer than this.
const CALL_TIMEOUT: Duration = Duration::from_secs(1);
/// The most characters of a control's text the bridge reads.
const TEXT_CHARS: i32 = 2048;
/// The object events the bridge hears: a change to a tree, a name, a state,
/// a text, or a place.
const EVENTS: [&str; 5] = [
    "object:children-changed",
    "object:property-change",
    "object:state-changed",
    "object:text-changed",
    "object:bounds-changed",
];

/// A connection to the person's accessibility bus.
pub struct DbusBus {
    conn: Connection,
    alive: Arc<AtomicBool>,
}

/// Connects to the accessibility bus the session bus names, and starts
/// listening for its object events, each of which `changes` hears as the
/// bus name of the app that changed.
pub fn connect(changes: Sender<Command>) -> Result<DbusBus, String> {
    let session = Connection::session().map_err(|e| format!("the session bus: {e}"))?;
    let reply = session
        .call_method(
            Some(ACCESSIBILITY_BUS),
            ACCESSIBILITY_BUS_PATH,
            Some(ACCESSIBILITY_BUS),
            "GetAddress",
            &(),
        )
        .map_err(|e| format!("the accessibility bus's address: {e}"))?;
    let address: String = reply
        .body()
        .deserialize()
        .map_err(|e| format!("the accessibility bus's address: {e}"))?;
    let conn = Builder::address(address.as_str())
        .and_then(|b| b.method_timeout(CALL_TIMEOUT).build())
        .map_err(|e| format!("the accessibility bus at {address}: {e}"))?;
    // Apps send only the events someone has asked the registry for.
    for event in EVENTS {
        let asked = conn.call_method(
            Some(REGISTRY),
            "/org/a11y/atspi/registry",
            Some("org.a11y.atspi.Registry"),
            "RegisterEvent",
            &(event, Vec::<String>::new(), ""),
        );
        if asked.is_err() {
            let _ = conn.call_method(
                Some(REGISTRY),
                "/org/a11y/atspi/registry",
                Some("org.a11y.atspi.Registry"),
                "RegisterEvent",
                &(event,),
            );
        }
    }
    let alive = Arc::new(AtomicBool::new(true));
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.a11y.atspi.Event.Object")
        .map_err(|e| e.to_string())?
        .build();
    let iterator = MessageIterator::for_match_rule(rule, &conn, Some(256)).map_err(|e| e.to_string())?;
    let listening = Arc::clone(&alive);
    std::thread::Builder::new()
        .name("lever-a11y-events".into())
        .spawn(move || {
            for message in iterator {
                let Ok(message) = message else { break };
                let Some(sender) = message.header().sender().map(std::string::ToString::to_string) else {
                    continue;
                };
                if changes.send(Command::Changed(sender)).is_err() {
                    break;
                }
            }
            listening.store(false, Ordering::Relaxed);
        })
        .map_err(|e| e.to_string())?;
    Ok(DbusBus { conn, alive })
}

impl DbusBus {
    fn call<B, R>(&self, key: &NodeKey, iface: &str, method: &str, body: &B) -> Result<R, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        let reply = self
            .conn
            .call_method(Some(key.0.as_str()), key.1.as_str(), Some(iface), method, body)
            .map_err(|e| format!("{method}: {e}"))?;
        reply.body().deserialize().map_err(|e| format!("{method}: {e}"))
    }

    fn property(&self, key: &NodeKey, iface: &str, name: &str) -> Result<OwnedValue, String> {
        self.call(key, "org.freedesktop.DBus.Properties", "Get", &(iface, name))
    }

    fn action_names(&self, key: &NodeKey) -> Option<Vec<String>> {
        let count = i32::try_from(self.property(key, ACTION, "NActions").ok()?).ok()?;
        if !(0..=32).contains(&count) {
            return None;
        }
        (0..count)
            .map(|index| {
                self.call::<_, String>(key, ACTION, "GetName", &(index,))
                    .ok()
                    .filter(|name| name.len() <= 128)
            })
            .collect()
    }
}

fn children(list: Vec<(String, OwnedObjectPath)>) -> Vec<NodeKey> {
    list.into_iter()
        // AT-SPI's null reference: no node.
        .filter(|(_, path)| path.as_str() != "/org/a11y/atspi/null")
        .map(|(bus, path)| (bus, path.to_string()))
        .collect()
}

impl Drop for DbusBus {
    /// Closing the connection ends the event listener's iterator, and the
    /// registry forgets the events this connection asked apps to send.
    fn drop(&mut self) {
        let _ = self.conn.clone().close();
    }
}

impl Bus for DbusBus {
    fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    fn summary(&mut self, key: &NodeKey) -> Result<Summary, String> {
        let name = self
            .property(key, ACCESSIBLE, "Name")
            .and_then(|v| String::try_from(v).map_err(|e| format!("Name: {e}")))?;
        let extents = self
            .call::<_, (i32, i32, i32, i32)>(key, "org.a11y.atspi.Component", "GetExtents", &(COORD_WINDOW,))
            .ok();
        let kids: Vec<(String, OwnedObjectPath)> = self.call(key, ACCESSIBLE, "GetChildren", &())?;
        Ok(Summary {
            name,
            extents,
            children: children(kids),
        })
    }

    fn states(&mut self, key: &NodeKey) -> Result<AtspiStates, String> {
        let words: Vec<u32> = self.call(key, ACCESSIBLE, "GetState", &())?;
        Ok(AtspiStates::from_words(&words))
    }

    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
        if !self.alive.load(Ordering::Relaxed) {
            return Err("the accessibility bus went".into());
        }
        let root = (REGISTRY.to_string(), ROOT.to_string());
        let apps: Vec<(String, OwnedObjectPath)> = self.call(&root, ACCESSIBLE, "GetChildren", &())?;
        let mut out = Vec::new();
        for key in children(apps) {
            let pid: Result<u32, String> = self
                .conn
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetConnectionUnixProcessID",
                    &(key.0.as_str(),),
                )
                .map_err(|e| e.to_string())
                .and_then(|m| m.body().deserialize().map_err(|e| e.to_string()));
            if let Ok(pid) = pid {
                out.push((key, pid));
            }
        }
        Ok(out)
    }

    fn do_action(&mut self, key: &NodeKey, index: i32) -> Result<bool, String> {
        self.call(key, ACTION, "DoAction", &(index,))
    }

    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
        let role: u32 = self.call(key, ACCESSIBLE, "GetRole", &())?;
        let name = self
            .property(key, ACCESSIBLE, "Name")
            .ok()
            .and_then(|v| String::try_from(v).ok());
        let words: Vec<u32> = self.call(key, ACCESSIBLE, "GetState", &())?;
        let interfaces: Vec<String> = self.call(key, ACCESSIBLE, "GetInterfaces", &()).unwrap_or_default();
        let has = |iface: &str| interfaces.iter().any(|i| i == iface);
        let extents = has("org.a11y.atspi.Component")
            .then(|| {
                self.call::<_, (i32, i32, i32, i32)>(key, "org.a11y.atspi.Component", "GetExtents", &(COORD_WINDOW,))
                    .ok()
            })
            .flatten();
        let actions = if name.is_some() && has(ACTION) {
            self.action_names(key).unwrap_or_default()
        } else {
            Vec::new()
        };
        let text = should_read_text(role, &interfaces)
            .then(|| {
                let count = self
                    .property(key, "org.a11y.atspi.Text", "CharacterCount")
                    .ok()
                    .and_then(|v| i32::try_from(v).ok())
                    .unwrap_or(TEXT_CHARS);
                self.call::<_, String>(
                    key,
                    "org.a11y.atspi.Text",
                    "GetText",
                    &(0i32, count.clamp(0, TEXT_CHARS)),
                )
                .ok()
            })
            .flatten();
        let value = has("org.a11y.atspi.Value")
            .then(|| {
                self.property(key, "org.a11y.atspi.Value", "CurrentValue")
                    .ok()
                    .and_then(|v| f64::try_from(v).ok())
            })
            .flatten();
        let kids: Vec<(String, OwnedObjectPath)> = self.call(key, ACCESSIBLE, "GetChildren", &()).unwrap_or_default();
        Ok(RawNode {
            role,
            name_unavailable: name.is_none(),
            name: name.unwrap_or_default(),
            states: AtspiStates::from_words(&words),
            extents,
            actions,
            text,
            value,
            editable_text: has("org.a11y.atspi.EditableText"),
            children: children(kids),
        })
    }
}

impl<T: Bus + ?Sized> Bus for Box<T> {
    fn do_action(&mut self, key: &NodeKey, index: i32) -> Result<bool, String> {
        (**self).do_action(key, index)
    }

    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
        (**self).apps()
    }

    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
        (**self).node(key)
    }

    fn summary(&mut self, key: &NodeKey) -> Result<Summary, String> {
        (**self).summary(key)
    }

    fn states(&mut self, key: &NodeKey) -> Result<AtspiStates, String> {
        (**self).states(key)
    }

    fn alive(&self) -> bool {
        (**self).alive()
    }
}

fn should_read_text(role: u32, interfaces: &[String]) -> bool {
    role != ROLE_PASSWORD_TEXT && interfaces.iter().any(|i| i == "org.a11y.atspi.Text")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Button;

    #[zbus::interface(name = "org.a11y.atspi.Accessible")]
    impl Button {
        fn get_role(&self) -> u32 {
            43
        }

        fn get_state(&self) -> Vec<u32> {
            vec![0, 0]
        }

        fn get_interfaces(&self) -> Vec<String> {
            vec![ACTION.into()]
        }
    }

    struct Actions(Arc<std::sync::Mutex<Vec<i32>>>, i32);

    #[zbus::interface(name = "org.a11y.atspi.Action")]
    impl Actions {
        #[zbus(property, name = "NActions")]
        fn count(&self) -> i32 {
            self.1
        }

        fn get_name(&self, index: i32) -> zbus::fdo::Result<String> {
            match index {
                0 => Ok("showContextMenu".into()),
                1 => Ok("press".into()),
                _ => Err(zbus::fdo::Error::InvalidArgs("no such action".into())),
            }
        }

        fn get_actions(&self) -> Vec<(String, String, String)> {
            vec![Default::default(); 2]
        }

        fn do_action(&self, index: i32) -> bool {
            self.0.lock().unwrap().push(index);
            true
        }
    }

    #[test]
    fn the_bus_reads_machine_names_even_when_the_labels_are_empty_and_preserves_the_index() {
        use std::os::unix::net::UnixStream;
        let log = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = Arc::clone(&log);
        let (server, client) = UnixStream::pair().unwrap();
        let serving = std::thread::spawn(move || {
            Builder::async_io_unix_stream(server)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/button", Button)
                .unwrap()
                .serve_at("/button", Actions(calls.clone(), 2))
                .unwrap()
                .serve_at("/partial", Actions(calls.clone(), 3))
                .unwrap()
                .serve_at("/large", Actions(calls, 33))
                .unwrap()
                .build()
                .unwrap()
        });
        let conn = Builder::async_io_unix_stream(client)
            .p2p()
            .method_timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let _service = serving.join().unwrap();
        let mut bus = DbusBus {
            conn,
            alive: Arc::new(AtomicBool::new(true)),
        };
        let key = |path: &str| (":1.5".to_string(), path.to_owned());
        let button = key("/button");
        let unreadable = bus.node(&button).unwrap();
        assert!(unreadable.name_unavailable);
        assert!(unreadable.actions.is_empty());
        let names = bus.action_names(&button).unwrap();
        assert_eq!(names, ["showContextMenu", "press"]);
        assert!(bus.action_names(&key("/partial")).is_none());
        assert!(bus.action_names(&key("/large")).is_none());
        assert!(log.lock().unwrap().is_empty());
        assert!(bus.do_action(&button, 1).unwrap());
        assert_eq!(*log.lock().unwrap(), [1]);
    }

    #[test]
    fn password_field_text_is_never_queried() {
        let ifaces = vec!["org.a11y.atspi.Text".to_string()];
        assert!(!should_read_text(ROLE_PASSWORD_TEXT, &ifaces));
        assert!(should_read_text(0, &ifaces));
        assert!(!should_read_text(0, &[]));
    }
}
