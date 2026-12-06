//! The person's keyring seam for sensitive harness environment variables
//! (ADR 0041, ADR 0062).
//!
//! Sensitive variable values live in `gnome-keyring` behind the Freedesktop
//! Secret Service (`org.freedesktop.secrets`) on the person's session bus,
//! never in `lever.json`, Lever's SQLite record, or its log. Lever checks
//! whether the keyring is unlocked and which variable names are stored without
//! reading any values, and reads values only at the moment it starts a harness
//! process.
//!
//! Nothing in [`SecretServiceKeyring`] or [`KeyringWatcher`] runs in host unit
//! tests: tests inject [`MemoryKeyring`] / [`LockedKeyring`] without a bus, and
//! the real Secret Service is exercised in Base's boot check inside the guest.

use crowbar_ipc::protocol::SecretValue;
use crowbar_ipc::secret::wipe;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Type, Value};
use zbus::{MatchRule, names::InterfaceName};

/// Bus name of the Freedesktop Secret Service.
const SECRETS_DEST: &str = "org.freedesktop.secrets";
/// Root object path of the Secret Service.
const SECRETS_PATH: &str = "/org/freedesktop/secrets";
/// `org.freedesktop.Secret.Service` interface.
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
/// `org.freedesktop.Secret.Collection` interface.
const COLLECTION_IFACE: &str = "org.freedesktop.Secret.Collection";
/// `org.freedesktop.Secret.Item` interface.
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
/// `org.freedesktop.Secret.Session` interface.
const SESSION_IFACE: &str = "org.freedesktop.Secret.Session";
/// `org.freedesktop.Secret.Prompt` interface.
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
/// Fallback collection path when the `"default"` alias is unset (`"/"`).
const LOGIN_COLLECTION_PATH: &str = "/org/freedesktop/secrets/collection/login";
/// Attribute identifying Lever's sensitive harness environment entries.
pub const ATTR_OWNER_KEY: &str = "crowbaros";
pub const ATTR_OWNER_VAL: &str = "lever-env";
pub const ATTR_INSTANCE_KEY: &str = "instance";
pub const ATTR_VARIABLE_KEY: &str = "variable";

/// Bounded D-Bus call timeout so a stalled daemon cannot wedge Lever.
const DBUS_TIMEOUT: Duration = Duration::from_secs(5);
/// Coalescing delay after `NameOwnerChanged` so `gnome-keyring-daemon --replace --unlock`
/// finishes unlocking the login collection before Lever probes it.
const UNLOCK_COALESCE: Duration = Duration::from_millis(120);
/// Retry delay if the session bus restarts while watching for keyring changes.
const WATCHER_RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// Human-readable message shown when the keyring is locked or not yet created.
pub const KEYRING_LOCKED_DETAIL: &str = "Keyring is locked. Unlock the desktop to use this harness.";

/// Non-secret status of an instance's declared `sensitive_env` variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyringStatus {
    /// The keyring is locked, not yet created, or the session bus is unavailable.
    Locked(String),
    /// The keyring is unlocked; `set` holds the subset of requested variable
    /// names that currently have a stored secret (in the requested order).
    Unlocked { set: Vec<String> },
}

/// Failure when reading, writing, or deleting a secret in the keyring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyringError {
    /// The keyring is locked, not yet created, or unavailable without a bus.
    Locked(String),
    /// Any other Secret Service failure (never contains secret bytes).
    Failed(String),
}

impl KeyringError {
    pub fn message(&self) -> &str {
        match self {
            Self::Locked(msg) | Self::Failed(msg) => msg,
        }
    }

    pub fn is_locked(&self) -> bool {
        matches!(self, Self::Locked(_))
    }
}

/// Pluggable keyring seam for Lever (Secret Service in production;
/// [`MemoryKeyring`] / [`LockedKeyring`] in bus-free host tests).
pub trait Keyring: Send + Sync {
    /// Checks whether the keyring is unlocked and which of `names` currently
    /// have a value stored for `instance_id`, without reading any secret bytes.
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus;

    /// Reads the stored values for `names` on `instance_id` right before
    /// starting a harness process. Variables in `names` that are not stored in
    /// the keyring are omitted.
    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError>;

