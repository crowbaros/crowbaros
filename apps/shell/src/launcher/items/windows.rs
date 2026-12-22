// SPDX-License-Identifier: MIT

use super::{ItemKind, LauncherItem};
use crate::{
    agent_workspaces::agent_chips,
    catalog::{AppEntry, unlisted_name},
    compositor::{AGENT_WORKSPACE, Client},
    dock,
    model::Model,
};

pub(super) fn identity<'a>(model: &'a Model, client: &'a Client) -> (Option<&'a AppEntry>, &'a str, &'a str) {
    let app = dock::app_for(&model.dock.pins, &model.apps, client)
        .or_else(|| model.apps.iter().find(|app| app.matches_class(&client.class)));
    let name = app.map_or_else(|| unlisted_name(&client.class), |a| a.name.as_str());
    let title = match (client.title.trim(), name) {
        ("", "") => "Untitled window",
        ("", name) => name,
        (title, _) => title,
    };
    (app, name, title)
}

pub(super) fn provide(model: &Model, items: &mut Vec<LauncherItem>) {
    let snapshot = &model.snapshot;
    let threads = model.agent.state().threads();
    let chips = agent_chips(snapshot, threads, &[]);
    for client in &snapshot.clients {
        let (app, name, title) = identity(model, client);
        let mut details = Vec::new();
        if !name.is_empty() {
            details.push(name.to_owned());
        }
        if client.workspace.id == AGENT_WORKSPACE {
            details.push("Agent Workspace".into());
            if let Some(chip) = chips.iter().find(|chip| Some(&chip.thread) == client.thread.as_ref()) {
                details.push(chip.title.clone());
            }
        } else {
            details.push(format!("Workspace {}", client.workspace.id));
        }
        if client.minimized {
            details.push("Minimized".into());
        }
        items.push(LauncherItem {
            agent: client.agent && client.workspace.id != AGENT_WORKSPACE,
            ..LauncherItem::new(
                format!("crowbaros:window/{}", client.address),
                title.to_owned(),
                details.join(" · "),
                &format!("{name} {}", client.class),
                ItemKind::Window {
                    address: client.address.clone(),
                    app: app.map(|a| a.id.clone()),
                },
            )
            .with_metadata(&client.class)
        });
    }

    if snapshot.connected {
        for id in 1..=9 {
            let clients = snapshot.clients.iter().filter(|client| client.workspace.id == id);
            items.push(LauncherItem::new(
                format!("crowbaros:workspace/{id}"),
                format!("Workspace {id}"),
                hint(clients, &snapshot.active),
                "",
                ItemKind::Workspace(id),
            ));
        }
    }
    for chip in chips {
        let clients = snapshot
            .clients
            .iter()
            .filter(|client| client.workspace.id == AGENT_WORKSPACE && client.thread.as_ref() == Some(&chip.thread));
        let project = threads
            .iter()
            .find(|t| t.thread == chip.thread)
            .and_then(|t| t.project.as_deref())
            .and_then(|id| model.agent.project().get(id))
            .map_or("", |project| project.name.as_str());
        let name = if chip.title == chip.thread && !project.is_empty() {
            project
        } else {
            &chip.title
        };
        items.push(
            LauncherItem::new(
                format!("crowbaros:agent-workspace/{}", chip.thread),
                format!("Agent Workspace · {name}"),
                hint(clients, &snapshot.active),
                project,
                ItemKind::AgentWorkspace(chip.thread),
            )
            .with_metadata(project),
        );
    }
}

fn hint<'a>(clients: impl Iterator<Item = &'a Client>, active: &Client) -> String {
    let mut count = 0;
    let mut title = "";
    for client in clients {
        count += 1;
        if client.address == active.address {
            title = client.title.trim();
        }
    }
    let windows = if count == 1 {
        "1 window".into()
    } else {
        format!("{count} windows")
    };
    if title.is_empty() {
        windows
    } else {
        format!("{windows} · {title}")
    }
}
