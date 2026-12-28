//! The pictures the Agent looked at: one row and two private files for each
//! content a thread saw, and a row for each act that saw it.

use super::{ActPlace, ActRecord, Store, TurnRecord, ViewedFiles};
use crate::attachments::previews::{self, Kept};
use crate::attachments::{PictureFile, ViewedPicture};
use crate::fulcrum::encode_base64;
use crate::sys;
use crowbar_protocol::lever::{ActState, ViewedImageWire};
use rusqlite::{OptionalExtension, Row, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// How many bytes of larger copies Lever keeps for one thread.
pub(crate) const MAX_VIEWED_COPY_BYTES_PER_THREAD: u64 = 64 * 1024 * 1024;

/// How much base64 of thumbnails one turn carries. A turn goes to the drawer
/// whole, and the drawer takes no message of more than 64 MiB.
const MAX_THUMBNAIL_BYTES_IN_TURN: usize = 32 * 1024 * 1024;

const PICTURE: &str = "v.id, i.name, v.width, v.height, v.thread_id, i.sha256";

/// Whose act a picture belongs to: the turn's own, or a subagent's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::store) enum ActOwner {
    Turn,
    Subagent,
}

impl ActOwner {
    const fn of(act: &ActPlace) -> Self {
        if act.subagent.is_some() {
            Self::Subagent
        } else {
            Self::Turn
        }
    }

    const fn column(self) -> &'static str {
        match self {
            Self::Turn => "act_id",
            Self::Subagent => "subagent_act_id",
        }
    }

    const fn table(self) -> &'static str {
        match self {
            Self::Turn => "acts",
            Self::Subagent => "subagent_acts",
        }
    }
}

struct Placed {
    files: PlacedFiles,
    picture: ViewedPicture,
}

#[derive(Clone)]
struct PlacedFiles {
    id: String,
    thumbnail_sha256: Vec<u8>,
    copy_sha256: Vec<u8>,
    copy_bytes: usize,
}

fn beyond_limit(newest_first: Vec<(String, u64)>, limit: u64) -> Vec<String> {
    let mut total = 0u64;
    newest_first
        .into_iter()
        .filter_map(|(id, bytes)| {
            total = total.saturating_add(bytes);
            (total > limit).then_some(id)
        })
        .collect()
}

pub(super) fn original_id(thread: &str, digest: Option<&str>) -> Option<String> {
    digest.map(|digest| {
        let key = Sha256::new().chain_update(thread).chain_update(digest).finalize();
        format!("{key:x}")
    })
}

fn without_thumbnail(row: &Row<'_>, at: usize) -> rusqlite::Result<ViewedImageWire> {
    Ok(ViewedImageWire {
        id: row.get(at)?,
        original_id: original_id(
            &row.get::<_, String>(at + 4)?,
            row.get::<_, Option<String>>(at + 5)?.as_deref(),
        ),
        name: row.get(at + 1)?,
        width: row.get(at + 2)?,
        height: row.get(at + 3)?,
        thumbnail_base64: String::new(),
    })
}

fn unread(e: rusqlite::Error) -> String {
    format!("could not read viewed images: {e}")
}

