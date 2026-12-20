// SPDX-License-Identifier: MIT

use super::{Choice, ItemKind, Launcher, Model, Query, refresh_entries};
use crate::agent::transport::SavedAction;
use crowbar_protocol::lever::ProjectScriptStatus;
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
    let model = view.model.clone();
    let action = action.clone();
    let choice = Choice::new(&item.id, Query::parse(&view.query).text);
    model.update(cx, |m, _| {
        m.scripts.running = true;
        m.scripts.last = Some((action.clone(), "Running".into()));
        m.launcher_history.record(choice);
    });
    view.set_apps(model.read(cx).apps.clone(), cx);
    cx.spawn(async move |_, cx| {
        let saved = action.clone();
        let result = cx.background_executor().spawn(async move { client.run(&saved) }).await;
        let status = match result {
            Ok(ProjectScriptStatus::Succeeded) => "Succeeded".to_owned(),
            Ok(ProjectScriptStatus::Failed) => "Failed".to_owned(),
            Ok(ProjectScriptStatus::TimedOut) => "Timed out".to_owned(),
            Ok(ProjectScriptStatus::Stopped) => "Stopped".to_owned(),
            Ok(_) => "Check the project for the result".to_owned(),
            Err(error) => error,
        };
        cx.update(|cx| {
            model.update(cx, |m, _| {
                m.scripts.running = false;
                m.scripts.last = Some((action, status));
            });
            refresh_entries(&model, cx);
        });
    })
    .detach();
}