    /// Stores or replaces `name`'s secret value for `instance_id` in the
    /// keyring.
    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError>;

    /// Removes `name`'s secret for `instance_id` from the keyring (idempotent
    /// if absent, once unlocked).
    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError>;

    /// Removes every stored secret belonging to `instance_id` from the keyring.
    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError>;
}

/// Keyring implementation that always reports locked (used when no keyring is
/// wired, or in tests without a bus).
#[derive(Clone, Copy, Debug, Default)]
pub struct LockedKeyring;

impl Keyring for LockedKeyring {
    fn status(&self, _instance_id: &str, _names: &[String]) -> KeyringStatus {
        KeyringStatus::Locked(KEYRING_LOCKED_DETAIL.to_string())
    }

    fn read_env(&self, _instance_id: &str, _names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }

    fn set(&self, _instance_id: &str, _name: &str, _value: &SecretValue) -> Result<(), KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }

    fn remove(&self, _instance_id: &str, _name: &str) -> Result<(), KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }

    fn remove_instance(&self, _instance_id: &str) -> Result<(), KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }
}

/// In-memory keyring fake for bus-free unit and integration tests.
#[derive(Debug, Default)]
pub struct MemoryKeyring {
    inner: Mutex<MemoryKeyringState>,
}

#[derive(Debug, Default)]
struct MemoryKeyringState {
    locked: bool,
    fail_next: Option<KeyringError>,
    entries: BTreeMap<(String, String), SecretValue>,
}

impl MemoryKeyring {
    pub fn unlocked() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn locked() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(MemoryKeyringState {
                locked: true,
                fail_next: None,
                entries: BTreeMap::new(),
            }),
        })
    }

    pub fn set_locked(&self, locked: bool) {
        self.inner.lock().unwrap().locked = locked;
    }

    pub fn is_locked(&self) -> bool {
        self.inner.lock().unwrap().locked
    }

    pub fn fail_next(&self, err: KeyringError) {
        self.inner.lock().unwrap().fail_next = Some(err);
    }

    /// Pre-populates an entry even while the fake keyring is locked (simulates
    /// secrets persisted across a lock/restart).
    pub fn seed(&self, instance_id: &str, name: &str, value: &str) {
        self.inner
            .lock()
            .unwrap()
            .entries
            .insert((instance_id.to_string(), name.to_string()), SecretValue::new(value));
    }

    pub fn contains(&self, instance_id: &str, name: &str) -> bool {
        self.inner
            .lock()
            .unwrap()
            .entries
            .contains_key(&(instance_id.to_string(), name.to_string()))
    }

    pub fn keys_for(&self, instance_id: &str) -> Vec<String> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .keys()
            .filter(|(inst, _)| inst == instance_id)
            .map(|(_, var)| var.clone())
            .collect()
    }
}

impl Keyring for MemoryKeyring {
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus {
        let state = self.inner.lock().unwrap();
        if state.locked {
            return KeyringStatus::Locked(KEYRING_LOCKED_DETAIL.to_string());
        }
        let set = names
            .iter()
            .filter(|name| state.entries.contains_key(&(instance_id.to_string(), (*name).clone())))
            .cloned()
            .collect();
        KeyringStatus::Unlocked { set }
    }

    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        let mut state = self.inner.lock().unwrap();
        if let Some(err) = state.fail_next.take() {
            return Err(err);
        }
        if state.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        let mut out = Vec::new();
        for name in names {
            if let Some(val) = state.entries.get(&(instance_id.to_string(), name.clone())) {
                out.push((name.clone(), val.clone()));
            }
        }
        Ok(out)
    }

    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap();
        if let Some(err) = state.fail_next.take() {
            return Err(err);
        }
        if state.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        state
            .entries
            .insert((instance_id.to_string(), name.to_string()), value.clone());
        Ok(())
    }

    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap();
        if let Some(err) = state.fail_next.take() {
            return Err(err);
        }
        if state.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        state.entries.remove(&(instance_id.to_string(), name.to_string()));
        Ok(())
    }

    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap();
        if let Some(err) = state.fail_next.take() {
            return Err(err);
        }
        if state.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        state.entries.retain(|(inst, _), _| inst != instance_id);
        Ok(())
    }
}

