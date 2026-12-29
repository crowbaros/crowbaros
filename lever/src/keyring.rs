//! The person's keyring seam for sensitive harness environment variables and
//! Provider API keys.
//!
//! Sensitive variable values and Provider API keys live in `gnome-keyring`
//! behind the Freedesktop Secret Service (`org.freedesktop.secrets`) on the
//! person's session bus, never in `lever.json`, Lever's SQLite record, or its
//! log. Each kind of entry has its own attribute namespace. Lever checks
//! whether the keyring is unlocked and which entries are stored without
//! reading any values, and reads values only at the moment it starts a harness
//! process or calls a Provider.
//!
//! Nothing in [`SecretServiceKeyring`] or [`KeyringSignal`] runs in host unit
//! tests: tests inject [`MemoryKeyring`] / [`LockedKeyring`] without a bus, and
//! the real Secret Service is exercised in Base's boot check inside the guest.

use crate::sys::{WakePipe, WakeSender};
use crowbar_ipc::secret::wipe;
use crowbar_ipc::secret_service::{
    BUS_NAME as SECRETS_DEST, COLLECTION_INTERFACE as COLLECTION_IFACE, LOCKED_PROPERTY, LOGIN_COLLECTION_PATH,
};
use crowbar_protocol::lever::{ProviderConfig, ProviderKind, SecretValue};
use serde::{Deserialize, Serialize};
#[cfg(any(test, feature = "test-support"))]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(test, feature = "test-support"))]
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type as MessageType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Type, Value};
use zbus::{MatchRule, names::InterfaceName};

/// Root object path of the Secret Service.
const SECRETS_PATH: &str = "/org/freedesktop/secrets";
/// `org.freedesktop.Secret.Service` interface.
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
/// `org.freedesktop.Secret.Item` interface.
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
/// `org.freedesktop.Secret.Session` interface.
const SESSION_IFACE: &str = "org.freedesktop.Secret.Session";
/// `org.freedesktop.Secret.Prompt` interface.
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
/// Attribute identifying Lever's sensitive harness environment entries.
pub const ATTR_OWNER_KEY: &str = "crowbaros";
pub const ATTR_OWNER_VAL: &str = "lever-env";
pub const ATTR_INSTANCE_KEY: &str = "instance";
pub const ATTR_VARIABLE_KEY: &str = "variable";
/// Attribute value identifying Lever's Provider API key entries.
pub const ATTR_PROVIDER_OWNER_VAL: &str = "lever-provider";
pub const ATTR_PROVIDER_KEY: &str = "provider";
pub(crate) const MCP_KEY_PREFIX: &str = "mcp:";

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

/// Identifies the destination for which the person stored a Provider key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderKey {
    pub(crate) id: String,
    kind: ProviderKind,
    endpoint: String,
    name: String,
}

impl ProviderKey {
    pub fn for_provider(provider: &ProviderConfig) -> Option<Self> {
        Some(Self {
            id: provider.id.clone(),
            kind: provider.kind,
            endpoint: provider.effective_base_url().to_string(),
            name: provider.api_key_secret.clone()?,
        })
    }
}

/// Non-secret status of one Provider API key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretPresence {
    Set,
    NotSet,
    /// The keyring is locked, not yet created, or the session bus is unavailable.
    Locked(String),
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

    #[cfg(test)]
    pub(crate) fn is_locked(&self) -> bool {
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

    /// Checks the exact Provider destination without reading its API key.
    fn provider_secret_status(&self, key: &ProviderKey) -> SecretPresence;

    /// Reads the destination's API key right before Lever
    /// calls the Provider, or `None` when none is stored.
    fn read_provider_secret(&self, key: &ProviderKey) -> Result<Option<SecretValue>, KeyringError>;

    /// Stores or replaces the API key for this destination.
    fn set_provider_secret(&self, key: &ProviderKey, value: &SecretValue) -> Result<(), KeyringError>;

    /// Removes every API key stored for `provider_id` (idempotent if absent,
    /// once unlocked).
    fn remove_provider_secrets(&self, provider_id: &str) -> Result<(), KeyringError>;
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

    fn provider_secret_status(&self, _key: &ProviderKey) -> SecretPresence {
        SecretPresence::Locked(KEYRING_LOCKED_DETAIL.to_string())
    }

    fn read_provider_secret(&self, _key: &ProviderKey) -> Result<Option<SecretValue>, KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }

    fn set_provider_secret(&self, _key: &ProviderKey, _value: &SecretValue) -> Result<(), KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }

    fn remove_provider_secrets(&self, _provider_id: &str) -> Result<(), KeyringError> {
        Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()))
    }
}

