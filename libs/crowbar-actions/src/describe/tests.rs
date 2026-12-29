use super::*;
use crowbar_protocol::lever::{action_tool_definition, action_tool_name, check_tool_budget};
use std::collections::HashSet;

fn action_tools(catalog: &CatalogDescription) -> Vec<Value> {
    catalog
        .actions
        .iter()
        .filter(|a| !catalog.person_only.contains(&format!("{} {}", a.thing, a.act)))
        .map(|a| {
            action_tool_definition(
                &action_tool_name(&a.thing, &a.act),
                &a.tool_description(),
                &a.input_schema,
                a.mutates,
            )
        })
        .collect()
}

const ACTION_TOOL_BUDGET: usize = 96 * 1024;

#[test]
fn desktop_actions_fit_the_tool_budget() -> Result<(), String> {
    check_tool_budget(&action_tools(&describe()), ACTION_TOOL_BUDGET)
}

#[test]
fn the_tool_budget_names_an_added_action_that_puts_the_list_over() {
    let mut catalog = catalog_of(&[ActionId::AppsList]);
    let mut extra = descriptor_for(ActionId::AppsStart);
    extra.thing = "example".into();
    extra.input_schema["description"] = json!("Open a résumé.");
    catalog.actions.push(extra);
    let tools = action_tools(&catalog);
    let bytes = serde_json::to_vec(&tools).unwrap().len();
    check_tool_budget(&tools, bytes).unwrap();
    let limit = bytes - 1;
    check_tool_budget(&tools[..1], limit).unwrap();
    let report = check_tool_budget(&tools, limit).unwrap_err();
    assert!(report.contains(&format!("{bytes} bytes of {limit}")), "{report}");
    assert!(
        report.contains("example_start") && report.contains("Shorten"),
        "{report}"
    );
}

#[test]
fn the_tool_budget_rejects_one_oversized_action_even_with_room_in_the_list() {
    let mut catalog = catalog_of(&[ActionId::AppsStart]);
    catalog.actions[0].input_schema["description"] = json!("é".repeat(4096));
    let tools = action_tools(&catalog);
    assert!(serde_json::to_vec(&tools).unwrap().len() < ACTION_TOOL_BUDGET);
    let report = check_tool_budget(&tools, ACTION_TOOL_BUDGET).unwrap_err();
    assert!(report.contains("apps_start") && report.contains("8192"), "{report}");
    catalog.person_only.push("apps start".into());
    assert!(action_tools(&catalog).is_empty());
}

#[test]
fn app_icons_require_an_installed_pack_and_start_covers_both_launcher_formats() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let save = descriptor_for(ActionId::VendorAppsSave);
    for (field, terms) in [
        (
            &set.input_schema["properties"]["icons"]["properties"]["apps"],
            ["own", "installed", "icon-packs list"],
        ),
        (
            &save.input_schema["properties"]["recipe"]["properties"]["start"],
            ["appimage", "deb with desktop", "/usr/local/lib/crowbaros/start"],
        ),
    ] {
        let advice = field["description"].as_str().unwrap();
        for term in terms {
            assert!(advice.contains(term), "{term}: {advice}");
        }
    }
}

#[test]
fn what_lever_tells_the_agent_of_a_display_mode_says_it_reverts_and_what_saves_it() {
    let configure = descriptor_for(ActionId::DisplaysConfigure).summary;
    for part in ["on its own", "15 seconds", "displays keep", "person first", "same turn"] {
        assert!(configure.contains(part), "{part}: {configure}");
    }
    assert!(descriptor_for(ActionId::DisplaysKeep).summary.contains("15 seconds"));
}

#[test]
fn an_app_s_name_never_stands_for_its_package_with_the_person() {
    for id in [ActionId::SoftwareSearch, ActionId::SoftwareShow] {
        let told = descriptor_for(id).description;
        for part in [
            "the app's name together with the package's",
            "what the package is from its description",
            "remove take the package's name",
        ] {
            assert!(told.contains(part), "{part}: {told}");
        }
    }
}