/// D-Bus `Secret` struct `(oayays)` per the Freedesktop Secret Service API.
#[derive(Serialize, Deserialize, Type)]
struct DbusSecret {
    session: OwnedObjectPath,
    parameters: Vec<u8>,
    value: Vec<u8>,
    content_type: String,
}

impl Drop for DbusSecret {
    fn drop(&mut self) {
        wipe(&mut self.value);
    }
}

/// Resolves the person's session bus address without ever spawning a daemon or
/// falling back outside `DBUS_SESSION_BUS_ADDRESS` / `$XDG_RUNTIME_DIR/bus`.
pub fn session_bus_address() -> Option<String> {
    if let Some(addr) = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").filter(|v| !v.is_empty()) {
        return Some(addr.to_string_lossy().into_owned());
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    let bus = PathBuf::from(runtime).join("bus");
    if bus.exists() {
        return Some(format!("unix:path={}", bus.display()));
    }
    None
}

/// Classifies a D-Bus error from `org.freedesktop.secrets` into either
/// [`KeyringError::Locked`] (keyring locked, absent, or bus unavailable) or
/// [`KeyringError::Failed`]. Never embeds any secret value.
fn classify_dbus_error(context: &str, err: &str) -> KeyringError {
    let locked_markers = [
        "IsLocked",
        "UnknownObject",
        "UnknownMethod",
        "NoSuchObject",
        "ServiceUnknown",
        "NameHasNoOwner",
        "NoReply",
        "Disconnected",
    ];
    if locked_markers.iter().any(|m| err.contains(m)) {
        return KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string());
    }
    KeyringError::Failed(format!("Keyring {context} failed: {err}"))
}

fn item_attributes<'a>(instance_id: &'a str, name: Option<&'a str>) -> HashMap<&'a str, &'a str> {
    let mut attrs = HashMap::with_capacity(3);
    attrs.insert(ATTR_OWNER_KEY, ATTR_OWNER_VAL);
    attrs.insert(ATTR_INSTANCE_KEY, instance_id);
    if let Some(var) = name {
        attrs.insert(ATTR_VARIABLE_KEY, var);
    }
    attrs
}

/// RAII guard closing a Secret Service session on drop.
struct SessionGuard<'a> {
    conn: &'a Connection,
    path: OwnedObjectPath,
}

impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        let _ = self.conn.call_method(
            Some(SECRETS_DEST),
            self.path.as_str(),
            Some(SESSION_IFACE),
            "Close",
            &(),
        );
    }
}

fn dismiss_prompt(conn: &Connection, prompt: &OwnedObjectPath) {
    if prompt.as_str() != "/" {
        let _ = conn.call_method(Some(SECRETS_DEST), prompt.as_str(), Some(PROMPT_IFACE), "Dismiss", &());
    }
}

/// Production keyring client speaking Freedesktop Secret Service over the
/// person's session bus (`org.freedesktop.secrets`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SecretServiceKeyring;

impl SecretServiceKeyring {
    fn connect(&self) -> Result<Connection, KeyringError> {
        let Some(addr) = session_bus_address() else {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        };
        Builder::address(addr.as_str())
            .and_then(|b| b.method_timeout(DBUS_TIMEOUT).build())
            .map_err(|e| KeyringError::Locked(format!("{KEYRING_LOCKED_DETAIL} ({e})")))
    }

    /// Resolves the unlocked default (or `login`) collection path, failing
    /// closed with [`KeyringError::Locked`] if no collection exists or it is
    /// locked. Never invokes `Unlock` (which would open a prompter).
    fn unlocked_collection(&self, conn: &Connection) -> Result<OwnedObjectPath, KeyringError> {
        let alias_reply = conn
            .call_method(
                Some(SECRETS_DEST),
                SECRETS_PATH,
                Some(SERVICE_IFACE),
                "ReadAlias",
                &("default",),
            )
            .map_err(|e| classify_dbus_error("alias lookup", &e.to_string()))?;
        let mut collection: OwnedObjectPath = alias_reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring alias reply was invalid: {e}")))?;
        if collection.as_str() == "/" {
            collection = OwnedObjectPath::try_from(LOGIN_COLLECTION_PATH)
                .map_err(|e| KeyringError::Failed(format!("Invalid collection path: {e}")))?;
        }
        let locked_reply = conn
            .call_method(
                Some(SECRETS_DEST),
                collection.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(COLLECTION_IFACE, "Locked"),
            )
            .map_err(|e| classify_dbus_error("lock check", &e.to_string()))?;
        let locked_val: OwnedValue = locked_reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring lock reply was invalid: {e}")))?;
        let locked = bool::try_from(locked_val)
            .map_err(|e| KeyringError::Failed(format!("Keyring lock property was not a boolean: {e}")))?;
        if locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        Ok(collection)
    }