/// In-memory keyring fake for bus-free unit and integration tests.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
pub struct MemoryKeyring {
    inner: Mutex<MemoryKeyringState>,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Space {
    Env,
    Provider(&'static str, String),
}

#[cfg(any(test, feature = "test-support"))]
type EntryKey = (Space, String, String);

#[cfg(any(test, feature = "test-support"))]
fn entry_key(space: Space, id: &str, name: &str) -> EntryKey {
    (space, id.to_string(), name.to_string())
}

#[cfg(any(test, feature = "test-support"))]
fn provider_entry(key: &ProviderKey) -> EntryKey {
    entry_key(
        Space::Provider(key.kind.as_str(), key.endpoint.clone()),
        &key.id,
        &key.name,
    )
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default)]
struct MemoryKeyringState {
    locked: bool,
    fail_next: Option<KeyringError>,
    entries: BTreeMap<EntryKey, SecretValue>,
}

#[cfg(any(test, feature = "test-support"))]
impl MemoryKeyringState {
    fn writable(&mut self) -> Result<(), KeyringError> {
        if let Some(err) = self.fail_next.take() {
            return Err(err);
        }
        if self.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "test-support"))]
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
            gate: Mutex::default(),
        })
    }

    pub fn set_locked(&self, locked: bool) {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).locked = locked;
    }

    pub fn fail_next(&self, err: KeyringError) {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).fail_next = Some(err);
    }

    /// Has the next read of a harness's variables wait for `gate`.
    pub fn delay_next_read(&self, gate: std::sync::mpsc::Receiver<()>) {
        *self.gate.lock().unwrap_or_else(PoisonError::into_inner) = Some(gate);
    }

    /// Pre-populates an entry even while the fake keyring is locked (simulates
    /// secrets persisted across a lock/restart).
    pub fn seed(&self, instance_id: &str, name: &str, value: &str) {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .insert(entry_key(Space::Env, instance_id, name), SecretValue::new(value));
    }

    /// The secret names stored for `provider_id`.
    pub fn provider_keys_for(&self, provider_id: &str) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .keys()
            .filter(|(space, id, _)| matches!(space, Space::Provider(..)) && id == provider_id)
            .map(|(_, _, name)| name.clone())
            .collect()
    }

    /// Whether any stored entry, of any kind, holds `needle` in its value.
    pub fn holds_value(&self, needle: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .values()
            .any(|v| v.as_str() == needle)
    }

    pub fn contains(&self, instance_id: &str, name: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .contains_key(&entry_key(Space::Env, instance_id, name))
    }

    pub fn keys_for(&self, instance_id: &str) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries
            .keys()
            .filter(|(space, inst, _)| *space == Space::Env && inst == instance_id)
            .map(|(_, _, var)| var.clone())
            .collect()
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Keyring for MemoryKeyring {
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus {
        let state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.locked {
            return KeyringStatus::Locked(KEYRING_LOCKED_DETAIL.to_string());
        }
        let set = names
            .iter()
            .filter(|name| state.entries.contains_key(&entry_key(Space::Env, instance_id, name)))
            .cloned()
            .collect();
        KeyringStatus::Unlocked { set }
    }

    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        let gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(std::time::Duration::from_secs(60));
        }
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(err) = state.fail_next.take() {
            return Err(err);
        }
        if state.locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        let mut out = Vec::new();
        for name in names {
            if let Some(val) = state.entries.get(&entry_key(Space::Env, instance_id, name)) {
                out.push((name.clone(), val.clone()));
            }
        }
        Ok(out)
    }

    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        state
            .entries
            .insert(entry_key(Space::Env, instance_id, name), value.clone());
        Ok(())
    }

    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        state.entries.remove(&entry_key(Space::Env, instance_id, name));
        Ok(())
    }

    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        state
            .entries
            .retain(|(space, inst, _), _| *space != Space::Env || inst != instance_id);
        Ok(())
    }

    fn provider_secret_status(&self, key: &ProviderKey) -> SecretPresence {
        let state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if state.locked {
            return SecretPresence::Locked(KEYRING_LOCKED_DETAIL.to_string());
        }
        if state.entries.contains_key(&provider_entry(key)) {
            SecretPresence::Set
        } else {
            SecretPresence::NotSet
        }
    }

    fn read_provider_secret(&self, key: &ProviderKey) -> Result<Option<SecretValue>, KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        Ok(state.entries.get(&provider_entry(key)).cloned())
    }

    fn set_provider_secret(&self, key: &ProviderKey, value: &SecretValue) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        state.entries.insert(provider_entry(key), value.clone());
        Ok(())
    }

    fn remove_provider_secrets(&self, provider_id: &str) -> Result<(), KeyringError> {
        let mut state = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        state.writable()?;
        state
            .entries
            .retain(|(space, id, _), _| !matches!(space, Space::Provider(..)) || id != provider_id);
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

/// Calls `method` on the Secret Service with `NoAutoStart`, so Lever never
/// has the bus start a keyring daemon. While none owns the name, as when
/// the daemon was killed or the unlock helper is replacing it, the call fails
/// as absent and reads as locked. A daemon the bus started for Lever would
/// come up locked and could take the name from the one the unlock helper is
/// starting with the person's password.
fn secrets_call<B, R>(conn: &Connection, path: &str, iface: &str, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let proxy: zbus::blocking::Proxy<'_> = zbus::blocking::proxy::Builder::new(conn)
        .destination(SECRETS_DEST)?
        .path(path)?
        .interface(iface)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    proxy
        .call_with_flags(method, zbus::proxy::MethodFlags::NoAutoStart.into(), body)?
        .ok_or_else(|| zbus::Error::Failure(format!("The keyring did not answer {method}.")))
}

fn is_missing_object(err: &zbus::Error) -> bool {
    let text = err.to_string();
    text.contains("UnknownObject") || text.contains("NoSuchObject")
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

/// Which entries an operation reaches: one harness instance's sensitive
/// variables or one Provider's API keys.
#[derive(Clone, Copy)]
struct Scope<'a> {
    owner: &'static str,
    key: &'static str,
    id: &'a str,
    destination: Option<&'a ProviderKey>,
}

impl<'a> Scope<'a> {
    fn instance(id: &'a str) -> Self {
        if let Some(id) = id.strip_prefix(MCP_KEY_PREFIX) {
            return Self {
                owner: "lever-mcp",
                key: "server",
                id,
                destination: None,
            };
        }
        Self {
            owner: ATTR_OWNER_VAL,
            key: ATTR_INSTANCE_KEY,
            id,
            destination: None,
        }
    }

    const fn provider(id: &'a str) -> Self {
        Self {
            owner: ATTR_PROVIDER_OWNER_VAL,
            key: ATTR_PROVIDER_KEY,
            id,
            destination: None,
        }
    }

    fn destination(key: &'a ProviderKey) -> Self {
        Self {
            destination: Some(key),
            ..Self::provider(&key.id)
        }
    }

    fn attributes(self, name: Option<&'a str>) -> HashMap<&'a str, &'a str> {
        let mut attrs = HashMap::with_capacity(3);
        attrs.insert(ATTR_OWNER_KEY, self.owner);
        attrs.insert(self.key, self.id);
        if let Some(key) = self.destination {
            attrs.insert("protocol", key.kind.as_str());
            attrs.insert("endpoint", &key.endpoint);
        }
        if let Some(var) = name {
            attrs.insert(ATTR_VARIABLE_KEY, var);
        }
        attrs
    }

    fn label(self, name: &str) -> String {
        if self.owner == "lever-mcp" {
            "CrowbarOS MCP server variables".to_string()
        } else if self.owner == ATTR_PROVIDER_OWNER_VAL {
            format!("CrowbarOS Provider {}: {name}", self.id)
        } else {
            format!("CrowbarOS harness {}: {name}", self.id)
        }
    }
}

/// RAII guard closing a Secret Service session on drop.
struct SessionGuard<'a> {
    conn: &'a Connection,
    path: OwnedObjectPath,
}

