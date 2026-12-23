use super::*;
use crowbar_protocol::lever::{MAX_NOTE_BYTES, MAX_PROJECT_NOTES, NoteDraft, NoteKind, ProjectNote};
use proptest::prelude::*;

const PROJECTS: [&str; 2] = ["p-book", "p-trip"];
const WORDS: [&str; 5] = ["Straße", "sqlite", "File", "plan", "ﬁle"];

fn projects(store: &Store) {
    store
        .conn
        .execute_batch(
            "INSERT INTO projects(id,name) VALUES ('p-book','Book'),('p-trip','Trip');
             INSERT INTO project_folders(project,path,identity,main)
             VALUES ('p-book','/work/Book','book',1),('p-book','/work/Art','art',0),('p-trip','/work/Trip','trip',1);",
        )
        .unwrap();
}

fn draft(kind: NoteKind, text: &str, source: Option<&str>) -> NoteDraft {
    NoteDraft {
        kind,
        text: text.into(),
        source: source.map(str::to_owned),
    }
}

fn found(store: &Store, project: &str, search: &str, kind: Option<NoteKind>) -> Vec<ProjectNote> {
    let filter = NoteFilter::new(Some(search), kind);
    store.project_notes(project, &filter).unwrap()
}

#[derive(Clone, Debug)]
enum Step {
    Add,
    Correct,
    Forget,
    Undo,
}

