use super::InstanceCoordinator;
use crate::settings;
use crowbar_protocol::lever::{HarnessInstanceConfig, HarnessKind, expand_tilde_from};
use std::borrow::Cow;
use std::path::Path;

impl InstanceCoordinator {
    pub(in crate::service) fn discovery_instance_for_test<'a>(
        &self,
        instance: &'a HarnessInstanceConfig,
    ) -> Cow<'a, HarnessInstanceConfig> {
        store_instance(instance, self.store_home_for_test.as_deref())
    }
}

pub(in crate::service) fn store_instance<'a>(
    instance: &'a HarnessInstanceConfig,
    fixture_home: Option<&Path>,
) -> Cow<'a, HarnessInstanceConfig> {
    let Some(root) = fixture_home else {
        return Cow::Borrowed(instance);
    };
    let mut instance = instance.clone();
    let home = crate::harness::instance_home_dir(&instance, root);
    instance.env.insert("HOME".into(), home.display().to_string());
    instance.program = root.join("fake-harness").display().to_string();
    for dir in instance.config_dir.iter_mut().chain(&mut instance.watch_paths) {
        *dir = expand_tilde_from(dir, Some(home.as_os_str())).display().to_string();
    }
    if instance.kind == HarnessKind::OpenCode {
        instance.env.entry("OPENCODE_DB".into()).or_default();
        if instance.config_dir.as_deref().map(Path::new).is_none_or(|dir| {
            dir.as_os_str().is_empty()
                || dir == home.join(".config/opencode")
                || Some(dir) == settings::default_opencode_config_dir().as_deref()
        }) {
            instance.config_dir = None;
            instance.env.entry("XDG_DATA_HOME".into()).or_default();
        }
    }
    Cow::Owned(instance)
}

#[test]
fn only_fixture_values_can_choose_an_opencode_database_in_tests() {
    use crate::harness::HarnessFactory;

    let root = Path::new("/fixture/home");
    let mut instance = settings::builtin_opencode();
    instance.config_dir = Some("~/.config/opencode".into());
    assert!(!crate::factory::ProductionHarnessFactory.isolate_stores_for_test());
    assert!(matches!(store_instance(&instance, None), Cow::Borrowed(_)));

    for (key, value) in [
        ("OPENCODE_DB", "/fixture/db/opencode.db"),
        ("XDG_DATA_HOME", "/fixture/data"),
    ] {
        let isolated = store_instance(&instance, Some(root));
        assert_eq!(isolated.env[key], "");
        assert!(!instance.env.contains_key(key));
        instance.env.insert(key.into(), value.into());
        assert_eq!(store_instance(&instance, Some(root)).env[key], value);
    }
}

#[test]
fn fake_discovery_keeps_explicit_stores_and_avoids_programs_on_path() {
    let root = Path::new("/fixture/home");
    let mut instance = settings::builtin_opencode();
    instance.program = "opencode".into();
    instance.env.insert("HOME".into(), "/fixture/other".into());
    instance.config_dir = Some("~/custom".into());
    instance.watch_paths.push("~/sessions".into());
    let isolated = store_instance(&instance, Some(root));
    assert!(Path::new(&isolated.program).starts_with(root));
    assert_eq!(isolated.watch_paths, ["/fixture/other/sessions"]);
    assert_eq!(isolated.config_dir.as_deref(), Some("/fixture/other/custom"));
}