impl Drop for SessionGuard<'_> {
    fn drop(&mut self) {
        let _ = secrets_call::<_, ()>(self.conn, self.path.as_str(), SESSION_IFACE, "Close", &());
    }
}

fn dismiss_prompt(conn: &Connection, prompt: &OwnedObjectPath) {
    if prompt.as_str() != "/" {
        let _ = secrets_call::<_, ()>(conn, prompt.as_str(), PROMPT_IFACE, "Dismiss", &());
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

    fn get_property_raw<T>(&self, conn: &Connection, path: &str, iface: &str, prop: &str) -> Result<T, zbus::Error>
    where
        T: TryFrom<OwnedValue>,
        T::Error: std::fmt::Display,
    {
        let val: OwnedValue = secrets_call(conn, path, "org.freedesktop.DBus.Properties", "Get", &(iface, prop))?;
        T::try_from(val).map_err(|e| zbus::Error::Failure(e.to_string()))
    }

    fn get_property<T>(
        &self,
        conn: &Connection,
        path: &str,
        iface: &str,
        prop: &str,
        context: &str,
    ) -> Result<T, KeyringError>
    where
        T: TryFrom<OwnedValue>,
        T::Error: std::fmt::Display,
    {
        self.get_property_raw(conn, path, iface, prop)
            .map_err(|e| classify_dbus_error(context, &e.to_string()))
    }

    /// Resolves the unlocked default (or `login`) collection path, failing
    /// closed with [`KeyringError::Locked`] if no collection exists or it is
    /// locked. Never invokes `Unlock` (which would open a prompter).
    fn unlocked_collection(&self, conn: &Connection) -> Result<OwnedObjectPath, KeyringError> {
        let mut collection: OwnedObjectPath =
            secrets_call(conn, SECRETS_PATH, SERVICE_IFACE, "ReadAlias", &("default",))
                .map_err(|e| classify_dbus_error("alias lookup", &e.to_string()))?;
        if collection.as_str() == "/" {
            collection = OwnedObjectPath::try_from(LOGIN_COLLECTION_PATH)
                .map_err(|e| KeyringError::Failed(format!("Invalid collection path: {e}")))?;
        }
        let locked: bool = self.get_property(
            conn,
            collection.as_str(),
            COLLECTION_IFACE,
            LOCKED_PROPERTY,
            "lock check",
        )?;
        if locked {
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        Ok(collection)
    }

    fn open_plain_session<'a>(&self, conn: &'a Connection) -> Result<SessionGuard<'a>, KeyringError> {
        let (_output, path): (OwnedValue, OwnedObjectPath) = secrets_call(
            conn,
            SECRETS_PATH,
            SERVICE_IFACE,
            "OpenSession",
            &("plain", Value::from("")),
        )
        .map_err(|e| classify_dbus_error("session open", &e.to_string()))?;
        Ok(SessionGuard { conn, path })
    }

    fn search_items(
        &self,
        conn: &Connection,
        collection: &OwnedObjectPath,
        attrs: &HashMap<&str, &str>,
    ) -> Result<Vec<OwnedObjectPath>, KeyringError> {
        secrets_call(conn, collection.as_str(), COLLECTION_IFACE, "SearchItems", &(attrs,))
            .map_err(|e| classify_dbus_error("item search", &e.to_string()))
    }

    fn item_is_locked(&self, conn: &Connection, item: &OwnedObjectPath) -> Result<bool, KeyringError> {
        self.get_property(conn, item.as_str(), ITEM_IFACE, LOCKED_PROPERTY, "item lock check")
    }

    fn delete_items(&self, conn: &Connection, items: &[OwnedObjectPath]) -> Result<(), KeyringError> {
        for item in items {
            let prompt: OwnedObjectPath = secrets_call(conn, item.as_str(), ITEM_IFACE, "Delete", &())
                .map_err(|e| classify_dbus_error("delete", &e.to_string()))?;
            if prompt.as_str() != "/" {
                dismiss_prompt(conn, &prompt);
                return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
            }
        }
        Ok(())
    }
}

