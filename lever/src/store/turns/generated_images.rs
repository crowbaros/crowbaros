use super::{ActPatch, ActRecord, Store, SubagentActPatch};
use crate::attachments::previews::{self, Kept};
use crate::attachments::{GeneratedImage, PictureFile};
use crate::fulcrum::encode_base64;
use crate::sys;
use crowbar_protocol::lever::{
    ActState, GeneratedImageSource, GeneratedImageWire, MAX_THUMBNAIL_PNG_BYTES, TOOL_GENERATE_IMAGE,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

impl Store {
    pub(crate) fn record_generated_image(
        &self,
        thread: &str,
        turn: u64,
        subagent: Option<&str>,
        image: GeneratedImage,
        now: i64,
    ) -> Result<ActRecord, String> {
        let GeneratedImage {
            metadata: output,
            source,
            thumbnail,
        } = image;
        if !(1..=MAX_THUMBNAIL_PNG_BYTES).contains(&thumbnail.len()) {
            return Err("The image preview has an invalid size.".into());
        }
        let mut detail = serde_json::json!(output);
        detail["status"] = serde_json::json!("done");
        let detail = detail.to_string();
        let id = format!("image-{}", sys::random_hex(12));
        let call_id = format!("generate-{}", sys::random_hex(12));
        let mut act = self.all_or_none("record a generated image", || {
            let active: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS (
                    SELECT 1 FROM turns t JOIN threads h ON h.id=t.thread_id
                    LEFT JOIN subagents s ON s.thread_id=t.thread_id AND s.turn_number=t.turn_number AND s.id=?3
                    WHERE t.thread_id=?1 AND t.turn_number=?2 AND h.archived=0
                      AND ((?3 IS NULL AND t.state='working') OR s.state='working')
                )",
                    params![thread, turn as i64, subagent],
                    |row| row.get(0),
                )
                .map_err(|e| format!("could not check the image's turn: {e}"))?;
            if !active {
                return Err("This image request is no longer active.".into());
            }
            let act = if let Some(subagent_id) = subagent {
                self.upsert_subagent_act_unguarded(
                    &SubagentActPatch {
                        subagent_id,
                        thread_id: thread,
                        harness_call_id: &call_id,
                        kind: Some(TOOL_GENERATE_IMAGE),
                        title: Some("Generate image"),
                        state: Some(&ActState::Done),
                        detail: Some(&detail),
                        replace_detail: true,
                    },
                    now,
                )?
            } else {
                self.upsert_act(
                    &ActPatch {
                        thread_id: thread,
                        turn_number: turn,
                        harness_call_id: &call_id,
                        is_new: true,
                        kind: Some(TOOL_GENERATE_IMAGE),
                        title: Some("Generate image"),
                        state: Some(&ActState::Done),
                        detail: Some(&detail),
                        replace_detail: true,
                    },
                    now,
                )?
                .1
            };
            let (provider, harness) = match &source {
                GeneratedImageSource::Provider(name) => (Some(name), None),
                GeneratedImageSource::Harness(name) => (None, Some(name)),
            };
            self.conn
                .execute(
                    "INSERT INTO generated_images (id, thread_id, act_id, subagent_act_id, path, sha256, bytes,
                                              mime_type, width, height, provider, harness, model, thumbnail_sha256)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        id,
                        thread,
                        subagent.is_none().then_some(&act.id),
                        subagent.map(|_| &act.id),
                        output.path,
                        output.sha256,
                        output.bytes as i64,
                        output.mime_type,
                        output.width,
                        output.height,
                        provider,
                        harness,
                        output.model,
                        Sha256::digest(&thumbnail).as_slice()
                    ],
                )
                .map_err(|e| format!("could not record a generated image: {e}"))?;
            Ok(act)
        })?;
        if let Some(state) = self.path().parent() {
            let _ = previews::save(
                state,
                &self.state_identity,
                thread,
                Kept::GeneratedThumbnail,
                &id,
                &thumbnail,
            );
        }
        act.detail = None;
        act.generated_image = Some(Box::new(GeneratedImageWire {
            id,
            mime_type: output.mime_type,
            width: output.width,
            height: output.height,
            source,
            model: output.model,
            thumbnail_base64: encode_base64(&thumbnail),
        }));
        Ok(act)
    }

    pub(crate) fn generated_image_file(&self, thread: &str, id: &str) -> Result<Option<PictureFile>, String> {
        self.conn
            .query_row(
                "SELECT path, sha256, bytes FROM generated_images WHERE thread_id=?1 AND id=?2",
                params![thread, id],
                |row| {
                    Ok(PictureFile {
                        path: row.get(0)?,
                        sha256: row.get(1)?,
                        bytes: u64::from(row.get::<_, u32>(2)?),
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not look up a generated image: {e}"))
    }
}
