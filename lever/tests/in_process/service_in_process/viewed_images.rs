//! The pictures the Agent looked at, through the real service: what is kept,
//! what is never kept, and how the drawer reads it back.

mod own_windows;

use super::*;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crowbar_lever::harness::ViewedImage;
use crowbar_lever::service::Broadcast;
use crowbar_protocol::launcher;
use crowbar_protocol::lever::{
    MAX_VIEWED_COPY_PNG_BYTES, MAX_VIEWED_THUMBNAIL_PNG_BYTES, THUMBNAIL_MAX_EDGE, VIEWED_COPY_MAX_EDGE,
};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::Instant;

const HELPER: &str = "helper-session";

fn picture(seed: u8, width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, y| {
        Rgb([(x as u8).wrapping_add(seed), (y as u8).wrapping_mul(3), seed])
    }))
}

fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn png(seed: u8, width: u32, height: u32) -> Vec<u8> {
    encoded(&picture(seed, width, height), ImageFormat::Png)
}

fn at(path: &Path) -> ViewedImage {
    ViewedImage {
        path: Some(path.to_owned()),
        data_base64: None,
    }
}

fn returned(bytes: &[u8]) -> ViewedImage {
    ViewedImage {
        path: None,
        data_base64: Some(STANDARD.encode(bytes)),
    }
}

fn returned_from(path: &Path, bytes: &[u8]) -> ViewedImage {
    ViewedImage {
        path: Some(path.to_owned()),
        ..returned(bytes)
    }
}

struct Viewing {
    svc: Service,
    handle: FakeHarnessHandle,
    log: Log,
    db: rusqlite::Connection,
    thread: String,
    canaries: u8,
    told: VecDeque<Value>,
    runtime: PathBuf,
    dir: TempDir,
}

impl Viewing {
    fn new() -> Self {
        let dir = TempDir::new();
        Self::over(
            dir,
            full_capabilities(),
            None,
            &json!({"op":"send","text":"Look around"}),
        )
    }

    fn over(dir: TempDir, caps: HarnessCapabilities, fulcrum: Option<&FakeShareFulcrum>, send: &Value) -> Self {
        let (mut svc, handle, mut log, db_path) = match fulcrum {
            Some(fulcrum) => build_service_with_fulcrum(&dir, caps, fulcrum.sock.clone()),
            None => build_service(&dir, caps, None),
        };
        let runtime = dir.0.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        svc.set_capture_runtime_dir_for_test(runtime.clone());
        svc.set_image_launcher_for_test(dir.0.join("launcher.sock"));
        let thread = if fulcrum.is_some() {
            request_with_capture(&mut svc, 1, false, false, send, &mut log).0
        } else {
            svc.handle_request(1, false, false, send, &mut log).reply
        }
        .unwrap()["thread"]
            .as_str()
            .unwrap()
            .to_owned();
        drive_init_and_session(&mut svc, &handle, &mut log, &thread, "main", "ask-first");
        Self {
            svc,
            handle,
            log,
            db: rusqlite::Connection::open(db_path).unwrap(),
            thread,
            canaries: 0,
            told: VecDeque::new(),
            runtime,
            dir,
        }
    }

    fn begin_turn(&mut self, turn: u64) {
        let thread = self.thread.clone();
        finish_turn(&mut self.svc, &self.handle, &mut self.log, &thread, turn - 1);
        let sent = self.ask(&json!({"op":"send","thread":thread,"text":"Go on"}));
        assert_eq!(
            (&sent["reply"], &sent["turn"]),
            (&json!("sent"), &json!(turn)),
            "{sent}"
        );
    }

    fn begin_another(&mut self, session: &str) {
        let sent = self.ask(&json!({"op":"send","text":"Another thread"}));
        sent["thread"].as_str().unwrap().clone_into(&mut self.thread);
        let thread = self.thread.clone();
        drive_init_and_session(
            &mut self.svc,
            &self.handle,
            &mut self.log,
            &thread,
            session,
            "ask-first",
        );
    }

    fn act(&self, call: &str, kind: &str, title: &str, state: &str) -> HarnessEvent {
        HarnessEvent::Act {
            thread_id: self.thread.clone(),
            harness_call_id: call.into(),
            is_new: false,
            kind: Some(kind.into()),
            title: Some(title.into()),
            state: Some(state.into()),
            detail: Some(format!("detail of {call}")),
        }
    }

    fn helper_act(&self, call: &str, state: &str) -> HarnessEvent {
        HarnessEvent::SubagentAct {
            thread_id: self.thread.clone(),
            harness_subagent_id: HELPER.into(),
            subagent_title: Some("Helper".into()),
            harness_call_id: call.into(),
            kind: Some("read".into()),
            title: Some("Read picture".into()),
            state: Some(state.into()),
            detail: None,
        }
    }

    fn images(&self, subagent: Option<&str>, call: &str, images: Vec<ViewedImage>) -> HarnessEvent {
        HarnessEvent::ActImages {
            thread_id: self.thread.clone(),
            harness_subagent_id: subagent.map(str::to_owned),
            harness_call_id: call.into(),
            images,
        }
    }

    fn tell(&mut self, events: impl IntoIterator<Item = HarnessEvent>) -> Vec<Broadcast> {
        self.handle.push_events(events);
        let broadcasts = self.svc.on_harness_readable(&mut self.log).broadcasts;
        self.hear(&broadcasts);
        broadcasts
    }

    fn hear(&mut self, broadcasts: &[Broadcast]) {
        for event in broadcasts {
            if event.message.get("viewed_images").is_some() {
                assert_eq!(event.thread_id, self.thread);
                self.told.push_back(event.message.clone());
            }
        }
    }

    fn view(&mut self, call: &str, images: Vec<ViewedImage>) -> Vec<Broadcast> {
        let events = [
            self.act(call, "read", "View image", "done"),
            self.images(None, call, images),
        ];
        self.tell(events)
    }

