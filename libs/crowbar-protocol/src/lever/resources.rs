use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    rename_all = "kebab-case",
    deny_unknown_fields,
    expecting = r#"a resource limit such as "unlimited" or {"maximum": 4096}"#
)]
pub enum ResourceLimit {
    #[default]
    Unlimited,
    Maximum(u32),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectLimit {
    pub default: ResourceLimit,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, ResourceLimit>,
}

impl ProjectLimit {
    pub fn for_project(&self, id: &str) -> ResourceLimit {
        self.projects.get(id).copied().unwrap_or(self.default)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectBudgets {
    pub cpu_percent: ProjectLimit,
    pub memory_mib: ProjectLimit,
}

impl ProjectBudgets {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn for_project(&self, id: &str) -> ResourceBudget {
        ResourceBudget {
            cpu_percent: self.cpu_percent.for_project(id),
            memory_mib: self.memory_mib.for_project(id),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceBudget {
    pub cpu_percent: ResourceLimit,
    pub memory_mib: ResourceLimit,
}

impl ResourceBudget {
    pub fn cpu_label(&self) -> String {
        match self.cpu_percent {
            ResourceLimit::Unlimited => "No limit".into(),
            ResourceLimit::Maximum(percent) => format!("{percent}%"),
        }
    }

    pub fn memory_label(&self) -> String {
        match self.memory_mib {
            ResourceLimit::Unlimited => "No limit".into(),
            ResourceLimit::Maximum(mib) if mib.is_multiple_of(1024) => format!("{} GiB", mib / 1024),
            ResourceLimit::Maximum(mib) => format!("{mib} MiB"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn project_budgets_override_only_the_named_project_and_resource(
            cpu in 1u32..=100_000, other in 1u32..=100_000, memory in 64u32..=4_194_304,
            project in "[a-z0-9-]{1,24}"
        ) {
            let mut budgets = ProjectBudgets::default();
            budgets.cpu_percent.default = ResourceLimit::Maximum(cpu);
            budgets.memory_mib.default = ResourceLimit::Maximum(memory);
            let other_id = format!("other-{project}");
            budgets.cpu_percent.projects.insert(project.clone(), ResourceLimit::Maximum(other));
            budgets.memory_mib.projects.insert(other_id.clone(), ResourceLimit::Unlimited);
            let json = serde_json::to_string(&budgets).unwrap();
            let read: ProjectBudgets = serde_json::from_str(&json).unwrap();
            prop_assert_eq!(read.for_project(&project), ResourceBudget {cpu_percent: ResourceLimit::Maximum(other), memory_mib: ResourceLimit::Maximum(memory)});
            prop_assert_eq!(read.for_project(&other_id), ResourceBudget {cpu_percent: ResourceLimit::Maximum(cpu), memory_mib: ResourceLimit::Unlimited});
            prop_assert_eq!(read.for_project(""), ResourceBudget {cpu_percent: ResourceLimit::Maximum(cpu), memory_mib: ResourceLimit::Maximum(memory)});
        }
    }
}
