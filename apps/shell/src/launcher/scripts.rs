// SPDX-License-Identifier: MIT

use super::{Choice, ItemKind, Launcher, Model, Query, refresh_entries};
use crate::agent::transport::SavedAction;
use crate::events::Event;
use gpui::{App, Context, Entity};

pub(crate) fn refresh_scripts(model: &Entity<Model>, invalidate: bool, cx: &mut App) {
    let m = model.read(cx);
    let count = m.agent.project().saved.len();
    let client = m
        .agent_tx
        .as_ref()
        .filter(|_| m.agent.state().connected() && count > 0)
        .map(|tx| tx.projects.clone());
    if !model.update(cx, |m, _| m.scripts.refresh(invalidate || client.is_none())) {
        return;
    }
    let Some(client) = client else {
        model.update(cx, |m, _| m.scripts.receive(None));
        return;
    };
    let model = model.clone();
    cx.spawn(async move |cx| {
        let actions = cx.background_executor().spawn(async move { client.list(count) }).await;
        cx.update(|cx| {
            if model.update(cx, |m, _| m.scripts.receive(actions)) {
                refresh_entries(&model, cx);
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
        && !m.scripts.loading
        && !m.scripts.running
        && m.scripts.saved.iter().any(|s| **s == *action)
}

pub(super) fn run(view: &mut Launcher, cx: &mut Context<Launcher>) {
    let Some(item) = view.selected_item() else { return };
    let ItemKind::ProjectAction(action) = &item.kind else {
        return;
    };
    let m = view.model.read(cx);
    if !can_run(m, action) {
        view.error = Some("Project action unavailable. Choose it again.".into());
        cx.notify();
        return;
    }
    let Some(tx) = &m.agent_tx else { return };
    let client = tx.projects.clone();
    let events = m.tx.clone();
    let saved = action.clone();
    let worker = std::thread::Builder::new()
        .name("project-action".into())
        .spawn(move || {
            let _ = events.send(Event::ProjectActionFinished(client.run(&saved)));
        });
    if worker.is_err() {
        view.error = Some("Could not start the project action. Try again.".into());
        cx.notify();
        return;
    }
    let choice = Choice::new(&item.id, Query::parse(&view.query).text);
    view.model.update(cx, |m, _| {
        m.scripts.running = true;
        m.scripts.last = Some((action.clone(), "Running".into()));
        m.launcher_history.record(choice);
    });
    view.set_apps(view.model.read(cx).apps.clone(), cx);
}
