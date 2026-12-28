use super::*;
use crate::appearance::export::ThemeExportArgs;
use crate::appearance::install::{ThemeDownloadArgs, ThemeInstallArgs, ThemeUpdateArgs};
use crate::appearance::library::{
    ThemeArtworkArgs, ThemeCreateArgs, ThemeEditArgs, ThemeIdArgs, ThemeVersionArgs, marketplace::MarketplaceArgs,
};
use crate::appearance::{
    AppearanceChange, AppearanceGetArgs, AppearanceResetArgs, AppearanceSetArgs, AppearanceSyncArgs,
    AppearanceUndoArgs, ThemeApplyArgs, ThemeCancelArgs, ThemeFavoriteArgs, ThemeListArgs, ThemePreviewArgs,
    WallpaperAddArgs, WallpaperAdjustArgs, WallpaperFollowArgs, WallpaperListArgs, WallpaperNextArgs, WallpaperPinArgs,
    WallpaperRemoveArgs, WallpaperSetArgs,
};
use crate::apps::{AppsListArgs, AppsStartArgs};
use crate::bluetooth::{BluetoothDeviceArgs, BluetoothGetArgs, BluetoothScanArgs, BluetoothSetArgs};
use crate::default_apps::{DefaultAppsGetArgs, DefaultAppsSetArgs};
use crate::diagnostics::CoreNameArgs;
use crate::displays::{DisplayTrialArgs, DisplaysConfigureArgs, DisplaysListArgs};
use crate::git::GitCloneArgs;
use crate::idle_art::{IdleArtDisableArgs, IdleArtGetArgs, IdleArtSetArgs};
use crate::input::{InputGetArgs, InputSetArgs};
use crate::network::{
    NetworkConnectArgs, NetworkDisconnectArgs, NetworkForgetArgs, NetworkGetArgs, NetworkScanArgs, NetworkSetArgs,
};
use crate::packs::{FontsAddArgs, FontsRemoveArgs, PackArgs, PacksListArgs};
use crate::power::{PowerActArgs, PowerGetArgs, PowerSetArgs};
use crate::services::{ServiceNameArgs, ServicesListArgs};
use crate::snapshots::{SnapshotLabelArgs, SnapshotsListArgs};
use crate::software::updates::{SoftwareCheckArgs, SoftwareProgressArgs, SoftwareUpdateEverythingArgs};
use crate::software::{
    SoftwareInstallArgs, SoftwareRemoveArgs, SoftwareSearchArgs, SoftwareShowArgs, SoftwareUpdateArgs,
};
use crate::sound::{SoundGetArgs, SoundSetArgs};
use crate::spelling::{SpellingGetArgs, SpellingSetArgs, SpellingWordArgs};
use crate::theme::ThemeValidateArgs;
use crate::time_format::{TimeFormatChoice, TimeFormatGetArgs};
use crate::transfer::{TransferDevicesArgs, TransferSendArgs, TransferSetArgs, TransferStatusArgs};
use crate::vendor_apps::{
    VendorAppSaveArgs, VendorAppsAddWebsiteArgs, VendorAppsCheckArgs, VendorAppsDiscardArgs, VendorAppsInstallArgs,
    VendorAppsListArgs, VendorAppsNextArgs, VendorAppsRemoveArgs, VendorAppsShowArgs, VendorAppsUpdateArgs,
};
use crate::windows::placement::{PlacementCaptureArgs, PlacementGetArgs, PlacementResetArgs, PlacementSetArgs};
use crate::windows::{
    WindowsCloseArgs, WindowsFocusRequest, WindowsListArgs, WindowsMinimizeArgs, WindowsMoveRequest,
    WindowsUnminimizeArgs, WorkspacesShowRequest,
};
use serde::de::DeserializeOwned;
use serde_json::Map;

const UNDECLARED: &str = "not_in_the_schema";

struct ArgsType {
    name: &'static str,
    decode: fn(Value) -> Result<(), String>,
}

fn args_type<T: DeserializeOwned>() -> ArgsType {
    ArgsType {
        name: std::any::type_name::<T>().rsplit("::").next().unwrap_or_default(),
        decode: |args| serde_json::from_value::<T>(args).map(drop).map_err(|e| e.to_string()),
    }
}

