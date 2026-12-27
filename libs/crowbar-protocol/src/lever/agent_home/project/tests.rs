use super::*;
use crate::lever::{DefinitionPath, DefinitionScope, ProjectSetupTrust};
use proptest::prelude::*;
use serde_json::json;

fn project(id: &str) -> ProjectInfo {
    ProjectInfo {
        id: id.into(),
        name: "Book".into(),
        revision: format!("{id}-revision"),
        path: format!("/{id}"),
        folders: vec![format!("/{id}/notes")],
        pinned: true,
        defaults: ProjectStart {
            instance: Some("fixture".into()),
            ..Default::default()
        },
        default_workspace: "root".into(),
        scripts: Vec::new(),
        trusted_setup: None,
        thread_count: 3,
        exists_on_disk: true,
        is_git_repo: false,
        copies: Vec::new(),
        copies_before: None,
    }
}

fn action(command: &str) -> ProjectScript {
    ProjectScript {
        id: "check".into(),
        name: "Check".into(),
        command: command.into(),
        icon: Some("terminal".into()),
        folder: None,
        run_on_copy_create: false,
    }
}

proptest! {
    #[test]
    fn an_imported_action_cannot_reuse_a_local_name_under_a_different_id(
        name in "[A-Z][a-z]{0,21}",
        other in "other-[a-z]{1,24}",
    ) {
        let mut receiver = project("receiver");
        let local = ProjectScript { name: name.clone(), ..action("make check") };
        receiver.scripts.push(local.clone());
        let mut source = project("source");
        source.scripts.push(ProjectScript {
            id: other.clone(), name, ..action("make all")
        });
        let saved = ProjectPreferences::save(&source, ProjectIcon::Folder, &[other]).unwrap();
        prop_assert!(saved.apply(&receiver).is_err());
        prop_assert_eq!(receiver.scripts, vec![local]);
        receiver.scripts = Vec::new();
        prop_assert_eq!(saved.apply(&receiver).unwrap().scripts, Some(source.scripts));
    }

    #[test]
    fn reuse_preserves_the_receivers_project_access_and_excludes_source_setup(
        source_mode in proptest::option::of("[a-z-]{1,24}"),
        local_mode in proptest::option::of("[a-z-]{1,24}"),
        automatic in any::<bool>(),
        pinned in any::<bool>(),
        flag in any::<bool>(),
    ) {
        let mut source = project("source");
        source.defaults.mode = source_mode;
        source.defaults.model = Some("fixture/model".into());
        source.defaults.effort = Some("high".into());
        source.defaults.switches.insert("fast".into(), flag);
        source.pinned = pinned;
        let mut script = action("make check");
        script.folder = Some(source.path.clone());
        script.run_on_copy_create = automatic;
        source.trusted_setup = Some(vec![ProjectSetupTrust {
            script_id: script.id.clone(), command: script.command.clone(), copy_path: "/private".into(),
        }]);
        source.scripts.push(script);
        let saved = ProjectPreferences::save(&source, ProjectIcon::Pencil, &["check".into()]).unwrap();
        let text = serde_json::to_string(&saved).unwrap();
        for private in ["mode", "trusted_setup", "run_on_copy_create", "folder", "revision"] {
            prop_assert!(serde_json::from_str::<serde_json::Value>(&text).unwrap().get(private).is_none());
        }
        prop_assert!(!text.contains("/source") && !text.contains("/private"));
        let mut receiver = project("destination");
        receiver.defaults.mode = local_mode;
        receiver.defaults.switches.insert("local".into(), true);
        let chosen = ProjectPreferences::read(&text).unwrap();
        prop_assert_eq!(&saved, &chosen);
        let update = chosen.apply(&receiver).unwrap();
        prop_assert_eq!(update.project, receiver.id.clone());
        prop_assert_eq!(update.expected_revision, Some(receiver.revision.clone()));
        prop_assert_eq!(update.name, Some(source.name));
        prop_assert_eq!(update.icon, Some(ProjectIcon::Pencil));
        prop_assert_eq!(update.pinned, Some(pinned));
        prop_assert!(update.trusted_setup.is_none());
        prop_assert_eq!(update.scripts, Some(vec![action("make check")]));
        let start = update.defaults.unwrap();
        prop_assert_eq!(start.mode.as_ref(), receiver.defaults.mode.as_ref());
        prop_assert_eq!(start.model, source.defaults.model);
        prop_assert_eq!(start.effort, source.defaults.effort);
        prop_assert!(start.switches["local"]);
        prop_assert_eq!(start.switches["fast"], flag);
        receiver.defaults.instance = Some("another".into());
        prop_assert_eq!(chosen.apply(&receiver).is_err(), receiver.defaults.mode.is_some());
    }

    #[test]
    fn rebasing_a_project_definition_preserves_its_kind_and_name(
        local in "[a-z][a-zA-Z0-9_-]{0,63}", source in "[a-z][a-zA-Z0-9_-]{0,63}", name in "[a-z0-9]{1,64}",
    ) {
        for suffix in [format!("instructions/{name}.md"), format!("skills/{name}/SKILL.md"), "project.json".into()] {
            let path = DefinitionPath::try_from(format!("project/{source}/{suffix}")).unwrap();
            let moved = path.in_project(&local).unwrap();
            prop_assert_eq!(moved.scope(), &DefinitionScope::Project(local.clone()));
            prop_assert_eq!(moved.kind(), path.kind());
            prop_assert_eq!(moved.name(), path.name());
            prop_assert_eq!(DefinitionPath::try_from(moved.to_string()).unwrap(), moved.clone());
            prop_assert_eq!(moved.in_project(&source).unwrap(), path);
        }
    }
}

