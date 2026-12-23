// SPDX-License-Identifier: MIT
use super::AgentSurface;
use crate::launcher_client::LauncherClient;
use gpui::*;

pub(super) fn open(
    launcher: LauncherClient,
    url: String,
    failed: impl FnOnce(&mut AgentSurface) + 'static,
    cx: &Context<AgentSurface>,
) -> Task<()> {
    let (sender, reply) = async_channel::bounded(1);
    cx.background_executor()
        .spawn(async move {
            let _ = sender.send(launcher.open_url(url)).await;
        })
        .detach();
    cx.spawn(async move |this, cx| {
        if !matches!(reply.recv().await, Ok(Ok(_))) {
            let _ = this.update(cx, |this, cx| {
                failed(this);
                cx.notify();
            });
        }
    })
}