fn args_type_of(id: ActionId) -> ArgsType {
    match id {
        ActionId::AppearanceGet => args_type::<AppearanceGetArgs>(),
        ActionId::AppearanceReset => args_type::<AppearanceResetArgs>(),
        ActionId::AppearanceSet => args_type::<AppearanceSetArgs>(),
        ActionId::AppearanceUndo => args_type::<AppearanceUndoArgs>(),
        ActionId::AppsList => args_type::<AppsListArgs>(),
        ActionId::DefaultAppsGet => args_type::<DefaultAppsGetArgs>(),
        ActionId::DefaultAppsSet => args_type::<DefaultAppsSetArgs>(),
        ActionId::AppsStart => args_type::<AppsStartArgs>(),
        ActionId::AppsOpenFolder => args_type::<crate::apps::OpenFolderArgs>(),
        ActionId::TransferStatus => args_type::<TransferStatusArgs>(),
        ActionId::TransferSet => args_type::<TransferSetArgs>(),
        ActionId::TransferDevices => args_type::<TransferDevicesArgs>(),
        ActionId::TransferSend => args_type::<TransferSendArgs>(),
        ActionId::ViewerInfo => args_type::<crate::viewer::InfoArgs>(),
        ActionId::ViewerFrame => args_type::<crate::viewer::FrameArgs>(),
        ActionId::ViewerPage => args_type::<crate::viewer::PageArgs>(),
        ActionId::ViewerText => args_type::<crate::viewer::TextArgs>(),
        ActionId::ViewerOpen => args_type::<crate::viewer::OpenArgs>(),
        ActionId::ViewerCompare => args_type::<crate::viewer::CompareArgs>(),
        ActionId::ViewerJump => args_type::<crate::viewer::JumpArgs>(),
        ActionId::GitClone => args_type::<GitCloneArgs>(),
        ActionId::SpellingGet => args_type::<SpellingGetArgs>(),
        ActionId::SpellingSet => args_type::<SpellingSetArgs>(),
        ActionId::SpellingAdd | ActionId::SpellingRemove => args_type::<SpellingWordArgs>(),
        ActionId::TimeFormatGet => args_type::<TimeFormatGetArgs>(),
        ActionId::TimeFormatSet => args_type::<TimeFormatChoice>(),
        ActionId::InputGet => args_type::<InputGetArgs>(),
        ActionId::InputSet => args_type::<InputSetArgs>(),
        ActionId::SoundGet => args_type::<SoundGetArgs>(),
        ActionId::SoundSet => args_type::<SoundSetArgs>(),
        ActionId::BluetoothGet => args_type::<BluetoothGetArgs>(),
        ActionId::BluetoothSet => args_type::<BluetoothSetArgs>(),
        ActionId::BluetoothScan => args_type::<BluetoothScanArgs>(),
        ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => args_type::<BluetoothDeviceArgs>(),
        ActionId::NetworkGet => args_type::<NetworkGetArgs>(),
        ActionId::NetworkSet => args_type::<NetworkSetArgs>(),
        ActionId::NetworkScan => args_type::<NetworkScanArgs>(),
        ActionId::NetworkConnect => args_type::<NetworkConnectArgs>(),
        ActionId::NetworkDisconnect => args_type::<NetworkDisconnectArgs>(),
        ActionId::NetworkForget => args_type::<NetworkForgetArgs>(),
        ActionId::DisplaysList => args_type::<DisplaysListArgs>(),
        ActionId::DisplaysConfigure => args_type::<DisplaysConfigureArgs>(),
        ActionId::DisplaysKeep | ActionId::DisplaysRevert => args_type::<DisplayTrialArgs>(),
        ActionId::RemoteEnable => args_type::<crate::remote::RemoteEnableArgs>(),
        ActionId::RemoteDisable => args_type::<crate::remote::RemoteArgs>(),
        ActionId::RemoteStatus => args_type::<crate::remote::RemoteArgs>(),
        ActionId::RemotePair => args_type::<crate::remote::RemotePairArgs>(),
        ActionId::RemoteDevices => args_type::<crate::remote::RemoteArgs>(),
        ActionId::RemoteRevoke => args_type::<crate::remote::RemoteRevokeArgs>(),
        ActionId::RemoteName => args_type::<crate::remote::RemoteNameArgs>(),
        ActionId::RecordStart => args_type::<crate::record::RecordStartArgs>(),
        ActionId::RecordStop => args_type::<crate::record::RecordStopArgs>(),
        ActionId::RecordStatus => args_type::<crate::record::RecordStatusArgs>(),
        ActionId::RecordPause => args_type::<crate::record::RecordPauseArgs>(),
        ActionId::RecordResume => args_type::<crate::record::RecordResumeArgs>(),
        ActionId::RecordDiscard => args_type::<crate::record::RecordDiscardArgs>(),
        ActionId::SystemCopyCreate => args_type::<crate::system_copy::SystemCopyCreateArgs>(),
        ActionId::SystemCopyList => args_type::<crate::system_copy::SystemCopyListArgs>(),
        ActionId::SystemCopyRun => args_type::<crate::system_copy::SystemCopyRunArgs>(),
        ActionId::SystemCopyChanges => args_type::<crate::system_copy::SystemCopyChangesArgs>(),
        ActionId::SystemCopyDiscard => args_type::<crate::system_copy::SystemCopyDiscardArgs>(),
        ActionId::SystemCopyApply => args_type::<crate::system_copy::SystemCopyApplyArgs>(),
        ActionId::SystemCopyUndo => args_type::<crate::system_copy::SystemCopyUndoArgs>(),
        ActionId::SystemCopyApplied => args_type::<crate::system_copy::SystemCopyAppliedArgs>(),
        ActionId::TimeZoneGet => args_type::<crate::time_zone::TimeZoneGetArgs>(),
        ActionId::TimeZoneList => args_type::<crate::time_zone::TimeZoneListArgs>(),
        ActionId::TimeZoneSet => args_type::<crate::time_zone::TimeZoneSetArgs>(),
        ActionId::ClockStatus => args_type::<crate::time_zone::ClockStatusArgs>(),
        ActionId::ZoneSuggestionsGet => args_type::<crate::zone_suggestions::ZoneSuggestionsGetArgs>(),
        ActionId::ZoneSuggestionsSet => args_type::<crate::zone_suggestions::ZoneSuggestionsSetArgs>(),
        ActionId::PowerGet => args_type::<PowerGetArgs>(),
        ActionId::PowerSet => args_type::<PowerSetArgs>(),
        ActionId::PowerLock => args_type::<crate::power::PowerLockArgs>(),
        ActionId::IdleArtGet => args_type::<IdleArtGetArgs>(),
        ActionId::IdleArtSet => args_type::<IdleArtSetArgs>(),
        ActionId::IdleArtDisable => args_type::<IdleArtDisableArgs>(),
        ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => args_type::<PowerActArgs>(),
        ActionId::SnapshotsList => args_type::<SnapshotsListArgs>(),
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => args_type::<SnapshotLabelArgs>(),
        ActionId::SoftwareSearch => args_type::<SoftwareSearchArgs>(),
        ActionId::SoftwareShow => args_type::<SoftwareShowArgs>(),
        ActionId::SoftwareInstall => args_type::<SoftwareInstallArgs>(),
        ActionId::SoftwareRemove => args_type::<SoftwareRemoveArgs>(),
        ActionId::SoftwareUpdate => args_type::<SoftwareUpdateArgs>(),
        ActionId::SoftwareCheck => args_type::<SoftwareCheckArgs>(),
        ActionId::SoftwareUpdateEverything => args_type::<SoftwareUpdateEverythingArgs>(),
        ActionId::SoftwareProgress => args_type::<SoftwareProgressArgs>(),
        ActionId::WindowsList => args_type::<WindowsListArgs>(),
        ActionId::WorkspacesShow => args_type::<WorkspacesShowRequest>(),
        ActionId::WindowsMove => args_type::<WindowsMoveRequest>(),
        ActionId::WindowsFocus => args_type::<WindowsFocusRequest>(),
        ActionId::WindowsClose => args_type::<WindowsCloseArgs>(),
        ActionId::WindowsMinimize => args_type::<WindowsMinimizeArgs>(),
        ActionId::WindowsUnminimize => args_type::<WindowsUnminimizeArgs>(),
        ActionId::WindowsPlacementGet => args_type::<PlacementGetArgs>(),
        ActionId::WindowsPlacementSet => args_type::<PlacementSetArgs>(),
        ActionId::WindowsPlacementCapture => args_type::<PlacementCaptureArgs>(),
        ActionId::WindowsPlacementReset => args_type::<PlacementResetArgs>(),
        ActionId::ServicesList => args_type::<ServicesListArgs>(),
        ActionId::ServicesShow
        | ActionId::ServicesStart
        | ActionId::ServicesStop
        | ActionId::ServicesRestart
        | ActionId::ServicesEnable
        | ActionId::ServicesDisable => args_type::<ServiceNameArgs>(),
        ActionId::VendorAppsList => args_type::<VendorAppsListArgs>(),
        ActionId::VendorAppsShow => args_type::<VendorAppsShowArgs>(),
        ActionId::VendorAppsSave => args_type::<VendorAppSaveArgs>(),
        ActionId::VendorAppsInstall => args_type::<VendorAppsInstallArgs>(),
        ActionId::VendorAppsRemove => args_type::<VendorAppsRemoveArgs>(),
        ActionId::VendorAppsUpdate => args_type::<VendorAppsUpdateArgs>(),
        ActionId::VendorAppsCheck => args_type::<VendorAppsCheckArgs>(),
        ActionId::VendorAppsDiscard => args_type::<VendorAppsDiscardArgs>(),
        ActionId::VendorAppsAddWebsite => args_type::<VendorAppsAddWebsiteArgs>(),
        ActionId::VendorAppsNext => args_type::<VendorAppsNextArgs>(),
        ActionId::DiagnosticsCore => args_type::<CoreNameArgs>(),
        ActionId::ThemeValidate => args_type::<ThemeValidateArgs>(),
        ActionId::AppearanceSync => args_type::<AppearanceSyncArgs>(),
        ActionId::ThemeList => args_type::<ThemeListArgs>(),
        ActionId::ThemeShow | ActionId::ThemeRestore => args_type::<ThemeIdArgs>(),
        ActionId::ThemeReset | ActionId::ThemeDelete => args_type::<ThemeVersionArgs>(),
        ActionId::ThemeCreate => args_type::<ThemeCreateArgs>(),
        ActionId::ThemeEdit => args_type::<ThemeEditArgs>(),
        ActionId::ThemeExport => args_type::<ThemeExportArgs>(),
        ActionId::ThemeInstall => args_type::<ThemeInstallArgs>(),
        ActionId::ThemeDownload => args_type::<ThemeDownloadArgs>(),
        ActionId::FontsList | ActionId::IconPacksList => args_type::<PacksListArgs>(),
        ActionId::FontsInstall | ActionId::IconPacksInstall | ActionId::IconPacksRemove => args_type::<PackArgs>(),
        ActionId::FontsAdd => args_type::<FontsAddArgs>(),
        ActionId::FontsRemove => args_type::<FontsRemoveArgs>(),
        ActionId::ThemeUpdate => args_type::<ThemeUpdateArgs>(),
        ActionId::ThemeArtwork => args_type::<ThemeArtworkArgs>(),
        ActionId::ThemeFavorite => args_type::<ThemeFavoriteArgs>(),
        ActionId::ThemeMarketplace => args_type::<MarketplaceArgs>(),
        ActionId::ThemeApply => args_type::<ThemeApplyArgs>(),
        ActionId::ThemePreview => args_type::<ThemePreviewArgs>(),
        ActionId::ThemeCancel => args_type::<ThemeCancelArgs>(),
        ActionId::WallpaperSet => args_type::<WallpaperSetArgs>(),
        ActionId::WallpaperNext => args_type::<WallpaperNextArgs>(),
        ActionId::WallpaperPin => args_type::<WallpaperPinArgs>(),
        ActionId::WallpaperFollow => args_type::<WallpaperFollowArgs>(),
        ActionId::WallpaperList => args_type::<WallpaperListArgs>(),
        ActionId::WallpaperAdd => args_type::<WallpaperAddArgs>(),
        ActionId::WallpaperRemove => args_type::<WallpaperRemoveArgs>(),
        ActionId::WallpaperAdjust => args_type::<WallpaperAdjustArgs>(),
    }
}

