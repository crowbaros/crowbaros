// SPDX-License-Identifier: MIT
use super::AgentSurface;
use crowbar_protocol::launcher::FileRefusal;
use gpui::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    File {
        path: String,
        name: String,
    },
    Copy {
        url: String,
        name: String,
    },
    Web {
        url: String,
        name: String,
    },
    Thread {
        id: String,
        goal: Option<String>,
        point: Option<crowbar_protocol::lever::ForkPoint>,
        name: String,
    },
}

impl Link {
    pub(super) fn same_destination(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File { path, .. }, Self::File { path: other, .. }) => path == other,
            (Self::Copy { url, .. }, Self::Copy { url: other, .. })
            | (Self::Web { url, .. }, Self::Web { url: other, .. }) => url == other,
            (
                Self::Thread { id, point, goal, .. },
                Self::Thread {
                    id: other,
                    point: at,
                    goal: target,
                    ..
                },
            ) => id == other && point == at && goal == target,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Unopened {
    Web(String),
    File { path: String, reason: FileRefusal },
}

pub(super) fn open<E: Send + 'static>(
    ask: impl FnOnce() -> Result<(), E> + Send + 'static,
    failed: impl FnOnce(&mut AgentSurface, Option<E>, &mut Context<AgentSurface>) + 'static,
    cx: &Context<AgentSurface>,
) -> Task<()> {
    let (sender, reply) = async_channel::bounded(1);
    cx.background_executor()
        .spawn(async move {
            let _ = sender.send(ask()).await;
        })
        .detach();
    cx.spawn(async move |this, cx| {
        let error = match reply.recv().await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => Some(error),
            Err(_) => None,
        };
        let _ = this.update(cx, |this, cx| {
            failed(this, error, cx);
            cx.notify();
        });
    })
}
