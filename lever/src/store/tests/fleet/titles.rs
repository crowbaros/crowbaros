use super::*;
use crate::project::Folder;
use crowbar_protocol::lever::{
    FleetDestination, LaunchThread, OwnedThread, PairedThreadPage, ProjectPlace, ThreadLaunch, ThreadState, thread_link,
};

const THREAD: &str = "t-draft";
const TITLE: &str = "Check the private window";

fn shared_title(page: &PairedThreadPage) -> &str {
    &page.threads.iter().find(|row| row.thread == THREAD).unwrap().title
}

fn check_title(store: &Store, visitor: &Store, target: &OwnedThread, title: &str, turns: usize, public: bool) {
    let destination = FleetDestination {
        pair: pair("B"),
        address: "127.0.0.1:1234".parse().unwrap(),
    };
    let owner = FleetDestination {
        pair: destination.pair.reversed(),
        address: destination.address,
    };
    let local = store.paired_threads(None, false).unwrap();
    assert_eq!(shared_title(&local), title);
    let page = store.paired_threads(None, true).unwrap();
    let opened = store.open_paired_thread(THREAD, None).unwrap();
    visitor.save_threads(&owner, None, &page).unwrap();
    let cached = visitor.saved_threads(&owner.pair, None).unwrap();
    let linked = store.linked_thread(target).unwrap().unwrap();
    let search = |query| {
        Store::search_linked_project(store.path(), &target.place, query, 0)
            .unwrap()
            .hits
    };
    assert_eq!(search(""), [(THREAD.to_owned(), None)]);
    assert_eq!(opened.turns.len(), turns);
    assert_eq!(store.linked_turns(target, None).unwrap().0.len(), turns);
    let expected = if public { title } else { "" };
    assert_eq!(
        [
            shared_title(&page),
            opened.row.title.as_str(),
            shared_title(&cached),
            linked.title.as_str()
        ],
        [expected; 4]
    );
    assert_eq!(search(title).len(), usize::from(public));
    let review = store.thread_move_review(&destination, THREAD, "writer", |_| Ok(()));
    if turns == 0 {
        assert!(review.is_err());
    } else {
        let (review, body) = review.unwrap();
        assert_eq!(review.title, expected);
        assert_eq!(review.turns, turns);
        assert_eq!(body.contains(title), public);
    }
    assert_eq!(store.title_source_known(THREAD).unwrap(), public);
}

fn linked_target(folder: Folder, project: String) -> OwnedThread {
    OwnedThread {
        thread: THREAD.into(),
        place: ProjectPlace {
            owner: pair("B").local.id,
            project,
            folder: folder.path,
            identity: folder.identity,
        },
    }
}

fn check_idle_title(start: impl FnOnce(&Store, &Folder, &str)) {
    let store = store_in_temp("paired-title-owner");
    let visitor = store_in_temp("paired-title-visitor");
    let folder = Folder {
        path: "/work/Book".into(),
        identity: "1:2:3".into(),
    };
    let project = store.open_project(&folder, None).unwrap();
    start(&store, &folder, &project);
    let target = linked_target(folder, project);
    check_title(&store, &visitor, &target, TITLE, 0, false);
    let turn = store.begin_turn(THREAD, None, "Read the chapter", None, 12).unwrap();
    store.finish_turn(THREAD, turn, &TurnState::Done, None, 13).unwrap();
    check_title(&store, &visitor, &target, TITLE, 1, false);
    assert!(store.set_model_title(THREAD, TITLE, Some(turn), 14).unwrap());
    check_title(&store, &visitor, &target, TITLE, 1, false);
    store.set_thread_title(THREAD, "Book", TitleBy::Person, 15).unwrap();
    check_title(&store, &visitor, &target, "Book", 1, true);
    discard(visitor);
    discard(store);
}

