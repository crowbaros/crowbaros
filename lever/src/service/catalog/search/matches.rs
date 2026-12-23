use super::{FAILED, Found, HarnessKind, InstanceState, Snapshot};
use crate::harness::EffortOption;
use crate::service::catalog::selection::permits_mode;
use crate::service::instance_resolve::customized_models;
use crowbar_protocol::lever::ModelInfo;
use serde::Serialize;

const MAX_BYTES: usize = 64 * 1024;
const DEFAULT_MODELS: usize = 8;
const MAX_MODELS: usize = 24;
const MAX_EFFORT_PROBES: usize = 4;

pub(super) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty())
}

#[derive(Serialize)]
struct Model<'a> {
    id: String,
    name: String,
    provider: Option<String>,
    provider_name: Option<String>,
    starred: bool,
    efforts: &'a [EffortOption],
    efforts_known: bool,
}

impl<'a> Model<'a> {
    fn new(m: ModelInfo, efforts: Option<&'a [EffortOption]>) -> Self {
        Self {
            id: m.id,
            name: m.name,
            provider: m.provider,
            provider_name: m.provider_name,
            starred: m.starred,
            efforts: efforts.unwrap_or_default(),
            efforts_known: efforts.is_some(),
        }
    }
}

#[derive(Serialize)]
struct Harness<'a> {
    id: &'a str,
    name: &'a str,
    kind: HarnessKind,
    state: InstanceState,
    modes: Vec<&'a str>,
    default_model: Option<&'a str>,
    models: Vec<Model<'a>>,
    omitted: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
}

#[derive(Serialize)]
struct Reply<'a> {
    instances: Vec<Harness<'a>>,
    omitted_instances: usize,
    next_instance: Option<&'a str>,
    note: &'static str,
}

impl Reply<'_> {
    fn bounded(mut self) -> Result<String, &'static str> {
        let mut available = MAX_BYTES;
        for instance in &mut self.instances {
            let models = std::mem::take(&mut instance.models);
            let size = serde_json::to_vec(&instance).map_err(|_| FAILED)?.len();
            let budget = available.saturating_sub(size + 256);
            let mut used = 0;
            for model in models {
                let size = serde_json::to_vec(&model).map_err(|_| FAILED)?.len() + 1;
                if used + size > budget {
                    instance.omitted += 1;
                } else {
                    used += size;
                    instance.models.push(model);
                }
            }
            available = available.saturating_sub(size + used + 1);
        }
        loop {
            let text = serde_json::to_string(&self).map_err(|_| FAILED)?;
            if text.len() <= MAX_BYTES {
                return Ok(text);
            }
            if let Some(instance) = self.instances.iter_mut().rev().find(|i| !i.models.is_empty()) {
                instance.models.pop();
                instance.omitted += 1;
            } else if let Some(omitted) = self.instances.pop() {
                if self.instances.is_empty() {
                    return Err("This harness listing is too large. Check its name in Lever Settings.");
                }
                self.next_instance = Some(omitted.id);
                self.omitted_instances += 1;
            } else {
                return Err(FAILED);
            }
        }
    }
}

fn model_text(model: &ModelInfo) -> String {
    format!(
        "{} {} {} {}",
        model.id,
        model.name,
        model.provider.as_deref().unwrap_or(""),
        model.provider_name.as_deref().unwrap_or("")
    )
    .to_lowercase()
}

fn matches_effort(levels: &[EffortOption], words: &[&str]) -> bool {
    levels.iter().any(|level| {
        let text = format!("{} {}", level.id, level.name).to_lowercase();
        words.iter().all(|word| text.contains(*word))
    })
}