fn type_dispatch_decodes_into(id: ActionId) -> &'static str {
    let source = include_str!("../dispatch/mod.rs");
    let (_, arms) = source
        .split_once("let value = match id {")
        .expect("dispatch matches on the action");
    let (arms, _) = arms
        .split_once("\n    };\n")
        .expect("dispatch's match on the action ends");
    let variant = format!("{id:?}");
    let arm = arms
        .split("\n        ActionId::")
        .find(|arm| {
            arm.split_once(" => {").is_some_and(|(names, _)| {
                names
                    .split('|')
                    .any(|name| name.trim().trim_start_matches("ActionId::") == variant)
            })
        })
        .unwrap_or_else(|| panic!("dispatch has no arm for {variant}"));
    let decoded: Vec<&str> = arm
        .match_indices(" = serde_json::from_value(args)")
        .map(|(end, _)| arm[..end].rsplit_once(": ").map_or("", |(_, name)| name))
        .collect();
    assert_eq!(
        decoded.len(),
        1,
        "dispatch decodes the arguments of {variant} once, into one type"
    );
    decoded[0]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fill {
    Required,
    Every,
}

fn keywords<'a>(schema: &'a Value, at: &str, read: &[&str]) -> &'a Map<String, Value> {
    let map = schema
        .as_object()
        .unwrap_or_else(|| panic!("{at}: a schema is an object, not {schema}"));
    for key in map.keys() {
        assert!(
            key == "description" || read.contains(&key.as_str()),
            "{at}: this test reads no `{key}` here, so teach it the keyword before a schema uses it"
        );
    }
    map
}