#[test]
fn paired_privacy_keeps_an_idle_launch_title_from_another_threads_private_turn_local() {
    check_idle_title(|store, folder, project| {
        let turn = begin_thread(store, "caller", "Check the windows");
        store.keep_turn_private("caller", turn).unwrap();
        let request = LaunchThread {
            title: Some(TITLE.into()),
            project: Some(project.into()),
            ..Default::default()
        };
        let receipt = ThreadLaunch {
            copy: None,
            copy_start: None,
            copy_exclusions: Default::default(),
            thread_id: THREAD.into(),
            title: TITLE.into(),
            link: thread_link(THREAD, TITLE).unwrap(),
            project_id: Some(project.into()),
            cwd: folder.path.clone(),
            instance: "desk".into(),
            harness_name: "Desk".into(),
            model: "writer".into(),
            effort: None,
            switches: Default::default(),
            mode: STARTING_MODE.into(),
            state: ThreadState::Idle,
            turn: None,
        };
        store
            .begin_launch(
                LaunchRecord {
                    linked: None,
                    configured_access: false,
                    project_baseline: None,
                    request: &request,
                    source: Some(("caller", turn)),
                    switches: &Default::default(),
                    folders: std::slice::from_ref(folder),
                    receipt: &receipt,
                },
                11,
            )
            .unwrap();
    });
}

fn empty_history(title: Option<String>) {
    check_idle_title(|store, folder, _| {
        store
            .create_discovered_thread(
                THREAD,
                TITLE,
                &folder.path,
                "desk",
                "Desk",
                "external",
                STARTING_MODE,
                10,
                10,
            )
            .unwrap();
        store
            .match_projects([(folder.path.clone(), Some(vec![folder.clone()]))].into())
            .unwrap();
        let history = SessionHistory {
            title,
            ..Default::default()
        };
        store.import_thread_history(THREAD, &history, None, 11).unwrap();
    });
}

#[test]
fn paired_privacy_keeps_a_discovered_title_local_when_empty_history_omits_it() {
    empty_history(None);
}

#[test]
fn paired_privacy_keeps_a_discovered_title_local_when_empty_history_repeats_it() {
    empty_history(Some(TITLE.into()));
}

#[test]
fn paired_privacy_adopting_an_existing_title_keeps_its_source_across_all_routes() {
    for (writer, adopter) in [
        (None, TitleBy::Harness),
        (Some(TitleBy::Harness), TitleBy::Harness),
        (None, TitleBy::Model),
        (Some(TitleBy::Harness), TitleBy::Model),
        (Some(TitleBy::Model), TitleBy::Model),
        (Some(TitleBy::Person), TitleBy::Model),
    ] {
        let store = store_in_temp("paired-title-adoption");
        let visitor = store_in_temp("paired-title-cache");
        let folder = Folder {
            path: "/tmp".into(),
            identity: "folder".into(),
        };
        let project = store.open_project(&folder, None).unwrap();
        let title = "Review the heading";
        let turn = begin_thread(&store, THREAD, title);
        store
            .match_projects([(folder.path.clone(), Some(vec![folder.clone()]))].into())
            .unwrap();
        store.finish_turn(THREAD, turn, &TurnState::Done, None, 11).unwrap();
        if let Some(by) = writer {
            store.set_thread_title(THREAD, title, by, 12).unwrap();
        }
        let later = store.begin_turn(THREAD, None, "Read the window", None, 13).unwrap();
        store.keep_turn_private(THREAD, later).unwrap();
        store.finish_turn(THREAD, later, &TurnState::Done, None, 14).unwrap();
        let target = linked_target(folder, project);
        check_title(&store, &visitor, &target, title, 1, true);
        if adopter == TitleBy::Harness {
            assert!(store.set_thread_title(THREAD, title, adopter, 15).unwrap());
        } else {
            assert!(store.set_model_title(THREAD, title, Some(later), 15).unwrap());
        }
        assert_eq!(store.thread_title(THREAD).unwrap(), Some((title.into(), Some(adopter))));
        check_title(&store, &visitor, &target, title, 1, true);
        let rewritten = store
            .set_thread_title(THREAD, "Later name", TitleBy::Harness, 16)
            .unwrap();
        assert_eq!(rewritten, adopter == TitleBy::Harness);
        if rewritten {
            assert_eq!(shared_title(&store.paired_threads(None, false).unwrap()), "Later name");
            assert_eq!(shared_title(&store.paired_threads(None, true).unwrap()), "");
        } else {
            check_title(&store, &visitor, &target, title, 1, true);
        }
        discard(visitor);
        discard(store);
    }
}
