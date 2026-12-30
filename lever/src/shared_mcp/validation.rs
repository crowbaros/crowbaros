// SPDX-License-Identifier: MIT

mod credentials;
mod launcher;
mod setting;

use super::{Result, Values};
use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use credentials::{private_arguments, private_field};
use crowbar_protocol::lever::{
    MAX_MCP_ARGUMENTS, MAX_MCP_SERVERS, MAX_MCP_VARIABLES, McpSetup, McpTarget, SharedMcpServer, check_base_url,
    is_valid_instance_id,
};
pub(super) use launcher::summary;
pub(super) use setting::{Setting, ordinary_scalar};
use std::collections::HashSet;
use std::path::Path;

const PRIVATE: &str = "Keep credentials out of names, commands and addresses. Use a variable or HTTP header.";
const MAX_SETUP_BYTES: usize = 16 * 1024;

pub(super) fn private(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("://")
        || credential_marker(&lower)
        || text.split_once(' ').is_some_and(|(scheme, value)| {
            scheme.eq_ignore_ascii_case("basic")
                && STANDARD_NO_PAD
                    .decode(value.trim().trim_end_matches('='))
                    .is_ok_and(|decoded| zeroize::Zeroizing::new(decoded).contains(&b':'))
        })
}

pub(super) fn complete_components(text: &str, value: &str) -> bool {
    let separator = |ch| matches!(ch, '-' | '_' | '.');
    text.match_indices(value).all(|(at, _)| {
        !super::matches_at(text, value, at)
            || (text[..at].chars().next_back().is_none_or(separator)
                && text[at + value.len()..].chars().next().is_none_or(separator))
    })
}

pub(super) fn toolset_header(key: &str, value: &str) -> bool {
    key.eq_ignore_ascii_case("X-MCP-Toolsets") && !private(value) && credentials::label(value)
}

fn private_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    credential_marker(&lower)
        || lower.contains("://")
        || path.split('/').any(|part| {
            part.split_once(['=', ':', ';'])
                .is_some_and(|(field, _)| private_field(field))
        })
}

fn known_key(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|part| {
            ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "eyjh"]
                .iter()
                .any(|marker| part.starts_with(marker))
        })
        || lower.contains("-----begin ")
}

fn opaque(part: &str) -> bool {
    part.len() >= 32 && part.bytes().any(|b| b.is_ascii_digit())
}

pub(crate) fn credential_marker(lower: &str) -> bool {
    known_key(lower) || lower.contains("bearer ") || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(opaque)
}

