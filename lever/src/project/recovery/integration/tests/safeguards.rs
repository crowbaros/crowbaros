use super::*;

#[test]
fn even_an_assigned_and_reported_guidance_or_settings_file_needs_the_person() {
    let mut kit = Kit::new(&[("text", b"earlier")], 1);
    let folder = scope(&kit.plan.sources[0].copy.working);
    let before = Arc::new(history::capture(&folder, &[], LOOK_LIMITS));
    assert!(kit.keeper.save_start(Start {
        point: "turn".into(),
        project: "p".into(),
        at: 1,
        scope: folder.clone(),
        snapshot: before.clone(),
        large: Default::default(),
    }));
    let protected = [
        "AGENTS.override.md",
        "AGENTS.md",
        "CLAUDE.md",
        ".claude/CLAUDE.md",
        "CLAUDE.local.md",
        "GEMINI.md",
        "opencode.json",
        "docs/opencode.jsonc",
        "docs/AGENTS.override.md",
        "_agent/hooks.json",
        "docs/_agents/plugins/extra",
        ".claude/settings.json",
        ".codex/config.toml",
        ".opencode/plugins/extra",
    ];
    kit.edit(0, "text", "allowed");
    for path in protected {
        kit.edit(0, path, "instructions");
    }
    let mut after = history::capture(&folder, &[], LOOK_LIMITS);
    assert!(kit.keeper.save_end("turn".into(), Ending::new(&before, &mut after)));
    let expected: Vec<_> = protected
        .into_iter()
        .chain(["text"])
        .map(|name| kit.copy(0).join(name).to_string_lossy().into_owned())
        .collect();
    kit.plan.sources[0].assignment = Some(Assignment {
        task: "child".into(),
        point: "turn".into(),
        parent: "parent".into(),
        turn_id: 1,
        automatic: true,
        reported: expected.iter().cloned().collect(),
        expected,
    });
    let manual = kit.compare();
    kit.plan.parent = Some("parent".into());
    let automatic = kit.compare();
    assert_eq!(
        automatic.changes.iter().map(|edit| &*edit.path).collect::<Vec<_>>(),
        ["text"]
    );
    for path in protected {
        let change = manual.changes.iter().find(|edit| edit.path == path).unwrap();
        assert!(change.needs_person.is_some() || change.blocked.is_some(), "{change:?}");
        let selected = vec![change.id.clone()];
        for action in [
            Act::Preview {
                copies: kit.copies(),
                selected: selected.clone(),
            },
            Act::Apply {
                copies: kit.copies(),
                selected,
                preview: "forged".into(),
            },
        ] {
            assert!(kit.job(action).run(|| true).is_err());
        }
    }
    let View::Receipt(saved) = kit.run(kit.all()) else {
        panic!()
    };
    assert_eq!(saved.written, ["text"]);
    assert_eq!(fs::read(kit.root.join("text")).unwrap(), b"allowed");
    for path in protected {
        assert!(!kit.root.join(path).exists());
    }
}

#[test]
fn a_change_with_attributes_blocks_only_that_file_in_the_comparison() {
    let kit = Kit::new(&[("safe", b"old"), ("source", b"old"), ("destination", b"old")], 1);
    for name in ["safe", "source", "destination"] {
        kit.edit(0, name, "new");
    }
    for path in [kit.copy(0).join("source"), kit.root.join("destination")] {
        rustix::fs::setxattr(path, "user.note", b"test", rustix::fs::XattrFlags::empty()).unwrap();
    }
    let comparison = kit.compare();
    for path in ["source", "destination"] {
        let edit = comparison.changes.iter().find(|edit| edit.path == path).unwrap();
        assert!(edit.blocked.is_some());
        let preview = Act::Preview {
            copies: kit.copies(),
            selected: vec![edit.id.clone()],
        };
        assert!(kit.job(preview).run(|| true).is_err());
    }
    let edit = comparison.changes.iter().find(|edit| edit.path == "safe").unwrap();
    let View::Receipt(applied) = kit.run(kit.apply(vec![edit.id.clone()])) else {
        panic!()
    };
    assert_eq!(applied.written, ["safe"]);
    for path in ["source", "destination"] {
        assert_eq!(fs::read(kit.root.join(path)).unwrap(), b"old");
        assert_eq!(fs::read(kit.copy(0).join(path)).unwrap(), b"new");
    }
}

#[test]
fn a_passing_check_with_a_hardlinked_input_cannot_certify_later_changes_through_its_alias() {
    let kit = Kit::new(&[("text", b"before")], 1);
    kit.edit(0, "text", "after");
    let View::Receipt(applied) = kit.run(kit.all()) else {
        panic!()
    };
    let alias = kit.state.join("other");
    fs::write(&alias, b"first").unwrap();
    fs::hard_link(&alias, kit.root.join("dependency")).unwrap();
    let check = Check {
        keeper: kit.keeper.clone(),
        point: applied.point.clone(),
        parent: None,
        registered: kit.plan.registered.clone(),
        revision: kit.plan.project.revision().unwrap(),
        at: 6,
    };
    let mut run = ProjectScriptRun {
        run_id: "test".into(),
        project: "p".into(),
        script_id: "book".into(),
        name: "Check book".into(),
        command: "grep first dependency".into(),
        cwd: applied.destination.path.clone(),
        thread_id: None,
        setup: false,
        status: Status::Starting,
        elapsed_ms: 0,
        stdout: String::new(),
        stderr: String::new(),
        stdout_truncated: false,
        stderr_truncated: false,
        stdout_omitted_bytes: 0,
        stderr_omitted_bytes: 0,
        exit_code: None,
        signal: None,
        diagnostic: None,
    };
    check.record(&run, &applied.destination).unwrap();
    assert_eq!(fs::read(kit.root.join("dependency")).unwrap(), b"first");
    run.status = Status::Succeeded;
    run.exit_code = Some(0);
    check.record(&run, &applied.destination).unwrap();
    fs::write(alias, b"later").unwrap();
    let View::Review {
        receipt,
        current,
        check_current,
        ..
    } = kit.run(Act::Review { point: applied.point })
    else {
        panic!()
    };
    assert!(current);
    assert!(!check_current);
    assert_eq!(receipt.check.as_ref().unwrap().status, Status::Succeeded);
    assert!(receipt.outcome().contains("incomplete file coverage"));
}
