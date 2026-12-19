use super::{AppearancePaths, ErrorKind, ONE_BLUE_PIXEL_PNG, fs, json, run_json};
use crate::appearance::{
    LiveEdit,
    drafts::{
        ArtworkGeneration, ArtworkOffer, ArtworkResult, artwork_fixture as fixture, artwork_offer, generate_artwork,
        open_draft, summaries,
    },
};
use crowbar_protocol::lever::{MAX_IMAGE_PROMPT_BYTES, MAX_OUTPUT_IMAGE_BYTES};
use serde_json::Value;
use std::{
    os::unix::net::UnixListener,
    path::Path,
    thread,
    time::{Duration, Instant},
};

struct Session {
    directory: tempfile::TempDir,
    paths: AppearancePaths,
    listener: UnixListener,
}

impl Session {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut paths = AppearancePaths::in_dir(root.join("config"), root.join("system"));
        let listener = fixture::bind(&mut paths, root.join("lever")).unwrap();
        Self {
            directory,
            paths,
            listener,
        }
    }

    fn status(&self, status: &Value) -> ArtworkResult {
        thread::scope(|scope| {
            scope.spawn(|| drop(fixture::status(&self.listener, status).unwrap()));
            artwork_offer(&self.paths)
        })
    }

    fn offer(&self, status: &Value) -> ArtworkOffer {
        let ArtworkResult::Offered(offer) = self.status(status) else {
            panic!("expected an offer")
        };
        offer
    }

    fn serve(&self, status: &Value, modify: impl FnOnce(&Value, &mut Value)) -> std::path::PathBuf {
        let mut peer = fixture::status(&self.listener, status).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let request = peer.read_frame_before::<Value>(until).unwrap();
        assert_eq!(request["op"], "generate-image");
        assert_eq!(request["aspect_ratio"], "16:9");
        let resolved = &status["image_generation"]["resolved"];
        assert_eq!(request["backend"], resolved["kind"]);
        assert_eq!(request["model"], resolved["model"]);
        assert_eq!(request["expected_provider"], status["image_generation"]["providers"][0]);
        assert_eq!(request["prompt"], "Moonlight");
        assert!(request.get("reference_images").is_none());
        let mut image = fixture::generated(&request, &ONE_BLUE_PIXEL_PNG, 1, 1).unwrap();
        modify(&request, &mut image);
        peer.write_frame_before(&image, until).unwrap();
        Path::new(request["output_path"].as_str().unwrap())
            .parent()
            .unwrap()
            .to_owned()
    }

    fn unchanged(&self) {
        let store = self.paths.theme_store();
        assert!(store.saved_appearance().unwrap().is_none());
        assert!(store.appearance_history().unwrap().is_empty());
        assert!(crate::appearance::current_trial(&self.paths).unwrap().is_none());
    }
}

#[test]
fn availability_requires_an_unambiguous_resolved_target_and_usable_settings() {
    let session = Session::new();
    for (state, expected) in [
        ("off", ArtworkResult::Off),
        ("ambiguous", ArtworkResult::Ambiguous),
        ("unavailable", ArtworkResult::Unavailable),
        ("ready", ArtworkResult::Unavailable),
    ] {
        assert_eq!(session.status(&fixture::inactive(state)), expected);
    }
    for (field, invalid) in [("model", ""), ("provider_name", "bad\nname"), ("provider", " ")] {
        let mut status = fixture::provider();
        status["image_generation"]["resolved"][field] = json!(invalid);
        assert_eq!(session.status(&status), ArtworkResult::Unavailable);
    }
    for (field, value) in [
        ("enabled", json!(false)),
        ("key_status", json!("locked")),
        ("name", json!("Another Provider")),
        ("base_url", json!("https://user@example.org")),
    ] {
        let mut status = fixture::provider();
        status["image_generation"]["providers"][0][field] = value;
        assert_eq!(session.status(&status), ArtworkResult::Unavailable);
    }
    let mut hidden = fixture::provider();
    hidden["image_generation"]["resolved"]["model"] = json!("studio\u{202e}model");
    assert_eq!(session.status(&hidden), ArtworkResult::Unavailable);
    for (mut status, list) in [(fixture::provider(), "providers"), (fixture::harness(), "harnesses")] {
        status["image_generation"][list] = json!([]);
        assert_eq!(session.status(&status), ArtworkResult::Unavailable);
    }
    let mut broken = fixture::provider();
    broken["settings_error"] = json!("private details");
    assert_eq!(session.status(&broken), ArtworkResult::Unavailable);
    let mut duplicate = fixture::harness();
    duplicate["image_generation"]["providers"] = fixture::provider()["image_generation"]["providers"].take();
    duplicate["image_generation"]["providers"][0]["id"] = json!("work");
    assert_eq!(
        session.offer(&duplicate).disclosure(),
        "Harness Work (work) · Model gemini-4-neon"
    );
    for model in [json!(null), json!("another-model"), json!("bad\u{202e}model")] {
        let mut mismatch = fixture::harness();
        mismatch["image_generation"]["resolved"]["model"] = model;
        assert_eq!(session.status(&mismatch), ArtworkResult::Unavailable);
    }
    let mut missing = fixture::harness();
    missing["image_generation"]["harnesses"][0]["model"] = Value::Null;
    assert_eq!(session.status(&missing), ArtworkResult::Unavailable);
    assert!(!session.paths.config_dir().exists());
}

