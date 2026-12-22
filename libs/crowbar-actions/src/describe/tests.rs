use super::*;
use std::collections::HashSet;

#[test]
fn what_lever_tells_the_agent_of_a_display_mode_says_it_reverts_and_what_saves_it() {
    let configure = descriptor_for(ActionId::DisplaysConfigure).summary;
    for part in ["on its own", "15 seconds", "displays keep", "person first", "same turn"] {
        assert!(configure.contains(part), "{part}: {configure}");
    }
    assert!(descriptor_for(ActionId::DisplaysKeep).summary.contains("15 seconds"));
}

#[test]
fn a_field_marked_write_only_is_secret_and_no_other_is() {
    let mut with_secret = descriptor_for(ActionId::AppsStart);
    with_secret.input_schema = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "passphrase": { "type": "string", "writeOnly": true },
            "hidden": { "type": "boolean", "writeOnly": false }
        }
    });
    assert_eq!(with_secret.secret_inputs(), vec!["passphrase"]);
    assert!(descriptor_for(ActionId::AppsStart).secret_inputs().is_empty());
}

#[test]
fn default_apps_catalog_names_every_category_and_needs_no_root() {
    let get = descriptor_for(ActionId::DefaultAppsGet);
    let set = descriptor_for(ActionId::DefaultAppsSet);
    assert!(!get.mutates && set.mutates);
    assert!(!get.needs_root && !set.needs_root);
    assert_eq!(get.input_schema, empty_input_schema());
    assert_eq!(set.input_schema["required"], json!(["category", "id"]));
    assert_eq!(
        set.input_schema["properties"]["category"]["enum"],
        json!([
            "browser",
            "terminal",
            "file-manager",
            "text-editor",
            "viewer",
            "media-player"
        ])
    );
    assert_eq!(get.output_schema, set.output_schema);
    assert_eq!(
        get.output_schema["properties"]["categories"]["items"]["properties"]["category"],
        set.input_schema["properties"]["category"]
    );
}

#[test]
fn the_whole_catalog_reads_back_as_it_was_printed() {
    let catalog = describe();
    let printed = serde_json::to_string(&catalog).unwrap();
    let bytes = printed.len() + 1;
    assert!(
        bytes <= crowbar_ipc::frames::DEFAULT_MAX_FRAME,
        "Action discovery uses {bytes} bytes"
    );
    let read: CatalogDescription = serde_json::from_str(&printed).unwrap();
    assert_eq!(read, catalog);
    assert_eq!(serde_json::to_string(&read).unwrap(), printed);
}

