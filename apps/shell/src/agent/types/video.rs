// SPDX-License-Identifier: MIT
//! The local videos an Agent's reply embeds, each in the place where the
//! reply wrote it.

use std::ops::Range;

use crowbar_protocol::lever::{ReplyPicture, SubagentMessage};
use crowbar_protocol::video_embed::media_embeds;

use super::{Act, RunPicture, Subagent, SubagentVideo, Turn, VideoCard, pictures_of_run};

/// Takes the videos off a subagent's messages, whose stills are too large to
/// copy with them.
pub(crate) fn take_videos(messages: &mut [SubagentMessage]) -> Vec<SubagentVideo> {
    messages
        .iter_mut()
        .enumerate()
        .flat_map(|(message, said)| {
            std::mem::take(&mut said.videos)
                .into_iter()
                .map(move |video| SubagentVideo {
                    message,
                    card: video.into(),
                })
        })
        .collect()
}

/// A video at its embed, in bytes of the text it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlacedVideo<'a> {
    pub(crate) range: Range<usize>,
    pub(crate) card: &'a VideoCard,
    pub(crate) alt: String,
    pub(crate) path: String,
}

impl PlacedVideo<'_> {
    pub(crate) fn caption(&self) -> &str {
        if self.alt.trim().is_empty() {
            &self.card.video.name
        } else {
            &self.alt
        }
    }
}

/// The videos of a reply's texts, each at the embed it stands for. An embed
/// Lever has no video for stays as the reply wrote it, and so does one the
/// text does not hold whole.
#[derive(Default)]
pub(crate) struct ReplyVideos<'a> {
    texts: Vec<(&'a str, Vec<PlacedVideo<'a>>)>,
}

impl<'a> ReplyVideos<'a> {
    fn add(&mut self, text: &'a str, cards: &[&'a VideoCard]) {
        if cards.is_empty() {
            return;
        }
        let placed = media_embeds(text)
            .into_iter()
            .filter_map(|embed| {
                let card = cards.iter().find(|card| {
                    usize::try_from(card.video.at) == Ok(embed.range.start)
                        && card.video.picture.is_some() == embed.is_picture()
                })?;
                Some(PlacedVideo {
                    range: embed.range,
                    alt: embed.alt,
                    path: embed.path,
                    card,
                })
            })
            .collect();
        self.texts.push((text, placed));
    }

    /// The videos in `part`, a slice of one of the texts, by their place in it.
    pub(crate) fn within(&self, part: &str) -> Vec<PlacedVideo<'a>> {
        let found = self
            .texts
            .iter()
            .find_map(|(text, placed)| Some((text.substr_range(part)?, placed)));
        let Some((part, placed)) = found else {
            return Vec::new();
        };
        placed
            .iter()
            .filter(|video| part.start <= video.range.start && video.range.end <= part.end)
            .map(|video| PlacedVideo {
                range: video.range.start - part.start..video.range.end - part.start,
                ..video.clone()
            })
            .collect()
    }
}

impl Turn {
    pub(crate) fn work_pictures<'a>(
        &self,
        subagent: Option<&Subagent>,
        acts: impl IntoIterator<Item = &'a Act>,
    ) -> Vec<RunPicture<'a>> {
        let mut pictures = pictures_of_run(acts);
        let mut omit = |card: &VideoCard| match &card.video.picture {
            Some(ReplyPicture::Kept(image)) => pictures.retain(|picture| picture.image.id != image.id),
            Some(ReplyPicture::Pending) => {
                if let Some(index) = pictures
                    .iter()
                    .rposition(|picture| picture.image.name.as_deref() == Some(card.video.name.as_str()))
                {
                    pictures.remove(index);
                }
            }
            Some(ReplyPicture::Unavailable) | None => {}
        };
        match subagent {
            Some(sub) => sub.videos.iter().for_each(|video| omit(&video.card)),
            None => self.videos.iter().for_each(omit),
        }
        pictures
    }

    pub(crate) fn reply_videos(&self) -> ReplyVideos<'_> {
        let mut videos = ReplyVideos::default();
        videos.add(&self.answer, &self.videos.iter().collect::<Vec<_>>());
        videos
    }
}

impl Subagent {
    pub(crate) fn reply_videos(&self) -> ReplyVideos<'_> {
        let mut videos = ReplyVideos::default();
        for (index, message) in self.messages.iter().enumerate() {
            let cards: Vec<_> = self
                .videos
                .iter()
                .filter(|video| video.message == index)
                .map(|video| &video.card)
                .collect();
            videos.add(&message.text, &cards);
        }
        videos
    }
}
