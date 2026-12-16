// SPDX-License-Identifier: MIT

use super::{Appearance, Comparison, DraftSummary, Message, Studio};
use crowbar_actions::ActionError;
use crowbar_actions::appearance::{AppearancePaths, TrialInfo, TrialWatch, connect_draft_trial};
use gpui::{Context, Task, Window};
use std::sync::Arc;

pub(super) struct Live {
    token: Arc<()>,
    _events: Task<()>,
    owner: Option<TrialWatch>,
    pub(super) info: Option<TrialInfo>,
}

impl Comparison {
    fn current(&mut self, token: &Arc<()>) -> Option<&mut Live> {
        self.trial.as_mut().filter(|live| Arc::ptr_eq(&live.token, token))
    }
}

impl Live {
    pub(super) fn begin(
        paths: AppearancePaths,
        row: Arc<DraftSummary>,
        tone: Appearance,
        w: &mut Window,
        cx: &mut Context<Studio>,
    ) -> Self {
        let connect = cx
            .background_executor()
            .spawn(async move { connect_draft_trial(&paths, &row, tone) });
        let token = Arc::new(());
        let pending = token.clone();
        let events = cx.spawn_in(w, async move |entity, cx| {
            let connection = connect.await;
            let (tx, rx) = async_channel::bounded(2);
            let started = entity.update_in(cx, |s, _, cx| {
                let Some(view) = &mut s.comparison else { return false };
                let Some(live) = view.current(&pending) else {
                    return false;
                };
                let watch = connection.and_then(|socket| {
                    socket
                        .watch(move |state| {
                            let _ = tx.try_send(state);
                        })
                        .map_err(|_| ActionError::io("Cannot start the desktop preview."))
                });
                match watch {
                    Ok(owner) => {
                        live.owner = Some(owner);
                        true
                    }
                    Err(reason) => {
                        view.trial = None;
                        view.message = Some(Message::Error(reason));
                        cx.notify();
                        false
                    }
                }
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            while let Ok(event) = rx.recv().await {
                let _ = entity.update_in(cx, |s, _, cx| {
                    let Some(view) = &mut s.comparison else { return };
                    let Some(live) = view.current(&pending) else { return };
                    match event {
                        Ok(Some(info)) => live.info = Some(info),
                        ended => {
                            view.trial = None;
                            view.message = Some(ended.err().map_or(Message::Ended, Message::Error));
                        }
                    }
                    cx.notify();
                });
            }
        });
        Self {
            token,
            _events: events,
            owner: None,
            info: None,
        }
    }
}