#[test]
fn every_action_id_is_described_with_valid_two_word_name_and_schemas() {
    let src = include_str!("mod.rs");
    let body = src
        .split_once(concat!("pub enum ", "ActionId {"))
        .and_then(|(_, rest)| rest.split_once('}'))
        .expect("ActionId enum body")
        .0;
    let variant_count: usize = body
        .lines()
        .map(|l| l.split("//").next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .flat_map(|l| l.split(','))
        .filter(|v| !v.trim().is_empty())
        .count();
    assert_eq!(
        variant_count,
        ActionId::COUNT,
        "every ActionId variant must be in ActionId::COUNT/ALL"
    );

    assert_eq!(
        ActionId::ALL.len(),
        ActionId::COUNT,
        "ActionId::ALL length must match ActionId::COUNT"
    );
    for (expected_idx, id) in ActionId::ALL.iter().copied().enumerate() {
        assert_eq!(
            id.index(),
            expected_idx,
            "ActionId::ALL[{expected_idx}] has mismatched index {}",
            id.index()
        );
    }

    let catalog = describe();
    assert_eq!(catalog.schema_version, DESCRIPTION_SCHEMA_VERSION);
    assert_eq!(catalog.actions.len(), ActionId::ALL.len());

    let mut seen = HashSet::new();
    let mut summaries = HashSet::new();
    for id in ActionId::ALL {
        let desc = catalog
            .actions
            .iter()
            .find(|a| a.thing == id.thing() && a.act == id.act())
            .unwrap_or_else(|| panic!("Action {} {} missing from describe()", id.thing(), id.act()));
        assert!(
            seen.insert((desc.thing.clone(), desc.act.clone())),
            "Duplicate action {} {}",
            desc.thing,
            desc.act
        );
        assert!(!desc.thing.is_empty() && !desc.thing.contains(' '));
        assert!(!desc.act.is_empty() && !desc.act.contains(' '));
        assert!(!desc.summary.trim().is_empty());
        assert_eq!(desc.summary.lines().count(), 1, "{id:?}");
        assert!(summaries.insert(desc.summary.trim()), "Duplicate summary for {id:?}");
        assert!(!desc.description.is_empty());
        assert_eq!(desc.input_schema["type"], "object");
        assert_eq!(desc.output_schema["type"], "object");
        assert_eq!(ActionId::from_parts(&desc.thing, &desc.act), Some(*id));
    }
}

#[test]
fn theme_summaries_and_schemas_route_omarchy_themes_to_the_import() {
    let summary = |id| descriptor_for(id).summary;
    for id in [ActionId::ThemeInstall, ActionId::ThemeDownload] {
        let text = summary(id);
        for part in [
            "CrowbarOS theme package",
            "Omarchy",
            "theme_create",
            "import.format set to omarchy",
        ] {
            assert!(text.contains(part), "{id:?}: {text}");
        }
        let help = descriptor_for(id).description;
        assert!(help.contains("theme create --import omarchy"), "{id:?}: {help}");
    }
    let text = summary(ActionId::ThemeCreate);
    for part in [
        "Omarchy GitHub URL",
        "local folder",
        "themes.omarchy.org/themes/",
        "import.repository",
        "before applying",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let create = descriptor_for(ActionId::ThemeCreate).input_schema;
    let local = &create["properties"]["import"]["oneOf"][0]["properties"]["path"]["description"];
    assert!(local.as_str().unwrap().contains("colors.toml"), "{local}");
}

#[test]
fn named_appearance_actions_describe_the_same_revision_as_the_settings_commands() {
    let catalog = describe();
    let action = |thing: &str, act: &str| {
        catalog
            .actions
            .iter()
            .find(|entry| entry.thing == thing && entry.act == act)
            .unwrap()
    };
    let list = action("theme", "list");
    assert!(!list.mutates && !list.needs_root);
    let mut committed = action("appearance", "get").output_schema.clone();
    let trial = committed["properties"]
        .as_object_mut()
        .unwrap()
        .remove("trial")
        .unwrap();
    assert_eq!(list.output_schema["properties"]["active"], committed);
    let favorite = action("theme", "favorite");
    assert!(favorite.mutates && !favorite.needs_root);
    assert_eq!(favorite.input_schema["required"], json!(["id"]));
    assert_eq!(favorite.input_schema["properties"]["remove"]["type"], "boolean");
    assert_eq!(favorite.output_schema["properties"]["favorite"]["type"], "boolean");
    let preview = action("theme", "preview");
    let cancel = action("theme", "cancel");
    for command in [preview, cancel] {
        assert!(command.mutates && !command.needs_root);
        assert_eq!(command.input_schema["additionalProperties"], false);
        assert_eq!(command.output_schema["additionalProperties"], false);
    }
    let mut short = trial;
    short["properties"]["expires_in_seconds"]["maximum"] = json!(30);
    assert_eq!(preview.output_schema, short);
    assert_eq!(preview.input_schema["required"], json!(["id"]));
    assert_eq!(cancel.input_schema["required"], json!(["trial_id"]));
    assert_eq!(cancel.output_schema["required"], json!(["revision"]));
    let entries = &list.output_schema["properties"]["themes"];
    assert_eq!(entries["maxItems"], crate::appearance::THEME_PAGE_LIMIT);
    let fields = &entries["items"]["properties"];
    let apply = action("theme", "apply");
    assert_eq!(apply.input_schema["required"], json!(["id"]));
    let mut selection = fields["id"].clone();
    selection["description"] = preview.input_schema["properties"]["id"]["description"].clone();
    assert!(selection["description"].as_str().unwrap().contains("theme drafts"));
    for command in [preview, apply] {
        assert_eq!(command.input_schema["properties"]["id"], selection);
    }
    assert_eq!(fields["id"]["pattern"], "^[a-z0-9]([a-z0-9-]*[a-z0-9])?$");
    assert_eq!(
        apply.input_schema["properties"]["background"],
        fields["backgrounds"]["items"]
    );
    let set = action("wallpaper", "set");
    assert_eq!(set.input_schema["required"], json!(["background"]));
    assert_eq!(
        set.input_schema["properties"]["background"],
        fields["backgrounds"]["items"]
    );
    let pin = action("wallpaper", "pin");
    assert_eq!(pin.input_schema["required"], json!(["path"]));
    assert_eq!(pin.input_schema["properties"]["path"]["pattern"], "^/");
    for writer in [
        apply,
        set,
        action("wallpaper", "next"),
        pin,
        action("wallpaper", "follow"),
    ] {
        assert!(writer.mutates && !writer.needs_root);
        assert_eq!(writer.input_schema["additionalProperties"], false);
        assert_eq!(writer.output_schema["additionalProperties"], false);
        assert_eq!(writer.output_schema, action("appearance", "set").output_schema);
        for field in [
            "theme_id",
            "personal_theme",
            "revision",
            "background",
            "background_revision",
            "selected_background",
            "wallpaper_origin",
            "wallpaper_pinned",
            "wallpaper_revision",
        ] {
            assert!(
                writer.output_schema["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field))
            );
            assert!(writer.output_schema["properties"][field].is_object());
        }
    }
}

#[test]
fn appearance_and_snapshots_metadata_flags_read_vs_write_and_root() {
    let get = descriptor_for(ActionId::AppearanceGet);
    assert!(!get.mutates);
    assert!(!get.needs_root);

    let set = descriptor_for(ActionId::AppearanceSet);
    assert!(set.mutates);
    assert!(!set.needs_root);

    let apps_list = descriptor_for(ActionId::AppsList);
    assert!(!apps_list.mutates);
    assert!(!apps_list.needs_root);

    let apps_start = descriptor_for(ActionId::AppsStart);
    assert!(apps_start.mutates);
    assert!(!apps_start.needs_root);

    let input_get = descriptor_for(ActionId::InputGet);
    assert!(!input_get.mutates);
    assert!(!input_get.needs_root);

    let input_set = descriptor_for(ActionId::InputSet);
    assert!(input_set.mutates);
    assert!(!input_set.needs_root);

    let power_get = descriptor_for(ActionId::PowerGet);
    assert!(!power_get.mutates);
    assert!(!power_get.needs_root);

    let power_set = descriptor_for(ActionId::PowerSet);
    assert!(power_set.mutates);
    assert!(!power_set.needs_root);

    let list = descriptor_for(ActionId::SnapshotsList);
    assert!(!list.mutates);
    assert!(list.needs_root);

    for id in [ActionId::SoftwareSearch, ActionId::SoftwareShow] {
        let desc = descriptor_for(id);
        assert!(!desc.mutates, "{id:?}");
        assert!(!desc.needs_root, "{id:?}");
        assert_eq!(desc.input_schema["additionalProperties"], false, "{id:?}");
        assert_eq!(desc.output_schema["additionalProperties"], false, "{id:?}");
    }
    assert_eq!(
        descriptor_for(ActionId::SoftwareSearch).input_schema["required"],
        json!(["query"])
    );
    assert_eq!(
        descriptor_for(ActionId::SoftwareShow).input_schema["required"],
        json!(["package"])
    );

    for id in [
        ActionId::SoftwareInstall,
        ActionId::SoftwareRemove,
        ActionId::SoftwareUpdate,
        ActionId::PowerRestart,
        ActionId::PowerOff,
        ActionId::PowerSleep,
        ActionId::SnapshotsCreate,
        ActionId::SnapshotsRestore,
    ] {
        let desc = descriptor_for(id);
        assert!(desc.mutates);
        assert!(desc.needs_root);
    }

    for id in [ActionId::ServicesList, ActionId::ServicesShow] {
        let desc = descriptor_for(id);
        assert!(!desc.mutates, "{id:?}");
        assert!(!desc.needs_root, "{id:?}");
    }
    for id in [
        ActionId::ServicesStart,
        ActionId::ServicesStop,
        ActionId::ServicesRestart,
    ] {
        let desc = descriptor_for(id);
        assert!(desc.mutates, "{id:?}");
        assert!(desc.needs_root, "{id:?}");
        assert!(desc.description.contains("crowbar-compositor"), "{id:?}");
        assert_eq!(desc.input_schema["required"], json!(["name"]), "{id:?}");
    }

    let windows_list = descriptor_for(ActionId::WindowsList);
    assert!(!windows_list.mutates);
    assert!(!windows_list.needs_root);
    for id in [
        ActionId::WorkspacesShow,
        ActionId::WindowsMove,
        ActionId::WindowsFocus,
        ActionId::WindowsClose,
        ActionId::WindowsMinimize,
        ActionId::WindowsUnminimize,
    ] {
        let desc = descriptor_for(id);
        assert!(desc.mutates, "{id:?}");
        assert!(!desc.needs_root, "{id:?}");
        assert_eq!(desc.input_schema["additionalProperties"], false, "{id:?}");
    }
}

#[test]
fn the_actions_on_windows_have_their_names() {
    let names: Vec<(&str, &str)> = [
        ActionId::WindowsList,
        ActionId::WorkspacesShow,
        ActionId::WindowsMove,
        ActionId::WindowsFocus,
        ActionId::WindowsClose,
        ActionId::WindowsMinimize,
        ActionId::WindowsUnminimize,
    ]
    .iter()
    .map(|id| (id.thing(), id.act()))
    .collect();
    assert_eq!(
        names,
        [
            ("windows", "list"),
            ("workspaces", "show"),
            ("windows", "move"),
            ("windows", "focus"),
            ("windows", "close"),
            ("windows", "minimize"),
            ("windows", "unminimize"),
        ]
    );
    let list = descriptor_for(ActionId::WindowsList);
    assert!(list.description.contains("never gives what a window holds"));
    let item = &list.output_schema["properties"]["windows"]["items"]["required"];
    assert_eq!(
        item,
        &json!(["id", "app_id", "title", "workspace", "display", "focused", "minimized"])
    );
}

#[test]
fn history_actions_describe_local_choices_and_guarded_decisions() {
    let list = descriptor_for(ActionId::AppearanceHistory);
    let pin = descriptor_for(ActionId::AppearancePin);
    let restore = descriptor_for(ActionId::AppearanceRestore);
    let undo = descriptor_for(ActionId::ThemeUndo);
    let remove = descriptor_for(ActionId::AppearanceRemove);
    assert_eq!(remove.input_schema, restore.input_schema);
    assert_eq!(
        pin.input_schema["properties"]["expected_revision"],
        restore.input_schema["properties"]["expected_revision"]
    );
    assert_eq!(
        remove.output_schema["required"],
        json!(["removed_revision", "revision"])
    );
    for action in [&list, &pin, &restore, &remove, &undo] {
        assert!(!action.needs_root);
        assert_eq!(action.mutates, action.act != "history");
        assert_eq!(action.input_schema["additionalProperties"], false);
        assert_eq!(action.output_schema["additionalProperties"], false);
    }
    let get = descriptor_for(ActionId::AppearanceGet);
    let sync = descriptor_for(ActionId::AppearanceSync);
    for action in [&restore, &undo] {
        let required = action.output_schema["required"].as_array().unwrap();
        for field in get.output_schema["required"].as_array().unwrap() {
            assert!(required.contains(field), "missing {field} from {}", action.act);
        }
        assert_eq!(action.output_schema["properties"]["applications"], sync.output_schema);
        assert!(!required.contains(&json!("applications")));
    }
    let entries = &list.output_schema["properties"]["entries"];
    assert_eq!(entries["maxItems"], 30);
    assert_eq!(entries["items"]["properties"]["from_agent"]["type"], "boolean");
    assert_eq!(pin.input_schema["required"], json!(["revision"]));
    assert_eq!(restore.input_schema["required"], json!(["revision"]));
    assert_eq!(
        undo.input_schema["properties"]["overlap"]["enum"],
        json!(["keep", "replace"])
    );
    assert_eq!(
        undo.output_schema["properties"]["status"]["enum"],
        json!(["applied", "unchanged", "needs-decision", "review"])
    );
}

#[test]
fn appearance_descriptions_name_the_choices_and_locks_at_stake() {
    for id in [
        ActionId::AppearanceGet,
        ActionId::AppearanceReset,
        ActionId::AppearanceRestore,
    ] {
        let action = descriptor_for(id);
        for choice in [
            "accent",
            "font",
            "icon",
            "cursor",
            "lock",
            "high contrast",
            "reduced motion",
        ] {
            assert!(
                action.description.contains(choice),
                "appearance {} omits {choice}",
                action.act
            );
        }
    }
}

#[test]
fn recovery_is_a_personal_write_with_no_optional_choices() {
    let reset = descriptor_for(ActionId::AppearanceReset);
    assert!(reset.mutates);
    assert!(
        reset
            .description
            .contains("Clear all local accents and the accent lock")
    );
    assert!(!reset.needs_root);
    assert_eq!(reset.input_schema, empty_input_schema());
    assert_eq!(
        reset.output_schema,
        descriptor_for(ActionId::AppearanceSet).output_schema
    );
    assert_eq!(
        reset.output_schema["properties"]["automation_paused"]["type"],
        "boolean"
    );
    assert_eq!((reset.thing.as_str(), reset.act.as_str()), ("appearance", "reset"));
}

fn output_field<'a>(schema: &'a Value, field: &str) -> &'a Value {
    let property = &schema["properties"][field];
    if let Some(reference) = property["$ref"].as_str() {
        schema.pointer(reference.strip_prefix('#').unwrap()).unwrap()
    } else {
        property
    }
}

#[test]
fn action_discovery_explains_both_the_displayed_accent_and_its_saved_choice() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let get = descriptor_for(ActionId::AppearanceGet);
    let history = descriptor_for(ActionId::AppearanceHistory);
    let properties = &set.input_schema["properties"];
    assert_eq!(properties["accent"]["oneOf"][0]["pattern"], "^#[0-9A-Fa-f]{6}$");
    assert_eq!(properties["accent"]["oneOf"][1]["enum"], json!(["inherit"]));
    assert_eq!(properties["lock_accent"]["type"], "boolean");
    assert_eq!(properties["expected_revision"]["minimum"], 0);
    let result = &get.output_schema["properties"]["accent"];
    for source in ["author", "adjustment", "locked", "studio", "accessibility"] {
        assert!(
            result["properties"]["source"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(source))
        );
    }
    assert_eq!(
        result["required"],
        json!(["value", "source", "choice", "choice_source"])
    );
    assert_eq!(set.output_schema["properties"]["accent"], *result);
    let entry = &history.output_schema["properties"]["entries"]["items"]["properties"];
    assert_eq!(entry["before"]["properties"]["accent"], *result);
    assert_eq!(entry["after"]["properties"]["accent"], *result);
    let changes = &entry["accent_changes"];
    assert_eq!(changes["items"]["oneOf"][0]["properties"]["scope"]["const"], "lock");
    assert_eq!(changes["items"]["oneOf"][1]["properties"]["scope"]["const"], "theme");
    assert_eq!(
        changes["items"]["oneOf"][1]["properties"]["personal_theme"]["type"],
        "boolean"
    );
    for action in [ActionId::ThemeUndo, ActionId::AppearanceRestore] {
        let schema = descriptor_for(action).output_schema;
        assert_eq!(schema["properties"]["accent_changes"], *changes);
        assert_eq!(output_field(&schema, "accent_conflicts")["items"], changes["items"]);
    }
    assert!(
        entry["fields"]["items"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("accent"))
    );
}