    fn next_with_pictures(&mut self) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(act) = self.told.pop_front() {
                return act;
            }
            assert!(Instant::now() < deadline, "no act came with pictures");
            std::thread::sleep(Duration::from_millis(2));
            let broadcasts = self.svc.on_wake(&mut self.log).broadcasts;
            self.hear(&broadcasts);
        }
    }

    fn see(&mut self, call: &str, images: Vec<ViewedImage>) -> Value {
        self.view(call, images);
        self.next_with_pictures()
    }

    fn nothing_kept(&mut self) {
        self.canaries += 1;
        let call = format!("canary-{}", self.canaries);
        let bytes = png(200 + self.canaries, 24, 24);
        let act = self.see(&call, vec![returned(&bytes)]);
        assert_eq!(act["detail"], format!("detail of {call}"));
        let kept: i64 = self
            .db
            .query_row("SELECT count(*) FROM viewed_images", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, i64::from(self.canaries), "only the later picture is kept");
        assert_eq!(self.files().len(), 2 * usize::from(self.canaries));
    }

    fn folder(&self) -> PathBuf {
        self.dir.0.join("attachments").join(&self.thread).join("viewed")
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.folder())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn ask(&mut self, request: &Value) -> Value {
        let outcome = self.svc.handle_request(9, false, false, request, &mut self.log);
        self.hear(&outcome.broadcasts);
        outcome.reply.unwrap_or_else(|| self.reply_to(9))
    }

    fn reply_to(&mut self, peer: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let effects = self.svc.on_wake(&mut self.log);
            self.hear(&effects.broadcasts);
            if let Some(reply) = effects.replies.into_iter().find(|reply| reply.peer_id == peer) {
                return reply.message;
            }
            assert!(Instant::now() < deadline, "no reply came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn read(&mut self, id: &Value) -> Value {
        let thread = self.thread.clone();
        let reply = self.ask(&json!({"op":"read-viewed-image","thread":thread,"id":id}));
        assert_eq!(reply["reply"], "viewed-image", "{reply}");
        assert_eq!((&reply["thread"], &reply["id"]), (&json!(thread), id));
        reply
    }

    fn resume(&mut self) -> Value {
        let thread = self.thread.clone();
        let reply = self.ask(&json!({"op":"resume","thread":thread}));
        assert_eq!(reply["reply"], "resumed", "{reply}");
        reply
    }

    fn reopen(self) -> Self {
        let Self {
            svc,
            log,
            thread,
            canaries,
            runtime,
            dir,
            ..
        } = self;
        drop((svc, log));
        let (mut svc, handle, log, db_path) = build_service(&dir, full_capabilities(), None);
        svc.set_capture_runtime_dir_for_test(runtime.clone());
        svc.set_image_launcher_for_test(dir.0.join("launcher.sock"));
        Self {
            svc,
            handle,
            log,
            db: rusqlite::Connection::open(db_path).unwrap(),
            thread,
            canaries,
            told: VecDeque::new(),
            runtime,
            dir,
        }
    }

    fn no_picture_in_the_record(&self) {
        for file in ["lever.db", "lever.db-wal", "lever.log"] {
            let bytes = fs::read(self.dir.0.join(file)).unwrap_or_default();
            for forbidden in [b"\x89PNG\r\n\x1a\n".as_slice(), b"iVBORw0KGgo"] {
                assert!(!bytes.windows(forbidden.len()).any(|w| w == forbidden), "{file}");
            }
        }
    }
}

fn thumbnail(image: &Value) -> DynamicImage {
    let png = STANDARD.decode(image["thumbnail_base64"].as_str().unwrap()).unwrap();
    assert!(png.len() <= MAX_VIEWED_THUMBNAIL_PNG_BYTES);
    image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap()
}

fn larger_copy(reply: &Value) -> DynamicImage {
    let copy = &reply["copy"];
    assert_eq!(copy["state"], "kept", "{}", copy["state"]);
    let png = STANDARD.decode(copy["data_base64"].as_str().unwrap()).unwrap();
    assert!(png.len() <= MAX_VIEWED_COPY_PNG_BYTES);
    let image = image::load_from_memory_with_format(&png, ImageFormat::Png).unwrap();
    assert_eq!(
        (copy["width"].as_u64(), copy["height"].as_u64()),
        (Some(image.width().into()), Some(image.height().into()))
    );
    image
}