impl SecretServiceKeyring {
    fn status_in(&self, scope: Scope<'_>, names: &[String]) -> KeyringStatus {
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
        let attrs = scope.attributes(None);
        let items = match self.search_items(&conn, &collection, &attrs) {
            Ok(items) => items,
            Err(e) => return KeyringStatus::Locked(e.message().to_string()),
        };
        let mut present = Vec::new();
        for item in &items {
            let item_attrs: HashMap<String, String> =
                match self.get_property_raw(&conn, item.as_str(), ITEM_IFACE, "Attributes") {
                    Ok(a) => a,
                    Err(e) if is_missing_object(&e) => continue,
                    Err(e) => {
                        return KeyringStatus::Locked(
                            classify_dbus_error("attribute read", &e.to_string())
                                .message()
                                .to_string(),
                        );
                    }
                };
            let Some(var) = item_attrs.get(ATTR_VARIABLE_KEY) else {
                continue;
            };
            if !names.iter().any(|n| n == var) {
                continue;
            }
            match self.get_property_raw::<bool>(&conn, item.as_str(), ITEM_IFACE, LOCKED_PROPERTY) {
                Ok(true) => return KeyringStatus::Locked(KEYRING_LOCKED_DETAIL.to_string()),
                Ok(false) => present.push(var.clone()),
                Err(e) if is_missing_object(&e) => {}
                Err(e) => {
                    return KeyringStatus::Locked(
                        classify_dbus_error("item lock check", &e.to_string())
                            .message()
                            .to_string(),
                    );
                }
            }
        }
        let set = names
            .iter()
            .filter(|name| present.iter().any(|p| p == *name))
            .cloned()
            .collect();
        KeyringStatus::Unlocked { set }
    }

