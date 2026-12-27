use super::{NewVideo, Passage, PlacedVideo, Said, Speaker, Store, TurnRecord, VideoSource};
use crate::attachments::previews::{self, Kept};
use crate::attachments::{StillPicture, VideoFile, ViewedPicture};
use crate::fulcrum::encode_base64;
use crate::sys;
use crowbar_protocol::lever::{
    MAX_TURN_VIDEOS, ReplyPicture, SubagentState, TurnState, VideoStill, VideoWire, ViewedImageWire,
};
use rusqlite::{OptionalExtension, Row, params};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;

const PLACED: &str = "SELECT t.turn_number, m.subagent_id,
        CASE WHEN m.id IS NOT NULL THEN
            (SELECT count(*) FROM subagent_messages p WHERE p.subagent_id=m.subagent_id AND p.seq<m.seq) END,
        v.id, v.at, v.name, v.is_picture, i.id, i.width, i.height,
        EXISTS (SELECT 1 FROM pending_pictures WHERE id=v.id), v.thread_id, v.picture_sha256
     FROM videos v JOIN turns t ON t.id=v.turn_id LEFT JOIN subagent_messages m ON m.id=v.message_id
     LEFT JOIN viewed_images i ON i.id=v.image_id AND i.thread_id=v.thread_id";

fn placed(row: &Row<'_>) -> rusqlite::Result<PlacedVideo> {
    Ok(PlacedVideo {
        turn: row.get::<_, i64>(0)? as u64,
        subagent: row.get(1)?,
        index: row.get::<_, Option<i64>>(2)?.map(|index| index as u64),
        video: VideoWire {
            id: row.get(3)?,
            at: row.get::<_, i64>(4)? as u64,
            name: row.get(5)?,
            picture: match row.get::<_, Option<String>>(7)? {
                Some(id) => Some(ReplyPicture::Kept(ViewedImageWire {
                    id,
                    original_id: super::viewed_images::original_id(
                        &row.get::<_, String>(11)?,
                        row.get::<_, Option<String>>(12)?.as_deref(),
                    ),
                    name: row.get(5)?,
                    width: row.get(8)?,
                    height: row.get(9)?,
                    thumbnail_base64: String::new(),
                })),
                None if row.get::<_, bool>(10)? => Some(ReplyPicture::Pending),
                None => row.get::<_, bool>(6)?.then_some(ReplyPicture::Unavailable),
            },
            still: None,
        },
    })
}

fn unread(e: rusqlite::Error) -> String {
    format!("could not read videos: {e}")
}

fn unwritten(e: rusqlite::Error) -> String {
    format!("could not record a video: {e}")
}

impl Store {
    /// What a speaker has said, without the texts in which nothing past
    /// `already` is settled. An act or a thought settles what was said before
    /// it, since the words after it begin a paragraph of their own
    /// ([`Store::append_answer`]). The end of the turn or the subagent settles
    /// the rest. `None` when the speaker is gone.
    pub(crate) fn said(&self, speaker: &Speaker, already: u64) -> Result<Option<Said>, String> {
        match &speaker.subagent {
            None => self.answer_said(speaker, already),
            Some(subagent) => self.subagent_said(speaker, subagent, already),
        }
    }

