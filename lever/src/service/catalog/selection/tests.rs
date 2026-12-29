use super::*;
use crate::factory::ProductionHarnessFactory;
use crate::harness::{EffortOption, HarnessConfig, ModelOption};
use crate::store::Store;
use crowbar_protocol::lever::HarnessKind;
use std::time::Duration;

#[test]
fn chosen_access_must_belong_to_the_harness_and_its_mode_family() {
    assert!(permits_mode(HarnessKind::Codex, "read-only+never"));
    assert!(!permits_mode(HarnessKind::Codex, "full-access"));
    assert!(!permits_mode(HarnessKind::Acp, "read-only+never"));
    for mode in ["ask-first", "accept-edits", "auto", "plan", "full-access"] {
        assert!(permits_mode(HarnessKind::Antigravity, mode), "{mode}");
    }
    assert!(!permits_mode(HarnessKind::Antigravity, "invented"));
    assert!(!permits_mode(HarnessKind::Acp, "invented"));
}

fn catalog(level: Option<&str>) -> ModelCatalog {
    ModelCatalog {
        supported: true,
        models: vec![ModelOption {
            auto_unavailable: false,
            id: "neon".into(),
            name: "Neon".into(),
            provider: None,
        }],
        default_model: Some("neon".into()),
        modes: vec!["plan".into()],
        forbidden: Vec::new(),
        access_source: None,
        requires_mode: false,
        efforts: [(
            "neon".into(),
            level
                .into_iter()
                .map(|id| EffortOption {
                    id: id.into(),
                    name: id.to_uppercase(),
                })
                .collect(),
        )]
        .into(),
        switches: Default::default(),
    }
}

fn refusal(result: Poll<Result<(), RequestOutcome>>, code: ErrorCode, hint: &str) {
    let Poll::Ready(Err(outcome)) = result else {
        panic!("expected a refusal");
    };
    assert!(outcome.broadcasts.is_empty());
    let reply = outcome.reply.unwrap();
    assert_eq!(reply.refusal_code(), Some(&code));
    let message = reply.refusal_message().unwrap();
    assert!(
        message.contains("list_harnesses") && message.contains(hint),
        "{message}"
    );
}

#[test]
fn validation_joins_one_recheck_per_miss_and_never_changes_a_thread() {
    let dir = std::env::temp_dir().join(format!("crowbar-catalog-{}", crate::sys::random_hex(8)));
    std::fs::create_dir(&dir).unwrap();
    let mut log = Log::open(dir.join("lever.log")).unwrap();
    let mut service = Service::new(
        Store::open(&dir.join("lever.sqlite"), 1).unwrap(),
        Some(HarnessConfig {
            id: "acp".into(),
            name: "Example".into(),
            program: "fake-harness".into(),
            args: Vec::new(),
            env: Vec::new(),
            watch_paths: Vec::new(),
            kind: HarnessKind::Acp,
        }),
        Box::new(ProductionHarnessFactory),
        None,
        None,
        dir.join("tool"),
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
        Duration::ZERO,
    );
    service.update_model_catalog("acp", "/project", catalog(Some("low")), true, None);
    service.update_model_catalog("acp", "/other", catalog(Some("high")), true, None);
    let mut sparse = catalog(None);
    sparse.modes.clear();
    sparse.efforts.clear();
    service.update_model_catalog("acp", "/sparse", sparse, true, None);
    for mode in [None, Some("ask-first")] {
        let mut valid = CatalogChoice::new("acp", "/sparse", Some("neon"), None, mode);
        assert!(matches!(
            valid.validate(&mut service, 1, None, &mut log),
            Poll::Ready(Ok(()))
        ));
    }
    let mut absent = CatalogChoice::new("absent", "/project", None, None, None);
    refusal(
        absent.validate(&mut service, 1, None, &mut log),
        ErrorCode::NoInstance,
        "enabled",
    );
    let mut invalid = CatalogChoice::new("acp", "/project", None, None, Some("unrestricted"));
    refusal(
        invalid.validate(&mut service, 1, None, &mut log),
        ErrorCode::InvalidMode,
        "modes",
    );
    for (model, effort, mode, code, hint) in [
        ("neon-1", None, "plan", ErrorCode::InvalidModel, "Did you mean neon?"),
        ("neon", None, "ask-first", ErrorCode::InvalidMode, "Did you mean plan?"),
        (
            "neon",
            Some("high"),
            "plan",
            ErrorCode::InvalidEffort,
            "Did you mean low?",
        ),
    ] {
        let probe = Probe {
            dir: "/project".into(),
            model: effort.map(|_| model.into()),
        };
        let mut choice = CatalogChoice::new("acp", "/project", Some(model), effort, Some(mode));
        let lookup = |peer| super::super::probes::Reader::Lookup { peer, refresh: false };
        service.request_probe("acp", probe.clone(), None, lookup(3));
        assert!(choice.validate(&mut service, 1, None, &mut log).is_pending());
        assert!(choice.validate(&mut service, 1, None, &mut log).is_pending());
        assert_eq!(
            service.catalog.instance_mut("acp").take_readers(&probe),
            [lookup(3), lookup(1)]
        );
        refusal(choice.validate(&mut service, 1, None, &mut log), code, hint);
    }
    for (cwd, model, effort) in [
        ("/other", Some("neon"), Some("high")),
        ("/project", None, Some("low")),
        ("/project", Some("neon"), None),
    ] {
        let mut valid = CatalogChoice::new("acp", cwd, model, effort, Some("plan"));
        assert!(matches!(
            valid.validate(&mut service, 1, None, &mut log),
            Poll::Ready(Ok(()))
        ));
    }
    service.update_model_catalog("acp", "/project", catalog(None), true, None);
    let mut empty = CatalogChoice::new("acp", "/project", Some("neon"), Some("low"), None);
    empty.read_efforts = true;
    refusal(
        empty.validate(&mut service, 1, None, &mut log),
        ErrorCode::InvalidEffort,
        "low",
    );
    let folder = |id: &str| {
        [crate::project::Folder {
            path: "/project".into(),
            identity: id.into(),
        }]
    };
    let probe = Probe::models("/project".into());
    let reader = super::super::probes::Reader::Lookup {
        peer: 3,
        refresh: false,
    };
    service.request_probe("acp", probe.clone(), Some(&folder("first")), reader);
    let mut replaced = CatalogChoice::new("acp", "/project", Some("neon"), None, None);
    let Poll::Ready(Err(outcome)) = replaced.validate(&mut service, 1, Some(&folder("second")), &mut log) else {
        panic!("the selection must fail before waiting for another folder's probe");
    };
    assert_eq!(outcome.reply.unwrap().refusal_code(), Some(&ErrorCode::ProjectError));
    assert_eq!(service.catalog.instance_mut("acp").take_readers(&probe).len(), 1);
    assert!(service.store.list_threads().unwrap().is_empty());
    drop(service);
    drop(log);
    std::fs::remove_dir_all(dir).unwrap();
}