    fn read_in(&self, scope: Scope<'_>, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let session = self.open_plain_session(&conn)?;
        let mut out = Vec::new();
        for name in names {
            let attrs = scope.attributes(Some(name));
            let items = self.search_items(&conn, &collection, &attrs)?;
            let Some(item) = items.first() else {
                continue;
            };
            if self.item_is_locked(&conn, item)? {
                return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
            }
            let mut secret: DbusSecret = secrets_call(&conn, item.as_str(), ITEM_IFACE, "GetSecret", &(&session.path,))
                .map_err(|e| classify_dbus_error("secret read", &e.to_string()))?;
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

    fn set_in(&self, scope: Scope<'_>, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let session = self.open_plain_session(&conn)?;
        let attrs = scope.attributes(Some(name));
        let label = scope.label(name);
        let mut props: HashMap<&str, Value<'_>> = HashMap::with_capacity(2);
        props.insert("org.freedesktop.Secret.Item.Label", Value::from(label.as_str()));
        props.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attrs));
        let secret = DbusSecret {
            session: session.path.clone(),
            parameters: Vec::new(),
            value: value.as_str().as_bytes().to_vec(),
            content_type: "text/plain; charset=utf8".to_string(),
        };
        let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) = secrets_call(
            &conn,
            collection.as_str(),
            COLLECTION_IFACE,
            "CreateItem",
            &(props, secret, true),
        )
        .map_err(|e| classify_dbus_error("secret store", &e.to_string()))?;
        if prompt.as_str() != "/" {
            dismiss_prompt(&conn, &prompt);
            return Err(KeyringError::Locked(KEYRING_LOCKED_DETAIL.to_string()));
        }
        Ok(())
    }

    fn remove_in(&self, scope: Scope<'_>, name: Option<&str>) -> Result<(), KeyringError> {
        let conn = self.connect()?;
        let collection = self.unlocked_collection(&conn)?;
        let attrs = scope.attributes(name);
        let items = self.search_items(&conn, &collection, &attrs)?;
        self.delete_items(&conn, &items)
    }
}

