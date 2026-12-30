use super::*;
use crate::factory::ProductionHarnessFactory;
use crate::fleet::ProjectContact;
use crate::harness::HarnessConfig;
use crate::project::Folder;
use crate::store::{LinkedMessage, Store};
use crowbar_protocol::lever::{
    FleetProjectCall, FleetProjectReport, HarnessKind, OwnedThread, ProjectPlace, ProjectReport, ProjectVisit,
};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

struct Owner {
    service: Service,
    log: Log,
    folders: Vec<Folder>,
    place: ProjectPlace,
    _dir: tempfile::TempDir,
}

pub(in crate::service::dispatch::fleet) fn task_target() -> (Service, Log, Route, tempfile::TempDir) {
    let owner = Owner::with_harness(HarnessKind::Codex);
    let mut route = fixture().0;
    route.thread = "t-first".into();
    let connection = rusqlite::Connection::open(owner._dir.path().join("lever.sqlite")).unwrap();
    connection.execute(
        "UPDATE threads SET session_instance=harness_instance,harness_session_id='fixture-session',
         access_instance=harness_instance,access_session_id='fixture-session',access_config='{}',access_cwd=cwd WHERE id=?1",
        [&route.thread],
    ).unwrap();
    connection.execute(
        "INSERT INTO turns (thread_id,turn_number,message,state,created_at) VALUES (?1,1,'Check the draft','done',1)",
        [&route.thread],
    ).unwrap();
    (owner.service, owner.log, route, owner._dir)
}

impl Owner {
    fn new() -> Self {
        Self::with_harness(HarnessKind::Acp)
    }

    fn with_harness(kind: HarnessKind) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Book");
        std::fs::create_dir(&root).unwrap();
        let folders = Folder::ancestors(root.to_str().unwrap());
        let db = dir.path().join("lever.sqlite");
        let store = Store::open(&db, wire::unix_now()).unwrap();
        let project = store.open_project(&folders[0], None).unwrap();
        let place = ProjectPlace {
            owner: fixture().0.pair.local.id,
            project,
            folder: folders[0].path.clone(),
            identity: LinkedMessage::identity(&folders),
        };
        let connection = rusqlite::Connection::open(db).unwrap();
        for id in ["t-first", "t-other"] {
            connection.execute(
                "INSERT INTO threads(id,harness_instance,harness_name,mode,title,cwd,created_at,updated_at,project_id,project_state)
                 VALUES (?1,'fixture','Fixture','ask-first','Chapter',?2,1,1,?3,'chosen')",
                rusqlite::params![id, place.folder, place.project],
            ).unwrap();
        }
        let service = Service::new(
            store,
            Some(HarnessConfig {
                id: "fixture".into(),
                name: "Fixture".into(),
                program: "fixture".into(),
                args: vec![],
                env: vec![],
                watch_paths: vec![],
                kind,
            }),
            Box::new(ProductionHarnessFactory),
            None,
            None,
            dir.path().join("tool.sock"),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
            Duration::from_secs(1),
        );
        let log = Log::open(dir.path().join("lever.log")).unwrap();
        Self {
            service,
            log,
            folders,
            place,
            _dir: dir,
        }
    }

    fn call(&mut self, peer: u64, call: FleetProjectCall) -> Receiver<FleetReport> {
        let (reply, result) = mpsc::channel();
        let mut effects = wire::Effects::default();
        self.service.project_contact(
            peer,
            ProjectContact {
                pair: fixture().0.pair,
                place: self.place.clone(),
                folders: self.folders.clone(),
                call,
                repository: None,
                matches: None,
                reply,
            },
            &mut self.log,
            &mut effects,
        );
        assert!(effects.replies.is_empty());
        result
    }

    fn visit(&mut self, peer: u64, operation: ProjectVisit) -> Receiver<FleetReport> {
        self.call(
            peer,
            FleetProjectCall::Visit {
                place: self.place.clone(),
                operation: Box::new(operation),
            },
        )
    }

    fn reply(&mut self, peer: u64, id: &str) -> Receiver<FleetReport> {
        let target = OwnedThread {
            place: self.place.clone(),
            thread: id.into(),
        };
        let thread = self.service.recorded().linked_thread(&target, &self.folders).unwrap();
        let result = self.visit(
            peer,
            ProjectVisit::Reply {
                key: id.into(),
                target,
                text: "Read the new page".into(),
                expected: thread.start,
            },
        );
        assert_eq!(result.try_recv().unwrap_err(), TryRecvError::Empty);
        result
    }

    fn launch(&mut self, peer: u64, require_images: bool) -> Receiver<FleetReport> {
        let offer = self.call(peer, FleetProjectCall::Inspect {});
        let FleetReport::Project(report) = offer.try_recv().unwrap() else {
            panic!("missing offer")
        };
        let FleetProjectReport::Offered(offer) = *report else {
            panic!("missing choices")
        };
        let result = self.visit(
            peer,
            ProjectVisit::Launch {
                key: "held".into(),
                text: "Read the new page".into(),
                expected: offer.start,
                require_images,
            },
        );
        assert_eq!(result.try_recv().unwrap_err(), TryRecvError::Empty);
        result
    }

    fn stop_all(&mut self) {
        assert!(self.service.project_check_fds().next().is_some());
        self.service.handle_stop_all(&mut self.log);
        if let Some(reply) = self.service.take_reply_frames().first() {
            panic!(
                "owner route {} received a direct reply: {:?}",
                reply.peer_id,
                reply.message.as_reply()
            );
        }
    }

    fn settled(&mut self, peer: u64, key: &str, reply: &Receiver<FleetReport>) {
        let response = self.response(reply);
        assert!(
            matches!(&response, ProjectReport::Unavailable { reason } if reason.contains("stopped")),
            "{response:?}"
        );
        let receipt = self.visit(peer, ProjectVisit::Resolve { key: key.into() });
        assert_eq!(self.response(&receipt), ProjectReport::Unknown { key: key.into() });
    }

    fn response(&self, reply: &Receiver<FleetReport>) -> ProjectReport {
        let FleetReport::Project(report) = reply
            .try_recv()
            .expect("the visitor gets an answer before the check returns")
        else {
            panic!("lost the route")
        };
        let FleetProjectReport::Visited { place, response } = *report else {
            panic!("missing visit")
        };
        assert_eq!(place, self.place);
        *response
    }

    fn release(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.service.project_check_fds().next().is_some() {
            assert!(Instant::now() < deadline);
            let effects = self.service.frames_on_wake(&mut self.log);
            assert!(effects.replies.is_empty());
            std::thread::yield_now();
        }
        assert!(self.service.take_reply_frames().is_empty());
        assert!(!self.service.launching_in_project(&self.place.project));
        let db = rusqlite::Connection::open(self.service.recorded().history_path()).unwrap();
        let turns: i64 = db
            .query_row("SELECT count(*) FROM turns", [], |row| row.get(0))
            .unwrap();
        assert_eq!(turns, 0);
    }
}