impl Store {
    /// The act a harness's call last stood for on a thread.
    pub(crate) fn act_of_call(
        &self,
        thread: &str,
        harness_subagent: Option<&str>,
        harness_call: &str,
    ) -> Result<Option<ActPlace>, String> {
        let place = |row: &Row<'_>| {
            Ok(ActPlace {
                id: row.get(0)?,
                turn: row.get::<_, i64>(1)? as u64,
                subagent: row.get(2)?,
                kind: row.get(3)?,
                title: row.get(4)?,
                state: ActState::from(row.get::<_, String>(5)?),
            })
        };
        match harness_subagent {
            None => self.conn.query_row(
                "SELECT id, turn_number, NULL, kind, title, state FROM acts
                 WHERE thread_id=?1 AND harness_call_id=?2 ORDER BY seq DESC LIMIT 1",
                params![thread, harness_call],
                place,
            ),
            Some(session) => self.conn.query_row(
                "SELECT a.id, s.turn_number, s.id, a.kind, a.title, a.state
                 FROM subagents s JOIN subagent_acts a ON a.subagent_id=s.id
                 WHERE s.thread_id=?1 AND s.harness_session_id=?2 AND a.harness_call_id=?3
                 ORDER BY s.seq DESC LIMIT 1",
                params![thread, session, harness_call],
                place,
            ),
        }
        .optional()
        .map_err(|e| format!("could not look up an act: {e}"))
    }

    pub(crate) fn has_viewed_images(&self, act: &ActPlace) -> Result<bool, String> {
        let owner = ActOwner::of(act).column();
        self.conn
            .query_row(
                &format!("SELECT EXISTS (SELECT 1 FROM act_images WHERE {owner}=?1)"),
                [&act.id],
                |row| row.get(0),
            )
            .map_err(unread)
    }

    /// Whether an act is still in a thread's record.
    pub(crate) fn act_stands(&self, thread: &str, act: &ActPlace) -> Result<bool, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM {} WHERE id=?1 AND thread_id=?2)",
                    ActOwner::of(act).table()
                ),
                params![act.id, thread],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not look up an act: {e}"))
    }

    /// The acts done in a turn, or by a subagent of it, by the harness's ID
    /// for each call. The newest comes first.
    pub(crate) fn done_acts(
        &self,
        thread: &str,
        turn: u64,
        subagent: Option<&str>,
    ) -> Result<Vec<(String, ActPlace)>, String> {
        let failed = |e: rusqlite::Error| format!("could not look up acts: {e}");
        let place = |row: &Row<'_>| {
            Ok((
                row.get(0)?,
                ActPlace {
                    id: row.get(1)?,
                    turn,
                    subagent: subagent.map(str::to_owned),
                    kind: row.get(2)?,
                    title: row.get(3)?,
                    state: ActState::Done,
                },
            ))
        };
        let mut acts = self
            .conn
            .prepare(match subagent {
                None => {
                    "SELECT harness_call_id, id, kind, title FROM acts
                     WHERE thread_id=?1 AND turn_number=?2 AND ?3 IS NULL AND state='done' ORDER BY seq DESC"
                }
                Some(_) => {
                    "SELECT a.harness_call_id, a.id, a.kind, a.title
                     FROM subagent_acts a JOIN subagents s ON s.id=a.subagent_id
                     WHERE s.thread_id=?1 AND s.turn_number=?2 AND s.id=?3 AND a.state='done' ORDER BY a.seq DESC"
                }
            })
            .map_err(failed)?;
        acts.query_map(params![thread, turn as i64, subagent], place)
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    /// Keeps the pictures an act looked at, each with its place in the act,
    /// in place of any the act had. Gives the act as the record now has it.
    pub(crate) fn record_viewed_images(
        &self,
        thread: &str,
        act: &ActPlace,
        pictures: Vec<(usize, ViewedPicture)>,
    ) -> Result<ActRecord, String> {
        self.record_pictures(thread, pictures, |placed| {
            self.write_viewed_rows(act, placed)?;
            self.act_with_viewed_images(thread, act)
        })
    }

    pub(super) fn keep_reply_picture(
        &self,
        thread: &str,
        id: &str,
        picture: ViewedPicture,
    ) -> Result<ViewedImageWire, String> {
        self.record_pictures(thread, vec![(0, picture)], |placed| {
            let [(_, Placed { files, picture })] = placed else {
                return Err("could not place the picture".into());
            };
            let original = picture.original.as_ref();
            let name = self
                .conn
                .query_row(
                    "UPDATE videos SET image_id=?3, path=COALESCE(?4, path), picture_sha256=?5, picture_bytes=?6
                     WHERE thread_id=?1 AND id=?2 AND is_picture AND image_id IS NULL RETURNING name",
                    params![
                        thread,
                        id,
                        files.id,
                        original.map(|file| &file.path),
                        original.map(|file| &file.sha256),
                        original.map(|file| file.bytes as i64),
                    ],
                    |row| row.get(0),
                )
                .map_err(|e| format!("could not record a reply picture: {e}"))?;
            Ok(ViewedImageWire {
                id: files.id.clone(),
                original_id: original_id(thread, original.map(|file| file.sha256.as_str())),
                name,
                width: picture.width,
                height: picture.height,
                thumbnail_base64: encode_base64(&picture.thumbnail),
            })
        })
    }

    fn record_pictures<T>(
        &self,
        thread: &str,
        pictures: Vec<(usize, ViewedPicture)>,
        write: impl FnOnce(&[(usize, Placed)]) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut fresh = Vec::new();
        let recorded = self
            .place_viewed_files(thread, pictures, &mut fresh)
            .and_then(|placed| {
                self.all_or_none("record viewed images", || {
                    self.write_picture_rows(thread, &placed)?;
                    let result = write(&placed)?;
                    Ok((self.prune_viewed(thread)?, result))
                })
            });
        match recorded {
            Ok((gone, result)) => {
                for (kept, id) in gone {
                    self.remove_viewed(thread, kept, &id);
                }
                Ok(result)
            }
            Err(err) => {
                for (kept, id) in fresh {
                    self.remove_viewed(thread, kept, &id);
                }
                Err(err)
            }
        }
    }

    fn remove_viewed(&self, thread: &str, kept: Kept, id: &str) {
        if let Some(state) = self.path().parent() {
            previews::remove(state, &self.state_identity, thread, kept, id);
        }
    }

    fn read_viewed(&self, thread: &str, kept: Kept, id: &str, digest: &[u8]) -> Option<Vec<u8>> {
        previews::read(self.path().parent()?, thread, kept, id, digest)
    }

    fn place_viewed_files(
        &self,
        thread: &str,
        pictures: Vec<(usize, ViewedPicture)>,
        fresh: &mut Vec<(Kept, String)>,
    ) -> Result<Vec<(usize, Placed)>, String> {
        let mut placed: Vec<(usize, Placed)> = Vec::with_capacity(pictures.len());
        for (position, picture) in pictures {
            if let Some((_, seen)) = placed.iter().find(|(_, seen)| seen.picture.sha256 == picture.sha256) {
                let files = seen.files.clone();
                placed.push((position, Placed { files, picture }));
                continue;
            }
            let known: Option<(String, Vec<u8>, Option<Vec<u8>>)> = self
                .conn
                .query_row(
                    "SELECT id, thumbnail_sha256, copy_sha256 FROM viewed_images WHERE thread_id=?1 AND sha256=?2",
                    params![thread, picture.sha256],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(unread)?;
            let (id, thumbnail, copy) = known.map_or_else(
                || (format!("viewed-{}", sys::random_hex(12)), None, None),
                |(id, thumbnail, copy)| (id, Some(thumbnail), copy),
            );
            let mut keep = |kept: Kept, digest: Option<Vec<u8>>, png: &[u8]| {
                if let Some(digest) = digest
                    && let Some(there) = self.read_viewed(thread, kept, &id, &digest)
                {
                    return Ok((digest, there.len()));
                }
                self.remove_viewed(thread, kept, &id);
                self.path()
                    .parent()
                    .and_then(|state| previews::save(state, &self.state_identity, thread, kept, &id, png))
                    .ok_or("could not write a viewed image")?;
                fresh.push((kept, id.clone()));
                Ok::<_, String>((Sha256::digest(png).to_vec(), png.len()))
            };
            let (thumbnail_sha256, _) = keep(Kept::ViewedThumbnail, thumbnail, &picture.thumbnail)?;
            let (copy_sha256, copy_bytes) = keep(Kept::ViewedCopy, copy, &picture.copy)?;
            let files = PlacedFiles {
                id,
                thumbnail_sha256,
                copy_sha256,
                copy_bytes,
            };
            placed.push((position, Placed { files, picture }));
        }
        Ok(placed)
    }

    fn write_picture_rows(&self, thread: &str, placed: &[(usize, Placed)]) -> Result<(), String> {
        let failed = |e: rusqlite::Error| format!("could not record viewed images: {e}");
        for (_, Placed { files, picture }) in placed {
            self.conn
                .execute(
                    "INSERT INTO viewed_images
                         (id, thread_id, sha256, width, height, thumbnail_sha256, copy_sha256, copy_bytes, used)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                             (SELECT COALESCE(MAX(used), 0) + 1 FROM viewed_images WHERE thread_id=?2))
                     ON CONFLICT (thread_id, sha256) DO UPDATE SET
                         thumbnail_sha256=excluded.thumbnail_sha256, copy_sha256=excluded.copy_sha256,
                         copy_bytes=excluded.copy_bytes, used=excluded.used",
                    params![
                        files.id,
                        thread,
                        picture.sha256,
                        picture.width,
                        picture.height,
                        files.thumbnail_sha256,
                        files.copy_sha256,
                        files.copy_bytes as i64,
                    ],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    fn write_viewed_rows(&self, act: &ActPlace, placed: &[(usize, Placed)]) -> Result<(), String> {
        let failed = |e: rusqlite::Error| format!("could not record viewed images: {e}");
        let owner = ActOwner::of(act).column();
        self.conn
            .execute(&format!("DELETE FROM act_images WHERE {owner}=?1"), [&act.id])
            .map_err(failed)?;
        for (position, Placed { files, picture }) in placed {
            let original = picture.original.as_ref();
            self.conn
                .execute(
                    &format!(
                        "INSERT INTO act_images (image_id, {owner}, position, name, path, bytes, sha256)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
                    ),
                    params![
                        files.id,
                        act.id,
                        *position as i64,
                        picture.name,
                        original.map(|file| &file.path),
                        original.map(|file| file.bytes as i64),
                        original.map(|file| &file.sha256),
                    ],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    fn prune_viewed(&self, thread: &str) -> Result<Vec<(Kept, String)>, String> {
        let failed = |e: rusqlite::Error| format!("could not record viewed images: {e}");
        let mut gone = Vec::new();
        let mut unseen = self
            .conn
            .prepare(
                "DELETE FROM viewed_images WHERE thread_id=?1
                 AND NOT EXISTS (SELECT 1 FROM act_images WHERE image_id=viewed_images.id)
                 AND NOT EXISTS (SELECT 1 FROM videos WHERE image_id=viewed_images.id) RETURNING id",
            )
            .map_err(failed)?;
        for id in unseen
            .query_map([thread], |row| row.get::<_, String>(0))
            .map_err(failed)?
        {
            let id = id.map_err(failed)?;
            gone.extend([(Kept::ViewedThumbnail, id.clone()), (Kept::ViewedCopy, id)]);
        }
        let newest_first = self
            .conn
            .prepare(
                "SELECT id, copy_bytes FROM viewed_images
                 WHERE thread_id=?1 AND copy_bytes IS NOT NULL
                 AND NOT EXISTS (SELECT 1 FROM videos WHERE image_id=viewed_images.id) ORDER BY used DESC",
            )
            .map_err(failed)?
            .query_map([thread], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))
            .map_err(failed)?
            .collect::<Result<Vec<(String, u64)>, _>>()
            .map_err(failed)?;
        for id in beyond_limit(newest_first, MAX_VIEWED_COPY_BYTES_PER_THREAD) {
            self.conn
                .execute(
                    "UPDATE viewed_images SET copy_sha256=NULL, copy_bytes=NULL WHERE id=?1",
                    [&id],
                )
                .map_err(failed)?;
            gone.push((Kept::ViewedCopy, id));
        }
        Ok(gone)
    }

    fn act_with_viewed_images(&self, thread: &str, act: &ActPlace) -> Result<ActRecord, String> {
        let owner = ActOwner::of(act);
        let mut record = self
            .conn
            .query_row(
                &format!(
                    "SELECT id, kind, title, state, detail, at, seq FROM {} WHERE id=?1",
                    owner.table()
                ),
                [&act.id],
                |row| {
                    Ok(ActRecord {
                        generated_image: None,
                        viewed_images: Vec::new(),
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        title: row.get(2)?,
                        state: ActState::from(row.get::<_, String>(3)?),
                        detail: row.get(4)?,
                        at: row.get::<_, Option<i64>>(5)?.map(|at| at as u64),
                        seq: row.get::<_, Option<i64>>(6)?.map(|seq| seq as u64),
                    })
                },
            )
            .map_err(|e| format!("could not read an act: {e}"))?;
        record.viewed_images = self.viewed_images_with_thumbnails(thread, owner, &act.id)?;
        Ok(record)
    }

    /// The pictures of one act, thumbnails and all.
    pub(in crate::store) fn viewed_images_with_thumbnails(
        &self,
        thread: &str,
        owner: ActOwner,
        act: &str,
    ) -> Result<Vec<ViewedImageWire>, String> {
        let mut images = self
            .conn
            .prepare_cached(&format!(
                "SELECT {PICTURE} FROM act_images i JOIN viewed_images v ON v.id=i.image_id
                 WHERE i.{}=?1 ORDER BY i.position",
                owner.column()
            ))
            .map_err(unread)?
            .query_map([act], |row| without_thumbnail(row, 0))
            .map_err(unread)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(unread)?;
        let mut read = HashMap::new();
        for image in &mut images {
            self.fill_thumbnail(thread, image, &mut read);
        }
        Ok(images)
    }

    pub(super) fn fill_thumbnail(&self, thread: &str, image: &mut ViewedImageWire, read: &mut HashMap<String, String>) {
        if let Some(thumbnail) = read.get(&image.id) {
            image.thumbnail_base64.clone_from(thumbnail);
            return;
        }
        let digest: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT thumbnail_sha256 FROM viewed_images WHERE thread_id=?1 AND id=?2",
                params![thread, image.id],
                |row| row.get(0),
            )
            .ok();
        image.thumbnail_base64 = digest
            .and_then(|digest| self.read_viewed(thread, Kept::ViewedThumbnail, &image.id, &digest))
            .map_or_else(String::new, |png| encode_base64(&png));
        read.insert(image.id.clone(), image.thumbnail_base64.clone());
    }

    /// Reads the thumbnails of a turn's pictures, which a thread's record
    /// is read without. Past the limit of a turn the oldest go without.
    pub(crate) fn fill_viewed_thumbnails(&self, thread: &str, turn: &mut TurnRecord) {
        self.fill_thumbnails_within(thread, turn, MAX_THUMBNAIL_BYTES_IN_TURN);
    }

    pub(in crate::store) fn fill_thumbnails_within(&self, thread: &str, turn: &mut TurnRecord, limit: usize) {
        let mut read = HashMap::new();
        let mut left = limit;
        let acts = turn
            .acts
            .iter_mut()
            .chain(turn.subagents.iter_mut().flat_map(|sub| &mut sub.acts));
        let images: Vec<_> = acts.flat_map(|act| &mut act.viewed_images).collect();
        for image in images.into_iter().rev() {
            self.fill_thumbnail(thread, image, &mut read);
            match left.checked_sub(image.thumbnail_base64.len()) {
                Some(rest) => left = rest,
                None => {
                    image.thumbnail_base64.clear();
                    left = 0;
                }
            }
        }
    }

    pub(in crate::store) fn attach_viewed_images(
        &self,
        thread: &str,
        first: i64,
        last: i64,
        turns: &mut [TurnRecord],
    ) -> Result<(), String> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT a.id, {PICTURE} FROM acts a
                 JOIN act_images i ON i.act_id=a.id JOIN viewed_images v ON v.id=i.image_id
                 WHERE a.thread_id=?1 AND a.turn_number BETWEEN ?2 AND ?3 ORDER BY i.position"
            ))
            .map_err(unread)?;
        let rows = statement
            .query_map(params![thread, first, last], |row| {
                Ok((row.get(0)?, without_thumbnail(row, 1)?))
            })
            .map_err(unread)?;
        give_to_acts(rows, turns.iter_mut().flat_map(|turn| &mut turn.acts))
    }

    pub(in crate::store) fn attach_subagent_viewed_images(
        &self,
        subagent: &str,
        acts: &mut [ActRecord],
    ) -> Result<(), String> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT a.id, {PICTURE} FROM subagent_acts a
                 JOIN act_images i ON i.subagent_act_id=a.id JOIN viewed_images v ON v.id=i.image_id
                 WHERE a.subagent_id=?1 ORDER BY i.position"
            ))
            .map_err(unread)?;
        let rows = statement
            .query_map([subagent], |row| Ok((row.get(0)?, without_thumbnail(row, 1)?)))
            .map_err(unread)?;
        give_to_acts(rows, acts.iter_mut())
    }

    pub(crate) fn viewed_files(&self, thread: &str, id: &str) -> Result<Option<ViewedFiles>, String> {
        let Some(copy_sha256) = self
            .conn
            .query_row(
                "SELECT copy_sha256 FROM viewed_images WHERE thread_id=?1 AND id=?2",
                params![thread, id],
                |row| row.get(0),
            )
            .optional()
            .map_err(unread)?
        else {
            return Ok(None);
        };
        let originals = self
            .conn
            .prepare(
                "SELECT path, sha256, bytes FROM (
                     SELECT path, sha256, bytes, rowid AS seq FROM act_images WHERE image_id=?1 AND path IS NOT NULL
                     UNION ALL
                     SELECT path, picture_sha256, picture_bytes, rowid FROM videos
                     WHERE image_id=?1 AND picture_sha256 IS NOT NULL)
                 GROUP BY path, sha256, bytes ORDER BY MAX(seq) DESC",
            )
            .map_err(unread)?
            .query_map([id], |row| {
                Ok(PictureFile {
                    path: row.get(0)?,
                    sha256: row.get(1)?,
                    bytes: row.get::<_, i64>(2)? as u64,
                })
            })
            .map_err(unread)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(unread)?;
        Ok(Some(ViewedFiles { copy_sha256, originals }))
    }
}