impl Keyring for SecretServiceKeyring {
    fn status(&self, instance_id: &str, names: &[String]) -> KeyringStatus {
        self.status_in(Scope::instance(instance_id), names)
    }

    fn read_env(&self, instance_id: &str, names: &[String]) -> Result<Vec<(String, SecretValue)>, KeyringError> {
        self.read_in(Scope::instance(instance_id), names)
    }

    fn set(&self, instance_id: &str, name: &str, value: &SecretValue) -> Result<(), KeyringError> {
        self.set_in(Scope::instance(instance_id), name, value)
    }

    fn remove(&self, instance_id: &str, name: &str) -> Result<(), KeyringError> {
        self.remove_in(Scope::instance(instance_id), Some(name))
    }

    fn remove_instance(&self, instance_id: &str) -> Result<(), KeyringError> {
        self.remove_in(Scope::instance(instance_id), None)
    }

    fn provider_secret_status(&self, key: &ProviderKey) -> SecretPresence {
        match self.status_in(Scope::destination(key), std::slice::from_ref(&key.name)) {
            KeyringStatus::Locked(detail) => SecretPresence::Locked(detail),
            KeyringStatus::Unlocked { set } if !set.is_empty() => SecretPresence::Set,
            KeyringStatus::Unlocked { .. } => SecretPresence::NotSet,
        }
    }

    fn read_provider_secret(&self, key: &ProviderKey) -> Result<Option<SecretValue>, KeyringError> {
        Ok(self
            .read_in(Scope::destination(key), std::slice::from_ref(&key.name))?
            .into_iter()
            .next()
            .map(|(_, value)| value))
    }

    fn set_provider_secret(&self, key: &ProviderKey, value: &SecretValue) -> Result<(), KeyringError> {
        self.set_in(Scope::destination(key), &key.name, value)
    }

    fn remove_provider_secrets(&self, provider_id: &str) -> Result<(), KeyringError> {
        self.remove_in(Scope::provider(provider_id), None)
    }
}

/// Non-blocking self-pipe waking Lever's `poll(2)` loop when the keyring
/// unlocks, locks, or changes.
pub struct KeyringSignal {
    wake: WakePipe,
    stop: Arc<AtomicBool>,
}

/// Sender half of [`KeyringSignal`] for background D-Bus watchers or unit tests.
#[derive(Clone)]
pub struct KeyringNotifier {
    sender: WakeSender,
}

impl KeyringNotifier {
    pub fn notify(&self) {
        self.sender.wake();
    }
}

impl KeyringSignal {
    pub fn new() -> io::Result<(Self, KeyringNotifier)> {
        let wake = WakePipe::new()?;
        let notifier = KeyringNotifier { sender: wake.sender() };
        Ok((
            Self {
                wake,
                stop: Arc::new(AtomicBool::new(false)),
            },
            notifier,
        ))
    }

    pub fn fd(&self) -> RawFd {
        self.wake.fd()
    }

