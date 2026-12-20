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
        let guard = listener.spawn(move |request| forward(&tx, request, Instant::now() + Duration::from_secs(3)));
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

fn forward(tx: &async_channel::Sender<Navigation>, request: ControlRequest, expires: Instant) -> ControlReply {
    let (reply, result) = sync_channel(1);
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_protocol::settings::NavigateOutcome;

    fn request() -> ControlRequest {
        ControlRequest::Navigate {
            target: None,
            trial_invitation: None,
        }
    }

    #[gpui::test]
    fn a_full_or_dropped_queue_refuses_requests_and_an_expired_request_never_reaches_the_view(
        cx: &mut gpui::TestAppContext,
    ) {
        let (tx, rx) = async_channel::bounded(1);
        let unavailable = ControlReply::Error {
            message: "The Settings window is unavailable.".into(),
        };
        let future = Instant::now() + Duration::from_secs(30);
        assert_eq!(
            forward(&tx, request(), Instant::now()),
            ControlReply::Error {
                message: "The Settings window did not respond in time.".into()
            }
        );
        assert_eq!(forward(&tx, request(), future), unavailable);
        let window = cx.add_empty_window();
        let calls = window.update(|w, cx| {
            use gpui::AppContext;
            let calls = cx.new(|_| 0_u32);
            SettingsNavigation(rx).attach(&calls, w, cx, |count, _, _, _| {
                *count += 1;
                ControlReply::Ok {
                    outcome: NavigateOutcome::Navigated,
                }
            });
            calls
        });
        window.run_until_parked();
        let (reply, result) = sync_channel(1);
        assert!(
            tx.try_send(Navigation {
                request: request(),
                expires: future,
                reply
            })
            .is_ok()
        );
        window.run_until_parked();
        assert_eq!(
            result.try_recv().unwrap(),
            ControlReply::Ok {
                outcome: NavigateOutcome::Navigated
            }
        );
        assert_eq!(window.read(|cx| *calls.read(cx)), 1);
        drop(calls);
        let (reply, result) = sync_channel(1);
        assert!(
            tx.try_send(Navigation {
                request: request(),
                expires: future,
                reply
            })
            .is_ok()
        );
        window.run_until_parked();
        assert_eq!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
        assert_eq!(forward(&tx, request(), future), unavailable);
    }
}
