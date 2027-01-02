// SPDX-License-Identifier: MIT

#[cfg(any(test, kani))]
use super::BackendReadiness;
use super::{
    CapabilityAvailability, CapabilityBackend, CapabilityReason, CapabilityResolvedTarget, CapabilityTarget, Route,
    RouteCandidate, RouteChoice, resolve_route,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The limits a person sets on a folder and all its descendants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCapabilityPolicy {
    pub folder: String,
    pub image_generation: ProjectCapabilityRule,
}

/// A folder can narrow the eligible backends, pin one target or forbid the job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "mode",
    rename_all = "kebab-case",
    deny_unknown_fields,
    expecting = "an image_generation object with a mode field"
)]
pub enum ProjectCapabilityRule {
    Off {},
    Allow {
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        providers: BTreeSet<String>,
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        harnesses: BTreeSet<String>,
    },
    Provider {
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    Harness {
        instance: String,
    },
}

impl ProjectCapabilityRule {
    /// Whether this rule permits a backend, independently of readiness and Model.
    pub fn permits(&self, backend: CapabilityBackend, id: &str) -> bool {
        match self {
            Self::Off {} => false,
            Self::Allow { providers, harnesses } => match backend {
                CapabilityBackend::Provider => providers.contains(id),
                CapabilityBackend::Harness => harnesses.contains(id),
            },
            Self::Provider { provider, .. } => backend == CapabilityBackend::Provider && provider == id,
            Self::Harness { instance } => backend == CapabilityBackend::Harness && instance == id,
        }
    }

    /// The intersection of every matching folder. A conflict permits no target.
    pub fn effective<'a>(rules: impl IntoIterator<Item = &'a Self>) -> Option<Self> {
        let mut rules = rules.into_iter();
        let first = rules.next()?.clone();
        let combined = rules.fold(first, |limit, rule| match (&limit, rule) {
            (Self::Off {}, _) | (_, Self::Off {}) => Self::Off {},
            (
                Self::Allow { providers, harnesses },
                Self::Allow {
                    providers: p,
                    harnesses: h,
                },
            ) => Self::Allow {
                providers: providers.intersection(p).cloned().collect(),
                harnesses: harnesses.intersection(h).cloned().collect(),
            },
            (Self::Provider { provider, model }, Self::Provider { provider: p, model: m })
                if provider == p && (model.is_none() || m.is_none() || model == m) =>
            {
                Self::Provider {
                    provider: provider.clone(),
                    model: model.as_ref().or(m.as_ref()).cloned(),
                }
            }
            (Self::Allow { .. }, Self::Provider { provider, .. })
                if limit.permits(CapabilityBackend::Provider, provider) =>
            {
                rule.clone()
            }
            (Self::Provider { provider, .. }, Self::Allow { .. })
                if rule.permits(CapabilityBackend::Provider, provider) =>
            {
                limit
            }
            (Self::Harness { instance }, _) if rule.permits(CapabilityBackend::Harness, instance) => limit,
            (_, Self::Harness { instance }) if limit.permits(CapabilityBackend::Harness, instance) => rule.clone(),
            _ => Self::Off {},
        });
        Some(if combined.is_off() { Self::Off {} } else { combined })
    }

    /// Whether the rule forbids every target, including through an empty allowlist.
    pub fn is_off(&self) -> bool {
        match self {
            Self::Off {} => true,
            Self::Allow { providers, harnesses } => providers.is_empty() && harnesses.is_empty(),
            _ => false,
        }
    }
}

/// Settings can inspect a folder. Thread routing gets its folder from Lever.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProjectCapabilityScope {
    Folder(String),
    Thread(String),
}

/// A capability preview on the person socket. At most one backend can be named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectCapabilityQuery {
    pub scope: ProjectCapabilityScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<CapabilityBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl ProjectCapabilityQuery {
    /// Inspect the default for this folder without overriding the choice.
    pub fn folder(folder: String) -> Self {
        Self::new(ProjectCapabilityScope::Folder(folder))
    }

    /// Inspect the default for a folder or thread without naming a target.
    pub fn new(scope: ProjectCapabilityScope) -> Self {
        Self {
            scope,
            backend: None,
            provider: None,
            instance: None,
            model: None,
        }
    }
}