fn step() -> impl Strategy<Value = (Step, usize, usize, usize, Vec<usize>, bool)> {
    let act = prop_oneof![
        3 => Just(Step::Add),
        2 => Just(Step::Correct),
        1 => Just(Step::Forget),
        1 => Just(Step::Undo)
    ];
    (
        act,
        0..PROJECTS.len(),
        any::<usize>(),
        0..4usize,
        proptest::collection::vec(0..WORDS.len(), 1..4),
        any::<bool>(),
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_lookup_returns_exactly_the_projects_matching_notes_and_never_a_corrected_or_forgotten_one(
        steps in proptest::collection::vec(step(), 1..24),
    ) {
        let store = store_in_temp("notes-property");
        projects(&store);
        let mut kept: Vec<(usize, ProjectNote)> = Vec::new();
        let mut gone: Vec<(usize, ProjectNote)> = Vec::new();
        for (now, (act, project, pick, kind, words, web)) in steps.into_iter().enumerate() {
            let now = now as i64 / 2;
            let words: Vec<_> = words.into_iter().map(|word| WORDS[word]).collect();
            let source = web.then_some("https://example.org/Plan");
            let next = draft(NoteKind::ALL[kind], &format!("{} {now} {pick}", words.join(" ")), source);
            match act {
                Step::Add => {
                    let note = store.add_note(PROJECTS[project], next.clone(), web, now).unwrap();
                    prop_assert_eq!(note.draft(), next);
                    kept.push((project, note));
                }
                Step::Correct if !kept.is_empty() => {
                    let at = pick % kept.len();
                    let (owner, note) = kept[at].clone();
                    for draft in [next.clone(), note.draft()] {
                        let stale = store.correct_note(PROJECTS[owner], &note.id, Some(note.revision + 1), draft, now);
                        prop_assert_eq!(stale, Err(NoteError::Changed(Some(Box::new(note.clone())))));
                    }
                    let elsewhere = store.correct_note(PROJECTS[1 - owner], &note.id, Some(note.revision), next.clone(), now);
                    prop_assert_eq!(elsewhere, Err(NoteError::Changed(None)));
                    let saved = store.correct_note(PROJECTS[owner], &note.id, Some(note.revision), next.clone(), now).unwrap();
                    prop_assert_eq!(saved.draft(), next);
                    prop_assert_eq!((saved.created, saved.from_agent), (note.created, note.from_agent));
                    kept[at].1 = saved;
                }
                Step::Forget if !kept.is_empty() => {
                    let (owner, note) = kept.remove(pick % kept.len());
                    let gone_already = Err(NoteError::Changed(None));
                    prop_assert_eq!(&store.forget_note(PROJECTS[1 - owner], &note.id, note.revision), &gone_already);
                    prop_assert!(store.forget_note(PROJECTS[owner], &note.id, note.revision + 1).is_err());
                    prop_assert_eq!(store.forget_note(PROJECTS[owner], &note.id, note.revision), Ok(()));
                    prop_assert_eq!(store.forget_note(PROJECTS[owner], &note.id, note.revision), gone_already);
                    gone.push((owner, note));
                }
                Step::Undo if !gone.is_empty() => {
                    let (owner, note) = gone.remove(pick % gone.len());
                    let undo = || store.bring_back_note(PROJECTS[owner], note.draft(), note.from_agent, now).unwrap();
                    let back = undo();
                    prop_assert_eq!((back.draft(), back.from_agent), (note.draft(), note.from_agent));
                    prop_assert_eq!(undo(), back.clone());
                    kept.push((owner, back));
                }
                _ => {}
            }
        }
        for (at, id) in PROJECTS.iter().enumerate() {
            for (search, has) in [("", None), ("STRASSE", Some("Straße")), ("SQLite", Some("sqlite")), ("nowhere", None)] {
                for kind in std::iter::once(None).chain(NoteKind::ALL.map(Some)) {
                    let shown = found(&store, id, search, kind);
                    prop_assert!(shown.is_sorted_by(|a, b| a.created >= b.created));
                    let mut shown: Vec<_> = shown.into_iter().map(|note| (at, note)).collect();
                    let mut expected: Vec<_> = kept
                        .iter()
                        .filter(|(owner, note)| {
                            *owner == at
                                && kind.is_none_or(|kind| note.kind == kind)
                                && search != "nowhere"
                                && has.is_none_or(|word| note.text.contains(word))
                        })
                        .cloned()
                        .collect();
                    shown.sort_by(|a, b| a.1.id.cmp(&b.1.id));
                    expected.sort_by(|a, b| a.1.id.cmp(&b.1.id));
                    prop_assert_eq!(shown, expected, "{} {} {:?}", id, search, kind);
                }
            }
        }
        let texts: Vec<String> = store
            .conn
            .prepare("SELECT text FROM project_notes")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        prop_assert_eq!(texts.len(), kept.len());
        prop_assert!(gone.iter().all(|(_, note)| !texts.contains(&note.text)));
    }
}

#[test]
fn a_search_finds_every_word_in_the_text_or_a_place_outside_threads() {
    let store = store_in_temp("notes-search");
    projects(&store);
    begin_thread(&store, "t-1", "Plan");
    store
        .conn
        .execute("UPDATE threads SET project_id='p-book',project_state='chosen'", [])
        .unwrap();
    let add = |text, source| {
        let note = draft(NoteKind::Fact, text, Some(source));
        store.add_note("p-book", note, false, 1).unwrap().id
    };
    let web = add("Use the ﬁle API", "https://example.org/Storage?id=100%25");
    let passage = add("Ask Ödön first", "crowbar-thread://t-1#turn-1");
    let ids = |search| -> Vec<String> {
        found(&store, "p-book", search, None)
            .into_iter()
            .map(|n| n.id)
            .collect()
    };
    for search in ["FILE use", "storage api", "100%25", " file "] {
        assert_eq!(ids(search), std::slice::from_ref(&web), "{search}");
    }
    assert_eq!(ids("ödön ASK"), [passage]);
    for search in ["crowbar-thread", "t-1", "turn", "use ask", "%", "_"] {
        let expected: &[String] = if search == "%" { std::slice::from_ref(&web) } else { &[] };
        assert_eq!(ids(search), expected, "{search}");
    }
}

#[test]
fn a_source_belongs_to_the_project_and_says_when_it_is_gone() {
    let store = store_in_temp("notes-source");
    projects(&store);
    for (thread, project) in [("t-1", "p-book"), ("t-2", "p-trip"), ("t-3", "p-book")] {
        begin_thread(&store, thread, "Choose a format");
        store
            .conn
            .execute(
                "UPDATE threads SET project_id=?2,project_state='chosen' WHERE id=?1",
                [thread, project],
            )
            .unwrap();
    }
    store
        .conn
        .execute(
            "UPDATE threads SET project_id=NULL,project_choices='p-book,p-trip' WHERE id='t-3'",
            [],
        )
        .unwrap();
    let add =
        |text: &str, source: &str| store.add_note("p-book", draft(NoteKind::Decision, text, Some(source)), false, 1);
    for source in [
        "crowbar-thread://t-2#turn-1",
        "crowbar-thread://t-3#turn-1",
        "crowbar-thread://t-9#turn-1",
        "crowbar-thread://t-1#turn-2",
        "crowbar-thread://t-1#turn-1-steer-1",
        "crowbar-thread://t-1#turn-1-reply",
        "/work/Trip/plan.md",
        "/work/Bookkeeping/plan.md",
        "/etc/hosts",
    ] {
        assert!(
            matches!(add("Elsewhere", source), Err(NoteError::Refused(_))),
            "{source}"
        );
        let draft = draft(NoteKind::Fact, source, Some(source));
        let back = store.bring_back_note("p-book", draft, true, 1).unwrap();
        assert_eq!((back.text.as_str(), back.source), (source, None));
        store.forget_note("p-book", &back.id, back.revision).unwrap();
    }
    store.append_answer("t-1", 1, "SQLite.", 1).unwrap();
    for (source, saved) in [
        ("/work/Book/docs/plan.md", "docs/plan.md"),
        ("/work/Art/cover.png", "/work/Art/cover.png"),
        ("docs/plan.md", "docs/plan.md"),
        ("https://example.org/", "https://example.org/"),
    ] {
        assert_eq!(add(source, source).unwrap().source.as_deref(), Some(saved));
    }
    let note = add("Use SQLite", "crowbar-thread://t-1#turn-1-reply").unwrap();
    let source_gone = |text: &str| {
        let shown = found(&store, "p-book", text, None);
        assert_eq!(shown.len(), 1);
        shown[0].source_unavailable
    };
    assert!(!source_gone("sqlite"));
    for change in [
        "archived=1",
        "archived=0,project_id='p-trip'",
        "project_id=NULL",
        "project_id='p-book',project_choices='p-book,p-trip'",
    ] {
        store
            .conn
            .execute(&format!("UPDATE threads SET {change} WHERE id='t-1'"), [])
            .unwrap();
        assert!(source_gone("sqlite"), "{change}");
        assert!(found(&store, "p-trip", "", None).is_empty());
    }
    let corrected = draft(NoteKind::Decision, "Use SQLite 3", note.source.as_deref());
    let corrected = store
        .correct_note("p-book", &note.id, Some(note.revision), corrected, 2)
        .unwrap();
    assert!(corrected.source_unavailable);
    store
        .conn
        .execute("UPDATE threads SET project_choices=NULL WHERE id='t-1'", [])
        .unwrap();
    assert!(!source_gone("sqlite"));
    for (independent, taken) in [(0, false), (1, true)] {
        store
            .conn
            .execute_batch(&format!(
                "DELETE FROM thread_sides;
                 INSERT INTO thread_sides(child,parent,parent_turn,instance,model,effort,cwd,folder_id,access,independent)
                 VALUES('t-1','p',1,'i','m','e','/w','f','x',{independent});"
            ))
            .unwrap();
        let kept = add(&format!("Side {independent}"), "crowbar-thread://t-1#turn-1");
        assert_eq!(kept.is_ok(), taken, "{kept:?}");
    }
    store.delete_thread("t-1", 3).unwrap();
    assert!(source_gone("sqlite"));
}

#[test]
fn the_same_note_is_kept_once_and_a_full_project_says_so() {
    let store = store_in_temp("notes-limit");
    projects(&store);
    let full = "x".repeat(MAX_NOTE_BYTES - 4);
    let numbered = |n: usize| draft(NoteKind::Fact, &format!("{n:03} {full}"), None);
    for n in 0..MAX_PROJECT_NOTES {
        store.add_note("p-book", numbered(n), false, 1).unwrap();
    }
    let first = store.add_note("p-book", numbered(0), true, 2).unwrap();
    assert_eq!((first.created, first.from_agent), (1, false));
    assert_eq!(store.check_new_note("p-book", numbered(0)), Ok((numbered(0), true)));
    assert!(matches!(
        store.check_new_note("p-book", draft(NoteKind::Fact, "One more", None)),
        Err(NoteError::Refused(_))
    ));
    let refused = store.add_note("p-book", draft(NoteKind::Fact, "One more", None), false, 2);
    assert!(matches!(refused, Err(NoteError::Refused(message)) if message.contains(&MAX_PROJECT_NOTES.to_string())));
    assert_eq!(store.count_notes("p-book"), Ok(MAX_PROJECT_NOTES));
    store
        .add_note("p-trip", draft(NoteKind::Fact, "One more", None), false, 2)
        .unwrap();
    let second = found(&store, "p-book", "001", None).remove(0);
    for (draft, same) in [(numbered(0), false), (numbered(1), true)] {
        let corrected = store.correct_note("p-book", &second.id, Some(second.revision), draft, 2);
        assert_eq!(corrected.as_ref() == Ok(&second), same, "{corrected:?}");
        assert_eq!(matches!(corrected, Err(NoteError::Refused(_))), !same);
    }
    assert_eq!(store.forget_note("p-book", &first.id, first.revision), Ok(()));
    store
        .add_note("p-book", draft(NoteKind::Fact, "One more", None), false, 2)
        .unwrap();
    assert!(matches!(
        store.bring_back_note("p-book", first.draft(), false, 3),
        Err(NoteError::Refused(_))
    ));
}

#[test]
fn a_v57_database_gains_notes_and_keeps_them() {
    let store = store_in_temp("notes-upgrade");
    let db = store.path().to_owned();
    projects(&store);
    let before = store.projects().unwrap();
    store
        .conn
        .execute_batch("DROP TABLE project_notes; UPDATE meta SET value='57' WHERE key='schema_version';")
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&db, 2).unwrap();
    assert_eq!(store.projects().unwrap(), before);
    assert!(found(&store, "p-book", "", None).is_empty());
    let note = store
        .add_note("p-book", draft(NoteKind::Question, "Which format?", None), true, 3)
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&db, 4).unwrap();
    assert_eq!(found(&store, "p-book", "", None), [note]);
}
