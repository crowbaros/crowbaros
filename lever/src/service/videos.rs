//! The local videos a reply embeds, from the words that name them to the
//! still the drawer shows: what is read for them and when, what is told to who
//! watches the thread, and what opens one.

use super::Service;
use super::action_worker::{VideoJob, VideoNews, VideoPlace};
use super::wire::{Broadcast, RequestOutcome};
use crate::store::{NewVideo, Speaker};
use crowbar_protocol::lever::{GeneratedImageLaunchStatus, Reply, VideoLaunch, VideoRequest};
use crowbar_protocol::video_embed::media_embeds;
use std::path::Path;

impl Service {
    /// Gives a row to each video embedded in words of a thread's that nothing
    /// more is written into, and tells who watches the thread.
    pub(super) fn show_settled_videos(&mut self, thread: &str) -> Vec<Broadcast> {
        let speakers = self.recorded().speakers_to_read(Some(thread));
        self.show_videos_of(speakers)
    }

    /// As [`Self::show_settled_videos`], for every turn and subagent that ended
    /// since its words were last read.
    pub(super) fn show_videos_of_the_ended(&mut self) -> Vec<Broadcast> {
        let recorded = self.recorded();
        let mut speakers = recorded.speakers_to_read(None);
        speakers.retain(|(speaker, _)| !recorded.speaks(speaker));
        self.show_videos_of(speakers)
    }

    fn show_videos_of(&mut self, speakers: Vec<(Speaker, u64)>) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (speaker, already) in speakers {
            let Ok(said) = self.recorded().said(&speaker, already) else {
                continue;
            };
            let Some(said) = said else {
                self.record().words_read(&speaker, None);
                continue;
            };
            let embedded: Vec<NewVideo> = said
                .passages
                .iter()
                .flat_map(|passage| {
                    media_embeds(&passage.text)
                        .into_iter()
                        .take_while(|embed| embed.range.end <= passage.settled)
                        .map(|embed| NewVideo {
                            message: passage.message,
                            at: embed.range.start as u64,
                            name: embed.file_name().to_owned(),
                            path: embed.path,
                        })
                })
                .collect();
            if !embedded.is_empty() {
                let Some(folder) = self.recorded().folder(&speaker) else {
                    continue;
                };
                let embedded = embedded.into_iter().filter_map(|video| {
                    let path = Path::new(&folder)
                        .join(&video.path)
                        .into_os_string()
                        .into_string()
                        .ok()?;
                    Some(NewVideo { path, ..video })
                });
                let Ok(added) = self
                    .record()
                    .embedded_videos(&speaker, said.turn_id, embedded.collect())
                else {
                    continue;
                };
                let recorded = self.recorded();
                let still = !said.stopped
                    && !recorded.asked_to_stop(&speaker)
                    && recorded.archived(&speaker.thread) == Ok(false);
                for (video, path, broadcast) in added {
                    broadcasts.push(broadcast);
                    let sight = self.sight(&speaker.thread, speaker.turn);
                    self.pending_actions().videos().look_at(VideoJob {
                        place: VideoPlace {
                            thread: speaker.thread.clone(),
                            turn: speaker.turn,
                            id: video,
                        },
                        path: path.into(),
                        sight,
                        still,
                    });
                }
            }
            self.record()
                .words_read(&speaker, (!said.whole).then_some(said.settled));
        }
        self.note_files_sought();
        broadcasts
    }

    /// Keeps what became of the videos that were looked for, and tells who
    /// watches each thread of its new stills.
    pub(super) fn take_video_broadcasts(&mut self) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for (place, news) in self.pending_actions().videos().take_news() {
            let VideoPlace { thread, id, .. } = place;
            match news {
                VideoNews::Picture(picture) => broadcasts.extend(self.record().reply_picture(&thread, &id, picture)),
                VideoNews::Found(file) => self.record().video_file(&thread, &id, &file),
                VideoNews::Still(still) => broadcasts.extend(self.record().video_still(&thread, &id, &still)),
            }
        }
        self.note_files_sought();
        broadcasts
    }

    pub(super) fn handle_open_video(&mut self, peer_id: u64, request: VideoRequest) -> RequestOutcome {
        let status = match self.recorded().video_source(&request.thread, &request.id) {
            Ok(Some(source)) => {
                let sight = self.sight(&request.thread, 0);
                if self.pending_actions().open_video(peer_id, &request, source, sight) {
                    return RequestOutcome::default();
                }
                GeneratedImageLaunchStatus::Unavailable
            }
            Ok(None) => GeneratedImageLaunchStatus::Missing,
            Err(_) => GeneratedImageLaunchStatus::Unavailable,
        };
        let VideoRequest { thread, id } = request;
        RequestOutcome {
            reply: Some(Reply::VideoLaunch(VideoLaunch { thread, id, status }).into()),
            ..RequestOutcome::default()
        }
    }
}
