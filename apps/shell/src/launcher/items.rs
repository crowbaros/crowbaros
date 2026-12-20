// SPDX-License-Identifier: MIT

use crate::{
    catalog::{self, AppEntry},
    model::Model,
};
use crowbar_ui::Icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Domain {
    App,
    Command,
    Setting,
    Agent,
    Window,
}

#[derive(Debug, PartialEq)]
pub(super) enum ItemKind {
    App(Box<AppEntry>),
    Project { id: String, primary: String, icon: Icon },
    Screenshot,
    WaitingThread(String),
}

impl ItemKind {
    pub(super) fn domain(&self) -> Domain {
        match self {
            Self::App(_) => Domain::App,
            Self::Screenshot => Domain::Command,
            Self::Project { .. } | Self::WaitingThread(_) => Domain::Agent,
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::App(_) => "App",
            Self::Screenshot => "Command",
            Self::Project { .. } => "Project",
            Self::WaitingThread(_) => "Waiting",
        }
    }

    pub(super) fn icon(&self) -> Icon {
        match self {
            Self::App(app) => app.builtin_icon().unwrap_or(Icon::Application),
            Self::Screenshot => Icon::Display,
            Self::Project { icon, .. } => *icon,
            Self::WaitingThread(_) => Icon::PanelRight,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct LauncherItem {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) kind: ItemKind,
    pub(super) folded: String,
    pub(super) aliases: String,
    pub(super) metadata: String,
}

impl LauncherItem {
    pub(super) fn new(id: String, title: String, subtitle: String, aliases: &str, kind: ItemKind) -> Self {
        let mut metadata = subtitle.to_lowercase();
        if matches!(kind, ItemKind::Project { .. }) {
            metadata.push(' ');
            metadata.push_str(&aliases.to_lowercase());
        }
        if let ItemKind::App(app) = &kind {
            metadata.push(' ');
            metadata.push_str(&app.keywords.to_lowercase());
            metadata.push(' ');
            metadata.push_str(&id.to_lowercase());
        }
        Self {
            id,
            folded: title.to_lowercase(),
            title,
            subtitle,
            aliases: aliases.to_lowercase(),
            metadata,
            kind,
        }
    }

    pub(super) fn app(&self) -> Option<&AppEntry> {
        match &self.kind {
            ItemKind::App(app) => Some(app),
            _ => None,
        }
    }

    fn desktop(app: AppEntry) -> Self {
        let aliases = match app.id.as_str() {
            "foot.desktop" | "footclient.desktop" => "terminal shell console",
            "chromium.desktop" => "web browser internet",
            "com.crowbaros.Files.desktop" => "folders documents file manager",
            "com.crowbaros.StudioSettings.desktop" => "preferences configuration",
            "com.crowbaros.Editor.desktop" => "text notes",
            "com.crowbaros.Viewer.desktop" => "photos images pdf",
            _ => "",
        };
        Self::new(
            app.id.clone(),
            app.name.clone(),
            app.description.clone(),
            aliases,
            ItemKind::App(Box::new(app)),
        )
    }
}

type Provider = fn(&Model, &mut Vec<LauncherItem>);
const PROVIDERS: &[Provider] = &[projects, commands, waiting];

pub(super) fn entries(apps: Vec<AppEntry>, model: &Model) -> Vec<LauncherItem> {
    let mut items: Vec<_> = apps.into_iter().map(LauncherItem::desktop).collect();
    for provide in PROVIDERS {
        provide(model, &mut items);
    }
    items
}

fn projects(model: &Model, items: &mut Vec<LauncherItem>) {
    let projects = &model.agent.project().saved;
    items.extend(projects.iter().map(|project| {
        LauncherItem::new(
            format!("crowbaros:project/{}", project.id),
            crate::drawer::rows::project_name(project, projects),
            format!("Project · {}", project.primary),
            &project.folders.join(" "),
            ItemKind::Project {
                id: project.id.clone(),
                primary: project.primary.clone(),
                icon: catalog::project_icon(&project.icon),
            },
        )
    }));
}

fn commands(_: &Model, items: &mut Vec<LauncherItem>) {
    items.push(LauncherItem::new(
        "crowbaros:screenshot".into(),
        "Screenshot".into(),
        "Capture and edit a region, window, or display".into(),
        "print screen capture annotate redact snip",
        ItemKind::Screenshot,
    ));
}

fn waiting(model: &Model, items: &mut Vec<LauncherItem>) {
    let state = model.agent.state();
    let mut seen = std::collections::HashSet::new();
    for id in state.ask_threads().iter().chain(state.waiting_threads()) {
        if !seen.insert(id) {
            continue;
        }
        let title = state
            .threads()
            .iter()
            .find(|t| t.thread == *id)
            .map(|t| t.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or(id);
        items.push(LauncherItem::new(
            format!("crowbaros:thread/{id}"),
            title.to_owned(),
            "Agent · Waiting for you".into(),
            "request",
            ItemKind::WaitingThread(id.clone()),
        ));
    }
}
