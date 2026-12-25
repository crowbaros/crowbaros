// SPDX-License-Identifier: MIT

use super::{Grid, Studio, market, market_mut};
use crowbar_actions::{
    ErrorKind,
    appearance::{library::marketplace::Preview, thumbnails::ThumbnailQueue},
};
use gpui::{Context, RenderImage, Task, Window};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

const FADE: Duration = Duration::from_millis(160);

const FIRST_WAIT: Duration = Duration::from_secs(5);
const LONGEST_WAIT: Duration = Duration::from_secs(5 * 60);

type Tile = Option<Arc<RenderImage>>;

enum Made {
    Settled(Tile),
    Away,
}

pub(super) struct Pictures {
    queue: ThumbnailQueue<Made, Preview>,
    loaded: HashMap<Preview, (Tile, Instant)>,
    away: HashSet<Preview>,
    wait: Duration,
    retry: Option<Task<()>>,
    _arrivals: Task<()>,
}

impl Pictures {
    pub(super) fn start(s: &Studio, cx: &mut Context<Studio>) -> Self {
        let (queue, mut arrivals) = s.paths.marketplace().previews(|made| match made {
            Ok(made) => Made::Settled(crowbar_ui::render_wallpaper(made.width, made.height, made.rgba)),
            Err(error) if error.kind == ErrorKind::Unavailable => Made::Away,
            Err(_) => Made::Settled(None),
        });
        let arrivals = cx.spawn(async move |this, cx| {
            while let Some((preview, made)) = arrivals.next().await {
                let kept = this.update(cx, |s, cx| {
                    if let Some(pictures) = market_mut(s).and_then(|market| market.pictures.as_mut()) {
                        match made {
                            Made::Settled(tile) => {
                                pictures.loaded.insert(preview, (tile, Instant::now()));
                            }
                            Made::Away => pictures.miss(preview, cx),
                        }
                        cx.notify();
                    }
                });
                if kept.is_err() {
                    break;
                }
            }
        });
        Self {
            queue,
            loaded: HashMap::new(),
            away: HashSet::new(),
            wait: FIRST_WAIT,
            retry: None,
            _arrivals: arrivals,
        }
    }

    fn miss(&mut self, preview: Preview, cx: &Context<Studio>) {
        self.away.insert(preview);
        if self.retry.is_some() {
            return;
        }
        let wait = self.wait;
        self.wait = (wait * 2).min(LONGEST_WAIT);
        self.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |s, cx| {
                if let Some(pictures) = market_mut(s).and_then(|market| market.pictures.as_mut()) {
                    pictures.away.clear();
                    pictures.retry = None;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn ask_again(&mut self) {
        self.away.clear();
        self.wait = FIRST_WAIT;
        self.retry = None;
    }

    pub(super) fn release(self, w: &mut Window) {
        for image in self.loaded.into_values().filter_map(|(tile, _)| tile) {
            let _ = w.drop_image(image);
        }
    }

    pub(super) fn tile(&self, preview: &Preview, fades: bool, w: &mut Window) -> Option<(Arc<RenderImage>, f32)> {
        let (tile, arrived) = self.loaded.get(preview)?;
        let shown = (arrived.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.);
        let left = 1. - shown;
        if fades && left > 0. {
            w.request_animation_frame();
        }
        Some((tile.clone()?, if fades { 1. - left * left } else { 1. }))
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.loaded.values().filter(|(tile, _)| tile.is_some()).count()
    }
}

pub(super) fn follow(s: &mut Studio, grid: Grid, w: &mut Window) {
    let Some(shown) = market(s) else { return };
    let (count, rows) = (shown.shown.len(), shown.rows.clone());
    let previews = |rows: Range<usize>| {
        let places = grid.places(rows, count);
        places.filter_map(|place| Some(shown.theme(place)?.preview()))
    };
    let screen = rows.len().max(1);
    let wanted: Vec<_> = previews(rows.start..rows.end + 1).collect();
    let near: HashSet<_> = previews(rows.start.saturating_sub(3 * screen)..rows.end + 3 * screen).collect();
    let Some(pictures) = market_mut(s).and_then(|market| market.pictures.as_mut()) else {
        return;
    };
    pictures.loaded.retain(|preview, (tile, _)| {
        let kept = near.contains(preview);
        if !kept && let Some(image) = tile.take() {
            let _ = w.drop_image(image);
        }
        kept
    });
    let settled = |preview: &Preview| pictures.loaded.contains_key(preview) || pictures.away.contains(preview);
    pictures
        .queue
        .show(wanted.into_iter().filter(|preview| !settled(preview)));
}