#[test]
fn the_agent_is_sent_to_the_list_of_apps_before_void_s_packages() {
    let search = descriptor_for(ActionId::SoftwareSearch);
    assert!(search.summary.contains("vendor-apps list"), "{}", search.summary);
    assert!(
        search
            .description
            .contains("names an app, look in vendor-apps list first"),
        "{}",
        search.description
    );
    for id in [ActionId::SoftwareInstall, ActionId::SoftwareRemove] {
        let action = descriptor_for(id);
        let packages = action.input_schema["properties"]["packages"]["description"]
            .as_str()
            .unwrap();
        for told in [packages, action.description.as_str()] {
            assert!(told.contains("vendor-apps list"), "{id:?}: {told}");
        }
    }
    let list = descriptor_for(ActionId::VendorAppsList);
    for told in [list.summary, list.description] {
        assert!(
            told.contains("Look here first to install an app") && told.contains("Void's packages"),
            "{told}"
        );
    }
    for id in [
        ActionId::VendorAppsList,
        ActionId::VendorAppsInstall,
        ActionId::VendorAppsRemove,
    ] {
        let summary = descriptor_for(id).summary;
        assert!(summary.contains("the catalog"), "{id:?}: {summary}");
    }
    let name = descriptor_for(ActionId::VendorAppsInstall).input_schema["properties"]["name"]["description"].clone();
    assert!(name.as_str().unwrap().contains("'tailscale'"), "{name}");
    let everything = descriptor_for(ActionId::SoftwareUpdateEverything).summary;
    assert!(everything.contains("machine up to date"), "{everything}");
}