    /// Drains all pending wake bytes and returns whether at least one arrived.
    pub fn drain(&self) -> bool {
        self.wake.drain()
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
        // Wake immediately after (re)connecting so unlocks during startup/restart are not missed.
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
            let iface = header.interface().map_or("", zbus::names::InterfaceName::as_str);
            if !matches!(
                iface,
                "org.freedesktop.DBus" | "org.freedesktop.DBus.Properties" | SERVICE_IFACE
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
    ];
    for rule in &rules {
        conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "AddMatch",
            &(rule.to_string(),),
        )?;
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

    fn provider_key(id: &str, name: &str) -> ProviderKey {
        ProviderKey {
            id: id.into(),
            kind: ProviderKind::OpenaiImages,
            endpoint: "https://example.org".into(),
            name: name.into(),
        }
    }

    #[test]
    fn provider_keys_live_apart_from_harness_variables_and_fail_closed_when_locked() {
        let kr = MemoryKeyring::locked();
        assert!(matches!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::Locked(_)
        ));
        assert!(
            kr.read_provider_secret(&provider_key("img", "API_KEY"))
                .unwrap_err()
                .is_locked()
        );
        assert!(
            kr.set_provider_secret(&provider_key("img", "API_KEY"), &SecretValue::new("k1"))
                .unwrap_err()
                .is_locked()
        );
        assert!(kr.remove_provider_secrets("img").unwrap_err().is_locked());
        assert!(!kr.holds_value("k1"));

        kr.set_locked(false);
        assert_eq!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::NotSet
        );
        assert!(
            kr.read_provider_secret(&provider_key("img", "API_KEY"))
                .unwrap()
                .is_none()
        );
        kr.set_provider_secret(&provider_key("img", "API_KEY"), &SecretValue::new("k1"))
            .unwrap();
        kr.set("img", "API_KEY", &SecretValue::new("harness-value")).unwrap();
        kr.set_provider_secret(&provider_key("other", "API_KEY"), &SecretValue::new("k2"))
            .unwrap();
        assert_eq!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::Set
        );
        assert_eq!(
            kr.provider_secret_status(&provider_key("img", "OTHER")),
            SecretPresence::NotSet
        );
        assert_eq!(
            kr.read_provider_secret(&provider_key("img", "API_KEY"))
                .unwrap()
                .unwrap()
                .as_str(),
            "k1"
        );
        assert_eq!(
            kr.read_env("img", &["API_KEY".into()]).unwrap()[0].1.as_str(),
            "harness-value"
        );

        kr.remove_instance("img").unwrap();
        assert_eq!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::Set
        );
        kr.set("img", "API_KEY", &SecretValue::new("harness-value")).unwrap();
        kr.remove_provider_secrets("img").unwrap();
        assert_eq!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::NotSet
        );
        assert!(kr.provider_keys_for("img").is_empty());
        assert_eq!(kr.keys_for("img"), vec!["API_KEY".to_string()]);
        assert_eq!(kr.provider_keys_for("other"), vec!["API_KEY".to_string()]);
        kr.remove_provider_secrets("img").unwrap();
    }

    #[test]
    fn locked_keyring_refuses_every_provider_operation() {
        let kr = LockedKeyring;
        assert!(matches!(
            kr.provider_secret_status(&provider_key("img", "API_KEY")),
            SecretPresence::Locked(_)
        ));
        assert!(
            kr.read_provider_secret(&provider_key("img", "API_KEY"))
                .unwrap_err()
                .is_locked()
        );
        assert!(
            kr.set_provider_secret(&provider_key("img", "API_KEY"), &SecretValue::new("k"))
                .unwrap_err()
                .is_locked()
        );
        assert!(kr.remove_provider_secrets("img").unwrap_err().is_locked());
    }

    #[test]
    fn provider_entries_carry_their_own_owner_attribute() {
        let key = provider_key("img", "API_KEY");
        let provider = Scope::destination(&key).attributes(Some("API_KEY"));
        assert_eq!(provider.get("protocol"), Some(&"openai-images"));
        assert_eq!(provider.get("endpoint"), Some(&"https://example.org"));
        assert_eq!(Scope::provider("img").attributes(None).len(), 2);
        assert_eq!(provider.get(ATTR_OWNER_KEY), Some(&ATTR_PROVIDER_OWNER_VAL));
        assert_eq!(provider.get(ATTR_PROVIDER_KEY), Some(&"img"));
        assert_eq!(provider.get(ATTR_VARIABLE_KEY), Some(&"API_KEY"));
        assert!(!provider.contains_key(ATTR_INSTANCE_KEY));
        let instance = Scope::instance("img").attributes(None);
        assert_eq!(instance.get(ATTR_OWNER_KEY), Some(&ATTR_OWNER_VAL));
        assert_eq!(instance.get(ATTR_INSTANCE_KEY), Some(&"img"));
        assert!(!instance.contains_key(ATTR_VARIABLE_KEY));
        assert_ne!(
            Scope::provider("img").label("API_KEY"),
            Scope::instance("img").label("API_KEY")
        );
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