    fn open_plain_session<'a>(&self, conn: &'a Connection) -> Result<SessionGuard<'a>, KeyringError> {
        let reply = conn
            .call_method(
                Some(SECRETS_DEST),
                SECRETS_PATH,
                Some(SERVICE_IFACE),
                "OpenSession",
                &("plain", Value::from("")),
            )
            .map_err(|e| classify_dbus_error("session open", &e.to_string()))?;
        let (_output, path): (OwnedValue, OwnedObjectPath) = reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring session reply was invalid: {e}")))?;
        Ok(SessionGuard { conn, path })
    }

    fn search_items(
        &self,
        conn: &Connection,
        collection: &OwnedObjectPath,
        attrs: &HashMap<&str, &str>,
    ) -> Result<Vec<OwnedObjectPath>, KeyringError> {
        let reply = conn
            .call_method(
                Some(SECRETS_DEST),
                collection.as_str(),
                Some(COLLECTION_IFACE),
                "SearchItems",
                &(attrs,),
            )
            .map_err(|e| classify_dbus_error("item search", &e.to_string()))?;
        reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring search reply was invalid: {e}")))
    }

    fn item_attributes(
        &self,
        conn: &Connection,
        item: &OwnedObjectPath,
    ) -> Result<HashMap<String, String>, KeyringError> {
        let reply = conn
            .call_method(
                Some(SECRETS_DEST),
                item.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(ITEM_IFACE, "Attributes"),
            )
            .map_err(|e| classify_dbus_error("attribute read", &e.to_string()))?;
        let val: OwnedValue = reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring attributes reply was invalid: {e}")))?;
        HashMap::<String, String>::try_from(val)
            .map_err(|e| KeyringError::Failed(format!("Keyring attributes were not a string map: {e}")))
    }

    fn item_is_locked(&self, conn: &Connection, item: &OwnedObjectPath) -> Result<bool, KeyringError> {
        let reply = conn
            .call_method(
                Some(SECRETS_DEST),
                item.as_str(),
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(ITEM_IFACE, "Locked"),
            )
            .map_err(|e| classify_dbus_error("item lock check", &e.to_string()))?;
        let val: OwnedValue = reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring item lock reply was invalid: {e}")))?;
        bool::try_from(val).map_err(|e| KeyringError::Failed(format!("Keyring item lock was not a boolean: {e}")))
    }

    fn delete_items(&self, conn: &Connection, items: &[OwnedObjectPath]) -> Result<(), KeyringError> {
        for item in items {
            let reply = conn
                .call_method(Some(SECRETS_DEST), item.as_str(), Some(ITEM_IFACE), "Delete", &())
                .map_err(|e| classify_dbus_error("delete", &e.to_string()))?;
            let prompt: OwnedObjectPath = reply
                .body()
                .deserialize()
                .map_err(|e| KeyringError::Failed(format!("Keyring delete reply was invalid: {e}")))?;
            if prompt.as_str() != "/" {
                dismiss_prompt(conn, &prompt);
                return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
            }
        }
        Ok(())
    }
}