#[test]
fn visual_settings_are_sparse_in_edits_and_complete_in_saved_choices() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let input = &set.input_schema["properties"]["visuals"];
    assert_eq!(input["minProperties"], 1);
    assert_eq!(input["additionalProperties"], false);
    let props = &input["properties"];
    assert_eq!(
        props["style"]["enum"],
        json!(["crowbar", "minimal", "glass", "sharp", "soft", "classic"])
    );
    assert_eq!(props["density"]["enum"], json!(["compact", "comfortable", "spacious"]));
    assert_eq!(props["effects"]["enum"], json!(["automatic", "full", "minimal"]));
    let saved = &set.output_schema["properties"]["visuals"];
    assert_eq!(saved["properties"], *props);
    assert!(
        set.output_schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("visuals"))
    );
    let history = descriptor_for(ActionId::AppearanceHistory);
    let entry = &history.output_schema["properties"]["entries"]["items"]["properties"];
    for side in ["before", "after"] {
        assert_eq!(entry[side]["properties"]["visuals"], *saved);
        assert!(entry[side]["required"].as_array().unwrap().contains(&json!("visuals")));
    }
    for field in crowbar_theme::style::StyleField::ALL {
        let key = serde_json::to_value(field).unwrap();
        let name = key.as_str().unwrap().replace('-', "_");
        assert!(entry["fields"]["items"]["enum"].as_array().unwrap().contains(&key));
        assert!(saved["required"].as_array().unwrap().contains(&json!(name)));
        for value in props[&name]["enum"].as_array().unwrap() {
            let edit = json!({"visuals":{&name:value}});
            let choice: crate::appearance::AppearanceSetArgs = serde_json::from_value(edit).unwrap();
            assert_eq!(choice.visuals.fields().collect::<Vec<_>>(), [field]);
        }
    }
}

