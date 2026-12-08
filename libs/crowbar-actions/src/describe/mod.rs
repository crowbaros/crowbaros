// SPDX-License-Identifier: MIT
//! Machine-readable action catalog served by `crowbar describe`.

mod apps_windows;
mod settings;
mod system;
#[cfg(test)]
mod tests;
mod vendor_apps;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Version of the `crowbar describe` JSON document schema.
pub const DESCRIPTION_SCHEMA_VERSION: u32 = 1;

/// Exhaustive registry of every OS action offered by `crowbar-actions`.
///
/// Every variant here must have an index in [`Self::index`], an entry in
/// [`Self::ALL`], a descriptor in [`descriptor_for`], and a handler in
/// [`crate::dispatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActionId {
    AppearanceGet,
    AppearanceSet,
    AppsList,
    AppsStart,
    InputGet,
    InputSet,
    PowerGet,
    PowerSet,
    PowerRestart,
    PowerOff,
    PowerSleep,
    SnapshotsList,
    SnapshotsCreate,
    SnapshotsRestore,
    SoftwareSearch,
    SoftwareShow,
    SoftwareInstall,
    SoftwareRemove,
    SoftwareUpdate,
    WindowsList,
    WorkspacesShow,
    WindowsMove,
    WindowsFocus,
    WindowsClose,
    ServicesList,
    ServicesShow,
    ServicesStart,
    ServicesStop,
    ServicesRestart,
    VendorAppsList,
    VendorAppsShow,
    VendorAppsSave,
    VendorAppsInstall,
    VendorAppsRemove,
    VendorAppsUpdate,
}

impl ActionId {
    /// Number of actions in [`ActionId`]; kept equal to the highest [`Self::index`] + 1.
    pub const COUNT: usize = 35;

