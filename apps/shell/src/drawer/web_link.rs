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
    let launch = cx.background_executor().spawn(async move { launcher.open_url(url) });
    cx.spawn(async move |this, cx| {
        if launch.await.is_err() {
            let _ = this.update(cx, |this, cx| {
                failed(this);
                cx.notify();
            });
        }
    })
}