#[test]
fn typography_documents_each_control_and_the_history_of_both_roles() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let input = &set.input_schema["properties"]["typography"];
    assert_eq!(input["minProperties"], 1);
    assert_eq!(input["additionalProperties"], false);
    let props = input["properties"].as_object().unwrap();
    assert_eq!(props.len(), 8);
    for (name, option) in props {
        let values = option["enum"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![json!(true), json!(false)]);
        for value in values {
            let args = json!({"typography":{name:value}});
            let edit: crate::appearance::AppearanceSetArgs = serde_json::from_value(args.clone()).unwrap();
            assert!(!edit.is_empty());
            assert_eq!(serde_json::to_value(edit).unwrap()["typography"], args["typography"]);
        }
    }
    let saved = &set.output_schema["properties"]["typography"];
    let history = descriptor_for(ActionId::AppearanceHistory);
    let entry = &history.output_schema["properties"]["entries"]["items"]["properties"];
    let changes = &entry["font_changes"];
    let description = changes["description"].as_str().unwrap();
    assert!(description.contains("unchanged") && description.contains("inherited"));
    for role in ["interface", "monospace"] {
        assert_eq!(
            saved["properties"][role]["properties"]["family"],
            props[&format!("{role}_family")]
        );
        assert_eq!(
            saved["properties"][role]["properties"]["source"]["enum"],
            json!(["default", "adjustment", "locked"])
        );
        assert!(
            entry["fields"]["items"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{role}-font")))
        );
    }
    for action in [ActionId::AppearanceRestore, ActionId::ThemeUndo] {
        let output = descriptor_for(action).output_schema;
        for property in ["font_changes", "font_conflicts"] {
            assert_eq!(output_field(&output, property)["items"], entry["font_changes"]["items"]);
        }
    }
}

