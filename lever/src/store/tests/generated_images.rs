use super::*;
use crate::attachments::GeneratedImage;
use crowbar_protocol::lever::{
    GeneratedImageResult, GeneratedImageSource, MAX_THUMBNAIL_PNG_BYTES, TOOL_GENERATE_IMAGE,
};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

fn harness_output() -> GeneratedImage {
    let png = crate::attachments::generated_thumbnail_png(
        image::DynamicImage::new_rgba8(2, 2),
        image::metadata::Orientation::NoTransforms,
    )
    .unwrap();
    let image = crate::image_gen::validate::verify_output_image(&png).unwrap();
    GeneratedImage {
        metadata: GeneratedImageResult {
            request_id: None,
            path: "/example/private.png".into(),
            mime_type: image.format.mime_type().into(),
            width: image.width,
            height: image.height,
            sha256: image.sha256,
            bytes: image.bytes.len() as u64,
            provider: "studio".into(),
            model: "illustrator".into(),
        },
        source: GeneratedImageSource::Harness("Studio".into()),
        thumbnail: image.thumbnail,
    }
}

#[test]
fn generated_images_are_owned_by_one_thread_and_removed_with_it() {
    let store = store_in_temp("generated-image");
    let turn = begin_thread(&store, "owner", "Draw");
    begin_thread(&store, "other", "Other");
    for (thread, number, subagent) in [
        ("missing", turn, None),
        ("owner", turn + 1, None),
        ("owner", turn, Some("unknown")),
    ] {
        assert!(
            store
                .record_generated_image(thread, number, subagent, harness_output(), 11)
                .is_err()
        );
    }
    let act = store
        .record_generated_image("owner", turn, None, harness_output(), 12)
        .unwrap();
    assert_eq!(act.kind, TOOL_GENERATE_IMAGE);
    assert!(act.detail.is_none());
    let preview = act.generated_image.unwrap();
    assert_eq!(preview.source, GeneratedImageSource::Harness("Studio".into()));
    store.finish_turn("owner", turn, &TurnState::Done, None, 13).unwrap();
    assert!(
        store
            .record_generated_image("owner", turn, None, harness_output(), 14)
            .is_err()
    );
    let record = store.get_thread("owner").unwrap().unwrap();
    let [restored] = record.turns[0].acts.as_slice() else {
        panic!("expected one image")
    };
    assert_eq!(restored.generated_image.as_ref(), Some(&preview));
    assert!(restored.detail.is_none());
    assert!(store.generated_image_file("other", &preview.id).unwrap().is_none());
    assert!(store.generated_image_file("owner", &preview.id).unwrap().is_some());
    store.delete_thread("owner", 15).unwrap();
    assert!(store.generated_image_file("owner", &preview.id).unwrap().is_none());
}

#[test]
fn only_the_original_private_preview_survives_reload_and_an_unreadable_cache_keeps_the_audit() {
    let store = store_in_temp("generated-preview");
    let turn = begin_thread(&store, "owner", "Draw");
    let output = harness_output();
    let original = output.thumbnail.clone();
    let act = store.record_generated_image("owner", turn, None, output, 12).unwrap();
    let image = act.generated_image.unwrap();
    let state = store.path().parent().unwrap();
    let dir = state.join("attachments/owner/generated");
    let thumbnail = dir.join(format!("{}.png", image.id));
    assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(&thumbnail).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&thumbnail).unwrap(), original);
    let restored = || {
        let record = store.get_thread("owner").unwrap().unwrap();
        let act = &record.turns[0].acts[0];
        assert!(act.detail.is_none());
        let preview = act.generated_image.as_ref().unwrap();
        assert_eq!(preview.id, image.id);
        assert_eq!(preview.source, image.source);
        preview.thumbnail_base64.clone()
    };
    assert_eq!(restored(), image.thumbnail_base64);
    let target = state.join("another.png");
    fs::rename(&thumbnail, &target).unwrap();
    assert!(restored().is_empty());
    symlink(&target, &thumbnail).unwrap();
    assert!(restored().is_empty());
    fs::remove_file(&thumbnail).unwrap();
    for len in [original.len(), MAX_THUMBNAIL_PNG_BYTES + 1] {
        fs::write(&thumbnail, vec![0; len]).unwrap();
        assert!(restored().is_empty());
    }
    fs::rename(&target, &thumbnail).unwrap();
    assert_eq!(restored(), image.thumbnail_base64);
    let elsewhere = state.join("elsewhere");
    fs::rename(&dir, &elsewhere).unwrap();
    symlink(&elsewhere, &dir).unwrap();
    assert!(restored().is_empty());
    let next = store
        .record_generated_image("owner", turn, None, harness_output(), 13)
        .unwrap();
    assert!(!next.generated_image.unwrap().thumbnail_base64.is_empty());
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 1);
    let audit: String = store
        .conn
        .query_row("SELECT detail FROM acts WHERE id=?1", [&next.id], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&audit).unwrap()["status"],
        "done"
    );
}

#[test]
fn an_empty_or_oversized_preview_cannot_create_an_act() {
    let store = store_in_temp("invalid-image-size");
    let turn = begin_thread(&store, "owner", "Draw");
    for size in [0, MAX_THUMBNAIL_PNG_BYTES + 1] {
        let mut output = harness_output();
        output.thumbnail.resize(size, 0);
        assert!(store.record_generated_image("owner", turn, None, output, 12).is_err());
    }
    let record = store.get_thread("owner").unwrap().unwrap();
    assert!(record.turns[0].acts.is_empty());
}

#[test]
fn generated_image_migration_keeps_the_private_audit_out_of_older_acts() {
    let store = store_in_temp("before-generated-images");
    let path = store.path().to_path_buf();
    let turn = begin_thread(&store, "thread", "Draw");
    let private = serde_json::json!(harness_output().metadata).to_string();
    store
        .upsert_act(
            &ActPatch {
                thread_id: "thread",
                turn_number: turn,
                harness_call_id: "before",
                is_new: true,
                kind: Some(TOOL_GENERATE_IMAGE),
                title: Some("Generate image"),
                state: Some(&ActState::Done),
                detail: Some(&private),
                replace_detail: true,
            },
            12,
        )
        .unwrap();
    store.finish_turn("thread", turn, &TurnState::Done, None, 13).unwrap();
    store
        .conn
        .execute_batch("DROP TABLE generated_images; UPDATE meta SET value='44' WHERE key='schema_version';")
        .unwrap();
    store.close().unwrap();
    let store = Store::open(&path, 14).unwrap();
    let record = store.get_thread("thread").unwrap().unwrap();
    let [act] = record.turns[0].acts.as_slice() else {
        panic!("missing act")
    };
    assert!(act.generated_image.is_none());
    assert!(act.detail.is_none());
    let audit: String = store
        .conn
        .query_row("SELECT detail FROM acts WHERE id=?1", [&act.id], |row| row.get(0))
        .unwrap();
    assert_eq!(audit, private);
}
