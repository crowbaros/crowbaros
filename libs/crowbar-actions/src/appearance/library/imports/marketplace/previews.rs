// SPDX-License-Identifier: MIT

use super::{MAX_PREVIEW, MarketTheme, Marketplace, PICTURE, SITE, Trouble, request};
use crate::{
    ActionError,
    appearance::thumbnails::{Thumbnail, ThumbnailArrivals, ThumbnailQueue, ThumbnailSize},
    curl,
};

const WORKERS: usize = 8;

/// The picture of one version of a marketplace theme.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Preview {
    slug: String,
    commit: String,
}

impl MarketTheme {
    pub fn preview(&self) -> Preview {
        Preview {
            slug: self.slug().to_owned(),
            commit: self.commit().to_owned(),
        }
    }
}

impl Marketplace {
    pub(super) fn picture(&self, preview: &Preview, unwanted: &dyn Fn() -> bool) -> Result<Thumbnail, ActionError> {
        let place = format!("{}/{}", preview.slug, preview.commit);
        self.previews.keep(&place, ThumbnailSize::Dense, || {
            let url = format!("{SITE}/previews/{place}/480.webp");
            let check = |_| if unwanted() { Err(()) } else { Ok(()) };
            curl::read_https(&self.curl, request(&url, PICTURE, MAX_PREVIEW), check).map_err(
                |failure| match Trouble::of(&failure) {
                    trouble if trouble.may_pass() => trouble.into(),
                    _ => ActionError::invalid_input("The marketplace has no picture of this theme."),
                },
            )
        })
    }

    /// Start a queue for the pictures of one view. Each is asked for once it is shown, and one
    /// that is no longer wanted is given up. `finish` runs on the worker.
    pub fn previews<T: Send + 'static>(
        &self,
        finish: impl Fn(Result<Thumbnail, ActionError>) -> T + Send + Sync + 'static,
    ) -> (ThumbnailQueue<T, Preview>, ThumbnailArrivals<T, Preview>) {
        let market = self.clone();
        ThumbnailQueue::start(WORKERS, move |preview, unwanted| {
            finish(market.picture(preview, unwanted))
        })
    }
}