fn count(map: &Map<String, Value>, key: &str, at: &str) -> Option<usize> {
    map.get(key).map(|value| {
        value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or_else(|| panic!("{at}: `{key}` is a count, not {value}"))
    })
}

fn child(at: &str, name: &str) -> String {
    if at.is_empty() {
        name.to_string()
    } else {
        format!("{at}.{name}")
    }
}

fn properties<'a>(map: &'a Map<String, Value>, at: &str) -> Vec<(&'a str, &'a Value)> {
    map.get("properties").map_or_else(Vec::new, |properties| {
        properties
            .as_object()
            .unwrap_or_else(|| panic!("{at}: `properties` is an object"))
            .iter()
            .map(|(name, schema)| (name.as_str(), schema))
            .collect()
    })
}

fn required<'a>(map: &'a Map<String, Value>, at: &str) -> Vec<&'a str> {
    let declared = properties(map, at);
    map.get("required").map_or_else(Vec::new, |required| {
        required
            .as_array()
            .unwrap_or_else(|| panic!("{at}: `required` is an array"))
            .iter()
            .map(|name| {
                let name = name
                    .as_str()
                    .unwrap_or_else(|| panic!("{at}: `required` names properties"));
                assert!(
                    declared.iter().any(|(declared, _)| *declared == name),
                    "{at}: `required` names `{name}`, which `properties` does not declare"
                );
                name
            })
            .collect()
    })
}