impl Keyring for SecretServiceKeyring {
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus {
        let conn = match self.connect() {
            Ok(c) => c,
            Err(e) => return KeyringStatus::Locked(e.message().to_string()),
        };
        let collection = match self.unlocked_collection(&conn) {
            Ok(c) => c,
            Err(e) => return KeyringStatus::Locked(e.message().to_string()),
        };
        if names.is_empty() {
            return KeyringStatus::Unlocked { set: Vec::new() };
        }
        let attrs = item_attributes(instance_id, None);
        let items = match self.search_items(&conn, &collection, &attrs) {
            Ok(items) => items,
            Err(KeyringError::Locked(msg)) => return KeyringStatus::Locked(msg),
            Err(_) => return KeyringStatus::Unlocked { set: Vec::new() },
        };
        let mut present = Vec::new();
        for item in &items {
            if self.item_is_locked(&conn, item).unwrap_or(true) {
                return KeyringStatus::Locked(KEYRING_LOCKED_DETAIL.to_string());
            }
            if let Ok(item_attrs) = self.item_attributes(&conn, item)
                && let Some(var) = item_attrs.get(ATTR_VARIABLE_KEY)
            {
                present.push(var.clone());
            }
        }
        let set = names
            .iter()
            .filter(|name| present.iter().any(|p| p == *name))
            .cloned()
            .collect();
        KeyringStatus::Unlocked { set }
    }

    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let session = self.open_plain_session(&conn)?;
        let mut out = Vec::new();
        for name in names {
            let attrs = item_attributes(instance_id, Some(name));
            let items = self.search_items(&conn, &collection, &attrs)?;
            let Some(item) = items.first() else {
                continue;
            };
            if self.item_is_locked(&conn, item)? {
                return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
            }
            let reply = conn
                .call_method(
                    Some(SECRETS_DEST),
                    item.as_str(),
                    Some(ITEM_IFACE),
                    "GetSecret",
                    &(&session.path,),
                )
                .map_err(|e| classify_dbus_error("secret read", &e.to_string()))?;
            let mut secret: DbusSecret = reply
                .body()
                .deserialize()
                .map_err(|e| KeyringError::Failed(format!("Keyring secret reply was invalid: {e}")))?;
            let bytes = std::mem::take(&mut secret.value);
            match String::from_utf8(bytes) {
                Ok(text) => out.push((name.clone(), SecretValue::new(text))),
                Err(err) => {
                    let mut bad = err.into_bytes();
                    wipe(&mut bad);
                    return Err(KeyringError::Failed(format!(
                        "Stored secret for '{name}' is not valid UTF-8."
                    )));
                }
            }
        }
        Ok(out)
    }

    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let session = self.open_plain_session(&conn)?;
        let attrs = item_attributes(instance_id, Some(name));
        let label = format!("CrowbarOS harness {instance_id}: {name}");
        let mut props: HashMap<&str, Value<'_>> = HashMap::with_capacity(2);
        props.insert("org.freedesktop.Secret.Item.Label", Value::from(label.as_str()));
        props.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attrs));
        let secret = DbusSecret {
            session: session.path.clone(),
            parameters: Vec::new(),
            value: value.as_str().as_bytes().to_vec(),
            content_type: "text/plain; charset=utf8".to_string(),
        };
        let reply = conn
            .call_method(
                Some(SECRETS_DEST),
                collection.as_str(),
                Some(COLLECTION_IFACE),
                "CreateItem",
                &(props, secret, true),
            )
            .map_err(|e| classify_dbus_error("secret store", &e.to_string()))?;
        let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) = reply
            .body()
            .deserialize()
            .map_err(|e| KeyringError::Failed(format!("Keyring store reply was invalid: {e}")))?;
        if prompt.as_str() != "/" {
            dismiss_prompt(&conn, &prompt);
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        Ok(())
    }

    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError> {
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let attrs = item_attributes(instance_id, Some(name));
        let items = self.search_items(&conn, &collection, &attrs)?;
        self.delete_items(&conn, &items)
    }

    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError> {
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let attrs = item_attributes(instance_id, None);
        let items = self.search_items(&conn, &collection, &attrs)?;
        self.delete_items(&conn, &items)
    }
}

/// Non-blocking self-pipe waking Lever's `poll(2)` loop when the keyring
/// unlocks, locks, or changes.
pub struct KeyringSignal {
    read_fd: OwnedFd,
    write_fd: Arc<OwnedFd>,
    stop: Arc<AtomicBool>,
}

