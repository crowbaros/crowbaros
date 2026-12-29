use super::sides::project;
use super::*;
use crate::codex::opened_mode;
use crate::store::{CheckedFolder, DelegatePlan};
use crowbar_protocol::lever::{AccessMode, CHOOSE_ACCESS, ForkThread, QueuedState};

const DEFAULTS: [&str; 5] = [
    "read-only",
    "read-only+never",
    "workspace-write",
    "workspace-write+never",
    "unrestricted",
];

const UNSYNCED: &str = "PRAGMA synchronous=OFF";

#[derive(Clone, Debug)]
struct Expected {
    id: String,
    mode: String,
    own: String,
    attached: bool,
    picked: bool,
    baseline: Option<String>,
}

impl Expected {
    fn opens(&self, default: &str) -> Option<String> {
        if self.picked {
            return Some(self.mode.clone());
        }
        self.keeps(&self.mode, default)
    }

    fn keeps(&self, mode: &str, default: &str) -> Option<String> {
        let [before, had, now] = [self.baseline.as_ref()?, mode, default].map(|mode| AccessMode::parse(mode).unwrap());
        if before.within(now) || had.within(now) {
            return Some(mode.to_owned());
        }
        now.within(had).then(|| now.id())
    }
}

struct Draws(u64);

impl Draws {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % count
    }
}

struct Run {
    store: Store,
    threads: Vec<Expected>,
    default: &'static str,
    made: usize,
}

impl Run {
    fn starts(mode: &'static str) -> Self {
        let store = store_in_temp("next-access");
        store.conn.execute_batch(UNSYNCED).unwrap();
        project(&store);
        store
            .conn
            .execute_batch("UPDATE turns SET answer='Monday'; UPDATE threads SET title_by='person';")
            .unwrap();
        store.finish_turn("parent", 1, &TurnState::Done, None, 12).unwrap();
        store
            .set_effective_access("parent", None, (mode, None), mode, "/tmp", Some("session"))
            .unwrap();
        let parent = Expected {
            id: "parent".into(),
            mode: mode.into(),
            own: mode.into(),
            attached: false,
            picked: false,
            baseline: Some(mode.into()),
        };
        Self {
            store,
            threads: vec![parent],
            default: mode,
            made: 0,
        }
    }