fn shortest_match(pattern: &str, at: &str) -> String {
    let anchored = pattern
        .strip_prefix('^')
        .unwrap_or_else(|| panic!("{at}: this test writes a string only for a pattern anchored at the start"));
    let body = anchored.strip_suffix('$').unwrap_or(anchored);
    let required = body
        .strip_suffix(")?")
        .and_then(|group| group.rsplit_once('('))
        .map_or(body, |(prefix, _)| prefix);
    let mut chars = required.chars().peekable();
    let mut text = String::new();
    while let Some(c) = chars.next() {
        let one = if c == '[' {
            let first = chars.next().unwrap_or_default();
            assert!(
                chars.by_ref().any(|c| c == ']'),
                "{at}: a character class in {pattern:?} never ends"
            );
            first
        } else {
            c
        };
        assert!(
            one.is_ascii_alphanumeric() || matches!(one, '/' | '#' | '-' | ':') || (c == '[' && one == '.'),
            "{at}: this test cannot write a string for `{one}` in the pattern {pattern:?}"
        );
        let least = match chars.peek().copied() {
            Some('*') => {
                chars.next();
                0
            }
            Some('+') => {
                chars.next();
                1
            }
            Some('{') => {
                chars.next();
                let bounds: String = chars.by_ref().take_while(|c| *c != '}').collect();
                bounds
                    .split(',')
                    .next()
                    .and_then(|least| least.parse().ok())
                    .unwrap_or_else(|| panic!("{at}: this test cannot read the repeat in {pattern:?}"))
            }
            _ => 1,
        };
        text.extend(std::iter::repeat_n(one, least));
    }
    text
}

fn stand_in(id: ActionId, at: &str, fill: Fill) -> Option<Value> {
    match (id, at, fill) {
        (ActionId::VendorAppsSave, CHECKSUM_AT, Fill::Required) => Some(json!({ "source": "github-digest" })),
        (ActionId::VendorAppsSave, CHECKSUM_AT, Fill::Every) => {
            Some(json!({ "source": "manifest", "file": "a", "field": "a" }))
        }
        _ => None,
    }
}

fn decoded_and_not_declared(id: ActionId, at: &str) -> &'static [&'static str] {
    match (id, at) {
        (ActionId::VendorAppsSave, "recipe") => &["next", "system", "void", "web"],
        (ActionId::VendorAppsSave, "recipe.app") => &["plate", "thread"],
        (ActionId::VendorAppsSave, "recipe.origin") => &["api", "packages"],
        (ActionId::VendorAppsSave, "recipe.root") => &["install", "remove"],
        _ => &[],
    }
}