#[test]
fn action_names_must_be_unambiguous_within_a_saved_definition() {
    let mut source = project("source");
    source.scripts = vec![
        action("make check"),
        ProjectScript {
            id: "second".into(),
            ..action("make all")
        },
    ];
    let selected = ["check".into(), "second".into()];
    assert!(ProjectPreferences::save(&source, ProjectIcon::Folder, &selected).is_err());
    source.scripts[1].name = "Build".into();
    let saved = ProjectPreferences::save(&source, ProjectIcon::Folder, &selected).unwrap();
    let mut wire = serde_json::to_value(&saved).unwrap();
    wire["actions"][1]["name"] = json!("Check");
    assert!(ProjectPreferences::read(&wire.to_string()).is_err());
}

#[test]
fn only_reviewed_actions_in_the_primary_folder_can_be_reused() {
    let mut source = project("source");
    source.scripts.push(action("make check"));
    let save = |source: &ProjectInfo| ProjectPreferences::save(source, ProjectIcon::Folder, &["check".into()]);
    let profile = save(&source).unwrap();
    assert!(
        ProjectPreferences::save(&source, ProjectIcon::Folder, &[])
            .unwrap()
            .actions
            .is_empty()
    );
    assert!(ProjectPreferences::save(&source, ProjectIcon::Folder, &["missing".into()]).is_err());
    let mut receiver = project("receiver");
    receiver.scripts.push(action("make check"));
    assert!(profile.apply(&receiver).unwrap().scripts.is_none());
    receiver.scripts[0].command = "make all".into();
    assert!(profile.apply(&receiver).is_err());
    source.scripts[0].folder = Some("/private".into());
    assert!(save(&source).is_err());
    for command in [
        "/private/check",
        "make ../check",
        "check --password value",
        "check --token=value",
        "check $HOME",
        "check ~/.private",
        "make check && make all",
        "check\nrun",
    ] {
        source.scripts[0] = action(command);
        assert!(save(&source).is_err(), "{command}");
    }
    for field in ["path", "mode", "trusted_setup", "credential", "workspace"] {
        let mut value = serde_json::to_value(&profile).unwrap();
        value[field] = json!("private");
        assert!(ProjectPreferences::read(&value.to_string()).is_err());
    }
    for field in ["folder", "run_on_copy_create", "trusted", "credentials"] {
        let mut value = serde_json::to_value(&profile).unwrap();
        value["actions"][0][field] = json!(true);
        assert!(ProjectPreferences::read(&value.to_string()).is_err());
    }
    for scope in ["global", "machine/desk", "harness/fixture"] {
        assert!(DefinitionPath::try_from(format!("{scope}/project.json")).is_err());
        let instruction = DefinitionPath::try_from(format!("{scope}/instructions/style.md")).unwrap();
        assert!(instruction.in_project("other").is_err());
    }
}