#[test]
fn stop_all_settles_a_linked_reply_before_its_folder_check_returns() {
    let mut owner = Owner::new();
    let reply = owner.reply(1, "t-first");
    owner.stop_all();
    owner.settled(1, "t-first", &reply);
    owner.release();
}

#[test]
fn stopping_one_thread_withdraws_only_its_own_pending_reply() {
    let mut owner = Owner::new();
    let first = owner.reply(1, "t-first");
    let other = owner.reply(2, "t-other");
    owner.service.handle_stop("t-first", None, &mut owner.log);
    assert!(owner.service.take_reply_frames().is_empty());
    owner.settled(1, "t-first", &first);
    assert_eq!(other.try_recv().unwrap_err(), TryRecvError::Empty);
    owner.stop_all();
    owner.settled(2, "t-other", &other);
    owner.release();
}

#[test]
fn stop_all_settles_a_linked_image_launch_before_its_capability_check_returns() {
    let mut owner = Owner::new();
    let launch = owner.launch(3, true);
    owner.stop_all();
    owner.settled(3, "held", &launch);
    owner.release();
}

#[test]
fn stop_all_does_not_reply_to_the_owners_wait_in_place_of_the_linked_visitor() {
    let mut owner = Owner::new();
    let launch = owner.launch(4, false);
    owner.stop_all();
    owner.settled(4, "held", &launch);
    owner.release();
}

#[test]
fn ending_a_route_forgets_its_folder_and_image_checks_without_stopping_other_routes() {
    let mut owner = Owner::new();
    let reply = owner.reply(1, "t-first");
    let images = owner.launch(2, true);
    let launch = owner.launch(3, false);
    let other = owner.reply(4, "t-other");
    assert!(owner.service.launching_in_project(&owner.place.project));
    for (peer, answer) in [(1, reply), (2, images), (3, launch)] {
        owner.service.withdraw_project_route(peer);
        assert_eq!(answer.try_recv().unwrap_err(), TryRecvError::Disconnected);
        assert_eq!(other.try_recv().unwrap_err(), TryRecvError::Empty);
    }
    assert!(!owner.service.launching_in_project(&owner.place.project));
    owner.stop_all();
    owner.settled(4, "t-other", &other);
    owner.release();
}
