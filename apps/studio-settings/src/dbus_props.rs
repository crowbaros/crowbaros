// SPDX-License-Identifier: MIT
//! Shared D-Bus `ObjectManager` property extraction and service-absence helpers
//! used by `network.rs` (iwd) and `bluetooth.rs` (BlueZ).

use std::collections::HashMap;
use zbus::blocking::{Connection, Proxy};
use zvariant::{OwnedObjectPath, OwnedValue, Value};

pub type PropMap = HashMap<String, OwnedValue>;
pub type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, PropMap>>;

pub fn get_string(props: &PropMap, key: &str) -> Option<String> {
    let value = props.get(key)?;
    <&str>::try_from(value).ok().map(str::to_string)
}

pub fn get_bool(props: &PropMap, key: &str) -> Option<bool> {
    let value = props.get(key)?;
    bool::try_from(value).ok()
}

pub fn get_i16(props: &PropMap, key: &str) -> Option<i16> {
    let value = props.get(key)?;
    i16::try_from(value).ok()
}

pub fn get_u8(props: &PropMap, key: &str) -> Option<u8> {
    let value = props.get(key)?;
    u8::try_from(value).ok()
}

pub fn get_object_path(props: &PropMap, key: &str) -> Option<String> {
    let value = props.get(key)?;
    match &**value {
        Value::ObjectPath(p) => Some(p.as_str().to_string()),
        _ => None,
    }
}

pub fn is_service_missing(err: &zbus::Error) -> bool {
    let text = err.to_string();
    text.contains("ServiceUnknown")
        || text.contains("NameHasNoOwner")
        || text.contains("No such file or directory")
}

pub fn fetch_managed_objects(conn: &Connection, dest: &str) -> Result<ManagedObjects, zbus::Error> {
    let proxy = Proxy::new(conn, dest, "/", "org.freedesktop.DBus.ObjectManager")?;
    proxy.call("GetManagedObjects", &())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zvariant::ObjectPath;

    #[test]
    fn extracts_typed_dbus_properties_and_ignores_mismatched_types() {
        let mut props: PropMap = HashMap::new();
        props.insert("Name".into(), Value::from("wlan0").try_to_owned().unwrap());
        props.insert("Powered".into(), Value::from(true).try_to_owned().unwrap());
        props.insert("RSSI".into(), Value::from(-55i16).try_to_owned().unwrap());
        props.insert("Percentage".into(), Value::from(82u8).try_to_owned().unwrap());
        props.insert(
            "Adapter".into(),
            Value::from(ObjectPath::try_from("/org/bluez/hci0").unwrap())
                .try_to_owned()
                .unwrap(),
        );

        assert_eq!(get_string(&props, "Name").as_deref(), Some("wlan0"));
        assert_eq!(get_bool(&props, "Powered"), Some(true));
        assert_eq!(get_i16(&props, "RSSI"), Some(-55));
        assert_eq!(get_u8(&props, "Percentage"), Some(82));
        assert_eq!(
            get_object_path(&props, "Adapter").as_deref(),
            Some("/org/bluez/hci0")
        );

        // Wrong type or missing key returns None safely.
        assert_eq!(get_string(&props, "Powered"), None);
        assert_eq!(get_bool(&props, "Name"), None);
        assert_eq!(get_object_path(&props, "Missing"), None);
    }
}