fn value_for(id: ActionId, schema: &Value, fill: Fill, at: &str) -> Value {
    if let Some(value) = stand_in(id, at, fill) {
        return value;
    }
    if let Some(alternatives) = schema.get("oneOf") {
        keywords(schema, at, &["oneOf"]);
        let first = alternatives
            .get(0)
            .unwrap_or_else(|| panic!("{at}: `oneOf` gives at least one schema"));
        return value_for(id, first, fill, at);
    }
    if let Some(values) = schema.get("enum") {
        keywords(schema, at, &["type", "enum"]);
        return values
            .get(0)
            .cloned()
            .unwrap_or_else(|| panic!("{at}: `enum` gives at least one value"));
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("boolean") => {
            keywords(schema, at, &["type"]);
            json!(true)
        }
        Some("integer") => {
            let map = keywords(schema, at, &["type", "minimum", "maximum"]);
            let least = map.get("minimum").and_then(Value::as_i64);
            let most = map.get("maximum").and_then(Value::as_i64);
            json!(least.unwrap_or_else(|| most.unwrap_or(0).min(0)))
        }
        Some("string") => {
            let map = keywords(schema, at, &["type", "minLength", "maxLength", "pattern", "writeOnly"]);
            assert!(map.get("writeOnly").is_none_or(Value::is_boolean));
            let least = count(map, "minLength", at).unwrap_or(0);
            let text = match map.get("pattern") {
                Some(pattern) => shortest_match(
                    pattern
                        .as_str()
                        .unwrap_or_else(|| panic!("{at}: `pattern` is a string")),
                    at,
                ),
                None => "a".repeat(least),
            };
            assert!(
                text.len() >= least && count(map, "maxLength", at).is_none_or(|most| text.len() <= most),
                "{at}: no string this test can write fits both the pattern and the lengths"
            );
            json!(text)
        }
        Some("array") => {
            let map = keywords(schema, at, &["type", "items", "minItems", "maxItems"]);
            let least = count(map, "minItems", at).unwrap_or(0);
            let items = match (fill, map.get("items")) {
                (Fill::Every, Some(_)) => least.max(1),
                _ => least,
            };
            assert!(
                count(map, "maxItems", at).is_none_or(|most| items <= most),
                "{at}: `maxItems` is below `minItems`"
            );
            let item = map
                .get("items")
                .map_or(Value::Null, |item| value_for(id, item, fill, &format!("{at}[]")));
            json!(vec![item; items])
        }
        Some("object") => {
            let map = keywords(
                schema,
                at,
                &[
                    "type",
                    "properties",
                    "required",
                    "additionalProperties",
                    "minProperties",
                    "maxProperties",
                ],
            );
            let required = required(map, at);
            let mut object = Map::new();
            for (name, property) in properties(map, at) {
                if fill == Fill::Every || required.contains(&name) {
                    object.insert(name.to_string(), value_for(id, property, fill, &child(at, name)));
                }
            }
            if fill == Fill::Every
                && let Some(others) = map.get("additionalProperties").filter(|v| v.is_object())
            {
                object.insert("any".to_string(), value_for(id, others, fill, &child(at, "*")));
            }
            if !at.is_empty()
                && let Some(least) = count(map, "minProperties", at)
            {
                for (name, property) in properties(map, at) {
                    if object.len() >= least {
                        break;
                    }
                    object
                        .entry(name)
                        .or_insert_with(|| value_for(id, property, fill, &child(at, name)));
                }
                assert!(
                    object.len() >= least,
                    "{at}: too few declared properties for `minProperties`"
                );
            }
            Value::Object(object)
        }
        other => panic!("{at}: this test cannot write a value of type {other:?}"),
    }
}

fn smallest_objects(id: ActionId, schema: &Value) -> Vec<Value> {
    let smallest = value_for(id, schema, Fill::Required, "");
    let map = keywords(
        schema,
        "",
        &[
            "type",
            "properties",
            "required",
            "additionalProperties",
            "minProperties",
            "maxProperties",
        ],
    );
    let held = smallest.as_object().map_or(0, Map::len);
    if let Some(most) = count(map, "maxProperties", "") {
        assert!(held <= most, "more required properties than allowed");
        assert_eq!(most, 1);
        assert_eq!(held, 0);
        assert_eq!(count(map, "minProperties", "").unwrap_or(0), 0);
        let mut inputs = vec![smallest];
        for (name, schema) in properties(map, "") {
            inputs.push(json!({(name): value_for(id, schema, Fill::Required, name)}));
        }
        return inputs;
    }
    match count(map, "minProperties", "").unwrap_or(0) {
        least if least <= held => vec![smallest],
        least if least == held + 1 => properties(map, "")
            .into_iter()
            .filter(|(name, _)| smallest.get(name).is_none())
            .map(|(name, property)| {
                let mut one_more = smallest.clone();
                one_more[name] = value_for(id, property, Fill::Required, name);
                one_more
            })
            .collect(),
        least => panic!("this test cannot yet choose {least} properties to add to the {held} required"),
    }
}

struct Place<'a> {
    at: String,
    pointer: String,
    schema: &'a Value,
}

fn places<'a>(id: ActionId, schema: &'a Value, at: &str, pointer: &str, found: &mut Vec<Place<'a>>) {
    if stand_in(id, at, Fill::Every).is_some() {
        return;
    }
    found.push(Place {
        at: at.to_string(),
        pointer: pointer.to_string(),
        schema,
    });
    if schema.get("oneOf").is_some() {
        return;
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("array") => {
            if let Some(item) = schema.get("items") {
                places(id, item, &format!("{at}[]"), &format!("{pointer}/0"), found);
            }
        }
        Some("object") => {
            if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
                for (name, property) in properties {
                    places(id, property, &child(at, name), &format!("{pointer}/{name}"), found);
                }
            }
            if let Some(others) = schema.get("additionalProperties").filter(|v| v.is_object()) {
                places(id, others, &child(at, "*"), &format!("{pointer}/any"), found);
            }
        }
        _ => {}
    }
}

