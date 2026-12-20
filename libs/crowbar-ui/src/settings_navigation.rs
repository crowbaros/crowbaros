// SPDX-License-Identifier: MIT

mod single_instance;
#[cfg(feature = "test-support")]
pub mod test_support;

use crowbar_protocol::settings::{ControlReply, ControlRequest};
use gpui::{App, Context, Entity, Window};
pub use single_instance::{
    AcquireOutcome, SingleInstanceError, SingleInstanceGuard, SingleInstanceListener, acquire_or_forward,
};
use std::{
    sync::mpsc::{SyncSender, sync_channel},
    time::{Duration, Instant},
};

struct Navigation {
    request: ControlRequest,
    expires: Instant,
    reply: SyncSender<ControlReply>,
}

/// A bounded handoff from the Settings control socket to its first window.
pub struct SettingsNavigation(async_channel::Receiver<Navigation>);

impl SettingsNavigation {
    /// Start accepting requests while the first window opens.
    pub fn start(listener: SingleInstanceListener) -> (SingleInstanceGuard, Self) {
        let (tx, rx) = async_channel::bounded(1);
        let guard = listener.spawn(move |request| {
            let (reply, result) = sync_channel(1);
            let expires = Instant::now() + Duration::from_secs(3);
            if tx
                .try_send(Navigation {
                    request,
                    expires,
                    reply,
                })
                .is_err()
            {
                return ControlReply::Error {
                    message: "The Settings window is unavailable.".into(),
                };
            }
            result
                .recv_timeout(expires.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|_| ControlReply::Error {
                    message: "The Settings window did not respond in time.".into(),
                })
        });
        (guard, Self(rx))
    }

    /// Handle each still-current navigation on the window's foreground executor.
    pub fn attach<T: 'static>(
        self,
        entity: &Entity<T>,
        window: &mut Window,
        cx: &mut App,
        handle: fn(&mut T, ControlRequest, &mut Window, &mut Context<T>) -> ControlReply,
    ) {
        let weak = entity.downgrade();
        window
            .spawn(cx, async move |cx| {
                while let Ok(nav) = self.0.recv().await {
                    if Instant::now() >= nav.expires {
                        continue;
                    }
                    let Ok(Ok(reply)) =
                        cx.update(|window, cx| weak.update(cx, |view, cx| handle(view, nav.request, window, cx)))
                    else {
                        break;
                    };
                    let _ = nav.reply.send(reply);
                }
            })
            .detach();
    }
}