#[test]
fn icon_settings_and_history_describe_the_same_choices_as_the_actions() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let input = &set.input_schema["properties"]["icons"];
    let output = &set.output_schema["properties"]["icons"]["properties"];
    assert_eq!(input["minProperties"], 1);
    assert_eq!(input["additionalProperties"], false);
    let properties = input["properties"].as_object().unwrap();
    assert_eq!(properties.len(), 4);
    for (name, field) in properties {
        let options = field["enum"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![json!(true), json!(false)]);
        for value in options {
            let args = json!({"icons":{name:value}});
            let edit: crate::appearance::AppearanceSetArgs = serde_json::from_value(args.clone()).unwrap();
            assert!(!edit.is_empty());
            assert_eq!(serde_json::to_value(edit).unwrap()["icons"], args["icons"]);
        }
    }
    for field in ["treatment", "folder"] {
        assert_eq!(output[field]["properties"]["value"], properties[field]);
    }
    let history = descriptor_for(ActionId::AppearanceHistory);
    let entry = &history.output_schema["properties"]["entries"]["items"]["properties"];
    let changes = &entry["icon_changes"];
    let description = changes["description"].as_str().unwrap();
    assert!(description.contains("unchanged") && description.contains("inherited"));
    for field in ["icon-treatment", "folder-color", "icon-lock"] {
        assert!(
            entry["fields"]["items"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(field))
        );
    }
    for action in [ActionId::AppearanceRestore, ActionId::ThemeUndo] {
        let output = descriptor_for(action).output_schema;
        for field in ["icon_changes", "icon_conflicts"] {
            assert_eq!(output_field(&output, field), changes);
        }
    }
}