fn url_credentials(text: &str) -> bool {
    text.split("://").skip(1).any(|rest| {
        rest.split(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

fn token_limit(field: &str, value: &str) -> bool {
    (field.ends_with("tokens") || matches!(field, "token_limit" | "token-limit"))
        && !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn list_item(line: &str) -> Option<&str> {
    let (marker, item) = line.trim_start().split_once(char::is_whitespace)?;
    let numbered = marker
        .strip_suffix(['.', ')'])
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    (numbered || matches!(marker, "-" | "+" | "*")).then(|| item.trim_start())
}

fn credential_assignment(line: &str, following: Option<&str>) -> bool {
    line.match_indices(['=', ':']).any(|(at, separator)| {
        let label = line[..at].trim_end();
        let quotes = ['"', '\''];
        let plain = label.trim_matches(['"', '\'', '*', '_', '`']).trim();
        let field = plain
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            .next()
            .unwrap_or_default()
            .trim_start_matches(['-', '_']);
        if matches!(field, "key" | "header" | "headers") || !private_field(field) {
            return false;
        }
        let decoration = |c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`');
        let mut rest = line[at + 1..].trim_start_matches(decoration);
        if rest.is_empty() {
            rest = following.unwrap_or_default().trim_start_matches(decoration);
        }
        if rest.is_empty() || rest.starts_with('=') {
            return false;
        }
        let punctuation = |c: char| !c.is_ascii_alphanumeric();
        let mut words = rest.split_whitespace();
        let first = words.next().unwrap_or_default();
        let value = first.trim_matches(punctuation);
        if token_limit(field, value) {
            return false;
        }
        if separator == "=" || label.ends_with(quotes) || rest.starts_with(quotes) {
            return true;
        }
        let prose = plain != field;
        if prose && value.contains('/') && !value.bytes().any(|byte| byte.is_ascii_digit()) {
            return false;
        }
        let next = words.next().filter(|word| !word.starts_with('#'));
        if field.ends_with("authorization") {
            let suspect = next.is_some_and(|word| {
                let word = word.trim_matches(punctuation);
                let status = prose && word.len() == 3 && matches!(word.parse::<u16>(), Ok(100..=599));
                !status && looks_like_value(word)
            });
            if matches!(value, "basic" | "bearer" | "token" | "apikey" | "api-key" | "digest")
                || suspect
                || plain == field && words.next().is_none() && !rest.ends_with(['.', '!', '?'])
            {
                return true;
            }
        }
        let api_key = field.ends_with("api-key") || field.ends_with("api_key") || field.ends_with("apikey");
        let single = next.is_none() || first.contains('`');
        looks_like_value(value)
            || single
                && (api_key || !prose && matches!(field, "password" | "passwd" | "passphrase" | "secret" | "token"))
    })
}

fn looks_like_value(value: &str) -> bool {
    value.len() >= 16 || value.bytes().any(|b| b.is_ascii_digit())
}

pub(crate) fn credential_in_prose(lower: &str) -> bool {
    if known_key(lower) || url_credentials(lower) {
        return true;
    }
    let mut lines = lower.lines().peekable();
    while let Some(line) = lines.next() {
        let line = list_item(line).unwrap_or(line).trim();
        let following = lines
            .peek()
            .copied()
            .filter(|next| !next.trim().is_empty() && list_item(next).is_none() && !next.trim_start().starts_with('#'));
        let indented = following.filter(|next| next.starts_with(char::is_whitespace));
        if credential_assignment(line, indented) || credential_words(line, following) {
            return true;
        }
    }
    false
}

fn credential_words(line: &str, following: Option<&str>) -> bool {
    let mut previous = "";
    let mut after_bearer_token = false;
    let wrapped = following.filter(|_| !line.ends_with(['.', '!', '?']));
    let values = std::iter::once(line)
        .chain(wrapped)
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || matches!(c, ':' | '=')));
    for value in values {
        let value = value.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if value.is_empty() {
            continue;
        }
        if (previous == "bearer" || after_bearer_token) && looks_like_value(value) {
            return true;
        }
        after_bearer_token = previous == "bearer" && matches!(value, "token" | "tokens");
        for word in value
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            if opaque(word) && (!crowbar_protocol::lever::is_definition_revision(word) || private_field(previous)) {
                return true;
            }
            previous = word;
        }
    }
    false
}

pub(super) fn validate_setup(setup: &McpSetup) -> Result<()> {
    if !is_valid_instance_id(&setup.name) {
        return Err("Use 1–64 letters, digits, underscores or hyphens. Start with a letter or digit.");
    }
    if private(&setup.name) {
        return Err(PRIVATE);
    }
    if setup.variables.len() > MAX_MCP_VARIABLES || setup.variables.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err("Use at most 32 different variables in name order.");
    }
    if setup.excluded.iter().any(|id| !is_valid_instance_id(id)) {
        return Err("Choose a harness from the list.");
    }
    if serde_json::to_vec(setup).map_or(true, |v| v.len() > MAX_SETUP_BYTES) {
        return Err("Shorten the server settings to 16 KiB or less.");
    }
    for key in &setup.variables {
        if credential_marker(&key.to_ascii_lowercase()) {
            return Err(PRIVATE);
        }
        if key.is_empty()
            || key.len() > 128
            || !key.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b == b'_' || (b == b'-' && matches!(setup.target, McpTarget::Http { .. }))
            })
        {
            return Err(
                "Check the variable or header name. Use letters, digits and underscores, or hyphens in headers.",
            );
        }
    }
    match &setup.target {
        McpTarget::Command { program, args } => {
            if program.is_empty()
                || program.starts_with('-')
                || program.trim() != program
                || (program.contains('/') && !Path::new(program).is_absolute() && !program.starts_with("~/"))
                || (!program.contains('/') && program.contains(char::is_whitespace))
            {
                return Err("Enter an executable name or an absolute path. Put arguments after the program.");
            }
            if args.len() > MAX_MCP_ARGUMENTS
                || std::iter::once(program)
                    .chain(args)
                    .any(|s| s.chars().any(char::is_control))
            {
                return Err("Use up to 64 arguments without control characters.");
            }
            if private(program) || private_arguments(args) {
                return Err(PRIVATE);
            }
            if setup
                .variables
                .iter()
                .any(|key| key.starts_with("CROWBAR_") || key.starts_with(|c: char| c.is_ascii_digit()))
            {
                return Err("Choose a variable that does not start with a digit or CROWBAR_.");
            }
        }
        McpTarget::Http { address } => {
            let checked = check_base_url(address)
                .map_err(|_| "Enter an HTTPS address without credentials, a query or a fragment.")?;
            if checked.is_insecure() {
                return Err("Use HTTPS for a remote server. HTTP is available only on this machine.");
            }
            if credential_marker(&checked.host.to_ascii_lowercase()) || private_path(checked.path) {
                return Err(PRIVATE);
            }
            let mut names = HashSet::new();
            for key in &setup.variables {
                let name = key.to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "host"
                        | "content-length"
                        | "content-type"
                        | "transfer-encoding"
                        | "connection"
                        | "proxy-authorization"
                        | "accept"
                        | "mcp-session-id"
                        | "mcp-protocol-version"
                ) || !names.insert(name)
                {
                    return Err("Use each header once. Lever supplies the connection and MCP headers.");
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate_values(setup: &McpSetup, values: &Values) -> Result<()> {
    if !setup.variables.iter().eq(values.keys()) {
        return Err("Enter a value for each variable or header.");
    }
    for (key, value) in values {
        let setting = if matches!(setup.target, McpTarget::Command { .. }) {
            Setting::classify(key, value.as_str())
        } else {
            None
        };
        for secret in super::credential_parts(key, value.as_str()) {
            let exposed = |field: &String| super::exposes(field, secret);
            let known_name = match setting {
                Some(Setting::Name) => setup.name == secret,
                Some(Setting::Service) => complete_components(&setup.name, secret),
                _ => false,
            };
            if (exposed(&setup.name) && !known_name)
                || setup.variables.iter().any(exposed)
                || match &setup.target {
                    McpTarget::Http { address } => exposed(address),
                    McpTarget::Command { program, args } => {
                        exposed(program)
                            || args.iter().enumerate().any(|(i, arg)| {
                                exposed(arg) && !setting.is_some_and(|kind| kind.permits(secret, program, args, i))
                            })
                    }
                }
            {
                return Err(PRIVATE);
            }
        }
    }
    if values.values().any(|value| {
        let text = value.as_str();
        text.len() > 8192
            || text.contains('\0')
            || (matches!(setup.target, McpTarget::Http { .. })
                && !text.bytes().all(|b| b.is_ascii_graphic() || b == b' '))
    }) || values.values().map(|v| v.as_str().len()).sum::<usize>() > 64 * 1024
    {
        return Err("Use values up to 8 KiB each and 64 KiB total. Keep headers on one line.");
    }
    Ok(())
}

pub(crate) fn validate_servers(servers: &[SharedMcpServer]) -> Result<()> {
    if servers.len() > MAX_MCP_SERVERS {
        return Err("Keep up to 64 shared MCP servers.");
    }
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for server in servers {
        validate_setup(&server.setup)?;
        if !names.insert(server.setup.name.to_ascii_lowercase()) {
            return Err("A shared server already has this name. Use another name or edit the saved server.");
        }
        if !ids.insert(&server.id)
            || server.id.len() != 12
            || server.revision.len() != 32
            || !server
                .id
                .bytes()
                .chain(server.revision.bytes())
                .all(|b| b.is_ascii_hexdigit())
        {
            return Err("Check the server identifier and revision.");
        }
    }
    Ok(())
}
