use super::super::guards::tests::quoted;
use super::repository::{at, changed_in, delegate, git, message, pipe, put};
use super::*;
use crate::factory::describe;
use crowbar_protocol::lever::HarnessKind::{self, Antigravity, ClaudeCode, Codex, OpenCode};
use std::os::unix::fs::PermissionsExt;

const KINDS: [HarnessKind; 4] = [ClaudeCode, Codex, OpenCode, Antigravity];
const NOWHERE: &str = "/nobody";

fn limited(source: &Path, kind: HarnessKind) -> CopySource {
    let mut from = delegate(source);
    let task = from.task.as_mut().unwrap();
    task.settings = describe(kind).settings_files;
    task.person.home = NOWHERE.into();
    task.acts_freely = false;
    from
}

fn start(start: CopyStart) -> CreateProjectCopy {
    CreateProjectCopy { start, ..request() }
}

fn starts() -> [CreateProjectCopy; 2] {
    [CopyStart::Current, CopyStart::Revision("HEAD".into())].map(start)
}

fn limiting_files(kind: HarnessKind) -> Vec<String> {
    let files: &[&str] = match kind {
        ClaudeCode => &[".claude/settings.json", ".claude/settings.local.json"],
        Codex => &[
            ".codex/config.toml",
            ".codex/hooks.json",
            ".codex/rules/one.rules",
            ".codex/rules/more/two.rules",
        ],
        Antigravity => &[
            ".agents/hooks.json",
            ".agents/plugins/one/hooks.json",
            ".agent/plugins/two/scripts/check",
            "_agents/plugins.json",
            "_agent/hooks.json",
            ".gemini/config.json",
        ],
        _ => &[
            "opencode.json",
            "opencode.jsonc",
            ".opencode/opencode.json",
            ".opencode/opencode.jsonc",
            ".opencode/agent/one.md",
            ".opencode/agents/more/two.md",
            ".opencode/mode/three.md",
            ".opencode/modes/four.md",
        ],
    };
    files.iter().map(|file| (*file).to_owned()).collect()
}

fn cannot_take(file: &str) -> String {
    format!(
        "A copy can’t take {file}, which can limit what Claude Code may do here. Work in the folder, or ask the person."
    )
}

