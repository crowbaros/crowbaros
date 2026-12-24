// SPDX-License-Identifier: MIT
use super::AgentSurface;
use gpui::*;

pub(super) fn open(
    ask: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
    failed: impl FnOnce(&mut AgentSurface, &mut Context<AgentSurface>) + 'static,
    cx: &Context<AgentSurface>,
) -> Task<()> {
    let (sender, reply) = async_channel::bounded(1);
    cx.background_executor()
        .spawn(async move {
            let _ = sender.send(ask()).await;
        })
        .detach();
    cx.spawn(async move |this, cx| {
        if !matches!(reply.recv().await, Ok(Ok(_))) {
            let _ = this.update(cx, |this, cx| {
                failed(this, cx);
                cx.notify();
            });
        }
    })
}