#[test]
fn cursor_settings_and_history_describe_the_same_choices_as_the_actions() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let input = &set.input_schema["properties"]["cursor"];
    let output = &set.output_schema["properties"]["cursor"]["properties"];
    assert_eq!(input["minProperties"], 1);
    assert_eq!(input["additionalProperties"], false);
    let properties = input["properties"].as_object().unwrap();
    assert_eq!(properties.len(), 5);
    for (name, field) in properties {
        let options = field["enum"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![json!(true), json!(false)]);
        for value in options {
            let args = json!({"cursor":{name:value}});
            let edit: crate::appearance::AppearanceSetArgs = serde_json::from_value(args.clone()).unwrap();
            assert!(!edit.is_empty());
            assert_eq!(serde_json::to_value(edit).unwrap()["cursor"], args["cursor"]);
        }
    }
    for field in ["family", "size"] {
        assert_eq!(output[field]["properties"]["value"], properties[field]);
    }
    let history = descriptor_for(ActionId::AppearanceHistory);
    let entry = &history.output_schema["properties"]["entries"]["items"]["properties"];
    let changes = &entry["cursor_changes"];
    let description = changes["description"].as_str().unwrap();
    assert!(description.contains("unchanged") && description.contains("inherited"));
    for field in ["cursor-family", "cursor-size"] {
        assert!(
            entry["fields"]["items"]["enum"]
                .as_array()
                .unwrap()
                .contains(&json!(field))
        );
    }
    for action in [ActionId::AppearanceRestore, ActionId::ThemeUndo] {
        let output = descriptor_for(action).output_schema;
        for field in ["cursor_changes", "cursor_conflicts"] {
            assert_eq!(output_field(&output, field), changes);
        }
    }
}

