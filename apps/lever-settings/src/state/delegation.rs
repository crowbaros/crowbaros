// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{DelegationSettings, ProjectBudgets, ProjectLimit, ResourceBudget, ResourceLimit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resource {
    Cpu,
    Memory,
}

impl Resource {
    pub(crate) fn limits(self, budgets: &ProjectBudgets) -> &ProjectLimit {
        match self {
            Self::Cpu => &budgets.cpu_percent,
            Self::Memory => &budgets.memory_mib,
        }
    }

    pub(crate) fn offer(self, current: ResourceLimit) -> Vec<ResourceLimit> {
        let mut levels = match self {
            Self::Cpu => vec![25, 50, 100, 150, 200, 400, 800, 1600],
            Self::Memory => vec![256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536],
        };
        if let ResourceLimit::Maximum(value) = current
            && let Err(index) = levels.binary_search(&value)
        {
            levels.insert(index, value);
        }
        std::iter::once(ResourceLimit::Unlimited)
            .chain(levels.into_iter().map(ResourceLimit::Maximum))
            .collect()
    }

    pub(crate) fn label(self, limit: ResourceLimit) -> String {
        match self {
            Self::Cpu => ResourceBudget {
                cpu_percent: limit,
                ..Default::default()
            }
            .cpu_label(),
            Self::Memory => ResourceBudget {
                memory_mib: limit,
                ..Default::default()
            }
            .memory_label(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DelegateLimit {
    Levels,
    AtOnce,
    PerProject,
}

impl DelegateLimit {
    pub(crate) fn of(self, settings: &DelegationSettings) -> u8 {
        match self {
            Self::Levels => settings.levels,
            Self::AtOnce => settings.active,
            Self::PerProject => settings.per_project,
        }
    }

    pub(crate) fn choices(self, current: u8) -> Vec<u8> {
        let mut choices: Vec<u8> = match self {
            Self::Levels => DelegationSettings::LEVELS.collect(),
            Self::AtOnce | Self::PerProject => vec![1, 2, 3, 4, 6, 8, 12, 16],
        };
        if let Err(place) = choices.binary_search(&current) {
            choices.insert(place, current);
        }
        choices
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Levels => "Levels of delegates",
            Self::AtOnce => "Delegates at once",
            Self::PerProject => "Delegates per project",
        }
    }

    pub(crate) fn label(self, value: u8) -> String {
        match (self, value) {
            (Self::Levels, 1) => "1 level".into(),
            (Self::Levels, _) => format!("{value} levels"),
            (Self::AtOnce | Self::PerProject, _) => value.to_string(),
        }
    }

    pub(crate) fn detail(self, current: u8) -> String {
        match (self, current) {
            (Self::Levels, 1) => "Delegates can’t give work to other threads.".into(),
            (Self::Levels, _) => format!(
                "A delegate can give part of its work to others, up to {current} levels below your thread."
            ),
            (Self::PerProject, _) => "Threads in a project share these places. Extra tasks wait for a place. Choose a different limit in Projects.".into(),
            (Self::AtOnce, _) => "The most that can work under one thread at the same time, counting every level. Each thread gives work to three at most.".into(),
        }
    }
}