    /// Every action offered by this crate, in canonical display order.
    pub const ALL: &'static [Self] = &[
        Self::AppearanceGet,
        Self::AppearanceSet,
        Self::AppsList,
        Self::AppsStart,
        Self::InputGet,
        Self::InputSet,
        Self::PowerGet,
        Self::PowerSet,
        Self::PowerRestart,
        Self::PowerOff,
        Self::PowerSleep,
        Self::SnapshotsList,
        Self::SnapshotsCreate,
        Self::SnapshotsRestore,
        Self::SoftwareSearch,
        Self::SoftwareShow,
        Self::SoftwareInstall,
        Self::SoftwareRemove,
        Self::SoftwareUpdate,
        Self::WindowsList,
        Self::WorkspacesShow,
        Self::WindowsMove,
        Self::WindowsFocus,
        Self::WindowsClose,
        Self::ServicesList,
        Self::ServicesShow,
        Self::ServicesStart,
        Self::ServicesStop,
        Self::ServicesRestart,
        Self::VendorAppsList,
        Self::VendorAppsShow,
        Self::VendorAppsSave,
        Self::VendorAppsInstall,
        Self::VendorAppsRemove,
        Self::VendorAppsUpdate,
    ];

    /// Exhaustive 0-based index for compile-time coverage checks against [`Self::ALL`].
    pub const fn index(self) -> usize {
        match self {
            Self::AppearanceGet => 0,
            Self::AppearanceSet => 1,
            Self::AppsList => 2,
            Self::AppsStart => 3,
            Self::InputGet => 4,
            Self::InputSet => 5,
            Self::PowerGet => 6,
            Self::PowerSet => 7,
            Self::PowerRestart => 8,
            Self::PowerOff => 9,
            Self::PowerSleep => 10,
            Self::SnapshotsList => 11,
            Self::SnapshotsCreate => 12,
            Self::SnapshotsRestore => 13,
            Self::SoftwareSearch => 14,
            Self::SoftwareShow => 15,
            Self::SoftwareInstall => 16,
            Self::SoftwareRemove => 17,
            Self::SoftwareUpdate => 18,
            Self::WindowsList => 19,
            Self::WorkspacesShow => 20,
            Self::WindowsMove => 21,
            Self::WindowsFocus => 22,
            Self::WindowsClose => 23,
            Self::ServicesList => 24,
            Self::ServicesShow => 25,
            Self::ServicesStart => 26,
            Self::ServicesStop => 27,
            Self::ServicesRestart => 28,
            Self::VendorAppsList => 29,
            Self::VendorAppsShow => 30,
            Self::VendorAppsSave => 31,
            Self::VendorAppsInstall => 32,
            Self::VendorAppsRemove => 33,
            Self::VendorAppsUpdate => 34,
        }
    }

    pub const fn thing(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::AppearanceSet => "appearance",
            Self::AppsList | Self::AppsStart => "apps",
            Self::InputGet | Self::InputSet => "input",
            Self::PowerGet | Self::PowerSet | Self::PowerRestart | Self::PowerOff | Self::PowerSleep => "power",
            Self::SnapshotsList | Self::SnapshotsCreate | Self::SnapshotsRestore => "snapshots",
            Self::SoftwareSearch
            | Self::SoftwareShow
            | Self::SoftwareInstall
            | Self::SoftwareRemove
            | Self::SoftwareUpdate => "software",
            Self::WindowsList | Self::WindowsMove | Self::WindowsFocus | Self::WindowsClose => "windows",
            Self::WorkspacesShow => "workspaces",
            Self::ServicesList
            | Self::ServicesShow
            | Self::ServicesStart
            | Self::ServicesStop
            | Self::ServicesRestart => "services",
            Self::VendorAppsList
            | Self::VendorAppsShow
            | Self::VendorAppsSave
            | Self::VendorAppsInstall
            | Self::VendorAppsRemove
            | Self::VendorAppsUpdate => "vendor-apps",
        }
    }

    pub const fn act(self) -> &'static str {
        match self {
            Self::AppearanceGet | Self::InputGet | Self::PowerGet => "get",
            Self::AppearanceSet | Self::InputSet | Self::PowerSet => "set",
            Self::AppsList | Self::SnapshotsList | Self::WindowsList | Self::ServicesList | Self::VendorAppsList => {
                "list"
            }
            Self::AppsStart | Self::ServicesStart => "start",
            Self::ServicesStop => "stop",
            Self::PowerRestart | Self::ServicesRestart => "restart",
            Self::PowerOff => "off",
            Self::PowerSleep => "sleep",
            Self::SnapshotsCreate => "create",
            Self::SnapshotsRestore => "restore",
            Self::SoftwareSearch => "search",
            Self::SoftwareShow | Self::WorkspacesShow | Self::ServicesShow | Self::VendorAppsShow => "show",
            Self::VendorAppsSave => "save",
            Self::SoftwareInstall | Self::VendorAppsInstall => "install",
            Self::SoftwareRemove | Self::VendorAppsRemove => "remove",
            Self::SoftwareUpdate | Self::VendorAppsUpdate => "update",
            Self::WindowsMove => "move",
            Self::WindowsFocus => "focus",
            Self::WindowsClose => "close",
        }
    }

    pub fn from_parts(thing: &str, act: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|id| id.thing() == thing && id.act() == act)
    }
}

const _: () = {
    assert!(ActionId::ALL.len() == ActionId::COUNT);
    let mut i = 0;
    while i < ActionId::COUNT {
        assert!(ActionId::ALL[i].index() == i);
        i += 1;
    }
};

/// Description of one OS action, with its two-word name, mutation/privilege
/// metadata, and JSON Schemas for its typed arguments and typed answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionDescriptor {
    pub thing: String,
    pub act: String,
    pub summary: String,
    pub description: String,
    pub mutates: bool,
    pub needs_root: bool,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl ActionDescriptor {
    /// The input fields that may hold a secret, such as a passphrase: those
    /// whose schema says `"writeOnly": true`. The person's interface never
    /// draws them back.
    pub fn secret_inputs(&self) -> Vec<&str> {
        self.input_schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, schema)| schema.get("writeOnly").and_then(Value::as_bool) == Some(true))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// Top-level document printed by `crowbar describe`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogDescription {
    pub schema_version: u32,
    pub actions: Vec<ActionDescriptor>,
}