/// Sender half of [`KeyringSignal`] for background D-Bus watchers or unit tests.
#[derive(Clone)]
pub struct KeyringNotifier {
    write_fd: Arc<OwnedFd>,
}

impl KeyringNotifier {
    pub fn notify(&self) {
        let byte = [1u8];
        // SAFETY: `write_fd` is a valid non-blocking pipe write end.
        unsafe {
            let _ = libc::write(self.write_fd.as_raw_fd(), byte.as_ptr().cast(), 1);
        }
    }
}

impl KeyringSignal {
    pub fn new() -> io::Result<(Self, KeyringNotifier)> {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` is a valid two-element array for `pipe2`.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `pipe2` returned two owned descriptors.
        let read_fd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) });
        let notifier = KeyringNotifier {
            write_fd: Arc::clone(&write_fd),
        };
        Ok((
            Self {
                read_fd,
                write_fd,
                stop: Arc::new(AtomicBool::new(false)),
            },
            notifier,
        ))
    }

    pub fn fd(&self) -> RawFd {
        self.read_fd.as_raw_fd()
    }

    /// Drains all pending wake bytes and returns whether at least one arrived.
    pub fn drain(&self) -> bool {
        let mut any = false;
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: `read_fd` is a valid non-blocking pipe read end.
            let n = unsafe { libc::read(self.read_fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                any = true;
            } else {
                break;
            }
        }
        any
    }

    /// Spawns a background thread watching the person's session bus for
    /// `org.freedesktop.secrets` ownership changes and collection lock/unlock
    /// signals. Returns `None` when no session bus is configured so host tests
    /// never connect to a bus.
    pub fn spawn_dbus_watcher() -> Option<Self> {
        session_bus_address()?;
        let (signal, notifier) = Self::new().ok()?;
        let stop = Arc::clone(&signal.stop);
        let _ = std::thread::Builder::new()
            .name("lever-keyring-watch".into())
            .spawn(move || watch_secret_service_loop(notifier, stop));
        Some(signal)
    }
}

impl Drop for KeyringSignal {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = &self.write_fd;
    }
}

fn watch_secret_service_loop(notifier: KeyringNotifier, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        let Some(addr) = session_bus_address() else {
            sleep_interruptible(&stop, WATCHER_RECONNECT_DELAY);
            continue;
        };
        let Ok(conn) = Builder::address(addr.as_str()).and_then(|b| b.method_timeout(DBUS_TIMEOUT).build()) else {
            sleep_interruptible(&stop, WATCHER_RECONNECT_DELAY);
            continue;
        };
        let Ok(iter) = subscribe_keyring_signals(&conn) else {
            sleep_interruptible(&stop, WATCHER_RECONNECT_DELAY);
            continue;
        };
        // Wake once after (re)connecting so any unlock that occurred during
        // startup or bus restart is observed immediately.
        notifier.notify();
        for msg in iter {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let Ok(msg) = msg else {
                break;
            };
            if msg.message_type() != MessageType::Signal {
                continue;
            }
            let header = msg.header();
            let iface = header.interface().map(|i| i.as_str()).unwrap_or("");
            if !matches!(
                iface,
                "org.freedesktop.DBus" | "org.freedesktop.DBus.Properties" | SERVICE_IFACE | COLLECTION_IFACE
            ) {
                continue;
            }
            let is_owner_change =
                iface == "org.freedesktop.DBus" && header.member().is_some_and(|m| m.as_str() == "NameOwnerChanged");
            if is_owner_change {
                sleep_interruptible(&stop, UNLOCK_COALESCE);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
            notifier.notify();
        }
        if !stop.load(Ordering::Relaxed) {
            sleep_interruptible(&stop, WATCHER_RECONNECT_DELAY);
        }
    }
}

fn subscribe_keyring_signals(conn: &Connection) -> Result<MessageIterator, zbus::Error> {
    let rules = [
        MatchRule::builder()
            .msg_type(MessageType::Signal)
            .interface(InterfaceName::from_static_str("org.freedesktop.DBus")?)?
            .member("NameOwnerChanged")?
            .arg(0, SECRETS_DEST)?
            .build(),
        MatchRule::builder()
            .msg_type(MessageType::Signal)
            .interface(InterfaceName::from_static_str("org.freedesktop.DBus.Properties")?)?
            .member("PropertiesChanged")?
            .arg(0, COLLECTION_IFACE)?
            .build(),
        MatchRule::builder()
            .msg_type(MessageType::Signal)
            .interface(InterfaceName::from_static_str(SERVICE_IFACE)?)?
            .build(),
        MatchRule::builder()
            .msg_type(MessageType::Signal)
            .interface(InterfaceName::from_static_str(COLLECTION_IFACE)?)?
            .build(),
    ];
    for rule in &rules {
        let _ = conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "AddMatch",
            &(rule.to_string(),),
        );
    }
    Ok(MessageIterator::from(conn))
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let mut left = total;
    let step = Duration::from_millis(50);
    while !left.is_zero() && !stop.load(Ordering::Relaxed) {
        let nap = left.min(step);
        std::thread::sleep(nap);
        left = left.saturating_sub(nap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbus_secret_has_exact_secret_service_signature() {
        assert_eq!(DbusSecret::SIGNATURE.to_string(), "(oayays)");
    }

    #[test]
    fn dbus_error_classifier_maps_locked_and_absent_bus_errors_to_locked() {
        for raw in [
            "org.freedesktop.Secret.Error.IsLocked: Cannot create an item in a locked collection",
            "org.freedesktop.DBus.Error.UnknownObject: Object does not exist",
            "org.freedesktop.Secret.Error.NoSuchObject: no such object",
            "org.freedesktop.DBus.Error.ServiceUnknown: org.freedesktop.secrets was not provided",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
        ] {
            let err = classify_dbus_error("secret store", raw);
            assert!(err.is_locked(), "expected Locked for {raw}, got {err:?}");
        }
        let other = classify_dbus_error("secret store", "org.freedesktop.DBus.Error.AccessDenied: denied");
        assert!(!other.is_locked(), "unexpected Locked for {other:?}");
        assert!(other.message().contains("AccessDenied"));
    }

    #[test]
    fn memory_keyring_handles_lock_unlock_set_read_and_remove() {
        let kr = MemoryKeyring::locked();
        let vars = vec!["API_KEY".to_string(), "OTHER_KEY".to_string()];
        assert!(matches!(kr.status("work", &vars), KeyringStatus::Locked(_)));
        assert!(kr.read_env("work", &vars).unwrap_err().is_locked());
        assert!(
            kr.set("work", "API_KEY", &SecretValue::new("secret-1"))
                .unwrap_err()
                .is_locked()
        );
        assert!(kr.remove("work", "API_KEY").unwrap_err().is_locked());
        assert!(kr.remove_instance("work").unwrap_err().is_locked());

        kr.set_locked(false);
        assert_eq!(kr.status("work", &vars), KeyringStatus::Unlocked { set: vec![] });
        kr.set("work", "API_KEY", &SecretValue::new("secret-1")).unwrap();
        assert_eq!(
            kr.status("work", &vars),
            KeyringStatus::Unlocked {
                set: vec!["API_KEY".to_string()]
            }
        );
        let read = kr.read_env("work", &vars).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].0, "API_KEY");
        assert_eq!(read[0].1.as_str(), "secret-1");

        kr.remove("work", "API_KEY").unwrap();
        assert_eq!(kr.status("work", &vars), KeyringStatus::Unlocked { set: vec![] });
        assert!(kr.read_env("work", &vars).unwrap().is_empty());

        kr.set("work", "API_KEY", &SecretValue::new("secret-2")).unwrap();
        kr.set("work", "OTHER_KEY", &SecretValue::new("secret-3")).unwrap();
        kr.set("other", "API_KEY", &SecretValue::new("keep-me")).unwrap();
        kr.remove_instance("work").unwrap();
        assert!(kr.keys_for("work").is_empty());
        assert_eq!(kr.keys_for("other"), vec!["API_KEY".to_string()]);
    }

    #[test]
    fn keyring_signal_wakes_and_drains_nonblocking() {
        let (signal, notifier) = KeyringSignal::new().unwrap();
        assert!(!signal.drain());
        notifier.notify();
        notifier.notify();
        assert!(signal.drain());
        assert!(!signal.drain());
    }
}