#[test]
fn each_backend_stages_only_a_private_review_and_even_kept_pixels_stay_out_of_export() {
    let session = Session::new();
    for status in [fixture::provider(), fixture::harness()] {
        let offer = session.offer(&status);
        for keep in [false, true] {
            let input = json!({"generate":{"offer":offer.offer,"prompt":"Moonlight"}});
            let reply = thread::scope(|scope| {
                let server = scope.spawn(|| session.serve(&status, |_, _| {}));
                let (_, reply) = run_json("theme", "artwork", input, &session.paths).unwrap();
                assert!(!server.join().unwrap().exists());
                reply
            });
            assert_eq!(reply["status"], "review");
            let id = reply["id"].as_str().unwrap();
            let draft = open_draft(&session.paths, id).unwrap();
            assert_eq!(draft.revision(), 1);
            assert!(draft.saved().unwrap().info.artwork);
            assert!(LiveEdit::design(&draft, None).is_none());
            let export = |revision| {
                run_json(
                    "theme",
                    "export",
                    json!({
                        "source":{"draft":id,"expected_revision":revision,"author":"Example","license":"CC0-1.0","include_generated":true},
                        "destination":session.directory.path().join("portable")
                    }),
                    &session.paths,
                )
            };
            assert_eq!(export(1).unwrap_err().kind, ErrorKind::Conflict);
            let command = if keep { "keep" } else { "cancel" };
            let (_, result) = run_json("theme", "artwork", json!({(command):id}), &session.paths).unwrap();
            if keep {
                assert_eq!(result["status"], "kept");
                let (_, preview) = export(2).unwrap();
                assert_eq!(preview["included"], json!([]));
                assert!(!preview["excluded"].as_array().unwrap().is_empty());
            } else {
                assert_eq!(result["status"], "discarded");
                assert!(open_draft(&session.paths, id).is_err());
            }
            session.unchanged();
        }
    }
}

#[test]
fn an_unrelated_unverified_or_refused_result_cannot_publish_a_draft() {
    let session = Session::new();
    let status = fixture::provider();
    let offer = session.offer(&status);
    for (key, value) in [
        ("provider", json!("elsewhere")),
        ("model", json!("coast-2")),
        ("path", json!(session.directory.path().join("another.png"))),
        ("request_id", json!(null)),
        ("request_id", json!("other")),
        ("sha256", json!("0".repeat(64))),
        ("mime_type", json!("image/jpeg")),
        ("width", json!(2)),
        ("height", json!(0)),
        ("bytes", json!(MAX_OUTPUT_IMAGE_BYTES + 1)),
        ("bytes", json!(1)),
        ("broken file", json!(null)),
        ("link", json!(null)),
        ("error", json!("error")),
        ("error", json!("cancelled")),
        ("error", json!("refused")),
    ] {
        let generation = ArtworkGeneration::new(&offer, "Moonlight".to_owned(), None);
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                session.serve(&status, |request, image| {
                    let output = Path::new(request["output_path"].as_str().unwrap());
                    match key {
                        "error" => *image = json!({"reply":"error","code":value,"message":"private details"}),
                        "broken file" => *image = fixture::generated(request, b"broken", 1, 1).unwrap(),
                        "link" => {
                            let path = session.directory.path().join("other");
                            fs::rename(output, &path).unwrap();
                            std::os::unix::fs::symlink(path, output).unwrap();
                        }
                        _ => image[key] = value.clone(),
                    }
                })
            });
            let error = generate_artwork(&session.paths, &generation, &|| false).unwrap_err();
            assert!(!error.message.contains("private details"));
            if key == "error" && value == "refused" {
                assert_eq!(error.kind, ErrorKind::Conflict);
            }
            assert!(!server.join().unwrap().exists());
        });
        assert!(summaries(&session.paths).unwrap().is_empty(), "{key}");
        session.unchanged();
    }
}