    fn ends(self) {
        let path = self.store.path().to_owned();
        self.store.close().unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn message(&mut self, at: usize) {
        let thread = &mut self.threads[at];
        let id = thread.id.as_str();
        let mode = self.store.thread_meta(id).unwrap().unwrap().mode;
        assert_eq!(mode, thread.mode, "{thread:?}");
        let request = self.store.saved_access(id).unwrap().next_request(&mode, false);
        let opened = request.as_ref().and_then(|request| opened_mode(self.default, request));
        assert_eq!(
            opened,
            thread.opens(self.default),
            "{request:?} {} {thread:?}",
            self.default
        );
        let Some(opened) = opened else { return };
        let session = format!("session-{id}");
        self.store.set_harness_session_id(id, &session).unwrap();
        self.store
            .set_effective_access(id, None, (&opened, None), self.default, "/tmp", Some(&session))
            .unwrap();
        if !thread.picked {
            thread.own = thread
                .keeps(&thread.own, self.default)
                .unwrap_or_else(|| opened.clone());
        }
        thread.mode = opened;
        thread.picked = false;
        thread.baseline = Some(self.default.into());
    }

    fn picks(&mut self, at: usize, mode: &str) {
        let thread = &mut self.threads[at];
        self.store.choose_thread_mode(&thread.id, mode, 20).unwrap();
        mode.clone_into(&mut thread.mode);
        mode.clone_into(&mut thread.own);
        thread.picked = true;
    }

    fn limits(&mut self, at: usize, holds: bool) {
        let thread = &mut self.threads[at];
        if !thread.attached {
            return;
        }
        let link = self.store.delegate_link(&thread.id).unwrap().unwrap();
        assert_eq!(link.own_mode, thread.own, "{thread:?}");
        let [own, limit] = [thread.own.as_str(), "read-only"].map(|mode| AccessMode::parse(mode).unwrap());
        let mode = if holds { own.limited_to(limit).id() } else { own.id() };
        self.store.set_side_mode(&thread.id, &mode, &thread.own, 20).unwrap();
        thread.mode = mode;
    }

    fn begins(&mut self, kind: usize) {
        let Some(parent) = self.threads.first().filter(|thread| thread.id == "parent").cloned() else {
            return;
        };
        let confirmed = !parent.picked && parent.baseline.is_some();
        if kind > 0 && !confirmed {
            return;
        }
        self.made += 1;
        let mut begun = Expected {
            own: parent.mode.clone(),
            picked: parent.picked && parent.baseline.is_none(),
            ..parent
        };
        if kind == 0 {
            let request = ForkThread {
                thread: "parent".into(),
                key: format!("{:032}", self.made),
                point: None,
                before: false,
            };
            begun.id = self.store.fork_thread(&request, 20).unwrap().0;
        } else {
            begun.id = format!("child-{}", self.made);
            let mut request = super::limits::task();
            request.key.clone_from(&begun.id);
            request.assignments[0].access = Some(crowbar_protocol::lever::DelegateAccess::Parent);
            if kind == 1 {
                let meta = self.store.thread_meta("parent").unwrap().unwrap();
                request.assignments[0].instance = meta.harness_instance;
            } else {
                request.assignments[0].instance = "another".into();
                begun.picked = true;
                begun.baseline = None;
            }
            let plan = DelegatePlan::Parent {
                why: None,
                child: begun.id.clone(),
                name: "Example".into(),
                mode: begun.mode.clone(),
                own_mode: begun.mode.clone(),
                session_id: None,
                copy: None,
            };
            let folder = CheckedFolder {
                cwd: "/tmp".into(),
                identity: "folder".into(),
            };
            let (_, tasks) = self
                .store
                .begin_group(&request, &folder, &[plan], admission(true, 20))
                .unwrap();
            self.store
                .finish_turn(&begun.id, 1, &TurnState::Failed, None, 21)
                .unwrap();
            self.store.finish_task(&begun.id, 1, 21).unwrap();
            if self.made % 2 == 0 {
                self.store.promote(&begun.id, &tasks[0].id).unwrap();
            } else {
                begun.attached = true;
            }
        }
        self.threads.push(begun);
    }

    fn continues(&mut self, at: usize) {
        let thread = self.threads[at].clone();
        self.made += 1;
        let mut request = super::limits::task();
        request.key = format!("again-{}", self.made);
        let choice = &mut request.assignments[0];
        choice.continue_child = Some(thread.id.clone());
        choice.instance = self.store.thread_meta(&thread.id).unwrap().unwrap().harness_instance;
        let folder = CheckedFolder {
            cwd: "/tmp".into(),
            identity: "folder".into(),
        };
        let session_id = self.store.ordinary_session_id("parent", choice, &folder).unwrap();
        if !thread.attached || session_id.is_none() {
            return;
        }
        let plan = DelegatePlan::Parent {
            why: None,
            child: thread.id.clone(),
            name: "Example".into(),
            mode: thread.mode.clone(),
            own_mode: thread.own,
            session_id,
            copy: None,
        };
        let (_, tasks) = self
            .store
            .begin_group(&request, &folder, &[plan], admission(true, 20))
            .unwrap();
        self.message(at);
        let turn = tasks[0].child.as_ref().unwrap().turn;
        self.store
            .finish_turn(&thread.id, turn, &TurnState::Done, None, 21)
            .unwrap();
        self.store.finish_task(&thread.id, turn, 21).unwrap();
    }

    fn moves(&mut self, at: usize, named: Option<&str>, end: usize) {
        let thread = &mut self.threads[at];
        if thread.attached {
            return;
        }
        let mode = named.unwrap_or(CHOOSE_ACCESS);
        let id = thread.id.as_str();
        let meta = self.store.thread_meta(id).unwrap().unwrap();
        self.made += 1;
        let place = format!("elsewhere-{}", self.made);
        let Some(from) = meta.session_instance.as_deref() else {
            let target = SameSessionTarget {
                harness_instance: Some(&place),
                harness_name: Some("Elsewhere"),
                model: None,
                mode: Some(mode),
                mode_named: named.is_some(),
                effort: None,
            };
            let back = SameSessionTarget {
                harness_instance: Some(&meta.harness_instance),
                ..target.clone()
            };
            for target in [target, back].iter().take(1 + end % 2) {
                self.store.set_thread_target_same_session(id, target, 20).unwrap();
                let moved = self.store.saved_access(id).unwrap();
                assert_eq!((moved.named, moved.baseline), (named.is_some(), None));
            }
            mode.clone_into(&mut thread.mode);
            thread.picked = named.is_some();
            thread.baseline = None;
            return;
        };
        let update = PendingMoveUpdate {
            target_instance: &place,
            target_harness_name: "Elsewhere",
            target_model: None,
            target_mode: mode,
            target_effort: None,
            mode_tightened: named.is_none(),
            mode_named: named.is_some(),
            task_handoff: false,
            pre_move_harness_name: Some("Codex"),
            pre_move_kind: None,
            pre_move_accent: None,
            pre_move_model: None,
            pre_move_mode: Some(&meta.mode),
            pre_move_effort: None,
        };
        let another_model = PendingMoveUpdate {
            target_model: Some("another"),
            mode_named: false,
            ..update.clone()
        };
        for update in [update, another_model] {
            self.store.set_pending_move_target(id, &update, 20).unwrap();
            let moving = self.store.saved_access(id).unwrap();
            assert_eq!((moving.named, moving.baseline), (named.is_some(), None));
        }
        if end < 2 {
            let named = named.filter(|_| end == 1);
            self.store
                .cancel_pending_move(id, "Codex", None, named, None, 21)
                .unwrap();
            if let Some(mode) = named {
                mode.clone_into(&mut thread.mode);
                thread.picked = true;
            }
            return;
        }
        let confirmed = named.filter(|_| end == 2).map(|_| self.default);
        let commit = CommitThreadMove {
            new_instance: &place,
            new_harness_name: "Elsewhere",
            new_continuation_key: None,
            new_session_id: "",
            retire_old_session: None,
            handoff: None,
            move_record: NewThreadMove {
                turn_number: 1,
                from_instance: from,
                from_harness_name: "Codex",
                from_kind: None,
                from_accent: None,
                from_model: None,
                to_instance: &place,
                to_harness_name: "Elsewhere",
                to_kind: None,
                to_accent: None,
                to_model: None,
                mode_changed_to: None,
                continued_session: false,
                failed: false,
                error: None,
            },
        };
        self.store
            .commit_move_with_access(id, &commit, confirmed, None, 21)
            .unwrap();
        mode.clone_into(&mut thread.mode);
        thread.picked = named.is_some() && confirmed.is_none();
        thread.baseline = confirmed.map(str::to_owned);
    }
}

#[test]
fn a_thread_goes_on_with_what_it_had_unless_codex_allows_less_than_at_its_last_message() {
    for seed in 0..40 {
        let mut draws = Draws(seed);
        let mut run = Run::starts(DEFAULTS[draws.below(5)]);
        for _ in 0..200 {
            let at = draws.below(run.threads.len());
            let mode = DEFAULTS[draws.below(5)];
            match draws.below(18) {
                0..=2 => run.default = mode,
                3 | 4 => run.picks(at, mode),
                5 if run.threads.len() < 8 => run.begins(draws.below(3)),
                6 => {
                    let id = run.threads[at].id.clone();
                    run.store
                        .mark_session_deleted(&id, &format!("session-{id}"), 20)
                        .unwrap();
                }
                7 => run.moves(at, (draws.below(2) == 0).then_some(mode), draws.below(4)),
                8 if draws.below(4) == 0 && run.threads.len() > 1 && run.threads[0].id == "parent" => {
                    run.store.delete_thread("parent", 20).unwrap();
                    run.threads.remove(0);
                    for thread in &mut run.threads {
                        thread.attached = false;
                    }
                }
                10 | 11 => run.limits(at, draws.below(2) == 0),
                12 => run.continues(at),
                9 if draws.below(4) == 0 => {
                    let path = run.store.path().to_owned();
                    run.store.close().unwrap();
                    run.store = Store::open(&path, 30).unwrap();
                    run.store.conn.execute_batch(UNSYNCED).unwrap();
                }
                _ => run.message(at),
            }
        }
        run.ends();
    }
}

#[test]
fn a_limited_child_returns_to_what_codex_now_allows_of_its_own_mode() {
    let mut run = Run::starts("unrestricted");
    run.begins(1);
    assert!(run.threads[1].attached);
    for before in DEFAULTS {
        for own in DEFAULTS {
            for now in DEFAULTS {
                run.picks(1, own);
                run.default = before;
                run.message(1);
                run.limits(1, true);
                run.default = now;
                run.message(1);
                run.limits(1, false);
            }
        }
    }
    run.ends();
}

#[test]
fn a_waiting_message_keeps_the_mode_it_names_until_the_person_picks_one_or_moves_the_thread() {
    let read = "read-only";
    let moves = PendingMoveUpdate {
        target_instance: "elsewhere",
        target_harness_name: "Elsewhere",
        target_model: None,
        target_mode: CHOOSE_ACCESS,
        target_effort: None,
        mode_tightened: true,
        mode_named: false,
        task_handoff: false,
        pre_move_harness_name: Some("Codex"),
        pre_move_kind: None,
        pre_move_accent: None,
        pre_move_model: None,
        pre_move_mode: Some("unrestricted"),
        pre_move_effort: None,
    };
    for (change, kept) in [("limits", true), ("picks", false), ("moves", false)] {
        let run = Run::starts("unrestricted");
        let store = &run.store;
        let queued = store
            .insert_queued(NewQueuedTurn {
                return_from: None,
                conversation: None,
                thread_id: "parent",
                catalog_folder: None,
                turn_number: 1,
                text: "Go on",
                has_quotes: false,
                from_surface: false,
                from_person: true,
                requires_caller: false,
                sent_by: None,
                had_shares: false,
                images: None,
                documents: None,
                delegate: None,
                mode: Some("unrestricted"),
                state: QueuedState::Confirming,
                now: 20,
            })
            .unwrap();
        let named = || store.saved_access("parent").unwrap().named;
        assert!(!named());
        match change {
            "picks" => store.choose_thread_mode("parent", read, 20).unwrap(),
            "moves" => store.set_pending_move_target("parent", &moves, 20).unwrap(),
            _ => store.set_thread_mode("parent", read, 20).unwrap(),
        }
        assert_eq!(named(), change == "picks");
        let (from, to) = (QueuedState::Confirming, QueuedState::Queued);
        assert!(store.set_queued_state("parent", &queued.id, &from, &to).unwrap());
        let waiting = store.queued_of("parent", false).unwrap();
        assert_eq!(waiting[0].1.mode.is_some(), kept, "{change}");
        run.ends();
    }
}

#[test]
fn leaving_auto_on_the_source_session_revokes_consent_during_a_pending_move() {
    let codex = "workspace-write+automatic";
    let run = Run::starts(codex);
    let store = &run.store;
    store.allow_unreviewed("parent", codex).unwrap();
    let target = PendingMoveUpdate {
        target_instance: "elsewhere",
        target_harness_name: "Elsewhere",
        target_model: None,
        target_mode: "auto",
        target_effort: None,
        mode_tightened: false,
        mode_named: true,
        task_handoff: false,
        pre_move_harness_name: Some("Codex"),
        pre_move_kind: None,
        pre_move_accent: None,
        pre_move_model: None,
        pre_move_mode: Some(codex),
        pre_move_effort: None,
    };
    store.set_pending_move_target("parent", &target, 20).unwrap();
    assert!(store.allows_unreviewed("parent").unwrap());
    for mode in ["read-only", codex] {
        store.set_mode_before_move("parent", mode, 21).unwrap();
        assert!(!store.allows_unreviewed("parent").unwrap());
    }
    run.ends();
}

#[test]
fn unreviewed_delegates_belong_only_to_the_thread_that_stays_in_auto() {
    let mut run = Run::starts("workspace-write+automatic");
    let parent = "parent";
    run.store.allow_unreviewed(parent, &AccessMode::AUTO.id()).unwrap();
    for kind in 0..=2 {
        run.begins(kind);
        assert!(!run.store.allows_unreviewed(&run.threads.last().unwrap().id).unwrap());
    }
    super::sides::open_side(&run.store, 1);
    assert!(!run.store.allows_unreviewed("aside").unwrap());
    let path = run.store.path().to_owned();
    run.store.close().unwrap();
    run.store = Store::open(&path, 30).unwrap();
    assert!(run.store.allows_unreviewed(parent).unwrap());
    for mode in ["auto", "workspace-write+automatic", "auto"] {
        run.store.choose_thread_mode(parent, mode, 31).unwrap();
        assert!(run.store.allows_unreviewed(parent).unwrap());
    }
    for mode in [
        "ask-first",
        "plan",
        "full-access",
        "choose-access",
        "workspace-write+automatic+network",
    ] {
        run.store.allow_unreviewed(parent, "auto").unwrap();
        run.store.choose_thread_mode(parent, mode, 32).unwrap();
        assert!(!run.store.allows_unreviewed(parent).unwrap());
        assert!(run.store.allow_unreviewed(parent, "auto").is_err());
        run.store.choose_thread_mode(parent, "auto", 33).unwrap();
        assert!(!run.store.allows_unreviewed(parent).unwrap());
    }
    run.store.allow_unreviewed(parent, "auto").unwrap();
    run.store.set_planning(parent, Some("session")).unwrap();
    run.store.set_planning(parent, None).unwrap();
    assert!(!run.store.allows_unreviewed(parent).unwrap());
    run.ends();
}