fn other_values(id: ActionId, place: &Place<'_>) -> Vec<Value> {
    let schema = place.schema;
    if let Some(alternatives) = schema.get("oneOf").and_then(Value::as_array) {
        return alternatives
            .iter()
            .map(|alternative| value_for(id, alternative, Fill::Every, &place.at))
            .collect();
    }
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        return values.clone();
    }
    match schema.get("type").and_then(Value::as_str) {
        Some("boolean") => vec![json!(true), json!(false)],
        Some("integer") => ["minimum", "maximum"]
            .iter()
            .filter_map(|bound| schema.get(bound).cloned())
            .collect(),
        _ => Vec::new(),
    }
}

fn put(whole: &Value, pointer: &str, change: impl FnOnce(&mut Value)) -> Value {
    let mut changed = whole.clone();
    change(
        changed
            .pointer_mut(pointer)
            .unwrap_or_else(|| panic!("nothing at {pointer} in {whole}")),
    );
    changed
}

#[test]
fn this_test_decodes_each_actions_arguments_into_the_type_dispatch_decodes_them_into() {
    for &id in ActionId::ALL {
        assert_eq!(
            args_type_of(id).name,
            type_dispatch_decodes_into(id),
            "{} {}",
            id.thing(),
            id.act()
        );
    }
}

#[test]
fn the_revision_guard_needs_a_setting_in_the_discovered_input() {
    let id = ActionId::AppearanceSet;
    let schema = descriptor_for(id).input_schema;
    assert_eq!(schema["type"], "object");
    for keyword in ["anyOf", "allOf", "oneOf"] {
        assert!(schema.get(keyword).is_none(), "tool input has top-level {keyword}");
    }
    assert_eq!(schema["minProperties"], 1);
    assert!(
        schema["properties"]["expected_revision"]["description"]
            .as_str()
            .unwrap()
            .contains("Include a setting to change")
    );
    for mut args in smallest_objects(id, &schema) {
        assert_eq!(args.as_object().unwrap().len(), 1);
        let guard_only = args.get("expected_revision").is_some();
        args["expected_revision"] = json!(0);
        let edit: AppearanceSetArgs = serde_json::from_value(args.clone()).unwrap();
        assert_eq!(AppearanceChange::from(edit).is_empty(), guard_only, "{args}");
    }
}

#[test]
fn every_action_decodes_what_its_input_schema_allows_and_refuses_a_property_the_schema_does_not_declare() {
    for &id in ActionId::ALL {
        let action = format!("{} {}", id.thing(), id.act());
        let schema = descriptor_for(id).input_schema;
        let decode = args_type_of(id).decode;
        let accepted = |what: &str, args: &Value| {
            if let Err(refusal) = decode(args.clone()) {
                panic!("{action}: the input schema allows {what}, and decoding refuses it: {refusal}\n{args}");
            }
        };

        for args in smallest_objects(id, &schema) {
            accepted("its smallest object", &args);
        }
        let every = value_for(id, &schema, Fill::Every, "");
        accepted("an object with every property", &every);

        let mut found = Vec::new();
        places(id, &schema, "", "", &mut found);
        for place in &found {
            let at = if place.at.is_empty() {
                "the arguments"
            } else {
                &place.at
            };
            for value in other_values(id, place) {
                let args = put(&every, &place.pointer, |slot| *slot = value.clone());
                accepted(&format!("{value} at {at}"), &args);
            }
            if place.schema.get("type").and_then(Value::as_str) != Some("object") {
                continue;
            }
            let args = put(&every, &place.pointer, |object| {
                object[UNDECLARED] = json!(true);
            });
            match place.schema.get("additionalProperties") {
                Some(Value::Bool(false)) => match decode(args.clone()) {
                    Ok(()) => panic!(
                        "{action}: the input schema allows no property but those it declares at {at}, \
                         and decoding accepts one\n{args}"
                    ),
                    Err(refusal) => {
                        let mut named = refusal.split('`').skip(1).step_by(2);
                        assert_eq!(
                            named.next(),
                            Some(UNDECLARED),
                            "{action}: decoding refuses an undeclared property at {at} for another reason: {refusal}"
                        );
                        let mut decoded: Vec<&str> = named.collect();
                        decoded.sort_unstable();
                        let undeclared = decoded_and_not_declared(id, &place.at);
                        let mut declared: Vec<&str> = place
                            .schema
                            .get("properties")
                            .and_then(Value::as_object)
                            .map_or_else(Vec::new, |properties| properties.keys().map(String::as_str).collect());
                        assert!(
                            undeclared.iter().all(|name| !declared.contains(name)),
                            "{action}: the input schema declares {undeclared:?} at {at} after all"
                        );
                        declared.extend(undeclared);
                        declared.sort_unstable();
                        assert_eq!(
                            decoded, declared,
                            "{action}: the properties decoding takes at {at}, and those the input schema declares"
                        );
                    }
                },
                None => accepted(&format!("an undeclared property at {at}"), &args),
                Some(_) => {}
            }
        }
    }
}