#[test]
fn cancellation_at_publication_drops_the_staged_copy_and_preserves_the_previous_draft() {
    let session = Session::new();
    let status = fixture::provider();
    let offer = session.offer(&status);
    let paths = &session.paths;
    run_json("theme", "create", json!({"name":"Previous"}), paths).unwrap();
    let before = summaries(paths).unwrap();
    let generation = ArtworkGeneration::new(&offer, "Moonlight".into(), None);
    thread::scope(|scope| {
        let server = scope.spawn(|| session.serve(&status, |_, _| {}));
        let interrupted = || {
            let root = paths.config_dir().join("theme-drafts");
            if fs::read_dir(root).unwrap().flatten().any(|entry| {
                entry.file_name().to_string_lossy().starts_with(".draft-") && entry.path().join("draft.json").exists()
            }) {
                assert!(generation.cancel());
            }
            false
        };
        let error = generate_artwork(paths, &generation, &interrupted).unwrap_err();
        assert!(error.message.contains("cancelled"));
        assert!(!server.join().unwrap().exists());
    });
    assert_eq!(summaries(paths).unwrap(), before);
    assert_eq!(
        fs::read_dir(paths.config_dir().join("theme-drafts")).unwrap().count(),
        1
    );
    session.unchanged();
}

#[test]
fn invalid_prompts_and_cancelled_work_stop_before_contacting_lever() {
    let session = Session::new();
    let offer = session.offer(&fixture::provider());
    for prompt in [
        String::new(),
        "   ".into(),
        "bad\0prompt".into(),
        "é".repeat(MAX_IMAGE_PROMPT_BYTES / 2 + 1),
    ] {
        let request = ArtworkGeneration::new(&offer, prompt, None);
        assert_eq!(
            generate_artwork(&session.paths, &request, &|| false).unwrap_err().kind,
            ErrorKind::InvalidInput
        );
    }
    let request = ArtworkGeneration::new(&offer, "Moonlight".into(), None);
    assert!(request.cancel());
    assert_eq!(
        generate_artwork(&session.paths, &request, &|| false).unwrap_err().kind,
        ErrorKind::Conflict
    );
    session.listener.set_nonblocking(true).unwrap();
    assert_eq!(
        session.listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(!session.paths.config_dir().exists());
}

#[test]
fn generated_jpeg_dimensions_follow_the_displayed_orientation() {
    use image::ImageEncoder as _;
    let session = Session::new();
    let status = fixture::harness();
    let offer = session.offer(&status);
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
    let exif = b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00";
    encoder.set_exif_metadata(exif.to_vec()).unwrap();
    encoder.encode_image(&image::RgbImage::new(18, 32)).unwrap();
    for (width, height) in [(18, 32), (32, 18)] {
        let generation = ArtworkGeneration::new(&offer, "Moonlight".to_owned(), None);
        let result = thread::scope(|scope| {
            scope.spawn(|| {
                session.serve(&status, |request, image| {
                    *image = fixture::generated(request, &bytes, width, height).unwrap();
                    image["mime_type"] = json!("image/jpeg");
                })
            });
            generate_artwork(&session.paths, &generation, &|| false)
        });
        if width == 18 {
            assert_eq!(result.unwrap_err().kind, ErrorKind::CorruptState);
        } else {
            let draft = open_draft(&session.paths, &result.unwrap().id).unwrap();
            let preview = draft.pictures()[0].preview();
            assert_eq!((preview.width, preview.height), (32, 18));
        }
        session.unchanged();
    }
}