pub(super) fn find(snapshot: &Snapshot, search: &str, hidden: bool, lazy: bool) -> Result<Found, &'static str> {
    let lower = search.to_lowercase();
    let tokens: Vec<_> = words(&lower).collect();
    let mut probes = Vec::new();
    let mut reply = Reply {
        instances: Vec::new(),
        omitted_instances: snapshot.omitted,
        next_instance: snapshot.next_instance.as_deref(),
        note: "Search checks each full catalog. Pass next_instance as start_instance to continue. Use an exact instance ID to narrow results.",
    };
    for source in &snapshot.sources {
        let inst = &source.instance;
        let instance_text = format!("{} {} {}", inst.id, inst.name, inst.kind.as_str()).to_lowercase();
        let remaining: Vec<_> = tokens
            .iter()
            .copied()
            .filter(|word| !instance_text.contains(word))
            .collect();
        let mut row = Harness {
            id: &inst.id,
            name: &inst.name,
            kind: inst.kind,
            state: inst.state,
            modes: Vec::new(),
            default_model: None,
            models: Vec::new(),
            omitted: 0,
            note: None,
        };
        let Some(catalog) = source.offers.as_ref().and_then(|o| o.models()) else {
            row.note = Some(if inst.available {
                "No catalog available. Try one instance with refresh=true."
            } else {
                "This harness is unavailable."
            });
            reply.instances.push(row);
            continue;
        };
        row.modes = catalog
            .modes
            .iter()
            .map(String::as_str)
            .filter(|m| permits_mode(inst.kind, m))
            .take(32)
            .collect();
        if !catalog.supported {
            row.note = Some("This harness does not offer Model selection.");
        }
        let mut models = customized_models(Some((inst.kind, &inst.models)), catalog, hidden);
        row.default_model = catalog
            .default_model
            .as_deref()
            .filter(|id| id.len() <= 512 && models.iter().any(|m| m.id == *id));
        let exact = |m: &ModelInfo| m.id == search.trim();
        models.sort_by_key(|m| (!exact(m), !m.starred));
        let targeted = models.first().is_some_and(exact);
        let mut ordinary = 0;
        let mut candidates = Vec::new();
        let mut fewest_missing = usize::MAX;
        let mut best_match = usize::MAX;
        for model in models {
            let levels = catalog.efforts.get(&model.id).map(Vec::as_slice);
            let text = if remaining.is_empty() {
                String::new()
            } else {
                model_text(&model)
            };
            let missing: Vec<_> = remaining.iter().copied().filter(|word| !text.contains(word)).collect();
            if levels.is_none()
                && (exact(&model) || missing.len() < remaining.len())
                && missing.len() <= 2
                && model.id.len() <= 512
                && catalog.supported
            {
                if lazy && (!targeted || exact(&model)) && missing.len() <= fewest_missing {
                    if missing.len() < fewest_missing {
                        fewest_missing = missing.len();
                        candidates.clear();
                    }
                    if candidates.len() <= MAX_EFFORT_PROBES {
                        candidates.push((inst.id.clone(), model.id.clone()));
                    }
                }
                row.note = Some("Some Efforts are unknown. Narrow the search to a Model ID or refresh this instance.");
            }
            if !missing.is_empty() && !levels.is_some_and(|levels| matches_effort(levels, &missing)) {
                continue;
            }
            best_match = best_match.min(missing.len());
            if row.models.len() >= MAX_MODELS || (tokens.is_empty() && !model.starred && ordinary >= DEFAULT_MODELS) {
                row.omitted += 1;
                continue;
            }
            ordinary += usize::from(!model.starred);
            row.models.push(Model::new(model, levels));
        }
        if fewest_missing <= best_match && candidates.len() <= MAX_EFFORT_PROBES {
            probes.extend(candidates);
        }
        if source.saved {
            row.note = Some("Refresh did not complete. These are saved choices.");
        }
        if remaining.is_empty() || !row.models.is_empty() || row.omitted > 0 || row.note.is_some() {
            reply.instances.push(row);
        }
    }
    if probes.len() > MAX_EFFORT_PROBES {
        probes.retain(|(_, model)| model == search.trim());
        probes.truncate(MAX_EFFORT_PROBES);
    }
    if !probes.is_empty() {
        Ok(Found::Efforts(probes))
    } else {
        reply.bounded().map(Found::Reply)
    }
}