const CHECKSUM_AT: &str = "recipe.checksum";

const WHAT_DECODING_TAKES_BESIDE_A_CHECKSUMS_SOURCE: &[(&str, &[&str])] = &[
    ("github-digest", &[]),
    ("sums", &["file"]),
    ("manifest", &["file", "field"]),
    ("apt", &[]),
    ("manifests", &[]),
];

#[test]
fn a_recipes_checksum_schema_allows_file_and_field_beside_every_source_and_decoding_takes_each_source_with_its_own() {
    let id = ActionId::VendorAppsSave;
    let schema = descriptor_for(id).input_schema;
    let checksum = schema
        .pointer("/properties/recipe/properties/checksum")
        .expect("the recipe's schema declares a checksum");
    let shape = keywords(
        checksum,
        CHECKSUM_AT,
        &["type", "properties", "required", "additionalProperties"],
    );
    assert_eq!(shape["type"], "object");
    assert_eq!(shape["required"], json!(["source"]));
    assert_eq!(shape["additionalProperties"], false);
    let mut declared: Vec<&str> = properties(shape, CHECKSUM_AT)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    declared.sort_unstable();
    assert_eq!(declared, ["field", "file", "source"]);
    assert_eq!(shape["properties"]["file"], json!({ "type": "string" }));
    assert_eq!(
        shape["properties"]["field"],
        json!({ "oneOf": [
            { "type": "string" },
            { "type": "object", "additionalProperties": { "type": "string" } }
        ] })
    );
    let sources: Vec<&str> = WHAT_DECODING_TAKES_BESIDE_A_CHECKSUMS_SOURCE
        .iter()
        .map(|(source, _)| *source)
        .collect();
    assert_eq!(
        shape["properties"]["source"],
        json!({ "type": "string", "enum": sources })
    );

    let decode = args_type_of(id).decode;
    let every = value_for(id, &schema, Fill::Every, "");
    decode(every.clone()).expect("a recipe with every property decodes");
    let with = |checksum: Value| put(&every, "/recipe/checksum", |slot| *slot = checksum);
    let what_the_schema_allows_beside_any_source: [&[&str]; 4] = [&[], &["file"], &["field"], &["file", "field"]];
    let mut refused = 0;
    for (source, takes) in WHAT_DECODING_TAKES_BESIDE_A_CHECKSUMS_SOURCE {
        for given in what_the_schema_allows_beside_any_source {
            let mut checksum = json!({ "source": source });
            for name in given {
                checksum[*name] = json!("a");
            }
            let decoded = decode(with(checksum.clone()));
            assert_eq!(
                decoded.is_ok(),
                given == *takes,
                "decoding a checksum the schema allows, {checksum}: {decoded:?}"
            );
            refused += usize::from(decoded.is_err());
        }
    }
    assert_eq!(refused, 15);

    decode(with(
        json!({ "source": "manifest", "file": "a", "field": { "any": "a" } }),
    ))
    .expect("a field for each machine decodes");
    let undeclared = decode(with(json!({ "source": "apt", UNDECLARED: true })))
        .expect_err("a checksum with a property the schema does not declare is refused");
    assert!(undeclared.contains(UNDECLARED), "{undeclared}");
}

#[test]
fn the_string_written_for_a_pattern_is_its_shortest_match() {
    for (pattern, shortest) in [
        ("^/", "/"),
        ("^art-[0-9a-f]{3}$", "art-000"),
        ("^[a-z0-9_-]+$", "a"),
        ("^[a-z0-9]([a-z0-9-]*[a-z0-9])?$", "a"),
        ("^[A-Za-z0-9][A-Za-z0-9._+~-]*$", "A"),
        ("^0x[0-9a-f]{1,16}$", "0x0"),
        ("^ab{2}[x-z]{3,}c*$", "abbxxx"),
    ] {
        assert_eq!(shortest_match(pattern, "a test"), shortest, "{pattern}");
    }
}

#[test]
fn the_catalog_keeps_recording_locking_and_remote_access_for_the_person() {
    assert_eq!(
        super::describe().person_only,
        [
            "record start",
            "record stop",
            "record status",
            "record pause",
            "record resume",
            "record discard",
            "power lock",
            "remote enable",
            "remote disable",
            "remote status",
            "remote pair",
            "remote devices",
            "remote revoke",
            "remote name",
        ]
    );
}

#[test]
fn an_action_whose_act_is_not_its_arguments_changes_the_system_as_root() {
    assert_eq!(super::describe().prepared, ["system-copy apply"]);
    for id in ActionId::ALL.iter().filter(|id| id.is_prepared()) {
        let action = super::descriptor_for(*id);
        assert!(action.mutates && action.needs_root, "{id:?}");
    }
}