pub(super) fn empty_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": false
    })
}

/// Returns the descriptor for a single [`ActionId`].
pub fn descriptor_for(id: ActionId) -> ActionDescriptor {
    match id {
        ActionId::AppearanceGet => settings::describe(id, settings::Action::AppearanceGet),
        ActionId::AppearanceSet => settings::describe(id, settings::Action::AppearanceSet),
        ActionId::InputGet => settings::describe(id, settings::Action::InputGet),
        ActionId::InputSet => settings::describe(id, settings::Action::InputSet),
        ActionId::PowerGet => settings::describe(id, settings::Action::PowerGet),
        ActionId::PowerSet => settings::describe(id, settings::Action::PowerSet),
        ActionId::AppsList => apps_windows::describe(id, apps_windows::Action::AppsList),
        ActionId::AppsStart => apps_windows::describe(id, apps_windows::Action::AppsStart),
        ActionId::WindowsList => apps_windows::describe(id, apps_windows::Action::WindowsList),
        ActionId::WorkspacesShow => apps_windows::describe(id, apps_windows::Action::WorkspacesShow),
        ActionId::WindowsMove => apps_windows::describe(id, apps_windows::Action::WindowsMove),
        ActionId::WindowsFocus => apps_windows::describe(id, apps_windows::Action::WindowsFocus),
        ActionId::WindowsClose => apps_windows::describe(id, apps_windows::Action::WindowsClose),
        ActionId::PowerRestart => system::describe(id, system::Action::PowerRestart),
        ActionId::PowerOff => system::describe(id, system::Action::PowerOff),
        ActionId::PowerSleep => system::describe(id, system::Action::PowerSleep),
        ActionId::SnapshotsList => system::describe(id, system::Action::SnapshotsList),
        ActionId::SnapshotsCreate => system::describe(id, system::Action::SnapshotsCreate),
        ActionId::SnapshotsRestore => system::describe(id, system::Action::SnapshotsRestore),
        ActionId::SoftwareSearch => system::describe(id, system::Action::SoftwareSearch),
        ActionId::SoftwareShow => system::describe(id, system::Action::SoftwareShow),
        ActionId::SoftwareInstall => system::describe(id, system::Action::SoftwareInstall),
        ActionId::SoftwareRemove => system::describe(id, system::Action::SoftwareRemove),
        ActionId::SoftwareUpdate => system::describe(id, system::Action::SoftwareUpdate),
        ActionId::ServicesList => system::describe(id, system::Action::ServicesList),
        ActionId::ServicesShow => system::describe(id, system::Action::ServicesShow),
        ActionId::ServicesStart => system::describe(id, system::Action::ServicesStart),
        ActionId::ServicesStop => system::describe(id, system::Action::ServicesStop),
        ActionId::ServicesRestart => system::describe(id, system::Action::ServicesRestart),
        ActionId::VendorAppsList => vendor_apps::describe(id, vendor_apps::Action::List),
        ActionId::VendorAppsShow => vendor_apps::describe(id, vendor_apps::Action::Show),
        ActionId::VendorAppsSave => vendor_apps::describe(id, vendor_apps::Action::Save),
        ActionId::VendorAppsInstall => vendor_apps::describe(id, vendor_apps::Action::Install),
        ActionId::VendorAppsRemove => vendor_apps::describe(id, vendor_apps::Action::Remove),
        ActionId::VendorAppsUpdate => vendor_apps::describe(id, vendor_apps::Action::Update),
    }
}

/// Returns the full machine-readable catalog for `crowbar describe`.
pub fn describe() -> CatalogDescription {
    CatalogDescription {
        schema_version: DESCRIPTION_SCHEMA_VERSION,
        actions: ActionId::ALL.iter().copied().map(descriptor_for).collect(),
    }
}
