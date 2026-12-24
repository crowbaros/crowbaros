// SPDX-License-Identifier: MIT

use super::{Choice, ItemKind, Launcher, Model, Query, refresh_entries};
use crate::agent::types::SavedAction;
use crate::drawer::project_actions_changed;
use crate::model::run_action;
use gpui::{App, Context, Entity};

pub(crate) fn refresh_scripts(model: &Entity<Model>, invalidate: bool, cx: &mut App) {
    let m = model.read(cx);
    let count = m.agent.project().saved.len();
    let connected = m.agent.state().connected();
    let client = m
        .agent_tx
        .as_ref()
        .filter(|_| connected && count > 0)
        .map(|tx| tx.projects.clone());
    if !model.update(cx, |m, _| m.scripts.refresh(invalidate || client.is_none())) {
        return;
    }
    let Some(client) = client else {
        model.update(cx, |m, _| m.scripts.receive(connected.then(Vec::new)));
        project_actions_changed(model, cx);
        return;
    };
    project_actions_changed(model, cx);
    let model = model.clone();
    cx.spawn(async move |cx| {
        let actions = cx.background_executor().spawn(async move { client.list(count) }).await;
        cx.update(|cx| {
            if model.update(cx, |m, _| m.scripts.receive(actions)) {
                refresh_entries(&model, cx);
                project_actions_changed(&model, cx);
            } else {
                refresh_scripts(&model, false, cx);
            }
        });
    })
    .detach();
}

pub(super) fn can_run(m: &Model, action: &SavedAction) -> bool {
    m.agent.state().connected()
        && m.agent_tx.is_some()
        && m.scripts.current(action)
        && m.scripts.active(action, None).is_none()
}

pub(super) fn run(view: &mut Launcher, cx: &mut Context<Launcher>) {
    let Some(item) = view.selected_item() else { return };
    let ItemKind::ProjectAction(action) = &item.kind else {
        return;
    };
    if let Err(message) = run_action(&view.model, action, None, cx) {
        view.error = Some(message.into());
        cx.notify();
        return;
    }
    let choice = Choice::new(&item.id, Query::parse(&view.query).text);
    view.model.update(cx, |m, _| m.launcher_history.record(choice));
    view.set_apps(view.model.read(cx).apps.clone(), cx);
}