#[test]
fn high_contrast_is_an_optional_edit_and_visible_in_queries_and_history() {
    let edit = descriptor_for(ActionId::AppearanceSet);
    assert_eq!(edit.input_schema["properties"]["high_contrast"]["type"], "boolean");
    for action in [
        ActionId::AppearanceGet,
        ActionId::AppearanceSet,
        ActionId::AppearanceReset,
        ActionId::AppearanceRestore,
        ActionId::ThemeUndo,
    ] {
        let output = descriptor_for(action).output_schema;
        for name in ["reduced_motion", "high_contrast", "contrast_adjusted"] {
            assert_eq!(output["properties"][name]["type"], "boolean");
            assert!(output["required"].as_array().unwrap().contains(&json!(name)));
        }
    }
    let list = descriptor_for(ActionId::AppearanceHistory);
    let entry = &list.output_schema["properties"]["entries"]["items"]["properties"];
    assert!(
        entry["fields"]["items"]["enum"]
            .as_array()
            .unwrap()
            .contains(&json!("high-contrast"))
    );
    for side in ["before", "after"] {
        assert_eq!(entry[side]["properties"]["high_contrast"]["type"], "boolean");
    }
}

#[test]
fn adding_and_revising_artwork_use_the_reported_settings_and_only_revisions_offer_recolor() {
    let edit = descriptor_for(ActionId::ThemeEdit);
    let list = descriptor_for(ActionId::ThemeDrafts);
    let forms = edit.input_schema["properties"]["generate"]["oneOf"].as_array().unwrap();
    assert_eq!(forms.len(), 2);
    assert_eq!(forms[0]["required"], json!(["generator", "seed"]));
    assert_eq!(forms[1]["required"], json!(["generator", "seed", "replace"]));
    let recipe = &list.output_schema["properties"]["wallpapers"]["items"]["oneOf"][1]["properties"];
    let settings = &recipe["settings"]["properties"];
    assert_eq!(forms[0]["properties"], *settings);
    let mut update = settings.clone();
    update["replace"] = edit.input_schema["properties"]["remove"].clone();
    update["recolor"] = json!({"type":"boolean"});
    assert_eq!(forms[1]["properties"], update);
    assert!(forms.iter().all(|form| form["additionalProperties"] == false));
    for settings in [
        json!({"generator":"waves","seed":1}),
        json!({"generator":"waves","seed":1,"replace":0}),
        json!({"generator":"waves","seed":1,"replace":0,"recolor":true}),
    ] {
        let input = json!({"id":"hills","expected_revision":2,"generate":settings});
        let args: crate::appearance::drafts::ThemeEditArgs = serde_json::from_value(input).unwrap();
        let encoded = serde_json::to_value(args).unwrap();
        assert_eq!(encoded["generate"], settings);
    }
}

#[test]
fn appearance_profiles_describe_shared_choices_and_keep_browsing_read_only() {
    let list = descriptor_for(ActionId::ProfileList);
    let compare = descriptor_for(ActionId::ProfileCompare);
    let save = descriptor_for(ActionId::ProfileSave);
    let apply = descriptor_for(ActionId::ProfileApply);
    for (action, mutates) in [(&list, false), (&compare, false), (&save, true), (&apply, true)] {
        assert_eq!(action.thing, "profile");
        assert_eq!(action.mutates, mutates);
        assert!(!action.needs_root);
        assert_eq!(action.input_schema["additionalProperties"], false);
        assert_eq!(action.output_schema["additionalProperties"], false);
    }
    assert_eq!(
        list.output_schema["properties"]["profiles"]["items"],
        save.output_schema
    );
    assert_eq!(compare.input_schema["required"], json!(["to"]));
    assert_eq!(
        compare.output_schema["properties"]["from"],
        compare.output_schema["properties"]["to"]
    );
    assert_eq!(
        compare.output_schema["properties"]["to"]["properties"]["summary"],
        save.output_schema
    );
    assert_eq!(
        apply.output_schema,
        descriptor_for(ActionId::AppearanceSet).output_schema
    );
}
