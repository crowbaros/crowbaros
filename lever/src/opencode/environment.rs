/// A variable as a harness of the instance has it: the last its
/// environment names, or else Lever's own.
pub(super) fn configured_var(env: &[(String, String)], key: &str) -> Option<String> {
    env.iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(key).ok())
}

/// A variable from the harness's environment, over Lever's own, when it is
/// not empty.
pub(super) fn env_var(env: &[(String, String)], key: &str) -> Option<String> {
    configured_var(env, key).filter(|v| !v.is_empty())
}