#[test]
fn a_file_or_returned_bytes_in_each_format_becomes_a_thumbnail_and_a_larger_copy() {
    let mut viewing = Viewing::new();
    let mut seed = 0;
    for (format, extension) in [
        (ImageFormat::Png, "png"),
        (ImageFormat::Jpeg, "jpg"),
        (ImageFormat::WebP, "webp"),
    ] {
        for (width, height) in [(2400, 1200), (31, 400), (1, 1)] {
            for from_file in [true, false] {
                seed += 1;
                let bytes = encoded(&picture(seed * 12, width, height), format);
                let path = viewing.dir.0.join(format!("shot {seed}.{extension}"));
                fs::write(&path, &bytes).unwrap();
                let image = if from_file { at(&path) } else { returned(&bytes) };
                let call = format!("view-{seed}");
                let act = viewing.see(&call, vec![image]);
                assert_eq!((&act["event"], &act["state"]), (&json!("act"), &json!("done")));
                assert_eq!(act["detail"], format!("detail of {call}"));
                let [shown] = act["viewed_images"].as_array().unwrap().as_slice() else {
                    panic!("expected one picture")
                };
                assert_eq!(
                    (shown["width"].as_u64(), shown["height"].as_u64()),
                    (Some(width.into()), Some(height.into()))
                );
                assert_eq!(
                    shown.get("name").and_then(Value::as_str),
                    from_file.then(|| format!("shot {seed}.{extension}")).as_deref()
                );
                assert!(!act.to_string().contains(viewing.dir.0.to_str().unwrap()));
                let small = thumbnail(shown);
                assert_eq!(
                    small.width().max(small.height()),
                    width.max(height).min(THUMBNAIL_MAX_EDGE)
                );
                let reply = viewing.read(&shown["id"]);
                assert_eq!(reply["original"], from_file);
                let large = larger_copy(&reply);
                assert_eq!(
                    large.width().max(large.height()),
                    width.max(height).min(VIEWED_COPY_MAX_EDGE)
                );
            }
        }
    }
    let folder = viewing.folder();
    assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(viewing.files().len(), 2 * usize::from(seed));
    for file in viewing.files() {
        let mode = fs::metadata(folder.join(file)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    viewing.no_picture_in_the_record();
}

#[test]
fn overwriting_or_deleting_the_original_changes_neither_copy_and_a_restart_restores_the_rows() {
    let mut viewing = Viewing::new();
    let path = viewing.dir.0.join("shot.png");
    fs::write(&path, png(1, 600, 300)).unwrap();
    let act = viewing.see("view", vec![at(&path), returned(&png(2, 50, 40))]);
    let images = act["viewed_images"].clone();
    let id = &images[0]["id"];
    let before = viewing.read(id);
    assert_eq!(before["original"], true);

    fs::write(&path, png(3, 600, 300)).unwrap();
    let overwritten = viewing.read(id);
    assert_eq!(
        (&overwritten["copy"], &overwritten["original"]),
        (&before["copy"], &json!(false))
    );
    fs::remove_file(&path).unwrap();
    let thread = viewing.thread.clone();
    let (mut svc, handle, mut log) = (viewing.svc, viewing.handle, viewing.log);
    finish_turn(&mut svc, &handle, &mut log, &thread, 1);
    let viewing = Viewing {
        svc,
        handle,
        log,
        ..viewing
    };

    let mut viewing = viewing.reopen();
    let resumed = viewing.resume();
    assert_eq!(resumed["turns"][0]["acts"][0]["viewed_images"], images);
    let page = viewing.ask(&json!({"op":"read-turns","thread":thread,"before":2}));
    assert_eq!(page["turns"][0]["acts"][0]["viewed_images"], images);
    let deleted = viewing.read(id);
    assert_eq!(
        (&deleted["copy"], &deleted["original"]),
        (&before["copy"], &json!(false))
    );
    let text = json!({"op":"read-text","thread":thread,"turn":1,"text":"act","act":act["act"]});
    let slice = viewing.ask(&text);
    assert_eq!(slice["slice"], "detail of view", "{slice}");
    assert!(slice.get("viewed_images").is_none());
    for reply in [&act, &resumed, &page, &before, &deleted] {
        assert!(!reply.to_string().contains("shot.png\"") || reply["reply"] != "viewed-image");
        assert!(!reply.to_string().contains(path.to_str().unwrap()));
    }
    viewing.no_picture_in_the_record();
}

#[test]
fn what_is_no_picture_leaves_the_text_and_the_turn_as_they_were() {
    let mut viewing = Viewing::new();
    let dir = viewing.dir.0.clone();
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let fifo = dir.join("pipe.png");
    rustix::fs::mknodat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::from_raw_mode(0o600),
        0,
    )
    .unwrap();
    let huge = write("huge.png", &png(4, 10, 10));
    fs::OpenOptions::new()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(20 * 1024 * 1024 + 1)
        .unwrap();
    let whole = png(5, 90, 90);
    let wide = png(6, 8193, 1);
    let refused = vec![
        at(&dir.join("missing.png")),
        at(&dir),
        at(&fifo),
        at(&huge),
        at(Path::new("shot.png")),
        at(Path::new("/dev/zero")),
        at(&write("notes.png", b"not a picture")),
        at(&write("cut.png", &whole[..whole.len() / 2])),
        at(&write("wide.png", &wide)),
        returned(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;"),
        returned(b""),
        ViewedImage {
            path: None,
            data_base64: Some("not base64!".into()),
        },
        ViewedImage {
            path: Some(write("fine.png", &whole)),
            data_base64: Some(String::new()),
        },
    ];
    for (at, image) in refused.into_iter().enumerate() {
        let call = format!("view-{at}");
        let told = viewing.view(&call, vec![image]);
        assert!(
            told.iter()
                .any(|event| event.message["detail"] == format!("detail of {call}"))
        );
        assert!(told.iter().all(|event| event.message.get("viewed_images").is_none()));
    }
    viewing.nothing_kept();
    let resumed = viewing.resume();
    assert_eq!(resumed["turns"][0]["state"], "working");
    let acts = resumed["turns"][0]["acts"].as_array().unwrap();
    assert_eq!(acts.iter().filter(|act| act.get("viewed_images").is_some()).count(), 1);
}

#[test]
fn a_good_picture_is_kept_beside_one_that_fails() {
    let mut viewing = Viewing::new();
    let (first, last) = (png(1, 20, 20), png(2, 20, 20));
    let act = viewing.see(
        "view",
        vec![
            returned(&first),
            returned(b"nothing"),
            returned(&last),
            returned(&first),
        ],
    );
    let images = act["viewed_images"].as_array().unwrap();
    assert_eq!(images.len(), 3);
    assert_eq!(images[0], images[2]);
    assert_ne!(images[0]["id"], images[1]["id"]);
    assert_eq!(viewing.files().len(), 4);
}

#[test]
fn pictures_wait_for_their_act_and_the_last_ones_reported_count() {
    let mut viewing = Viewing::new();
    let (early, late) = (png(1, 30, 20), png(2, 40, 20));
    let path = viewing.dir.0.join("early.png");
    fs::write(&path, &early).unwrap();
    let begun = [
        viewing.act("view", "read", "Read", "working"),
        viewing.images(None, "view", vec![at(&path)]),
    ];
    viewing.tell(begun);
    let done = [
        viewing.act("view", "read", "Read", "done"),
        viewing.images(None, "view", vec![returned_from(&path, &late)]),
    ];
    viewing.tell(done);
    let act = viewing.next_with_pictures();
    assert_eq!(act["viewed_images"][0]["width"], 40);
    assert_eq!(act["viewed_images"][0]["name"], "early.png");
    let reply = viewing.read(&act["viewed_images"][0]["id"]);
    assert_eq!(reply["original"], true, "the file is checked apart from the bytes");
    let kept: i64 = viewing
        .db
        .query_row("SELECT count(*) FROM viewed_images", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);

    let begun = [
        viewing.act("alone", "read", "Read", "working"),
        viewing.images(None, "alone", vec![at(&path)]),
    ];
    viewing.tell(begun);
    let done = [viewing.act("alone", "read", "Read", "done")];
    viewing.tell(done);
    let act = viewing.next_with_pictures();
    assert_eq!(act["detail"], "detail of alone");
    assert_eq!(act["viewed_images"][0]["width"], 30);
}

#[test]
fn pictures_of_a_failed_unknown_or_unfinished_act_are_dropped() {
    let mut viewing = Viewing::new();
    let bytes = png(1, 30, 20);
    let path = viewing.dir.0.join("shot.png");
    fs::write(&path, &bytes).unwrap();
    let events = [
        viewing.act("failing", "read", "Read", "working"),
        viewing.images(None, "failing", vec![returned(&bytes)]),
        viewing.act("failing", "read", "Read", "failed"),
        viewing.images(None, "unknown", vec![returned(&bytes)]),
        viewing.act("edit", "edit", "Edit shot.png", "done"),
        viewing.images(None, "edit", vec![at(&path)]),
        viewing.act("search", "search", "Search", "done"),
        viewing.images(None, "search", vec![at(&path)]),
        viewing.act("helper", "read", "Read", "done"),
        viewing.images(Some(HELPER), "helper", vec![returned(&bytes)]),
    ];
    viewing.tell(events);
    viewing.nothing_kept();
    let late = [
        viewing.act("slow", "read", "Read", "working"),
        viewing.images(None, "slow", vec![returned(&bytes)]),
        HarnessEvent::PromptFinished {
            thread_id: viewing.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ];
    viewing.tell(late);
    let done = [viewing.act("slow", "read", "Read", "done")];
    viewing.tell(done);
    viewing.nothing_kept();
}

#[test]
fn a_subagent_that_outlasts_the_turn_keeps_the_picture_it_reported_before() {
    let mut viewing = Viewing::new();
    let events = [
        viewing.helper_act("late", "working"),
        viewing.images(Some(HELPER), "late", vec![returned(&png(1, 60, 40))]),
        HarnessEvent::PromptFinished {
            thread_id: viewing.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ];
    viewing.tell(events);
    let done = [viewing.helper_act("late", "done")];
    viewing.tell(done);
    assert_eq!(viewing.next_with_pictures()["viewed_images"][0]["width"], 60);
}

#[test]
fn the_last_picture_of_a_turn_is_kept_after_the_turn_ends() {
    let mut viewing = Viewing::new();
    let events = [
        viewing.act("view", "read", "View image", "done"),
        viewing.images(None, "view", vec![returned(&png(1, 1500, 1500))]),
        HarnessEvent::PromptFinished {
            thread_id: viewing.thread.clone(),
            turn: 1,
            outcome: TurnOutcome::Done,
        },
    ];
    viewing.tell(events);
    assert_eq!(viewing.resume()["turns"][0]["state"], "done");
    let act = viewing.next_with_pictures();
    assert_eq!(
        viewing.resume()["turns"][0]["acts"][0]["viewed_images"],
        act["viewed_images"]
    );
}

#[test]
fn a_call_id_used_again_in_a_later_turn_does_not_get_the_earlier_ones_picture() {
    let mut viewing = Viewing::new();
    viewing.view("view", vec![returned(&png(1, 3000, 3000))]);
    viewing.begin_turn(2);
    let again = [HarnessEvent::Act {
        thread_id: viewing.thread.clone(),
        harness_call_id: "view".into(),
        is_new: true,
        kind: Some("read".into()),
        title: Some("Another".into()),
        state: Some("done".into()),
        detail: None,
    }];
    viewing.tell(again);
    viewing.view("canary", vec![returned(&png(2, 24, 24))]);
    while viewing.next_with_pictures()["detail"] != "detail of canary" {}
    let resumed = viewing.resume();
    assert_eq!(resumed["turns"][1]["acts"][0]["title"], "Another");
    assert!(resumed["turns"][1]["acts"][0].get("viewed_images").is_none());
}

#[test]
fn every_later_word_of_an_act_still_carries_its_pictures() {
    let mut viewing = Viewing::new();
    let first = viewing.see("view", vec![returned(&png(1, 30, 20))]);
    let again = [viewing.act("view", "read", "View image again", "done")];
    let told = viewing.tell(again);
    let act = &told
        .iter()
        .find(|event| event.message["event"] == "act")
        .unwrap()
        .message;
    assert_eq!(act["title"], "View image again");
    assert_eq!(act["viewed_images"], first["viewed_images"]);
    assert_eq!(viewing.next_with_pictures(), *act);

    let begun = [
        viewing.helper_act("look", "done"),
        viewing.images(Some(HELPER), "look", vec![returned(&png(2, 30, 20))]),
    ];
    viewing.tell(begun);
    let first = viewing.next_with_pictures();
    let again = [viewing.helper_act("look", "done")];
    let told = viewing.tell(again);
    let act = &told
        .iter()
        .find(|event| event.message["event"] == "subagent-act")
        .unwrap()
        .message;
    assert_eq!(act["viewed_images"], first["viewed_images"]);
}

#[test]
fn a_subagents_pictures_are_on_its_own_act_and_not_on_the_threads() {
    let mut viewing = Viewing::new();
    let events = [
        viewing.act("look", "read", "Read", "done"),
        viewing.helper_act("look", "done"),
        viewing.images(Some(HELPER), "look", vec![returned(&png(1, 30, 20))]),
    ];
    viewing.tell(events);
    let act = viewing.next_with_pictures();
    assert_eq!(act["event"], "subagent-act");
    let resumed = viewing.resume();
    let turn = &resumed["turns"][0];
    assert!(turn["acts"][0].get("viewed_images").is_none());
    let helper = &turn["subagents"][0];
    assert_eq!(helper["subagent"], act["subagent"]);
    assert_eq!(helper["acts"][0]["viewed_images"], act["viewed_images"]);
}

#[test]
fn one_id_stands_for_one_content_and_a_changed_file_has_both() {
    let mut viewing = Viewing::new();
    let path = viewing.dir.0.join("chart.png");
    let mut seen = Vec::new();
    for (call, seed) in [("a", 1), ("b", 1), ("c", 2), ("d", 1)] {
        fs::write(&path, png(seed, 64, 48)).unwrap();
        seen.push(viewing.see(call, vec![at(&path)])["viewed_images"][0].clone());
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0], seen[3]);
    assert_ne!(seen[0]["id"], seen[2]["id"]);
    assert_eq!(viewing.files().len(), 4);
    assert_eq!(viewing.read(&seen[0]["id"])["original"], true);
    assert_eq!(viewing.read(&seen[2]["id"])["original"], false);
}

#[test]
fn past_the_limit_the_oldest_larger_copies_go_and_seeing_one_again_brings_it_back() {
    let mut viewing = Viewing::new();
    let pictures: Vec<_> = (1..=3).map(|seed| png(seed, 300, 200)).collect();
    let mut ids = Vec::new();
    for (at, bytes) in pictures.iter().take(2).enumerate() {
        ids.push(viewing.see(&format!("view-{at}"), vec![returned(bytes)])["viewed_images"][0]["id"].clone());
    }
    viewing
        .db
        .execute("UPDATE viewed_images SET copy_bytes=40*1024*1024", [])
        .unwrap();
    ids.push(viewing.see("view-2", vec![returned(&pictures[2])])["viewed_images"][0]["id"].clone());
    let states = |viewing: &mut Viewing| -> Vec<Value> {
        ids.iter().map(|id| viewing.read(id)["copy"]["state"].clone()).collect()
    };
    assert_eq!(states(&mut viewing), ["removed", "kept", "kept"]);
    assert_eq!(viewing.files().len(), 5);
    let resumed = viewing.resume();
    let thumbnails: Vec<_> = resumed["turns"][0]["acts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|act| thumbnail(&act["viewed_images"][0]).width())
        .collect();
    assert_eq!(thumbnails, [240, 240, 240]);

    let again = viewing.see("view-3", vec![returned(&pictures[0])]);
    assert_eq!(again["viewed_images"][0]["id"], ids[0]);
    assert_eq!(states(&mut viewing), ["kept", "kept", "kept"]);
    viewing
        .db
        .execute("UPDATE viewed_images SET copy_bytes=copy_bytes+30*1024*1024", [])
        .unwrap();
    viewing.see("view-4", vec![returned(&png(9, 300, 200))]);
    assert_eq!(
        states(&mut viewing),
        ["kept", "removed", "kept"],
        "the last use decides, not the first"
    );
}

#[test]
fn a_missing_or_altered_copy_is_removed_and_an_unknown_picture_unavailable() {
    let mut viewing = Viewing::new();
    let bytes = png(1, 300, 200);
    let shown = viewing.see("view", vec![returned(&bytes)])["viewed_images"][0].clone();
    let id = shown["id"].as_str().unwrap().to_owned();
    let copy = viewing.folder().join(format!("{id}.full.png"));
    let small = viewing.folder().join(format!("{id}.png"));
    let kept = fs::read(&copy).unwrap();
    fs::write(&copy, png(2, 300, 200)).unwrap();
    assert_eq!(viewing.read(&shown["id"])["copy"], json!({"state":"removed"}));
    fs::remove_file(&copy).unwrap();
    symlink(&small, &copy).unwrap();
    assert_eq!(viewing.read(&shown["id"])["copy"], json!({"state":"removed"}));
    fs::write(&small, b"altered").unwrap();
    let resumed = viewing.resume();
    assert_eq!(
        resumed["turns"][0]["acts"][0]["viewed_images"][0]["thumbnail_base64"],
        ""
    );

    assert_eq!(viewing.see("again", vec![returned(&bytes)])["viewed_images"][0], shown);
    assert_eq!(fs::read(&copy).unwrap(), kept);
    assert_eq!(viewing.read(&shown["id"])["copy"]["state"], "kept");

    assert_eq!(
        viewing.read(&json!("viewed-unknown"))["copy"],
        json!({"state":"unavailable"})
    );
    let elsewhere = viewing.ask(&json!({"op":"read-viewed-image","thread":"other","id":id}));
    assert_eq!(elsewhere["copy"], json!({"state":"unavailable"}));
    for (key, value) in [("thread", "../other"), ("id", "../outside"), ("path", "/etc/hostname")] {
        for op in ["read-viewed-image", "open-viewed-image"] {
            let mut request = json!({"op":op,"thread":viewing.thread,"id":id});
            request[key] = json!(value);
            assert_eq!(viewing.ask(&request)["reply"], "error", "{request}");
        }
    }
    for op in ["read-viewed-image", "open-viewed-image"] {
        let request = json!({"op":op,"thread":viewing.thread,"id":id});
        for (person, tool) in [(true, false), (false, true)] {
            let refused = viewing.svc.handle_request(2, person, tool, &request, &mut viewing.log);
            assert_eq!(refused.reply.unwrap()["reply"], "error");
        }
        let thread = viewing.thread.clone();
        let refused = viewing
            .svc
            .handle_thread_request(2, false, &thread, &request, &mut viewing.log);
        assert_eq!(refused.reply.unwrap()["reply"], "error");
    }
}

#[test]
fn viewer_opens_the_newest_original_that_is_unchanged() {
    let mut viewing = Viewing::new();
    let listener = UnixListener::bind(viewing.dir.0.join("launcher.sock")).unwrap();
    let launched = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        writeln!(stream, "{}", json!({"ok":true})).unwrap();
        serde_json::from_str::<launcher::PersonRequest>(&line).unwrap()
    });
    let real = viewing.dir.0.join("real");
    fs::create_dir(&real).unwrap();
    let linked = viewing.dir.0.join("linked");
    symlink(&real, &linked).unwrap();
    let bytes = png(1, 64, 48);
    let (kept, changed) = (real.join("kept.png"), viewing.dir.0.join("changed.png"));
    fs::write(&kept, &bytes).unwrap();
    fs::write(&changed, &bytes).unwrap();
    let id = viewing.see("a", vec![at(&linked.join("kept.png"))])["viewed_images"][0]["id"].clone();
    let act = viewing.see("b", vec![at(&changed)]);
    assert_eq!(act["viewed_images"][0]["id"], id);
    fs::write(&changed, png(2, 64, 48)).unwrap();
    assert_eq!(viewing.read(&id)["original"], true);
    let open = json!({"op":"open-viewed-image","thread":viewing.thread,"id":id});
    let opened = viewing.ask(&open);
    assert_eq!(
        opened,
        json!({"reply":"viewed-image-launch","thread":viewing.thread,"id":id,"status":"opened"})
    );
    let launcher::PersonRequest::Launch { desktop, args } = launched.join().unwrap() else {
        panic!("expected a launch")
    };
    assert_eq!(desktop, launcher::VIEWER_DESKTOP);
    assert_eq!(args, [kept.canonicalize().unwrap().to_str().unwrap()]);

    fs::write(&kept, png(3, 64, 48)).unwrap();
    assert_eq!(viewing.read(&id)["original"], false);
    assert_eq!(viewing.ask(&open)["status"], "changed");
    let bytes_only = viewing.see("c", vec![returned(&png(4, 64, 48))])["viewed_images"][0]["id"].clone();
    for id in [bytes_only, json!("viewed-unknown")] {
        let open = json!({"op":"open-viewed-image","thread":viewing.thread,"id":id});
        assert_eq!(viewing.ask(&open)["status"], "missing");
    }
}

#[test]
fn deleting_a_thread_removes_its_pictures_and_one_still_being_read_writes_nothing() {
    for looked_at_first in [true, false] {
        let mut viewing = Viewing::new();
        viewing.see("view", vec![returned(&png(1, 30, 20))]);
        let first = viewing.thread.clone();
        let folder = viewing.folder();
        let events = [
            viewing.act("late", "read", "View image", "done"),
            viewing.images(None, "late", vec![returned(&png(2, 3000, 3000))]),
            HarnessEvent::PromptFinished {
                thread_id: first.clone(),
                turn: 1,
                outcome: TurnOutcome::Done,
            },
        ];
        viewing.tell(events);
        let delete = json!({"op":"delete","thread":first});
        let pending = viewing.svc.handle_request(9, false, false, &delete, &mut viewing.log);
        assert!(pending.reply.is_none(), "{:?}", pending.reply);

        viewing.begin_another("second");
        if looked_at_first {
            viewing.see("canary", vec![returned(&png(3, 24, 24))]);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        }
        let gone = [HarnessEvent::SessionDeleted {
            thread_id: first.clone(),
            result: Ok(()),
        }];
        viewing.tell(gone);
        assert!(!folder.exists());
        viewing.see("last", vec![returned(&png(4, 24, 24))]);
        assert!(!folder.parent().unwrap().exists());
        let left: i64 = viewing
            .db
            .query_row(
                "SELECT count(*) FROM viewed_images WHERE thread_id=?1",
                [&first],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }
}

#[test]
fn archiving_keeps_the_pictures_and_a_fork_copies_none() {
    let mut viewing = Viewing::new();
    let images = viewing.see("view", vec![returned(&png(1, 30, 20))])["viewed_images"].clone();
    let thread = viewing.thread.clone();
    finish_turn(&mut viewing.svc, &viewing.handle, &mut viewing.log, &thread, 1);
    let forked = viewing
        .svc
        .handle_request(
            1,
            false,
            false,
            &json!({"op":"fork-thread","thread":thread,"key":"branch"}),
            &mut viewing.log,
        )
        .reply
        .unwrap_or_else(|| viewing.reply_to(1));
    let fork = forked["thread"]
        .as_str()
        .unwrap_or_else(|| panic!("{forked}"))
        .to_owned();
    assert_ne!(fork, thread);
    assert!(!viewing.dir.0.join("attachments").join(&fork).exists());
    let of_fork: i64 = viewing
        .db
        .query_row(
            "SELECT count(*) FROM viewed_images WHERE thread_id=?1",
            [&fork],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(of_fork, 0);
    let archived = viewing.ask(&json!({"op":"archive","thread":thread,"archived":true}));
    assert_eq!(archived["reply"], "archived");
    assert_eq!(viewing.resume()["turns"][0]["acts"][0]["viewed_images"], images);
    assert_eq!(viewing.read(&images[0]["id"])["copy"]["state"], "kept");
}

#[test]
fn a_record_that_takes_no_picture_leaves_no_file_and_the_act_as_it_was() {
    let mut viewing = Viewing::new();
    viewing.nothing_kept();
    viewing
        .db
        .execute_batch(
            "CREATE TRIGGER reject_picture BEFORE INSERT ON act_images WHEN NEW.name='full.png'
             BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
    let path = viewing.dir.0.join("full.png");
    fs::write(&path, png(1, 30, 20)).unwrap();
    viewing.view("view", vec![at(&path)]);
    viewing.nothing_kept();
    let resumed = viewing.resume();
    let act = &resumed["turns"][0]["acts"][1];
    assert_eq!(act["detail"], "detail of view");
    assert!(act.get("viewed_images").is_none());
}

fn window(id: &str) -> Value {
    json!({
        "reply":"capture", "kind":"window", "id":id, "app_id":"com.crowbaros.Editor", "title":"notes.md",
        "width":320, "height":200, "scale":120, "mime":"image/png", "bytes":68, "data_base64":""
    })
}

fn display(name: &str) -> Value {
    json!({
        "reply":"capture", "kind":"display", "name":name, "width":400, "height":300, "scale":120,
        "mime":"image/png", "bytes":67, "data_base64":""
    })
}

fn clipboard(bytes: &[u8]) -> Value {
    json!({
        "reply":"clipboard", "empty":false, "mime":"image/png",
        "data_base64":STANDARD.encode(bytes), "bytes":bytes.len()
    })
}

fn shared_desktop(dir: &TempDir) -> FakeShareFulcrum {
    let fulcrum = FakeShareFulcrum::start(&dir.0);
    fulcrum.set_window_capture("0x1", window("0x1"));
    fulcrum.set_display_capture("Virtual-1", display("Virtual-1"));
    fulcrum.set_clipboard(clipboard(&png(77, 120, 90)));
    fulcrum.set_selection(json!({ "reply": "selection", "empty": true }));
    fulcrum
}

impl Viewing {
    fn shared(&mut self, tool: &str, arguments: &Value) -> Vec<u8> {
        let (auth, session) = mcp_credentials(&self.handle, &self.thread);
        let (reply, ..) = request_with_capture(
            &mut self.svc,
            70,
            false,
            true,
            &json!({"op":"mcp-call","auth":auth,"session":session,"tool":tool,"arguments":arguments}),
            &mut self.log,
        );
        let reply = reply.unwrap_or_else(|| panic!("{tool} waits"));
        assert_eq!(reply["ok"], true, "{reply}");
        let bytes = STANDARD.decode(reply["image"]["data"].as_str().unwrap()).unwrap();
        image::load_from_memory(&bytes).expect("a picture that would be kept");
        bytes
    }

    fn try_to_keep(&mut self, name: &str, bytes: &[u8], file: &Path) {
        let link = self.dir.0.join(format!("{name}-link.png"));
        symlink(file, &link).unwrap();
        let copy = self.dir.0.join(format!("{name}-copy.png"));
        fs::copy(file, &copy).unwrap();
        let reencoded = encoded(&image::load_from_memory(bytes).unwrap(), ImageFormat::Jpeg);
        let ways = [
            ("other-title", vec![returned(bytes)]),
            ("by-path", vec![at(file)]),
            ("by-path-with-bytes", vec![returned_from(file, &reencoded)]),
            ("by-link", vec![at(&link)]),
            ("by-link-with-bytes", vec![returned_from(&link, &reencoded)]),
            ("by-copy", vec![at(&copy)]),
            ("by-copy-with-bytes", vec![returned_from(&copy, &reencoded)]),
            (
                "copy-gone",
                vec![returned_from(&self.dir.0.join("gone.png"), &reencoded)],
            ),
        ];
        for (way, images) in ways {
            self.view(&format!("{name}-{way}"), images);
        }
        for (call, kind, title) in [("code", "other", "execute"), ("shell", "command", "convert shot.png")] {
            let call = format!("{name}-{call}");
            let events = [
                self.act(&call, kind, title, "done"),
                self.images(None, &call, vec![returned(&reencoded)]),
            ];
            self.tell(events);
        }
        let events = [
            self.helper_act(&format!("{name}-helper"), "done"),
            self.images(Some(HELPER), &format!("{name}-helper"), vec![returned(bytes)]),
        ];
        self.tell(events);
    }

    fn capture_file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let folder = self.runtime.join("crowbar-lever/captures");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

#[test]
fn a_shared_window_display_or_clipboard_picture_from_a_tool_is_never_kept() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    let mut viewing = Viewing::over(
        dir,
        full_capabilities(),
        Some(&fulcrum),
        &json!({"op":"send","text":"Look around"}),
    );
    let thread = viewing.thread.clone();
    fulcrum.grant(&thread, "allowance");
    fulcrum.grant_visual(&thread, "window", "0x1", "allowance");
    fulcrum.grant_visual(&thread, "display", "Virtual-1", "allowance");
    for (tool, arguments) in [
        ("capture_window", json!({"id":"0x1","fresh":true})),
        ("capture_display", json!({"name":"Virtual-1","fresh":true})),
        ("read_clipboard", json!({})),
        ("zoom", json!({"id":"0x1","x":10,"y":10,"width":100,"height":80})),
    ] {
        let bytes = viewing.shared(tool, &arguments);
        let file = viewing.capture_file(&format!("{tool}.png"), &bytes);
        viewing.try_to_keep(tool, &bytes, &file);
        for title in [
            tool.to_owned(),
            format!("crowbar_{tool}"),
            format!("mcp__crowbar__{tool}"),
        ] {
            let call = format!("{title}-named");
            let events = [
                viewing.act(&call, "other", &title, "done"),
                viewing.images(None, &call, vec![returned(&png(9, 50, 50))]),
            ];
            viewing.tell(events);
        }
        viewing.nothing_kept();
    }
    viewing.no_picture_in_the_record();
}

#[test]
fn a_shared_picture_sent_with_a_message_is_never_kept_by_any_later_turn_or_thread() {
    for harness_takes_images in [true, false] {
        let dir = TempDir::new();
        let fulcrum = shared_desktop(&dir);
        fulcrum.grant("pending:new", "allowance");
        fulcrum.grant_visual("pending:new", "window", "0x1", "allowance");
        fulcrum.grant_visual("pending:new", "display", "Virtual-1", "allowance");
        let caps = HarnessCapabilities {
            supports_prompt_images: harness_takes_images,
            ..full_capabilities()
        };
        let send = json!({"op":"send","text":"What is this?","shares":[
            {"kind":"window","scope":"allowance","target":"0x1","share_thread":"pending:new"},
            {"kind":"display","scope":"allowance","target":"Virtual-1","share_thread":"pending:new"},
            {"kind":"clipboard","scope":"once","share_thread":"pending:new"}
        ]});
        let mut viewing = Viewing::over(dir, caps, Some(&fulcrum), &send);
        let (context, images) = viewing
            .handle
            .take_calls()
            .into_iter()
            .find_map(|call| match call {
                RecordedCall::SendPrompt { context, images, .. } => Some((context.unwrap_or_default(), images)),
                _ => None,
            })
            .unwrap();
        let shared: Vec<(Vec<u8>, PathBuf)> = if harness_takes_images {
            images
                .iter()
                .enumerate()
                .map(|(at, image)| {
                    let bytes = STANDARD.decode(&image.data_base64).unwrap();
                    let file = viewing.capture_file(&format!("{at}.png"), &bytes);
                    (bytes, file)
                })
                .collect()
        } else {
            assert!(images.is_empty());
            context
                .split_whitespace()
                .map(|word| word.trim_end_matches(']'))
                .filter(|word| word.contains("/crowbar-lever/captures/"))
                .map(|path| (fs::read(path).unwrap(), PathBuf::from(path)))
                .collect()
        };
        assert_eq!(shared.len(), 3, "{context}");
        for (at, (bytes, file)) in shared.iter().enumerate() {
            viewing.try_to_keep(&format!("first-{at}"), bytes, file);
        }
        viewing.nothing_kept();

        let thread = viewing.thread.clone();
        finish_turn(&mut viewing.svc, &viewing.handle, &mut viewing.log, &thread, 1);
        viewing.begin_another("second");
        for (index, (bytes, file)) in shared.iter().enumerate() {
            let copy = viewing.dir.0.join(format!("later-{index}.png"));
            fs::copy(file, &copy).unwrap();
            for (way, image) in [("bytes", returned(bytes)), ("file", at(file)), ("copy", at(&copy))] {
                viewing.view(&format!("later-{index}-{way}"), vec![image]);
            }
        }
        viewing.canaries += 1;
        let act = viewing.see("canary-later", vec![returned(&png(250, 24, 24))]);
        assert_eq!(act["detail"], "detail of canary-later");
        let kept: i64 = viewing
            .db
            .query_row("SELECT count(*) FROM viewed_images", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, 2);
        viewing.no_picture_in_the_record();
    }
}

#[test]
fn a_picture_an_input_tool_returned_is_never_kept_and_code_waits_for_the_next_turn() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    let mut viewing = Viewing::over(
        dir,
        full_capabilities(),
        Some(&fulcrum),
        &json!({"op":"send","text":"Click it"}),
    );
    fulcrum.grant_use(&viewing.thread, "0x1", "allowance");
    fulcrum.grant_visual(&viewing.thread, "window", "0x1", "allowance");
    let bytes = viewing.shared("click", &json!({"id":"0x1","x":30,"y":40,"capture":true}));
    for title in ["click", "crowbar_click"] {
        let events = [
            viewing.act(title, "other", title, "done"),
            viewing.images(None, title, vec![returned(&bytes)]),
        ];
        viewing.tell(events);
    }
    viewing.nothing_kept();
    let code = |viewing: &mut Viewing, call: &str| {
        let events = [
            viewing.act(call, "other", "execute", "done"),
            viewing.images(None, call, vec![returned(&png(3, 60, 40))]),
        ];
        viewing.tell(events);
    };
    code(&mut viewing, "code-now");
    viewing.nothing_kept();
    viewing.begin_turn(2);
    code(&mut viewing, "code-later");
    assert_eq!(viewing.next_with_pictures()["detail"], "detail of code-later");
}

#[test]
fn nothing_in_levers_own_capture_folder_is_kept_whatever_it_holds() {
    let mut viewing = Viewing::new();
    let bytes = png(1, 60, 40);
    let file = viewing.capture_file("unknown.png", &bytes);
    let link = viewing.dir.0.join("link.png");
    symlink(&file, &link).unwrap();
    let folder = viewing.dir.0.join("folder");
    symlink(file.parent().unwrap(), &folder).unwrap();
    let around = file.parent().unwrap().join("../captures/unknown.png");
    let missing = file.with_file_name("gone.png");
    let missing_by_link = folder.join("gone.png");
    let expired = viewing.dir.0.join("expired.png");
    symlink(&missing, &expired).unwrap();
    let expired_nearby = viewing.dir.0.join("nearby.png");
    symlink("expired.png", &expired_nearby).unwrap();
    let paths = [
        &file,
        &link,
        &folder.join("unknown.png"),
        &around,
        &missing,
        &missing_by_link,
        &expired,
        &expired_nearby,
    ];
    for (index, path) in paths.into_iter().enumerate() {
        viewing.view(&format!("path-{index}"), vec![at(path)]);
        viewing.view(&format!("both-{index}"), vec![returned_from(path, &png(2, 60, 40))]);
    }
    viewing.nothing_kept();
}

#[test]
fn a_relative_path_names_the_picture_and_opens_no_file_of_that_name() {
    let dir = TempDir::new();
    let send = json!({"op":"send","text":"Look around","cwd":dir.0});
    let mut viewing = Viewing::over(dir, full_capabilities(), None, &send);
    let bytes = png(1, 60, 40);
    fs::write(viewing.dir.0.join("shot.png"), &bytes).unwrap();
    let relative = Path::new("shot.png");
    viewing.view("alone", vec![at(relative)]);
    let act = viewing.see("both", vec![returned_from(relative, &bytes)]);
    let image = &act["viewed_images"][0];
    assert_eq!(image["name"], "shot.png");
    assert_eq!(viewing.read(&image["id"])["original"], false);
}

#[test]
fn a_relative_path_into_levers_capture_folder_is_refused_wherever_it_starts() {
    let mut viewing = Viewing::new();
    let file = viewing.capture_file("unknown.png", &png(1, 60, 40));
    let link = viewing.dir.0.join("captures");
    symlink(file.parent().unwrap(), &link).unwrap();
    for (index, path) in ["../elsewhere/captures/unknown.png", "unknown.png", "./unknown.png"]
        .into_iter()
        .enumerate()
    {
        let image = returned_from(Path::new(path), &png(2, 60, 40));
        viewing.view(&format!("relative-{index}"), vec![image]);
    }
    viewing.nothing_kept();
}

#[test]
fn a_files_name_is_shown_without_control_characters() {
    let mut viewing = Viewing::new();
    let file = viewing.dir.0.join("two\n\u{1b}[31mlines.png");
    fs::write(&file, png(1, 60, 40)).unwrap();
    let act = viewing.see("a", vec![at(&file)]);
    assert_eq!(act["viewed_images"][0]["name"], "two[31mlines.png");
}

#[test]
fn viewer_is_not_offered_a_file_that_is_no_picture() {
    let mut viewing = Viewing::new();
    let notes = viewing.dir.0.join("notes.ipynb");
    fs::write(&notes, "{}").unwrap();
    let act = viewing.see("a", vec![returned_from(&notes, &png(1, 60, 40))]);
    let id = act["viewed_images"][0]["id"].clone();
    assert_eq!(viewing.read(&id)["original"], false);
}

#[test]
fn a_copy_of_a_shared_picture_is_still_known_after_lever_restarts() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    let send = json!({"op":"send","text":"Look at it"});
    let mut viewing = Viewing::over(dir, full_capabilities(), Some(&fulcrum), &send);
    let thread = viewing.thread.clone();
    fulcrum.grant_visual(&thread, "window", "0x1", "allowance");
    let bytes = viewing.shared("capture_window", &json!({"id":"0x1","fresh":true}));
    let copy = viewing.dir.0.join("copy.png");
    fs::write(&copy, &bytes).unwrap();
    let mut viewing = viewing.reopen();
    viewing.begin_another("after");
    viewing.view("by-path", vec![at(&copy)]);
    viewing.view("by-bytes", vec![returned(&bytes)]);
    viewing.nothing_kept();
}

#[test]
fn a_shared_pictures_copy_read_by_relative_path_in_a_later_turn_is_refused() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    let send = json!({"op":"send","text":"Look at it","cwd":dir.0});
    let mut viewing = Viewing::over(dir, full_capabilities(), Some(&fulcrum), &send);
    let thread = viewing.thread.clone();
    fulcrum.grant_visual(&thread, "window", "0x1", "allowance");
    let bytes = viewing.shared("capture_window", &json!({"id":"0x1","fresh":true}));
    fs::write(viewing.dir.0.join("copy.png"), &bytes).unwrap();
    let reencoded = encoded(&image::load_from_memory(&bytes).unwrap(), ImageFormat::Jpeg);
    viewing.begin_turn(2);
    for path in ["copy.png", "./copy.png"] {
        viewing.view(path, vec![returned_from(Path::new(path), &reencoded)]);
    }
    viewing.nothing_kept();
}

#[test]
fn a_picture_shared_with_a_queued_message_is_on_record_once_the_harness_has_it() {
    let dir = TempDir::new();
    let fulcrum = shared_desktop(&dir);
    let send = json!({"op":"send","text":"Start"});
    let caps = HarnessCapabilities {
        supports_prompt_images: true,
        ..full_capabilities()
    };
    let mut viewing = Viewing::over(dir, caps, Some(&fulcrum), &send);
    let thread = viewing.thread.clone();
    viewing.handle.set_decline_steer(true);
    fulcrum.grant(&thread, "allowance");
    let share = json!([{"kind":"clipboard","scope":"allowance"}]);
    let queued = viewing.ask(&json!({"op":"send","thread":thread,"text":"Then this","shares":share}));
    assert_eq!(queued["reply"], "queued", "{queued}");
    let known = |viewing: &Viewing| -> i64 {
        let count = "SELECT count(*) FROM shared_pictures";
        viewing.db.query_row(count, [], |row| row.get(0)).unwrap()
    };
    assert_eq!(known(&viewing), 0);
    let _ = viewing.handle.take_calls();
    finish_turn(&mut viewing.svc, &viewing.handle, &mut viewing.log, &thread, 1);
    let sent = viewing.handle.take_calls();
    assert!(
        sent.iter()
            .any(|call| matches!(call, RecordedCall::SendPrompt { images, .. } if !images.is_empty())),
        "{sent:?}"
    );
    assert_eq!(known(&viewing), 1);
}

#[test]
fn a_refused_later_report_takes_back_the_acts_picture_and_an_unreadable_one_does_not() {
    let mut viewing = Viewing::new();
    let capture = viewing.capture_file("shot.png", &png(9, 60, 40));
    let gone = viewing.dir.0.join("gone.png");
    for (call, later, kept) in [
        ("unreadable", vec![at(&gone)], 1),
        ("broken", vec![returned(b"no picture")], 1),
        ("replaced", vec![returned(&png(3, 24, 24))], 1),
        ("refused", vec![at(&capture)], 0),
        ("taken-back", Vec::new(), 0),
    ] {
        viewing.view(call, vec![returned(&png(2, 60, 40))]);
        while viewing.next_with_pictures()["detail"] != format!("detail of {call}") {}
        let again = [viewing.images(None, call, later)];
        viewing.tell(again);
        let canary = format!("after-{call}");
        viewing.view(&canary, vec![returned(&png(4, 24, 24))]);
        while viewing.next_with_pictures()["detail"] != format!("detail of {canary}") {}
        let resumed = viewing.resume();
        let acts = resumed["turns"][0]["acts"].as_array().unwrap();
        let act = acts
            .iter()
            .find(|act| act["detail"] == format!("detail of {call}"))
            .unwrap();
        assert_eq!(act["viewed_images"].as_array().map_or(0, Vec::len), kept, "{call}");
    }
}

#[test]
fn a_picture_taken_back_while_it_is_being_read_is_never_kept() {
    let mut viewing = Viewing::new();
    viewing.view("large", vec![returned(&png(1, 1500, 1500))]);
    let back = [viewing.images(None, "large", Vec::new())];
    viewing.tell(back);
    viewing.nothing_kept();
}

#[test]
fn a_relative_path_in_a_thread_without_a_whole_folder_is_only_a_name() {
    let mut viewing = Viewing::new();
    let thread = viewing.thread.clone();
    viewing
        .db
        .execute("UPDATE threads SET cwd='' WHERE id=?1", [&thread])
        .unwrap();
    let act = viewing.see("a", vec![returned_from(Path::new("shot.png"), &png(1, 60, 40))]);
    assert_eq!(act["viewed_images"][0]["name"], "shot.png");
}

#[test]
fn a_hard_link_to_a_file_of_levers_is_refused_and_any_other_is_a_picture() {
    let mut viewing = Viewing::new();
    let attached = viewing
        .dir
        .0
        .join("attachments")
        .join(&viewing.thread)
        .join("generated");
    fs::create_dir_all(&attached).unwrap();
    let attached = attached.join("image.png");
    fs::write(&attached, png(1, 60, 40)).unwrap();
    let captured = viewing.capture_file("unknown.png", &png(2, 60, 40));
    for (index, file) in [attached, captured].iter().enumerate() {
        let link = viewing.dir.0.join(format!("hard-{index}.png"));
        fs::hard_link(file, &link).unwrap();
        viewing.view(&format!("path-{index}"), vec![at(&link)]);
        viewing.view(&format!("both-{index}"), vec![returned_from(&link, &png(3, 60, 40))]);
    }
    viewing.nothing_kept();
    let folder = viewing.dir.0.join("attachments").join(&viewing.thread);
    symlink(viewing.dir.0.join("attachments"), folder.join("loop")).unwrap();
    symlink("/", folder.join("root")).unwrap();
    let own = viewing.dir.0.join("own.png");
    fs::write(&own, png(4, 60, 40)).unwrap();
    let link = viewing.dir.0.join("own-link.png");
    fs::hard_link(&own, &link).unwrap();
    let act = viewing.see("own", vec![at(&link)]);
    assert_eq!(act["viewed_images"][0]["name"], "own-link.png");
}

#[test]
fn a_call_known_as_a_share_stays_one_under_a_later_name() {
    let mut viewing = Viewing::new();
    let events = [
        viewing.act("call", "other", "crowbar_capture_window", "working"),
        viewing.act("call", "other", "Look closely", "done"),
        viewing.images(None, "call", vec![returned(&png(1, 60, 40))]),
    ];
    viewing.tell(events);
    viewing.nothing_kept();
}

#[test]
fn a_tool_of_levers_whose_detail_is_private_shows_no_picture() {
    let mut viewing = Viewing::new();
    for title in ["Run crowbar_generate_image", "crowbar_request_secret"] {
        let events = [
            viewing.act(title, "other", title, "done"),
            viewing.images(None, title, vec![returned(&png(1, 60, 40))]),
        ];
        viewing.tell(events);
    }
    viewing.nothing_kept();
}

#[test]
fn a_file_the_person_attached_is_not_kept_twice() {
    let bytes = png(1, 60, 40);
    let send = json!({"op":"send","text":"See this","images":[{"mime_type":"image/png","data_base64":STANDARD.encode(&bytes)}]});
    let mut viewing = Viewing::over(TempDir::new(), full_capabilities(), None, &send);
    let folder = viewing.dir.0.join("attachments").join(&viewing.thread);
    let attached = fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    viewing.view("path", vec![at(&attached)]);
    viewing.view("both", vec![returned_from(&attached, &png(2, 60, 40))]);
    viewing.nothing_kept();
}

#[test]
fn code_may_return_a_picture_in_a_turn_that_was_shown_no_share() {
    let mut viewing = Viewing::new();
    let events = [
        viewing.act("code", "other", "execute", "done"),
        viewing.images(None, "code", vec![returned(&png(1, 60, 40))]),
    ];
    viewing.tell(events);
    assert_eq!(viewing.next_with_pictures()["viewed_images"][0]["width"], 60);
}