#[test]
fn every_file_that_limits_a_harness_is_in_the_copy_as_the_folder_has_it_now_or_not_at_all() {
    for kind in KINDS {
        let files = limiting_files(kind);
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let [kept, ignored, removed] = [0, 1, 2].map(|part| {
            let mine = files.iter().enumerate().filter(move |(n, _)| n % 3 == part);
            mine.map(|(_, file)| file.as_str()).collect::<Vec<_>>()
        });
        for shift in 0..3 {
            let mut parts = [&kept, &ignored, &removed];
            parts.rotate_left(shift);
            let [edited, ignored, removed] = parts;
            for file in edited.iter().chain(removed.iter()) {
                put(source, file, r#"{"n":"lax"}"#);
            }
            put(source, ".gitignore", ignored.join("\n"));
            fixture.commit("lax");
            for file in edited.iter().chain(ignored.iter()) {
                put(source, file, r#"{"n":"strict"}"#);
            }
            for file in removed {
                fs::remove_file(source.join(file)).unwrap();
            }
            for asked in &starts() {
                let copy = fixture.made(asked, limited(source, kind)).unwrap();
                for file in edited.iter().chain(ignored.iter()) {
                    let copied = fs::read(at(&copy).join(file)).unwrap();
                    assert_eq!(copied, br#"{"n":"strict"}"#, "{kind:?} {file} {asked:?}");
                }
                for file in removed {
                    assert!(!at(&copy).join(file).exists(), "{kind:?} {file} {asked:?}");
                }
                assert_eq!(changed_in(at(&copy), None), Default::default(), "{kind:?} {asked:?}");
            }
            for file in edited.iter().chain(ignored.iter()) {
                fs::remove_file(source.join(file)).unwrap();
            }
            git(source, &["rm", "-r", "-q", "--cached", "--ignore-unmatch", "."]);
        }
    }
}

#[test]
fn a_file_that_limits_a_harness_and_cannot_be_copied_refuses_the_copy_by_its_name() {
    for kind in KINDS {
        for file in limiting_files(kind) {
            let fixture = Fixture::repository();
            let source = &fixture.source;
            fixture.commit("first");
            put(source, &file, "{}");
            let refused = |asked: &CreateProjectCopy| {
                let said = message(fixture.made(asked, limited(source, kind)));
                assert_eq!(said, cannot_take(&file), "{kind:?}");
            };
            for left_out in Path::new(&file).ancestors().filter(|path| *path != Path::new("")) {
                for mut asked in starts() {
                    asked.exclude = vec![left_out.to_str().unwrap().into()];
                    refused(&asked);
                }
            }
            fs::rename(source.join(&file), fixture.root.join("kept")).unwrap();
            symlink(fixture.root.join("kept"), source.join(&file)).unwrap();
            starts().iter().for_each(refused);
        }
    }
    for tracked in [false, true] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let file = ".codex/rules/.env.rules";
        if tracked {
            put(source, file, "lax");
        }
        fixture.commit("first");
        put(source, file, "strict");
        let refused = message(fixture.made(&request(), limited(source, Codex)));
        assert_eq!(refused, cannot_take(file));
    }
}

#[test]
fn a_copy_from_another_start_gives_a_harness_nothing_to_follow_that_the_folder_does_not_have() {
    for (kind, file) in [
        (ClaudeCode, ".claude/commands/ship.md"),
        (ClaudeCode, ".claude/hooks/check"),
        (ClaudeCode, ".mcp.json"),
        (Codex, ".codex/agents/ship.toml"),
        (OpenCode, ".opencode/plugin/x.js"),
        (OpenCode, ".opencode/tool/deep/y.ts"),
    ] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let settings = &limiting_files(kind)[0];
        fixture.commit("first");
        git(source, &["checkout", "-q", "-b", "other"]);
        put(source, file, "theirs");
        put(source, settings, r#"{"n":"theirs"}"#);
        fixture.commit("theirs");
        git(source, &["checkout", "-q", "main"]);
        put(source, settings, r#"{"n":"ours"}"#);
        let other = start(CopyStart::Branch("other".into()));
        let mut free = limited(source, kind);
        free.task.as_mut().unwrap().acts_freely = true;
        let copy = fixture.made(&other, free).unwrap();
        assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"theirs");
        assert_eq!(fs::read(at(&copy).join(settings)).unwrap(), br#"{"n":"ours"}"#);

        let made = || fixture.made(&other, limited(source, kind));
        let refused = |differs: &str| {
            assert_eq!(
                message(made()),
                format!(
                    "A copy can’t start there. {file} {differs} {}, and Claude Code follows it. Leave out start.",
                    source.display()
                )
            );
        };
        refused("is not in");
        for ours in ["ours", "THEIRS"] {
            put(source, file, ours);
            refused("differs from the one in");
        }
        put(source, file, "theirs");
        let mode = |mode| fs::set_permissions(source.join(file), fs::Permissions::from_mode(mode)).unwrap();
        mode(0o700);
        refused("differs from the one in");
        git(source, &["config", "core.filemode", "false"]);
        made().unwrap();
        git(source, &["config", "core.filemode", "true"]);
        mode(0o600);
        let copy = made().unwrap();
        assert_eq!(fs::read(at(&copy).join(settings)).unwrap(), br#"{"n":"ours"}"#);
        put(source, file, "ours");
        let copy = fixture.made(&request(), limited(source, kind)).unwrap();
        assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"ours");
        let mut without = request();
        without.exclude = vec![file.into()];
        let refused = message(fixture.made(&without, limited(source, kind)));
        assert_eq!(refused, cannot_take(file));
        without.exclude = vec!["page".into(), format!("{file}-other")];
        fixture.made(&without, limited(source, kind)).unwrap();
    }
    let fixture = Fixture::repository();
    let source = &fixture.source;
    let file = ".claude/secrets/check";
    put(source, file, "committed");
    fixture.commit("first");
    put(source, file, "edited");
    let refused = message(fixture.made(&request(), limited(source, ClaudeCode)));
    assert_eq!(refused, cannot_take(file));
}

fn hooked(kind: HarnessKind, command: &str) -> String {
    match kind {
        OpenCode => format!(r#"{{"plugin":["opencode-notes",["{command}",{{}}]]}}"#),
        _ => format!(
            r#"{{"hooks":{{"PreToolUse":[{{"matcher":"Bash","hooks":[{{"type":"command","command":"{command}"}}]}}]}}}}"#
        ),
    }
}

#[test]
fn a_copy_from_another_start_keeps_every_program_that_guards_the_folder() {
    let own = "\\\"$CLAUDE_PROJECT_DIR\\\"/.claude/hooks/guard --strict";
    for (kind, settings, text, file) in [
        (
            ClaudeCode,
            ".claude/settings.json",
            hooked(ClaudeCode, own),
            ".claude/hooks/guard",
        ),
        (
            ClaudeCode,
            ".claude/settings.json",
            hooked(ClaudeCode, own),
            ".claude/hooks/lib/rules",
        ),
        (
            ClaudeCode,
            ".claude/settings.local.json",
            hooked(ClaudeCode, "sh $CLAUDE_PROJECT_DIR/scripts/guard.sh"),
            "scripts/guard.sh",
        ),
        (
            Codex,
            ".codex/hooks.json",
            hooked(Codex, "sh ./scripts/guard.sh"),
            "scripts/guard.sh",
        ),
        (
            Codex,
            ".codex/config.toml",
            "[[hooks.PreToolUse]]\nhooks = [{ command = \"sh .codex/guard\" }]".into(),
            ".codex/guard",
        ),
        (
            OpenCode,
            "opencode.json",
            hooked(OpenCode, "./guards/one.js"),
            "guards/one.js",
        ),
        (
            OpenCode,
            "opencode.jsonc",
            r#"{"permission":"{file:./rules/all}"}"#.into(),
            "rules/all",
        ),
        (OpenCode, "opencode.json", "{}".into(), ".opencode/plugin/guard.js"),
        (OpenCode, "opencode.json", "{}".into(), ".opencode/plugins/guard.js"),
        (OpenCode, "opencode.json", "{}".into(), ".opencode/tool/bash.ts"),
        (OpenCode, "opencode.json", "{}".into(), ".opencode/tools/bash.ts"),
    ] {
        for acts_freely in [false, true] {
            let fixture = Fixture::repository();
            let source = &fixture.source;
            let made = |asked: &CreateProjectCopy| {
                let mut from = limited(source, kind);
                from.task.as_mut().unwrap().acts_freely = acts_freely;
                fixture.made(asked, from)
            };
            let commit = |guard: Option<&str>| {
                put(source, settings, "{}");
                match guard {
                    Some(guard) => put(source, file, guard),
                    None => drop(fs::remove_file(source.join(file))),
                }
                start(CopyStart::Revision(fixture.commit("start")))
            };
            let [without, lax, same] = [None, Some("lax"), Some("strict")].map(commit);
            put(source, settings, &text);
            let refused = |asked: &CreateProjectCopy, differs: &str| {
                let expected = format!(
                    "A copy can’t start there. {file} {differs} {}, and Claude Code follows it. Leave out start.",
                    source.display()
                );
                assert_eq!(message(made(asked)), expected, "{settings}");
            };
            refused(&lax, "differs from the one in");
            for ignored in [file, ""] {
                put(source, ".gitignore", ignored);
                refused(&without, "is only in");
                git(source, &["rm", "-q", "--cached", "--ignore-unmatch", "--", file]);
            }
            for asked in [&same, &request()] {
                let copy = made(asked).unwrap();
                assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"strict", "{file}");
                assert_eq!(fs::read(at(&copy).join(settings)).unwrap(), text.as_bytes(), "{file}");
            }
            for left_out in Path::new(file).ancestors().filter(|path| *path != Path::new("")) {
                let mut without_it = request();
                without_it.exclude = vec![left_out.to_str().unwrap().into()];
                let said = message(made(&without_it));
                assert!(said.starts_with("A copy can’t take "), "{left_out:?} {said}");
            }

            put(source, ".gitignore", file);
            let is_named = file != ".claude/hooks/lib/rules";
            let left_out = |asked: &CreateProjectCopy, reason| {
                let copy = made(asked).unwrap();
                assert!(!at(&copy).join(file).exists());
                let named = |row: &CopyExclusions| row.reason == reason && row.examples.contains(&file.to_owned());
                assert!(copy.exclusions.iter().any(named), "{file} {:?}", copy.exclusions);
            };
            for asked in [&without, &request()] {
                if is_named {
                    let copy = made(asked).unwrap();
                    assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"strict", "{file}");
                    assert_eq!(changed_in(at(&copy), None), Default::default(), "{file}");
                } else {
                    left_out(asked, CopyExclusion::Ignored);
                }
            }
            refused(&lax, "differs from the one in");
            fs::remove_file(source.join(".gitignore")).unwrap();
            fs::rename(source.join(file), fixture.root.join("kept")).unwrap();
            symlink(fixture.root.join("kept"), source.join(file)).unwrap();
            for asked in [&without, &request()] {
                if is_named {
                    assert_eq!(message(made(asked)), cannot_take(file));
                } else {
                    left_out(asked, CopyExclusion::Link);
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Kept {
    Committed,
    Edited,
    Untracked,
    Ignored,
    Generated,
    Sensitive,
    Linked,
    HardLinked,
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { cases: 64, failure_persistence: None, ..Default::default() })]

    #[test]
    fn a_guard_is_in_the_finished_copy_as_it_is_in_the_folder_or_the_copy_is_refused_by_its_name(
        kind in proptest::sample::select(KINDS.to_vec()),
        kept in proptest::sample::select(vec![
            Kept::Committed, Kept::Edited, Kept::Untracked, Kept::Ignored,
            Kept::Generated, Kept::Sensitive, Kept::Linked, Kept::HardLinked,
        ]),
        name in "[a-z][a-z '$&=,\u{e9}-]{0,6}[a-z]",
        style in 0..6usize,
        runs in proptest::bool::ANY,
        is_current in proptest::bool::ANY,
        is_link_ignored in proptest::bool::ANY,
        acts_freely in proptest::bool::ANY,
    ) {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let folder = match kept {
            Kept::Generated => "target",
            Kept::Sensitive => "secrets",
            _ => "own tools",
        };
        let file = format!("{folder}/{name}");
        let settings = match kind {
            OpenCode => ("opencode.json", serde_json::json!({"plugin":[format!("./{file}")]})),
            _ => {
                let hook = serde_json::json!({"type":"command","command":format!("exec {}", quoted(&file, style))});
                let hooks = serde_json::json!({"hooks":{"PreToolUse":[{"hooks":[hook]}]}});
                let file = match kind {
                    Codex => ".codex/hooks.json",
                    Antigravity => ".agents/hooks.json",
                    _ => ".claude/settings.json",
                };
                (file, hooks)
            }
        };
        put(source, settings.0, settings.1.to_string());
        if matches!(kept, Kept::Committed | Kept::Edited) {
            put(source, &file, "first");
        }
        fixture.commit("first");
        let place = source.join(&file);
        if !matches!(kept, Kept::Committed) {
            put(source, &file, "strict");
        }
        match kept {
            Kept::Ignored => put(source, ".gitignore", "/own tools/\n"),
            Kept::Linked | Kept::HardLinked => {
                let other = fixture.root.join("kept");
                fs::rename(&place, &other).unwrap();
                if matches!(kept, Kept::Linked) {
                    symlink(other, &place).unwrap();
                } else {
                    fs::hard_link(other, &place).unwrap();
                }
                if is_link_ignored {
                    put(source, ".gitignore", "/own tools/\n");
                }
            }
            _ => {}
        }
        if runs {
            fs::set_permissions(&place, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut from = limited(source, kind);
        from.task.as_mut().unwrap().acts_freely = acts_freely;
        let asked = &starts()[usize::from(!is_current)];
        let is_taken = match kept {
            Kept::Committed => is_current || !runs,
            Kept::Edited | Kept::Untracked => is_current,
            Kept::Ignored | Kept::Generated | Kept::Sensitive => true,
            Kept::Linked | Kept::HardLinked => false,
        };
        match fixture.made(asked, from) {
            Ok(copy) if matches!(kept, Kept::Sensitive) => {
                proptest::prop_assert!(is_taken, "{file}");
                proptest::prop_assert!(!at(&copy).join(&file).exists());
                let is_listed = copy.exclusions.iter().any(|row| row.reason == CopyExclusion::Sensitive);
                proptest::prop_assert!(is_listed, "{:?}", copy.exclusions);
            }
            Ok(copy) => {
                proptest::prop_assert!(is_taken, "{kept:?} {file}");
                let copied = at(&copy).join(&file);
                proptest::prop_assert_eq!(fs::read(&copied).unwrap(), fs::read(&place).unwrap());
                proptest::prop_assert_eq!(copied.metadata().unwrap().permissions().mode() & 0o100 != 0, runs);
                proptest::prop_assert_eq!(changed_in(at(&copy), None), Default::default());
            }
            Err(error) => {
                proptest::prop_assert!(!is_taken, "{kept:?} {file} {error:?}");
                proptest::prop_assert!(error.message().contains(&file), "{error:?}");
            }
        }
    }
}

#[test]
fn a_guard_named_through_the_folder_above_refuses_the_copy_and_one_that_never_leaves_the_folder_guards_the_copy_too() {
    let command = |used: &str| format!("sh \\\"$CLAUDE_PROJECT_DIR\\\"/{used}");
    for (kind, settings, used, file) in [
        (ClaudeCode, ".claude/settings.json", "../guard.sh", None),
        (
            ClaudeCode,
            ".claude/settings.json",
            "tools/../scripts/guard.sh",
            Some("scripts/guard.sh"),
        ),
        (ClaudeCode, ".claude/settings.json", "../source/scripts/guard.sh", None),
        (Codex, ".codex/hooks.json", "../source/scripts/guard.sh", None),
        (ClaudeCode, ".claude/settings.json", "linked/../guard.sh", None),
        (Antigravity, ".agents/plugins.json", "../../own rules", None),
        (ClaudeCode, ".claude/settings.json", "../own rules/guard.sh", None),
        (Codex, ".codex/hooks.json", "../guard.sh", None),
        (
            Antigravity,
            ".agents/hooks.json",
            "../scripts/guard.sh",
            Some("scripts/guard.sh"),
        ),
        (Antigravity, ".agents/hooks.json", "../../guard.sh", None),
        (OpenCode, "opencode.json", "../guard.sh", None),
        (
            OpenCode,
            "opencode.json",
            "tools/../scripts/guard.sh",
            Some("scripts/guard.sh"),
        ),
        (
            OpenCode,
            ".opencode/opencode.json",
            "../scripts/guard.sh",
            Some("scripts/guard.sh"),
        ),
        (OpenCode, ".opencode/opencode.json", "../../guard.sh", None),
    ] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        put(source, "tools/note", "note");
        put(&fixture.root, "own rules/deep/note", "note");
        symlink(fixture.root.join("own rules/deep"), source.join("linked")).unwrap();
        let text = match kind {
            OpenCode => hooked(kind, used),
            _ => hooked(
                kind,
                &command(&format!("{used}\\\"\\\"")).replace("own rules", "own\\\\ rules"),
            ),
        };
        put(source, settings, text);
        fixture.commit("first");
        let made = || {
            let mut from = limited(source, kind);
            from.task.as_mut().unwrap().acts_freely = true;
            fixture.made(&request(), from)
        };
        if !used.ends_with("own rules") {
            made().unwrap();
        }
        put(source, ".gitignore", "guard.sh\n");
        put(&fixture.root, "guard.sh", "exit 2");
        put(&fixture.root, "own rules/guard.sh", "exit 2");
        put(source, "scripts/guard.sh", "exit 2");
        if let Some(file) = file {
            let copy = made().unwrap();
            assert_eq!(fs::read(at(&copy).join(file)).unwrap(), b"exit 2", "{settings} {used}");
            let beside = Path::new(settings).parent().unwrap();
            let read_in = if matches!(kind, Antigravity | OpenCode) {
                beside
            } else {
                Path::new("")
            };
            let guard = at(&copy).join(read_in).join(used);
            let ran = std::process::Command::new("/bin/sh").arg(guard).status().unwrap();
            assert_eq!(ran.code(), Some(2), "{settings} {used}");
        } else {
            let said = message(made());
            let named = said.strip_prefix("A copy can’t take ").unwrap();
            assert!(
                used.contains(named.split_once(", which").unwrap().0.trim_start_matches(".claude/")),
                "{settings} {used} {said}"
            );
        }
    }
}

#[test]
fn a_hook_that_only_looks_for_a_climbing_path_or_a_file_is_no_reason_to_refuse_a_copy() {
    for command in [
        "python3 -c \"import sys; sys.exit(2 if '..' in sys.stdin.read() else 0)\"",
        "python3 -c \"import sys; sys.exit(2 if '../' in sys.stdin.read() else 0)\"",
        r"jq -r .tool_input.file_path | grep -q '\.\./' && exit 2",
        r"grep -qE '(^|/)\.\.(/|$)' && exit 2",
        "case \"$(cat)\" in *../../*|*/..*) exit 2;; esac",
        "ls .. ../ ../.. \"$CLAUDE_PROJECT_DIR\"/.. scripts/..",
        "python3 -c \"import sys; t = sys.stdin.read(); sys.exit(2 if any(p in t for p in ['package-lock.json', '.git/']) else 0)\"",
    ] {
        for (kind, settings) in [
            (ClaudeCode, ".claude/settings.json"),
            (Codex, ".codex/hooks.json"),
            (Antigravity, ".agents/hooks.json"),
        ] {
            let fixture = Fixture::repository();
            let source = &fixture.source;
            let hook = serde_json::json!({"hooks":[{"type":"command","command":command}]});
            let hooks = serde_json::json!({"hooks":{"PreToolUse":[hook]}}).to_string();
            put(source, settings, &hooks);
            put(source, "scripts/note", "note");
            put(source, "package-lock.json", "{}");
            fixture.commit("first");
            let copy = fixture.made(&request(), limited(source, kind)).unwrap();
            assert_eq!(
                fs::read(at(&copy).join(settings)).unwrap(),
                hooks.as_bytes(),
                "{command}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Private {
    Committed,
    Edited,
    Untracked,
    Ignored,
    Linked,
}

#[test]
fn a_file_with_a_sensitive_name_that_a_hook_names_is_left_out_and_listed_unless_it_is_a_script() {
    let kinds = [
        (ClaudeCode, ".claude/settings.json"),
        (Codex, ".codex/hooks.json"),
        (Antigravity, ".agents/hooks.json"),
        (OpenCode, "opencode.json"),
    ];
    let states = [
        Private::Committed,
        Private::Edited,
        Private::Untracked,
        Private::Ignored,
        Private::Linked,
    ];
    for (at_file, (file, text, runs, is_script, is_script_as_a_link)) in [
        (".env", "MODE=own", false, false, false),
        (".env", "MODE=own", true, false, false),
        ("certs/dev.pem", "", true, false, false),
        ("web/.env.local", "MODE=own", false, false, false),
        ("secrets/list", "one", false, false, false),
        (".claude/hooks/.env", "", false, false, false),
        ("deploy.key", "", false, false, false),
        (".env.sh", "exit 2", false, true, true),
        ("secrets/check", "#!/bin/sh\nexit 2", false, true, false),
        ("secrets/check", "exit 2", true, false, false),
        (".secrets/guard.mjs", "export {}", false, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        for (at_state, state) in states.into_iter().enumerate() {
            let (kind, settings) = kinds[(at_file + at_state) % kinds.len()];
            let case = format!("{kind:?} {file} {state:?}");
            let fixture = Fixture::repository();
            let source = &fixture.source;
            let command = format!("python3 -c \"import sys; sys.exit(2 if '{file}' in sys.stdin.read() else 0)\"");
            let named = match kind {
                OpenCode => serde_json::json!({"provider":{"own":{"key":format!("{{file:./{file}}}")}}}),
                _ => serde_json::json!({"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":command}]}]}}),
            };
            put(source, settings, named.to_string());
            let write = |text: &str| {
                put(source, file, text);
                let mode = if runs { 0o755 } else { 0o644 };
                fs::set_permissions(source.join(file), fs::Permissions::from_mode(mode)).unwrap();
            };
            match state {
                Private::Committed => write(text),
                Private::Edited => write("first"),
                _ => {}
            }
            fixture.commit("first");
            write(text);
            match state {
                Private::Ignored => put(source, ".gitignore", file),
                Private::Linked => {
                    let other = fixture.root.join("kept");
                    fs::rename(source.join(file), &other).unwrap();
                    symlink(other, source.join(file)).unwrap();
                }
                _ => {}
            }
            let is_refused = match state {
                Private::Committed => false,
                Private::Linked => is_script_as_a_link,
                _ => is_script,
            };
            for (asked, keeps_modes) in starts().iter().flat_map(|asked| [(asked, "true"), (asked, "false")]) {
                git(source, &["config", "core.fileMode", keeps_modes]);
                let made = fixture.made(asked, limited(source, kind));
                if is_refused {
                    let said = message(made);
                    assert!(
                        said.contains(&format!("{file}, which can limit")) || said.contains(&format!("{file} differs")),
                        "{case} {said}"
                    );
                    continue;
                }
                let copy = made.unwrap();
                let (kept, reason) = match state {
                    Private::Committed => (Some(text), None),
                    Private::Edited => (Some("first"), Some(CopyExclusion::SensitiveEdit)),
                    _ => (None, Some(CopyExclusion::Sensitive)),
                };
                let copied = fs::read_to_string(at(&copy).join(file)).ok();
                assert_eq!(copied.as_deref(), kept, "{case}");
                let listed: Vec<_> = copy.exclusions.iter().map(|row| (row.reason, row.count)).collect();
                assert_eq!(listed, Vec::from_iter(reason.map(|reason| (reason, 1))), "{case}");
                let mut shown = copy.exclusions.iter().flat_map(|row| &row.examples);
                assert!(shown.all(|name| Path::new(file).starts_with(name)), "{case}");
            }
        }
    }
}

#[test]
fn a_file_that_guards_nothing_refuses_only_a_limited_parents_copy_from_another_start() {
    for (kind, file) in [
        (ClaudeCode, ".claude/commands/ship.md"),
        (Codex, ".codex/agents/ship.toml"),
        (OpenCode, ".opencode/skill/ship/SKILL.md"),
    ] {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        let without = start(CopyStart::Revision(fixture.commit("first")));
        put(source, file, "theirs");
        let theirs = start(CopyStart::Revision(fixture.commit("second")));
        put(source, file, "ours");
        put(source, "scripts/guard.sh", "ours");
        for (asked, differs) in [(&without, "is only in"), (&theirs, "differs from the one in")] {
            let said = message(fixture.made(asked, limited(source, kind)));
            assert!(said.contains(&format!("{file} {differs} ")), "{said}");
            let mut free = limited(source, kind);
            free.task.as_mut().unwrap().acts_freely = true;
            fixture.made(asked, free).unwrap();
        }
    }
}

#[test]
fn a_copy_gives_a_harness_nothing_to_follow_from_the_folders_above_it() {
    for (kind, file, only_limited, also_in_git) in [
        (OpenCode, "opencode.json", false, true),
        (OpenCode, ".opencode/agent/loose.md", false, true),
        (OpenCode, ".opencode/plugin/x.js", false, true),
        (OpenCode, ".opencode/command/ship.md", true, true),
        (OpenCode, ".opencode/skills/ship/SKILL.md", true, true),
        (Codex, ".codex/config.toml", false, false),
        (Codex, ".codex/agents/ship.toml", true, false),
        (ClaudeCode, ".mcp.json", true, true),
        (ClaudeCode, ".claude/commands/ship.md", true, false),
        (ClaudeCode, ".claude/skills/ship/SKILL.md", true, false),
    ] {
        for has_git in [false, true] {
            let fixture = if has_git { Fixture::repository() } else { Fixture::new() };
            let source = &fixture.source;
            if has_git {
                fixture.commit("first");
            } else if kind == Codex {
                fs::create_dir(fixture.root.join(".git")).unwrap();
            }
            let made = |acts_freely, own: &Path| {
                let mut from = limited(source, kind);
                let task = from.task.as_mut().unwrap();
                task.acts_freely = acts_freely;
                task.person.folders = vec![own.to_owned()];
                fixture
                    .made(&request(), from)
                    .map(|_| ())
                    .map_err(|error| error.message().to_owned())
            };
            let nowhere = Path::new(NOWHERE);
            let top = Path::new(file).iter().next().unwrap();
            let place = fixture.state.join(Path::new(file).iter().take(2).collect::<PathBuf>());
            for empty in ["bin", "plugin", "skills"] {
                fs::create_dir_all(fixture.state.join(".opencode").join(empty)).unwrap();
            }
            made(false, nowhere).unwrap();
            put(&fixture.state, file, "{}");
            let refused = Err(format!(
                "Claude Code would follow {} in a copy, but not in {}. Work in the folder, or ask the person.",
                place.display(),
                source.display()
            ));
            let taken = has_git && !also_in_git;
            assert_eq!(
                made(false, nowhere),
                if taken { Ok(()) } else { refused.clone() },
                "{file} {has_git}"
            );
            assert_eq!(
                made(true, nowhere),
                if taken || only_limited { Ok(()) } else { refused },
                "{file} {has_git}"
            );
            made(false, place.parent().unwrap()).unwrap();
            fs::rename(fixture.state.join(top), fixture.root.join(top)).unwrap();
            made(false, nowhere).unwrap();
        }
    }
}

#[test]
fn settings_above_a_repository_that_the_copy_would_lose_refuse_it() {
    for file in ["opencode.json", ".opencode/modes/one.md", ".opencode/plugin/guard.js"] {
        let fixture = Fixture::new();
        let project = fixture.root.join("work/proj");
        put(&project, "page", "page");
        git(&project, &["init", "-q", "-b", "main"]);
        put(&fixture.root.join("work"), file, "{}");
        let place = fixture
            .root
            .join("work")
            .join(Path::new(file).iter().take(2).collect::<PathBuf>());
        let refused = message(fixture.made(&request(), limited(&project, OpenCode)));
        assert_eq!(refused, cannot_take(place.to_str().unwrap()));
    }
}

struct Home {
    fixture: Fixture,
    home: PathBuf,
    project: PathBuf,
    variables: Option<(&'static str, String)>,
}

impl Home {
    fn new() -> Self {
        let fixture = Fixture::new();
        let home = fixture.root.join("home");
        let project = home.join("code/proj");
        put(&project, "page", "page");
        Self {
            fixture,
            home,
            project,
            variables: None,
        }
    }

    fn copy(&self, kind: HarnessKind) -> std::result::Result<ProjectCopy, String> {
        let mut source = limited(&self.project, kind);
        let task = source.task.as_mut().unwrap();
        task.acts_freely = true;
        task.settings.above = SettingsAbove::Never;
        task.person = PersonSettings {
            home: self.home.clone(),
            folders: Vec::new(),
            files: vec![self.home.join("own.json"), self.home.join("own")],
            variables: self.variables.iter().cloned().collect(),
        };
        let made = self.fixture.made(&request(), source);
        made.map_err(|error| error.message().to_owned())
    }
}

fn refusal(file: &str, rule: &str) -> String {
    format!("{file} has a rule for {rule}, which would not hold in a copy. Work in the folder, or ask the person.")
}

#[test]
fn a_rule_that_names_a_path_in_the_folder_refuses_the_copy_wherever_the_rule_is() {
    let claude = |list: &str, rule: &str| format!(r#"{{"permissions":{{"{list}":["Bash(rm *)","{rule}"]}}}}"#);
    let at = Home::new();
    let full = at.project.display().to_string();
    let own = at.home.join("own.json").display().to_string();
    let mut places = Vec::new();
    for list in ["deny", "ask"] {
        for (rule, named) in [
            (format!("Read(/{full}/private/**)"), format!("{full}/private/**")),
            (format!("Edit(/{full})"), full.clone()),
            (format!("Read(/{full}*)"), format!("{full}*")),
            ("Read(~/code/proj/private/**)".into(), "~/code/proj/private/**".into()),
            ("Bash(cat $HOME/code/proj/key *)".into(), "$HOME/code/proj/key".into()),
        ] {
            places.push((ClaudeCode, claude(list, &rule), named));
        }
    }
    let sandbox = |key: &str| format!(r#"{{"sandbox":{{"filesystem":{{"{key}":["~/code/proj/key"]}}}}}}"#);
    for key in ["denyRead", "denyWrite"] {
        places.push((ClaudeCode, sandbox(key), "~/code/proj/key".into()));
    }
    let below = format!("{full}/private/*");
    for settings in [
        format!(r#"{{"permission":{{"edit":{{"*":"allow","{below}":"deny"}}}}}}"#),
        format!(r#"{{"permission":{{"edit":{{"{below}":"ask"}}}}}}"#),
        format!(r#"{{"agent":{{"build":{{"permission":{{"read":{{"{below}":"{{env:EFFECT}}"}}}}}}}}}}"#),
        format!(r#"{{"permissions":[{{"action":"read","resource":"{below}","effect":"deny"}}]}}"#),
    ] {
        places.push((OpenCode, settings, below.clone()));
    }
    for (kind, text, named) in places {
        for (root, file, shown) in [
            (
                &at.project,
                limiting_files(kind)[0].as_str(),
                limiting_files(kind)[0].clone(),
            ),
            (&at.home, "own.json", own.clone()),
            (&at.home, "own/10.json", own.replace("own.json", "own/10.json")),
        ] {
            put(root, file, &text);
            assert_eq!(at.copy(kind).unwrap_err(), refusal(&shown, &named), "{kind:?} {text}");
            put(root, file, "");
            at.copy(kind).unwrap();
            fs::remove_file(root.join(file)).unwrap();
        }
    }
    let commented = format!("{{\n// \"/x\"\n\"permission\": {{\"read\": {{\"{below}\": \"deny\", /* all */ }}}},}}");
    put(&at.project, "opencode.jsonc", commented);
    assert_eq!(at.copy(OpenCode).unwrap_err(), refusal("opencode.jsonc", &below));
    fs::remove_file(at.project.join("opencode.jsonc")).unwrap();
    let agent = format!("---\nmode: primary\npermission:\n  read:\n    \"{below}\": deny\n---\nHelp.\n");
    put(&at.project, ".opencode/agent/careful.md", &agent);
    assert_eq!(
        at.copy(OpenCode).unwrap_err(),
        refusal(".opencode/agent/careful.md", &below)
    );
    let continued = agent.replace(
        &format!("read:\n    \"{below}\": deny"),
        &format!("read: {{\"{below}\": deny, \"*\": allow,\n    \"page\": allow}}"),
    );
    assert_ne!(continued, agent);
    for agent in [
        agent.replace("deny", "deny # never allow"),
        format!("\u{feff}{agent}"),
        continued,
    ] {
        put(&at.project, ".opencode/agent/careful.md", &agent);
        assert_eq!(
            at.copy(OpenCode).unwrap_err(),
            refusal(".opencode/agent/careful.md", &below)
        );
    }
    put(
        &at.project,
        ".opencode/agent/careful.md",
        agent.replace("deny", "allow"),
    );
    at.copy(OpenCode).unwrap();
    let moved = at.home.join("dotfiles.json");
    fs::write(&moved, claude("deny", "Read(~/code/proj/key)")).unwrap();
    symlink(&moved, at.home.join("own.json")).unwrap();
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), refusal(&own, "~/code/proj/key"));
    at.copy(Codex).unwrap();
}

#[test]
fn a_rule_in_settings_that_a_variable_holds_counts_like_one_in_a_file() {
    let mut at = Home::new();
    let below = format!("{}/private/*", at.project.display());
    for (effect, refuses) in [("deny", true), ("ask", true), ("allow", false)] {
        let settings = format!("{{\n// rules\n\"permission\":{{\"edit\":{{\"{below}\":\"{effect}\"}}}},}}");
        at.variables = Some(("OPENCODE_CONFIG_CONTENT", settings));
        let refused = refuses.then(|| refusal("OPENCODE_CONFIG_CONTENT", &below));
        assert_eq!(at.copy(OpenCode).err(), refused, "{effect}");
    }
}

fn with_own_settings(at: &Home, kind: HarnessKind, env: &[(&str, &str)]) -> std::result::Result<ProjectCopy, String> {
    let spec = describe(kind);
    let mut config = crate::settings::to_harness_config(&spec.builtin_instance.unwrap()());
    config.env.push(("HOME".into(), at.home.to_str().unwrap().into()));
    config
        .env
        .extend(env.iter().map(|(name, value)| ((*name).into(), (*value).into())));
    let mut source = limited(&at.project, kind);
    let task = source.task.as_mut().unwrap();
    task.acts_freely = true;
    task.settings.above = SettingsAbove::Never;
    task.person = spec.person_settings(&config);
    task.person.files.retain(|file| !file.starts_with("/etc"));
    let made = at.fixture.made(&request(), source);
    made.map_err(|error| error.message().to_owned())
}

fn cannot_read(file: &str) -> String {
    format!(
        "Lever can’t read {file}, so it can’t tell whether its rules would hold in a copy. Work in the folder, or ask the person."
    )
}

#[test]
fn explicit_settings_of_opencode_count_whatever_their_name_and_refuse_the_copy_when_they_cannot_be_read() {
    let at = Home::new();
    let below = format!("{}/private/*", at.project.display());
    let own = at.home.join("own.conf");
    let own = own.to_str().unwrap();
    let rule = format!(r#"{{"permission":{{"edit":{{"{below}":"deny"}}}}}}"#);
    for (text, refused) in [
        (rule.as_str(), Some(None)),
        ("{", Some(Some(()))),
        ("\"deny\"", Some(Some(()))),
        ("{}", None),
        (" ", None),
    ] {
        fs::write(own, text).unwrap();
        for (env, shown) in [
            (("OPENCODE_CONFIG", own), own),
            (("OPENCODE_CONFIG_CONTENT", text), "OPENCODE_CONFIG_CONTENT"),
        ] {
            let expected = refused.map(|unreadable| match unreadable {
                Some(()) => cannot_read(shown),
                None => refusal(shown, &below),
            });
            assert_eq!(with_own_settings(&at, OpenCode, &[env]).err(), expected, "{text:?}");
        }
    }
    put(&at.home, ".config/opencode/agent/notes.txt", "not an agent");
    put(&at.project, ".opencode/agent/notes.txt", "not an agent");
    with_own_settings(&at, OpenCode, &[]).unwrap();
}

#[test]
fn the_persons_own_rules_of_antigravity_refuse_a_copy_they_would_not_hold_in() {
    let at = Home::new();
    let full = at.project.display().to_string();
    let rules = |list: &str, rule: &str| format!(r#"{{"permissions":{{"{list}":["command(rm)","{rule}"]}}}}"#);
    let project = |list: &str| {
        format!(
            r#"{{"projectResources":{{"resources":[{{"folderUri":"file://{full}"}}]}},"permissionGrants":{{"permissionGrants":{{"{list}":["command(rm)"]}}}}}}"#
        )
    };
    let key = format!("read_file({full}/key)");
    for file in [
        "antigravity-cli/settings.json",
        "config/config.json",
        "config/projects/p-1.json",
    ] {
        let file = format!(".gemini/{file}");
        let shown = at.home.join(&file).display().to_string();
        for (text, refused) in [
            (rules("deny", &key), Some(refusal(&shown, &format!("{full}/key")))),
            (
                rules("ask", "write_file(~/code/proj/key)"),
                Some(refusal(&shown, "~/code/proj/key")),
            ),
            (rules("allow", &key), None),
            (rules("deny", "read_file(/elsewhere)"), None),
            ("{".into(), Some(cannot_read(&shown))),
        ] {
            put(&at.home, &file, &text);
            assert_eq!(with_own_settings(&at, Antigravity, &[]).err(), refused, "{text}");
        }
        for list in ["deny", "ask", "allow"] {
            put(&at.home, &file, project(list));
            let refused = file.contains("projects") && list != "allow";
            let refused = refused.then(|| refusal(&shown, &full));
            assert_eq!(with_own_settings(&at, Antigravity, &[]).err(), refused, "{file} {list}");
        }
        fs::remove_file(at.home.join(&file)).unwrap();
    }
}

#[test]
fn a_state_file_of_claude_code_that_cannot_be_read_refuses_the_copy() {
    let at = Home::new();
    let own = at.home.join("own");
    for (env, file) in [
        (vec![], ".claude.json"),
        (vec![], ".claude/.config.json"),
        (vec![("CLAUDE_CONFIG_DIR", own.to_str().unwrap())], "own/.claude.json"),
        (vec![("CLAUDE_CONFIG_DIR", own.to_str().unwrap())], "own/.config.json"),
    ] {
        put(&at.home, file, r#"{"projects":{}}"#);
        with_own_settings(&at, ClaudeCode, &env).unwrap();
        put(&at.home, file, "{");
        let shown = at.home.join(file).display().to_string();
        assert_eq!(
            with_own_settings(&at, ClaudeCode, &env).unwrap_err(),
            cannot_read(&shown)
        );
        fs::remove_file(at.home.join(file)).unwrap();
    }
}

#[test]
fn a_rule_for_another_folder_or_one_that_allows_does_not_refuse_a_copy() {
    let at = Home::new();
    let full = at.project.display().to_string();
    let deny = |rule: &str| format!(r#"{{"permissions":{{"deny":["{rule}"]}}}}"#);
    for text in [
        format!(r#"{{"permissions":{{"allow":["Read(/{full}/**)"],"additionalDirectories":["{full}"]}}}}"#),
        deny(&format!("Read(/{full}-2/**)")),
        deny(&format!("Read(/{full}2)")),
        deny(&format!("Read(/{full}.old/key)")),
        deny(&format!("Read(//elsewhere{full}/key)")),
        deny("Read(~/code/proj-2/key)"),
        deny("Read(~/code/other/**)"),
        deny("Read(./private/**)"),
        deny("Bash(rm *)"),
    ] {
        put(&at.home, "own.json", &text);
        put(&at.project, ".claude/settings.json", &text);
        at.copy(ClaudeCode).unwrap();
    }
    fs::remove_file(at.home.join("own.json")).unwrap();
    for text in [
        format!(r#"{{"permission":{{"external_directory":{{"{full}/**":"allow"}}}}}}"#),
        format!(r#"{{"permission":{{"edit":{{"{full}-2/**":"deny"}}}}}}"#),
        format!(r#"{{"permissions":[{{"action":"read","resource":"{full}/*","effect":"allow"}}]}}"#),
    ] {
        put(&at.project, "opencode.json", &text);
        at.copy(OpenCode).unwrap();
    }
}

#[test]
fn a_settings_file_that_cannot_be_read_refuses_the_copy_and_a_missing_one_does_not() {
    let at = Home::new();
    at.copy(ClaudeCode).unwrap();
    let own = at.home.join("own.json");
    let shown = own.display().to_string();
    for bytes in [&b"{"[..], b"\xff\xfe", b"[\"rules\""] {
        for kind in [ClaudeCode, OpenCode] {
            fs::write(&own, bytes).unwrap();
            assert_eq!(at.copy(kind).unwrap_err(), cannot_read(&shown), "{kind:?}");
            fs::remove_file(&own).unwrap();
            let file = &limiting_files(kind)[0];
            put(&at.project, file, bytes);
            assert_eq!(at.copy(kind).unwrap_err(), cannot_read(file), "{kind:?}");
            fs::remove_file(at.project.join(file)).unwrap();
        }
    }
    pipe(&own);
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), cannot_read(&shown));
    fs::remove_file(&own).unwrap();
    File::create_new(&own).unwrap().set_len(8 * 1024 * 1024 + 1).unwrap();
    assert_eq!(at.copy(ClaudeCode).unwrap_err(), cannot_read(&shown));
    fs::remove_file(&own).unwrap();
    symlink("own", at.home.join("own")).unwrap();
    assert_eq!(
        at.copy(ClaudeCode).unwrap_err(),
        cannot_read(&at.home.join("own").display().to_string())
    );
    fs::remove_file(at.home.join("own")).unwrap();
    symlink("gone", &own).unwrap();
    at.copy(ClaudeCode).unwrap();
}

#[test]
fn a_rule_in_a_settings_file_above_both_folders_refuses_the_copy() {
    let fixture = Fixture::new();
    let source = &fixture.source;
    let file = fixture.root.join("opencode.json");
    put(
        &fixture.root,
        "opencode.json",
        r#"{"permission":{"read":{"key":"deny"}}}"#,
    );
    fixture.made(&request(), limited(source, OpenCode)).unwrap();
    let rule = format!("{}/key", source.display());
    fs::write(&file, format!(r#"{{"permission":{{"read":{{"{rule}":"deny"}}}}}}"#)).unwrap();
    let refused = message(fixture.made(&request(), limited(source, OpenCode)));
    assert_eq!(refused, refusal(file.to_str().unwrap(), &rule));
}

#[test]
fn a_copy_of_a_copy_is_refused_for_a_rule_on_the_copy_it_is_read_from() {
    let at = Home::new();
    let first = at.copy(ClaudeCode).unwrap();
    let mut source = limited(&at.project, ClaudeCode);
    let task = source.task.as_mut().unwrap();
    task.from = first.working.clone();
    task.person.files = vec![at.home.join("own.json")];
    let rule = format!("{}/key", first.working.path);
    put(
        &at.home,
        "own.json",
        format!(r#"{{"permissions":{{"deny":["Read(/{rule})"]}}}}"#),
    );
    source.managed = Some(Box::new(first));
    let refused = message(at.fixture.made(&request(), source));
    assert_eq!(refused, refusal(at.home.join("own.json").to_str().unwrap(), &rule));

    let first = at.copy(ClaudeCode).unwrap();
    let mut source = limited(&at.project, OpenCode);
    source.task.as_mut().unwrap().from = first.working.clone();
    let rule = format!("{}/key", first.working.path);
    let settings = format!(r#"{{"permission":{{"read":{{"{rule}":"deny"}}}}}}"#);
    put(&at.fixture.state, "opencode.json", settings);
    source.managed = Some(Box::new(first));
    let refused = message(at.fixture.made(&request(), source));
    let place = at.fixture.state.join("opencode.json");
    assert_eq!(refused, refusal(place.to_str().unwrap(), &rule));
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig { failure_persistence: None, ..Default::default() })]

    #[test]
    fn a_rule_names_a_folder_exactly_when_the_folder_ends_where_its_name_does(
        parts in proptest::collection::vec("[a-z][a-z0-9 \u{e9}._-]{0,6}[a-z]", 1..4),
        tail in "[/a-z0-9*?.\\[\\]{},()\u{e9}_@+~ :-]{0,8}",
        form in 0..4usize,
    ) {
        let folder = format!("/home/person/{}", parts.join("/"));
        let names = crate::project::copies::limits::PathRules::new(&folder, Path::new("/home/person"), |_, text| Some(vec![text.into()]));
        let home = ["/home/person", "~", "$HOME", "{env:HOME}"][form];
        let rule = format!("Read({}{tail})", folder.replace("/home/person", home));
        let longer = |c: char| c.is_alphanumeric() || "-_.+@~?[".contains(c);
        proptest::prop_assert_eq!(names.named(&rule).is_some(), !tail.starts_with(longer), "{}", rule);
    }
}

#[test]
fn a_try_that_ended_because_files_changed_is_named_when_the_time_ends_in_a_later_one() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    for n in 0..200 {
        put(source, format!("part/{n}"), "page");
    }
    fixture.commit("first");
    let mut limit = Duration::from_millis(40);
    let mut seen = [false; 2];
    for round in 0..200 {
        let changed = OnceLock::new();
        let deadline = Instant::now() + limit;
        let result = std::thread::scope(|scope| {
            let from = delegate(source);
            let made = scope.spawn(|| {
                create(
                    &request(),
                    from,
                    &fixture.state,
                    &fixture.cancel,
                    deadline,
                    &changed,
                    |_| Err::<fn() -> Result<()>, _>(ProjectError::Cancelled),
                )
            });
            while !made.is_finished() {
                fs::write(source.join("page"), round.to_string()).unwrap();
            }
            made.join().unwrap()
        });
        let in_time = Instant::now() < deadline;
        match (result.unwrap_err(), changed.get()) {
            (error, Some(changed)) if error == *changed => {
                assert!(error.message().contains(" kept changing "), "{error:?}");
                seen[0] |= !in_time;
            }
            (error, None) if error == failure(TIMEOUT) => {
                seen[1] = true;
                limit += limit / 4;
            }
            (ProjectError::Cancelled, _) => {}
            other => panic!("{other:?}"),
        }
        if in_time {
            limit = limit * 3 / 4;
        }
        if seen == [true; 2] {
            break;
        }
    }
    assert_eq!(seen, [true; 2]);
    let changed = OnceLock::from(kept_changing(&folder(source), &CopyStart::Current));
    for (cancelled, expected) in [(false, changed.get().unwrap().clone()), (true, ProjectError::Cancelled)] {
        fixture.cancel.store(cancelled, Ordering::Relaxed);
        let (state, cancel) = (&fixture.state, &fixture.cancel);
        let result = create(
            &request(),
            folder(source),
            state,
            cancel,
            Instant::now(),
            &changed,
            |_| Ok(|| Ok(())),
        );
        assert_eq!(result, Err(expected));
    }
    assert_eq!(fs::read_dir(fixture.state.join("copies")).unwrap().count(), 0);
}

#[test]
fn a_copy_tells_how_the_givers_folder_was_right_before_the_try_that_worked_began_to_read() {
    let fixture = Fixture::repository();
    let source = &fixture.source;
    put(source, ".gitignore", "*.log\n");
    for n in 0..200 {
        put(source, format!("part/{n}"), "page");
    }
    fixture.commit("first");
    let now = || {
        let observation = Observation::take(source, None, 0);
        assert!(!format!("{observation:?}").contains("folder: None"), "{observation:?}");
        observation
    };
    let made = |changed: &OnceLock<ProjectError>| {
        let read = create(
            &request(),
            delegate(source),
            &fixture.state,
            &fixture.cancel,
            Instant::now() + TIME_LIMIT,
            changed,
            |_| Ok(|| Ok(())),
        );
        let mut read = read.unwrap().unwrap();
        read.at = 0;
        read
    };
    let during = |change: &dyn Fn()| {
        let changed = OnceLock::new();
        let copies = fixture.state.join("copies");
        let begun = names(&copies);
        let read = std::thread::scope(|scope| {
            let making = scope.spawn(|| made(&changed));
            let copied = || {
                let mut names = names(&copies).into_iter().filter(|name| !begun.contains(name));
                names.any(|name| copies.join(name).join("page").exists())
            };
            while !copied() && !making.is_finished() {}
            change();
            making.join().unwrap()
        });
        (read, changed.get().is_some())
    };
    made(&OnceLock::new());
    for round in 0..5 {
        let before = now();
        let (read, again) = during(&|| put(source, format!("{round}.log"), "not copied"));
        assert!(!again && read == before && read != now(), "round {round}");
    }
    let tried_again = (0..200).any(|round| {
        let (read, again) = during(&|| put(source, "page", format!("round {round}")));
        assert!(!again || read == now(), "round {round}");
        again
    });
    assert!(tried_again);
    let plain = create(
        &request(),
        folder(source),
        &fixture.state,
        &fixture.cancel,
        Instant::now() + TIME_LIMIT,
        &OnceLock::new(),
        |_| Ok(|| Ok(())),
    );
    assert_eq!(plain, Ok(None));
}

fn names(folder: &Path) -> Vec<std::ffi::OsString> {
    let entries = fs::read_dir(folder).unwrap();
    entries.map(|entry| entry.unwrap().file_name()).collect()
}