/// Effective image generation limits and route for one checked folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCapabilityStatus {
    pub folder: String,
    pub inherited: Vec<ProjectCapabilityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<ProjectCapabilityRule>,
    pub state: CapabilityAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<CapabilityResolvedTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<CapabilityReason>,
}

/// Resolves the image backend and any Model pin or override. A successful
/// Provider route with no Model uses that Provider's default. The Harness
/// adapter must verify any requested Model before reporting a ready route.
pub fn resolve_image_route<'a>(
    configured: &'a CapabilityTarget,
    limit: Option<&'a ProjectCapabilityRule>,
    request: Option<(CapabilityBackend, &'a str)>,
    model: Option<&'a str>,
    candidates: &[RouteCandidate<&'a str>],
) -> (Route<&'a str>, Option<&'a str>) {
    use ProjectCapabilityRule as Rule;
    if matches!(configured, CapabilityTarget::Off) || limit.is_some_and(Rule::is_off) {
        return (Route::Off, None);
    }
    let (choice, pinned_model) = match limit {
        Some(Rule::Provider { provider, model }) => (
            RouteChoice::Pinned(CapabilityBackend::Provider, provider.as_str()),
            model.as_deref(),
        ),
        Some(Rule::Harness { instance }) => (RouteChoice::Pinned(CapabilityBackend::Harness, instance.as_str()), None),
        _ => {
            let pinned_model = match configured {
                CapabilityTarget::Provider { provider, model, .. }
                    if request.is_none_or(|target| target == (CapabilityBackend::Provider, provider.as_str())) =>
                {
                    model.as_deref()
                }
                _ => None,
            };
            (RouteChoice::of(configured), pinned_model)
        }
    };
    let named = request.or(match choice {
        RouteChoice::Pinned(backend, id) => Some((backend, id)),
        _ => None,
    });
    if let Some(rule) = limit
        && (named.is_some_and(|(backend, id)| !rule.permits(backend, id))
            || matches!(rule, Rule::Provider { model: Some(pin), .. } if model.is_some_and(|m| m != pin)))
    {
        return (Route::Restricted, None);
    }
    let allowed;
    let candidates = if let Some(rule @ Rule::Allow { .. }) = limit {
        allowed = candidates
            .iter()
            .copied()
            .filter(|c| rule.permits(c.backend, c.id))
            .collect::<Vec<_>>();
        &allowed
    } else {
        candidates
    };
    let route = resolve_route(choice, request, candidates);
    match route {
        Route::Resolved(CapabilityBackend::Harness, _) => (route, model),
        Route::Resolved(CapabilityBackend::Provider, _) => (route, model.or(pinned_model)),
        _ => (route, None),
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;
    use CapabilityBackend::{Harness, Provider};

    /// A folder pin admits only its ready Provider and Model, even with a
    /// different ready Provider available. Covers Off, Automatic and a global
    /// pin to q, a folder pin to p/m, p present in any readiness or missing,
    /// both backend kinds and IDs p or q, absent requests, and Models m or n
    /// or absent. Unwind bound 5. No assumptions or stubs.
    #[kani::proof]
    #[kani::unwind(5)]
    fn image_generation_cannot_bypass_a_folder_pin() {
        let configured = match kani::any::<u8>() % 3 {
            0 => CapabilityTarget::Off,
            1 => CapabilityTarget::Auto,
            _ => CapabilityTarget::Provider {
                provider: "q".into(),
                model: None,
            },
        };
        let pin = ProjectCapabilityRule::Provider {
            provider: "p".into(),
            model: Some("m".into()),
        };
        let request = if kani::any() {
            Some((kani::any(), if kani::any() { "p" } else { "q" }))
        } else {
            None
        };
        let model = match kani::any::<u8>() % 3 {
            0 => None,
            1 => Some("m"),
            _ => Some("n"),
        };
        let readiness = kani::any();
        let candidates = [
            RouteCandidate {
                backend: Provider,
                id: "q",
                readiness: BackendReadiness::Ready,
            },
            RouteCandidate {
                backend: Provider,
                id: "p",
                readiness,
            },
        ];
        let present = kani::any();
        let candidates = if present { &candidates[..] } else { &candidates[..1] };
        let result = resolve_image_route(&configured, Some(&pin), request, model, candidates);
        let expected = if matches!(configured, CapabilityTarget::Off) {
            Route::Off
        } else if matches!(request, Some((Harness, _)) | Some((Provider, "q"))) || model == Some("n") {
            Route::Restricted
        } else if !present {
            Route::Missing(Provider, "p")
        } else if readiness == BackendReadiness::Ready {
            assert!(result == (Route::Resolved(Provider, "p"), Some("m")));
            return;
        } else {
            Route::NotReady(Provider, "p", readiness)
        };
        assert!(result == (expected, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CapabilityBackend::{Harness, Provider};
    use ProjectCapabilityRule as Rule;
    use serde_json::json;

    fn rules() -> Vec<Rule> {
        let mut rules = vec![Rule::Off {}];
        for mask in 0..16 {
            let ids = |bit| {
                ["a", "b"]
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << (bit + i)) != 0)
                    .map(|(_, id)| id.to_owned())
                    .collect()
            };
            rules.push(Rule::Allow {
                providers: ids(0),
                harnesses: ids(2),
            });
        }
        for id in ["a", "b"] {
            rules.push(Rule::Harness { instance: id.into() });
            for model in [None, Some("ink"), Some("chalk")] {
                rules.push(Rule::Provider {
                    provider: id.into(),
                    model: model.map(str::to_string),
                });
            }
        }
        rules
    }

    fn allows(rule: &Rule, backend: CapabilityBackend, id: &str, model: &str) -> bool {
        match rule {
            Rule::Off {} => false,
            Rule::Allow { providers, harnesses } => match backend {
                Provider => providers.contains(id),
                Harness => harnesses.contains(id),
            },
            Rule::Provider { provider, model: pin } => {
                backend == Provider && id == provider && pin.as_deref().is_none_or(|p| p == model)
            }
            Rule::Harness { instance } => backend == Harness && id == instance,
        }
    }

    #[test]
    fn every_three_limits_allow_exactly_their_common_backends_and_models_in_any_order() {
        assert_eq!(Rule::effective([]), None);
        let rules = rules();
        for a in &rules {
            for b in &rules {
                for c in &rules {
                    let effective = Rule::effective([a, b, c]).unwrap();
                    assert_eq!(Rule::effective([c, b, a]).unwrap(), effective);
                    assert_eq!(Rule::effective([b, c, a]).unwrap(), effective);
                    for backend in [Harness, Provider] {
                        for id in ["a", "b", "other"] {
                            for model in ["ink", "chalk", "other"] {
                                let permitted = [a, b, c].iter().all(|rule| allows(rule, backend, id, model));
                                assert_eq!(allows(&effective, backend, id, model), permitted, "{a:?} {b:?} {c:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn no_request_or_global_default_can_escape_a_limit_or_substitute_for_an_unavailable_pin() {
        let candidates = [
            RouteCandidate {
                backend: Provider,
                id: "a",
                readiness: BackendReadiness::Ready,
            },
            RouteCandidate {
                backend: Harness,
                id: "a",
                readiness: BackendReadiness::Ready,
            },
            RouteCandidate {
                backend: Harness,
                id: "b",
                readiness: BackendReadiness::Disabled,
            },
        ];
        let choices = [
            CapabilityTarget::Off,
            CapabilityTarget::Auto,
            CapabilityTarget::Provider {
                provider: "a".into(),
                model: Some("ink".into()),
            },
            CapabilityTarget::Harness { instance: "a".into() },
        ];
        for rule in rules() {
            let permits_any = [Harness, Provider].into_iter().any(|backend| {
                ["a", "b"].into_iter().any(|id| {
                    ["ink", "chalk"]
                        .into_iter()
                        .any(|name| allows(&rule, backend, id, name))
                })
            });
            for configured in &choices {
                for request in [
                    None,
                    Some((Provider, "a")),
                    Some((Provider, "b")),
                    Some((Harness, "a")),
                    Some((Harness, "b")),
                ] {
                    for model in [None, Some("ink"), Some("chalk")] {
                        let (route, selected) =
                            resolve_image_route(configured, Some(&rule), request, model, &candidates);
                        if matches!(configured, CapabilityTarget::Off) || !permits_any {
                            assert_eq!(route, Route::Off, "{configured:?}, {rule:?}");
                        }
                        if let Route::Resolved(backend, id) = route {
                            assert!(allows(&rule, backend, id, selected.unwrap_or("default")));
                            assert_eq!(id, "a");
                            assert!(request.is_none_or(|named| named == (backend, id)));
                            assert!(model.is_none_or(|m| selected == Some(m)));
                        } else {
                            assert_eq!(selected, None);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_pin_replaces_the_global_default_and_filters_before_automatic_selection() {
        let candidates = [Provider, Harness].map(|backend| RouteCandidate {
            backend,
            id: "a",
            readiness: BackendReadiness::Ready,
        });
        let limit = Rule::Provider {
            provider: "a".into(),
            model: Some("ink".into()),
        };
        let global = CapabilityTarget::Harness { instance: "a".into() };
        for request in [None, Some((Provider, "a"))] {
            assert_eq!(
                resolve_image_route(&global, Some(&limit), request, None, &candidates),
                (Route::Resolved(Provider, "a"), Some("ink"))
            );
            assert_eq!(
                resolve_image_route(&global, Some(&limit), request, Some("chalk"), &candidates),
                (Route::Restricted, None)
            );
        }
        let only_provider = Rule::Allow {
            providers: ["a".into()].into(),
            harnesses: BTreeSet::new(),
        };
        assert_eq!(
            resolve_image_route(&CapabilityTarget::Auto, Some(&only_provider), None, None, &candidates),
            (Route::Resolved(Provider, "a"), None)
        );
        assert_eq!(
            resolve_image_route(&global, Some(&only_provider), None, None, &candidates),
            (Route::Restricted, None)
        );
        assert_eq!(
            resolve_image_route(&global, Some(&limit), None, None, &candidates[1..]),
            (Route::Missing(Provider, "a"), None)
        );
    }

    #[test]
    fn explicit_profiles_keep_their_model_and_pass_harness_models_to_the_adapter_for_verification() {
        let candidates = [(Provider, "a"), (Harness, "a"), (Provider, "b")].map(|(backend, id)| RouteCandidate {
            backend,
            id,
            readiness: BackendReadiness::Ready,
        });
        let global = CapabilityTarget::Provider {
            provider: "a".into(),
            model: Some("ink".into()),
        };
        let allowed = Rule::Allow {
            providers: ["a".into(), "b".into()].into(),
            harnesses: ["a".into()].into(),
        };
        for limit in [None, Some(&allowed)] {
            for (backend, id, requested, selected) in [
                (Provider, "a", None, Some("ink")),
                (Provider, "b", None, None),
                (Provider, "a", Some("blue"), Some("blue")),
                (Harness, "a", None, None),
                (Harness, "a", Some("native"), Some("native")),
            ] {
                assert_eq!(
                    resolve_image_route(&global, limit, Some((backend, id)), requested, &candidates),
                    (Route::Resolved(backend, id), selected)
                );
            }
        }
    }

    #[test]
    fn rule_records_round_trip_and_reject_misspelled_or_mixed_modes() {
        for rule in rules() {
            let encoded = serde_json::to_value(&rule).unwrap();
            assert_eq!(serde_json::from_value::<Rule>(encoded).unwrap(), rule);
        }
        for value in [
            json!({"mode":"auto"}),
            json!({"mode":"off","provider":"a"}),
            json!({"mode":"allow","provider":["a"]}),
            json!({"mode":"provider","provider":"a","modle":"ink"}),
            json!({"mode":"harness","instance":"a","providers":["a"]}),
        ] {
            assert!(serde_json::from_value::<Rule>(value.clone()).is_err(), "{value}");
        }
    }
}
