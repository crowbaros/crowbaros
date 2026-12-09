//! Zero-subprocess sign-in detection and version floor for OpenCode.

use super::discoverer::{data_dir, database_path};
use super::permissions::person_settings;
use rusqlite::{Connection, OpenFlags};

/// Oldest OpenCode version Lever supports.
pub(crate) const MIN_OPENCODE_VERSION: (u64, u64, u64) = (2, 0, 0);

/// Provider API key environment variables recognized by OpenCode.
pub(crate) const OPENCODE_API_KEY_VARS: &[&str] = &[
    "OPENCODE_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_GENERATIVE_AI_API_KEY",
    "XAI_API_KEY",
    "MISTRAL_API_KEY",
    "GROQ_API_KEY",
    "DEEPSEEK_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_BEARER_TOKEN_BEDROCK",
];

/// Checks whether an OpenCode instance has any configured sign-in or provider
/// without starting OpenCode or creating its database.
///
/// Returns `Some(signed_in_as)` when signed in / configured, or `None` when
/// not signed in.
pub(crate) fn detect_opencode_signin(env: &[(String, String)], sensitive_env_set: &[String]) -> Option<Option<String>> {
    if let Some(db_path) = database_path(env)
        && db_path.is_file()
        && let Ok(conn) = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    {
        if let Ok(mut stmt) = conn.prepare("SELECT email FROM account WHERE email IS NOT NULL AND email <> '' LIMIT 1")
            && let Ok(email) = stmt.query_row([], |r| r.get::<_, String>(0))
        {
            return Some(Some(email));
        }
        for table in ["credential", "account"] {
            let query = format!("SELECT 1 FROM {table} LIMIT 1");
            if let Ok(mut stmt) = conn.prepare(&query)
                && stmt.query_row([], |r| r.get::<_, i64>(0)).is_ok()
            {
                return Some(None);
            }
        }
    }

    if let Some(data_dir) = data_dir(env) {
        let auth_json = data_dir.join("auth.json");
        if let Ok(raw) = std::fs::read_to_string(&auth_json)
            && let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&raw)
            && !map.is_empty()
        {
            return Some(None);
        }
    }

    let docs = person_settings(env, None);
    for doc in &docs {
        if let Some(serde_json::Value::Object(providers)) = doc.get("provider")
            && !providers.is_empty()
        {
            return Some(None);
        }
    }

    for &key in OPENCODE_API_KEY_VARS {
        if sensitive_env_set.iter().any(|k| k == key) {
            return Some(None);
        }
        let found = env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| !v.trim().is_empty())
            .unwrap_or_else(|| std::env::var(key).is_ok_and(|v| !v.trim().is_empty()));
        if found {
            return Some(None);
        }
    }

    None
}