#[test]
fn a_request_to_change_software_names_no_command_to_the_person() {
    let commands: Vec<String> = ActionId::ALL
        .iter()
        .flat_map(|id| {
            [
                format!("{} {}", id.thing(), id.act()),
                crowbar_protocol::lever::action_tool_name(id.thing(), id.act()),
            ]
        })
        .collect();
    for id in ActionId::ALL
        .iter()
        .filter(|id| matches!(id.thing(), "software" | "vendor-apps"))
    {
        let action = descriptor_for(*id);
        if action.mutates {
            let named = commands
                .iter()
                .find(|command| action.summary.contains(command.as_str()));
            assert_eq!(named, None, "{id:?}: {}", action.summary);
        }
    }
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
        "themes.omarchy.org link",
        "before applying",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let create = descriptor_for(ActionId::ThemeCreate).input_schema;
    let local = &create["properties"]["import"]["oneOf"][0]["properties"]["path"]["description"];
    assert!(local.as_str().unwrap().contains("colors.toml"), "{local}");
    let remote = &create["properties"]["import"]["oneOf"][1]["properties"]["address"]["description"];
    for part in [
        "https://themes.omarchy.org/themes/SLUG",
        "https://github.com/OWNER/REPO",
    ] {
        assert!(remote.as_str().unwrap().contains(part), "{remote}");
    }
    let search = descriptor_for(ActionId::ThemeMarketplace);
    assert!(!search.mutates && search.description.contains("import.address"));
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
    assert!(selection["description"].as_str().unwrap().contains("theme list"));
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
        action("appearance", "set").input_schema["properties"]["wallpaper"]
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
        action("wallpaper", "adjust"),
    ] {
        assert!(writer.mutates && !writer.needs_root);
        assert_eq!(writer.input_schema["additionalProperties"], false);
        assert_eq!(writer.output_schema["additionalProperties"], false);
        assert_eq!(writer.output_schema, action("appearance", "set").output_schema);
        for field in [
            "theme_id",
            "theme_changed",
            "revision",
            "background",
            "background_revision",
            "selected_background",
            "wallpaper_origin",
            "wallpaper_pinned",
            "wallpaper_revision",
            "wallpaper_choice",
            "wallpaper_adjustments",
            "lock_screen",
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

    let power_lock = descriptor_for(ActionId::PowerLock);
    assert!(power_lock.mutates);
    assert!(!power_lock.needs_root);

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
fn theme_and_undo_actions_name_the_version_or_revision_they_expect() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let undo = descriptor_for(ActionId::AppearanceUndo);
    let properties = undo.input_schema["properties"].as_object().unwrap();
    assert_eq!(properties.keys().collect::<Vec<_>>(), ["expected_revision"]);
    assert_eq!(undo.output_schema, set.output_schema);
    let list = descriptor_for(ActionId::ThemeList);
    let entry = &list.output_schema["properties"]["themes"]["items"];
    let version = &entry["properties"]["version"];
    for id in [ActionId::ThemeEdit, ActionId::ThemeReset, ActionId::ThemeDelete] {
        let input = descriptor_for(id).input_schema;
        assert_eq!(input["required"], json!(["id", "expected_version"]), "{id:?}");
        assert_eq!(
            input["properties"]["expected_version"]["pattern"], version["pattern"],
            "{id:?}"
        );
    }
    for id in [ActionId::ThemeReset, ActionId::ThemeRestore] {
        assert_eq!(descriptor_for(id).output_schema, *entry, "{id:?}");
    }
    let show = descriptor_for(ActionId::ThemeShow);
    assert!(!show.mutates);
    let shown = show.output_schema["properties"].as_object().unwrap();
    for (field, schema) in entry["properties"].as_object().unwrap() {
        assert_eq!(&shown[field], schema);
    }
    for id in [
        ActionId::AppearanceUndo,
        ActionId::ThemeCreate,
        ActionId::ThemeEdit,
        ActionId::ThemeReset,
        ActionId::ThemeDelete,
        ActionId::ThemeRestore,
        ActionId::ThemeArtwork,
    ] {
        let action = descriptor_for(id);
        assert!(action.mutates && !action.needs_root, "{id:?}");
        assert_eq!(action.input_schema["additionalProperties"], false, "{id:?}");
    }
}

#[test]
fn removing_a_vendor_app_names_the_parts_that_were_there_before_and_go_with_it() {
    let remove = descriptor_for(ActionId::VendorAppsRemove).description;
    let exception = "What was there before stays, except the parts of the app that need its own package";
    assert!(remove.contains(exception), "{remove}");
    let shown = &descriptor_for(ActionId::VendorAppsShow).output_schema["properties"]["removes_packages"];
    assert!(shown.is_object(), "{shown}");
}

#[test]
fn appearance_descriptions_name_every_choice_that_holds_for_every_theme() {
    for id in [
        ActionId::AppearanceGet,
        ActionId::AppearanceSet,
        ActionId::AppearanceReset,
    ] {
        let action = descriptor_for(id);
        for choice in ["style", "font", "text size", "icon", "cursor", "reduced motion"] {
            assert!(
                action.description.to_lowercase().contains(choice),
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

#[test]
fn visual_settings_are_sparse_in_edits_and_complete_in_saved_choices() {
    let set = descriptor_for(ActionId::AppearanceSet);
    let input = &set.input_schema["properties"]["visuals"];
    assert_eq!(input["minProperties"], 1);
    assert_eq!(input["additionalProperties"], false);
    let props = &input["properties"];
    assert_eq!(props["style"]["enum"], json!(["crowbar", "sharp", "soft", "minimal"]));
    assert_eq!(props["density"]["enum"], json!(["compact", "comfortable", "spacious"]));
    let saved = &set.output_schema["properties"]["visuals"];
    assert_eq!(saved["properties"], *props);
    assert!(
        set.output_schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("visuals"))
    );
    assert_eq!(
        props.as_object().unwrap().len(),
        crowbar_theme::style::StyleField::ALL.len()
    );
    for field in crowbar_theme::style::StyleField::ALL {
        let key = serde_json::to_value(field).unwrap();
        let name = key.as_str().unwrap().replace('-', "_");
        assert!(saved["required"].as_array().unwrap().contains(&json!(name)));
        for value in props[&name]["enum"].as_array().unwrap() {
            let edit = json!({"visuals":{&name:value}});
            let choice: crate::appearance::AppearanceSetArgs = serde_json::from_value(edit.clone()).unwrap();
            assert_eq!(serde_json::to_value(choice).unwrap(), edit);
        }
    }
}

#[test]
fn font_icon_and_cursor_settings_are_sparse_in_edits_and_complete_in_saved_choices() {
    let set = descriptor_for(ActionId::AppearanceSet);
    for (group, count) in [("typography", 2), ("icons", 3), ("cursor", 2)] {
        let input = &set.input_schema["properties"][group];
        assert_eq!(input["minProperties"], 1, "{group}");
        assert_eq!(input["additionalProperties"], false, "{group}");
        let properties = input["properties"].as_object().unwrap();
        assert_eq!(properties.len(), count, "{group}");
        for (name, field) in properties {
            let named = [json!("Noto Sans"), json!("papirus")];
            let values = field["enum"]
                .as_array()
                .map_or(&named[usize::from(name == "apps")..][..1], Vec::as_slice);
            for value in values {
                let args = json!({group:{name:value}});
                let edit: crate::appearance::AppearanceSetArgs = serde_json::from_value(args.clone()).unwrap();
                assert_eq!(serde_json::to_value(edit).unwrap(), args);
            }
        }
        if group != "typography" {
            assert_eq!(
                set.output_schema["properties"][group]["properties"],
                input["properties"]
            );
        }
    }
}

fn fields_no_schema_has(value: &Value, schema: &Value, at: &str) -> Vec<String> {
    if let (Some(entries), Some(entry)) = (value.as_array(), schema.get("items")) {
        let fields = entries.iter().flat_map(|value| fields_no_schema_has(value, entry, at));
        return fields.collect();
    }
    let (Some(fields), Some(known)) = (value.as_object(), schema["properties"].as_object()) else {
        return Vec::new();
    };
    fields
        .iter()
        .flat_map(|(name, value)| {
            let at = format!("{at}.{name}");
            match known.get(name) {
                Some(schema) => fields_no_schema_has(value, schema, &at),
                None => vec![at],
            }
        })
        .collect()
}

#[test]
fn every_field_of_an_update_s_result_is_in_what_its_actions_say_of_themselves() {
    use crate::software::updates::{
        FailedKind, NoSnapshot, NoSnapshotReason, NotUpdated, UpdateOutcome, UpdateResult, Updated, UpdatedKind,
    };
    use crate::vendor_apps::{VendorAppCheckItem, VendorAppCheckStatus, VendorAppProcess};
    use crowbar_ipc::root_helper::{CleanedUp, RestartReason};

    let some = || Some("example".to_string());
    let result = json!(UpdateResult {
        finished_at: 1,
        outcome: UpdateOutcome::Updated,
        message: some(),
        no_snapshot: Some(NoSnapshot {
            reason: NoSnapshotReason::RestorePending,
            message: "example".into(),
            free: Some(1),
            needed: Some(2),
        }),
        updated: vec![Updated {
            kind: UpdatedKind::App,
            name: "example".into(),
            label: some(),
            from: some(),
            to: "example".into(),
        }],
        failed: vec![NotUpdated {
            kind: FailedKind::App,
            name: "example".into(),
            label: some(),
            version: some(),
            message: "example".into(),
        }],
        alone: vec![VendorAppCheckItem {
            name: "example".into(),
            label: "Example".into(),
            status: VendorAppCheckStatus::Available,
            release: some(),
            version: some(),
            message: some(),
            running: vec![VendorAppProcess {
                pid: 1,
                command: "example".into(),
            }],
            download: Some(1),
        }],
        reopen: vec!["Example".into()],
        restart: vec![RestartReason::Kernel],
        cleaned: Some(CleanedUp {
            kernels: vec!["example".into()],
            packages: vec!["example".into()],
            downloads: 1,
            bytes: 1,
            problems: vec!["example".into()],
        }),
    });
    for id in [ActionId::SoftwareUpdateEverything, ActionId::SoftwareProgress] {
        let schema = &descriptor_for(id).output_schema["properties"]["job"]["properties"]["result"];
        assert_eq!(fields_no_schema_has(&result, schema, "result"), [""; 0], "{id:?}");
    }
}

#[test]
fn an_update_of_everything_says_which_apps_it_leaves_and_what_updates_them() {
    for id in [
        ActionId::SoftwareCheck,
        ActionId::SoftwareUpdateEverything,
        ActionId::SoftwareProgress,
    ] {
        let told = descriptor_for(id).description;
        for part in ["only root can change", "'vendor-apps update'"] {
            assert!(told.contains(part), "{id:?}: {part}: {told}");
        }
    }
}
