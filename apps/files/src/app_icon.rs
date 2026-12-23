// SPDX-License-Identifier: MIT

use crowbar_actions::open_with::draw_icon;
use crowbar_protocol::launcher::ICON_EDGE;
use crowbar_ui::render_image_from_rgba;
use gpui::{App, Asset, ImageCacheError, RenderImage};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::{Duration, Instant},
};

const DRAW_LIMIT: Duration = Duration::from_secs(2);

pub(crate) struct AppIcon;

impl Asset for AppIcon {
    type Source = String;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(name: String, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        drawn(name)
    }
}

async fn drawn(name: String) -> Result<Arc<RenderImage>, ImageCacheError> {
    drawn_within(DRAW_LIMIT, || draw_icon(&name))
        .and_then(|pixels| render_image_from_rgba(ICON_EDGE, ICON_EDGE, pixels))
        .ok_or_else(|| ImageCacheError::Asset(name.into()))
}

fn drawn_within(limit: Duration, draw: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let began = Instant::now();
    let pixels = catch_unwind(AssertUnwindSafe(draw)).ok().flatten();
    pixels.filter(|_| began.elapsed() <= limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_that_is_slow_to_draw_or_breaks_the_drawing_is_none() {
        let soon = Duration::from_secs(60);
        assert_eq!(drawn_within(soon, || Some(vec![1])), Some(vec![1]));
        assert_eq!(drawn_within(soon, || panic!("broken")), None);
        assert_eq!(drawn_within(Duration::ZERO, || Some(vec![1])), None);
    }
}
