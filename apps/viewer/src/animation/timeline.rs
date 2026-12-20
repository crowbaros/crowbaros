// SPDX-License-Identifier: MIT
use super::{Input, Kind, Target, decode_error, gif, webp};
use std::time::Duration;

const INITIAL_HEADERS: usize = 2048;
const SMALL_FILE: u64 = 256 << 10;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Summary {
    pub(crate) dimensions: (u32, u32),
    pub(crate) count: usize,
    pub(crate) complete: bool,
    pub(crate) duration: Duration,
    pub(crate) repeats: Option<u32>,
}

impl Summary {
    pub(super) fn new(dimensions: (u32, u32), repeats: Option<u32>) -> Self {
        Self {
            dimensions,
            count: 0,
            complete: false,
            duration: Duration::ZERO,
            repeats,
        }
    }

    fn add(&mut self, delay: Duration) -> Result<(), String> {
        self.count = self.count.checked_add(1).ok_or("Invalid animation frame count.")?;
        self.duration = self.duration.checked_add(delay).ok_or("Invalid animation duration.")?;
        Ok(())
    }
}

enum Headers {
    Gif(Box<gif::Headers>),
    WebP(Box<webp::Headers>),
}

pub(super) struct Timeline {
    pub(super) summary: Summary,
    headers: Option<Headers>,
}

impl Timeline {
    fn open(input: &Input, kind: Kind) -> Result<Option<Self>, String> {
        let (summary, headers) = match kind {
            Kind::Gif => {
                let (summary, reader) = gif::Headers::open(input)?;
                (summary, Headers::Gif(Box::new(reader)))
            }
            Kind::WebP => {
                let Some((summary, reader)) = webp::Headers::open(input).map_err(decode_error)? else {
                    return Ok(None);
                };
                (summary, Headers::WebP(Box::new(reader)))
            }
        };
        Ok(Some(Self {
            summary,
            headers: Some(headers),
        }))
    }

    pub(super) fn inspect(input: &Input, kind: Kind) -> Result<Option<Self>, String> {
        let Some(mut timeline) = Self::open(input, kind)? else {
            return Ok(None);
        };
        let limit = if input.size() <= SMALL_FILE { INITIAL_HEADERS } else { 2 };
        timeline.scan(input, kind, limit)?;
        match timeline.summary.count {
            0 => Err("This animation has no frames.".into()),
            1 => Ok(None),
            _ => Ok(Some(timeline)),
        }
    }

    pub(super) fn resolve(
        &mut self,
        input: &Input,
        kind: Kind,
        current: usize,
        target: Target,
    ) -> Result<usize, String> {
        let position = match target {
            Target::Index(index) => index as i128,
            Target::Step(delta) => current as i128 + delta as i128,
        };
        let index = usize::try_from(position).unwrap_or(usize::MAX);
        if let Err(error) = self.scan(input, kind, index.saturating_add(2))
            && index >= self.summary.count
        {
            return Err(error);
        }
        input.check().map_err(decode_error)?;
        let count = self.summary.count;
        if index < count {
            Ok(index)
        } else if matches!(target, Target::Step(_)) && count != 0 && self.summary.complete {
            Ok(position.rem_euclid(count as i128) as usize)
        } else {
            Err("This animation has no such frame.".into())
        }
    }

    fn scan(&mut self, input: &Input, kind: Kind, limit: usize) -> Result<(), String> {
        if self.summary.complete || self.summary.count >= limit {
            return Ok(());
        }
        if self.headers.is_none() {
            *self = Self::open(input, kind)?.ok_or("The animation changed while reading it.")?;
        }
        let mut headers = self.headers.take().ok_or("Missing animation headers.")?;
        while self.summary.count < limit {
            input.check().map_err(decode_error)?;
            let delay = match &mut headers {
                Headers::Gif(reader) => reader.next_delay()?,
                Headers::WebP(reader) => reader.next_delay()?,
            };
            let Some(delay) = delay else {
                self.summary.complete = true;
                return Ok(());
            };
            self.summary.add(delay)?;
        }
        self.headers = Some(headers);
        Ok(())
    }
}