fn give_to_acts<'a>(
    rows: impl Iterator<Item = rusqlite::Result<(String, ViewedImageWire)>>,
    acts: impl Iterator<Item = &'a mut ActRecord>,
) -> Result<(), String> {
    let mut images: HashMap<String, Vec<ViewedImageWire>> = HashMap::new();
    for row in rows {
        let (act, image) = row.map_err(unread)?;
        images.entry(act).or_default().push(image);
    }
    if !images.is_empty() {
        for act in acts {
            act.viewed_images = images.remove(&act.id).unwrap_or_default();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::beyond_limit;

    #[test]
    fn the_newest_copies_within_the_limit_stay_and_every_older_one_goes() {
        let mut state = 41u64;
        for limit in [0, 1, 50, 200, 5000] {
            for count in 0..40 {
                let copies: Vec<(String, u64)> = (0..count)
                    .map(|n| {
                        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                        (format!("viewed-{n}"), (state >> 33) % 60)
                    })
                    .collect();
                let gone = beyond_limit(copies.clone(), limit);
                let (kept, removed) = copies.split_at(copies.len() - gone.len());
                assert!(removed.iter().map(|(id, _)| id).eq(&gone));
                assert!(kept.iter().map(|(_, bytes)| bytes).sum::<u64>() <= limit);
                if let Some((_, newest_removed)) = removed.first() {
                    assert!(kept.iter().map(|(_, bytes)| bytes).sum::<u64>() + newest_removed > limit);
                }
            }
        }
    }
}