    fn answer_said(&self, speaker: &Speaker, already: u64) -> Result<Option<Said>, String> {
        let known: Option<(i64, String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT t.id, t.state, length(CAST(t.answer AS BLOB)), (SELECT COALESCE(MAX(at), 0) FROM (
                     SELECT MAX(at) AS at FROM acts WHERE thread_id=?1 AND turn_number=?2
                     UNION ALL SELECT MAX(at) FROM thoughts WHERE thread_id=?1 AND turn_number=?2))
                 FROM turns t WHERE t.thread_id=?1 AND t.turn_number=?2",
                params![speaker.thread, speaker.turn as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(unread)?;
        let Some((turn_id, state, length, broken)) = known else {
            return Ok(None);
        };
        let state = TurnState::from(state);
        let settled = if state == TurnState::Working {
            broken.clamp(0, length)
        } else {
            length
        };
        let mut passages = Vec::new();
        if settled as u64 > already {
            passages.push(Passage {
                message: None,
                text: self
                    .conn
                    .query_row("SELECT answer FROM turns WHERE id=?1", [turn_id], |row| row.get(0))
                    .map_err(unread)?,
                settled: settled as usize,
            });
        }
        Ok(Some(Said {
            turn_id,
            passages,
            settled: settled as u64,
            whole: settled == length,
            stopped: state == TurnState::Stopped,
        }))
    }

    fn subagent_said(&self, speaker: &Speaker, subagent: &str, already: u64) -> Result<Option<Said>, String> {
        let known: Option<(i64, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT t.id, t.state, s.state,
                        COALESCE((SELECT MAX(at) FROM subagent_acts WHERE subagent_id=s.id), 0)
                 FROM subagents s JOIN turns t ON t.thread_id=s.thread_id AND t.turn_number=s.turn_number
                 WHERE s.thread_id=?1 AND s.id=?2",
                params![speaker.thread, subagent],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .map_err(unread)?;
        let Some((turn_id, turn_state, state, broken)) = known else {
            return Ok(None);
        };
        let state = SubagentState::from(state);
        let messages: Vec<(i64, bool, i64)> = self
            .conn
            .prepare(
                "SELECT id, role='prompt', length(CAST(text AS BLOB)) FROM subagent_messages
                 WHERE subagent_id=?1 ORDER BY seq",
            )
            .map_err(unread)?
            .query_map([subagent], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(unread)?
            .collect::<Result<_, _>>()
            .map_err(unread)?;
        let working = state == SubagentState::Working;
        let (mut before, mut settled) = (0, 0);
        let mut passages = Vec::new();
        for (index, (id, prompt, length)) in messages.iter().enumerate() {
            if *prompt {
                continue;
            }
            let still_written = working && index + 1 == messages.len();
            let settled_here = if still_written {
                (broken - before).clamp(0, *length)
            } else {
                *length
            };
            settled = before + settled_here;
            before += length;
            if settled as u64 > already {
                passages.push(Passage {
                    message: Some((*id, index as u64)),
                    text: self
                        .conn
                        .query_row("SELECT text FROM subagent_messages WHERE id=?1", [id], |row| row.get(0))
                        .map_err(unread)?,
                    settled: settled_here as usize,
                });
            }
        }
        Ok(Some(Said {
            turn_id,
            passages,
            settled: settled as u64,
            whole: settled == before,
            stopped: state == SubagentState::Stopped || TurnState::from(turn_state) == TurnState::Stopped,
        }))
    }

    /// Keeps a row for each video that has none, up to the most one turn can
    /// have, and gives those it added, each with the file it names.
    pub(crate) fn add_videos(
        &self,
        speaker: &Speaker,
        turn_id: i64,
        videos: Vec<NewVideo>,
    ) -> Result<Vec<(PlacedVideo, String)>, String> {
        self.all_or_none("record videos", || {
            let mut added = Vec::new();
            for video in videos {
                let NewVideo {
                    message,
                    at,
                    name,
                    path,
                } = video;
                let id = format!("video-{}", sys::random_hex(12));
                let is_picture = crowbar_protocol::video_embed::is_picture(&path);
                let rows = self
                    .conn
                    .execute(
                        "INSERT INTO videos (id, thread_id, turn_id, message_id, at, name, path, is_picture)
                         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
                         WHERE (SELECT count(*) FROM videos WHERE turn_id=?3) < ?9
                         ON CONFLICT DO NOTHING",
                        params![
                            id,
                            speaker.thread,
                            turn_id,
                            message.map(|(id, _)| id),
                            at as i64,
                            name,
                            path,
                            is_picture,
                            MAX_TURN_VIDEOS as i64,
                        ],
                    )
                    .map_err(unwritten)?;
                if rows == 1 {
                    let placed = PlacedVideo {
                        turn: speaker.turn,
                        subagent: speaker.subagent.clone(),
                        index: message.map(|(_, index)| index),
                        video: VideoWire {
                            id,
                            at,
                            name,
                            picture: is_picture.then_some(ReplyPicture::Pending),
                            still: None,
                        },
                    };
                    added.push((placed, path));
                }
            }
            Ok(added)
        })
    }

    /// Keeps the file a video's row stands for as it was found.
    pub(crate) fn set_video_file(&self, thread: &str, id: &str, file: &VideoFile) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE videos SET path=?3, identity=?4 WHERE thread_id=?1 AND id=?2 AND NOT is_picture",
                params![thread, id, file.path, file.identity],
            )
            .map(|_| ())
            .map_err(unwritten)
    }

    pub(crate) fn video_source(&self, thread: &str, id: &str) -> Result<Option<VideoSource>, String> {
        self.conn
            .query_row(
                "SELECT path, identity FROM videos WHERE thread_id=?1 AND id=?2 AND NOT is_picture",
                params![thread, id],
                |row| {
                    let path: String = row.get(0)?;
                    Ok(match row.get(1)? {
                        Some(identity) => VideoSource::Found(VideoFile { path, identity }),
                        None => VideoSource::Named(PathBuf::from(path)),
                    })
                },
            )
            .optional()
            .map_err(unread)
    }

    fn placed_video(&self, thread: &str, id: &str) -> Result<Option<PlacedVideo>, String> {
        self.conn
            .query_row(
                &format!("{PLACED} WHERE v.thread_id=?1 AND v.id=?2"),
                params![thread, id],
                placed,
            )
            .optional()
            .map_err(unread)
    }

    pub(crate) fn record_reply_picture(
        &self,
        thread: &str,
        id: &str,
        picture: Option<ViewedPicture>,
    ) -> Result<Option<PlacedVideo>, String> {
        let finished = self
            .conn
            .execute(
                "DELETE FROM pending_pictures WHERE id=?1 AND thread_id=?2",
                params![id, thread],
            )
            .map_err(unwritten)?;
        if finished == 0 {
            return Ok(None);
        }
        let Some(mut placed) = self.placed_video(thread, id)? else {
            return Ok(None);
        };
        if placed.video.picture != Some(ReplyPicture::Unavailable) {
            return Ok(None);
        }
        if let Some(picture) = picture
            && let Ok(image) = self.keep_reply_picture(thread, id, picture)
        {
            placed.video.picture = Some(ReplyPicture::Kept(image));
        }
        Ok(Some(placed))
    }

    /// Keeps a video's still and gives the video with it, or nothing when the
    /// video's row is gone.
    pub(crate) fn record_video_still(
        &self,
        thread: &str,
        id: &str,
        still: &StillPicture,
    ) -> Result<Option<PlacedVideo>, String> {
        let Some(mut placed) = self.placed_video(thread, id)? else {
            return Ok(None);
        };
        if placed.video.picture.is_some() {
            return Ok(None);
        }
        let state = self.path().parent().ok_or("could not find the state folder")?;
        let kept = Kept::VideoStill;
        previews::remove(state, &self.state_identity, thread, kept, id);
        previews::save(state, &self.state_identity, thread, kept, id, &still.png).ok_or("could not write a still")?;
        let written = self.conn.execute(
            "UPDATE videos SET width=?3, height=?4, still_sha256=?5 WHERE thread_id=?1 AND id=?2",
            params![
                thread,
                id,
                still.width,
                still.height,
                Sha256::digest(&still.png).to_vec()
            ],
        );
        if let Err(err) = written {
            previews::remove(state, &self.state_identity, thread, kept, id);
            return Err(unwritten(err));
        }
        placed.video.still = Some(still_wire(still.width, still.height, &still.png));
        Ok(Some(placed))
    }

    pub(in crate::store) fn attach_videos(
        &self,
        thread: &str,
        first: i64,
        last: i64,
        turns: &mut [TurnRecord],
    ) -> Result<(), String> {
        let mut statement = self
            .conn
            .prepare(&format!(
                "{PLACED} WHERE t.thread_id=?1 AND t.turn_number BETWEEN ?2 AND ?3 ORDER BY v.at"
            ))
            .map_err(unread)?;
        for found in statement
            .query_map(params![thread, first, last], placed)
            .map_err(unread)?
        {
            let PlacedVideo {
                turn,
                subagent,
                index,
                video,
            } = found.map_err(unread)?;
            let Some(turn) = turns.iter_mut().find(|t| t.turn == turn) else {
                continue;
            };
            let videos = match subagent.zip(index) {
                None => Some(&mut turn.videos),
                Some((id, index)) => turn
                    .subagents
                    .iter_mut()
                    .find(|sub| sub.id == id)
                    .and_then(|sub| sub.messages.get_mut(index as usize))
                    .map(|message| &mut message.videos),
            };
            videos.into_iter().for_each(|videos| videos.push(video.clone()));
        }
        Ok(())
    }

    /// Reads the stills of a turn's videos, which a thread's record is read
    /// without.
    pub(crate) fn fill_video_stills(&self, thread: &str, turn: &mut TurnRecord) {
        let mut read = HashMap::new();
        let said = turn.subagents.iter_mut().flat_map(|sub| &mut sub.messages);
        for video in turn
            .videos
            .iter_mut()
            .chain(said.flat_map(|message| &mut message.videos))
        {
            match &mut video.picture {
                Some(ReplyPicture::Kept(image)) => self.fill_thumbnail(thread, image, &mut read),
                Some(_) => {}
                None => video.still = self.video_still(thread, &video.id),
            }
        }
    }

    fn video_still(&self, thread: &str, id: &str) -> Option<VideoStill> {
        let (width, height, digest): (u32, u32, Vec<u8>) = self
            .conn
            .query_row(
                "SELECT width, height, still_sha256 FROM videos
                 WHERE thread_id=?1 AND id=?2 AND still_sha256 IS NOT NULL",
                params![thread, id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok()?;
        let png = previews::read(self.path().parent()?, thread, Kept::VideoStill, id, &digest)?;
        Some(still_wire(width, height, &png))
    }
}

fn still_wire(width: u32, height: u32, png: &[u8]) -> VideoStill {
    VideoStill {
        width,
        height,
        png_base64: encode_base64(png),
    }
}
