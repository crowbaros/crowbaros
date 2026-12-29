// SPDX-License-Identifier: MIT

use super::{Result, Values};
use crowbar_protocol::lever::{
    MAX_MCP_ARGUMENTS, MAX_MCP_SERVERS, MAX_MCP_VARIABLES, McpSetup, McpTarget, SharedMcpServer, check_base_url,
    is_valid_instance_id,
};
use std::collections::HashSet;
use std::path::Path;

const PRIVATE: &str = "Keep credentials out of names, commands and addresses. Use a variable or HTTP header.";
const MAX_SETUP_BYTES: usize = 16 * 1024;

pub(super) fn private(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let field = text
        .trim_start_matches('-')
        .split(['=', ':', ' '])
        .next()
        .unwrap_or_default();
    private_field(field)
        || (lower.starts_with('-') && field.eq_ignore_ascii_case("key"))
        || lower.contains("://")
        || credential_marker(&lower)
}

fn private_field(field: &str) -> bool {
    let mut normalized = String::with_capacity(field.len());
    let mut previous = false;
    for ch in field.chars() {
        if ch == '_' || (ch.is_ascii_uppercase() && previous) {
            normalized.push('-');
        }
        if ch != '_' {
            normalized.push(ch.to_ascii_lowercase());
        }
        previous = ch.is_ascii_lowercase() || ch.is_ascii_digit();
    }
    let words: Vec<_> = normalized.split('-').collect();
    field.eq_ignore_ascii_case("pat")
        || words.iter().any(|word| {
            matches!(
                *word,
                "authorization"
                    | "auth"
                    | "header"
                    | "headers"
                    | "cookie"
                    | "password"
                    | "passwd"
                    | "secret"
                    | "token"
                    | "apikey"
                    | "credential"
                    | "credentials"
                    | "pat"
                    | "bearer"
                    | "accesskey"
                    | "privatekey"
            )
        })
        || words
            .windows(2)
            .any(|pair| matches!(pair, ["api" | "access" | "private" | "client", "key"]))
        || [
            "accesstoken",
            "githubtoken",
            "clientsecret",
            "authtoken",
            "refreshtoken",
            "bearertoken",
        ]
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
}

pub(super) fn sensitive_variable(key: &str, value: &str) -> bool {
    private_field(key)
        || key.split(['-', '_']).any(|part| part.eq_ignore_ascii_case("key"))
        || credential_marker(&value.to_ascii_lowercase())
}

fn private_arguments(args: &[String]) -> bool {
    args.iter().any(|arg| {
        private(arg)
            || arg.starts_with("-H")
            || ((arg.starts_with("-u") || arg.starts_with("--user=")) && arg.contains(':'))
            || arg
                .split_once('=')
                .is_some_and(|(_, value)| value.starts_with("-H") || private(value))
    }) || args
        .windows(2)
        .any(|pair| matches!(pair[0].as_str(), "-u" | "--user") && pair[1].contains(':'))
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

fn credential_marker(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|part| {
            ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "eyjh"]
                .iter()
                .any(|marker| part.starts_with(marker))
        })
        || lower.contains("-----begin ")
        || lower.contains("bearer ")
        || lower.contains("basic ")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 32 && part.bytes().any(|b| b.is_ascii_digit()))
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

fn public_argument(key: &str, value: &str, program: &str, args: &[String], index: usize) -> bool {
    let arg = &args[index];
    match (key, value) {
        ("MCP_TRANSPORT", "stdio") => arg == "stdio" && index > 0 && args[index - 1] == "--transport",
        ("DEBUG", "0" | "1") => {
            Path::new(program).file_name().is_some_and(|name| name == "npx")
                && args[..index].iter().all(|arg| matches!(arg.as_str(), "-y" | "--yes"))
                && arg.rsplit_once('@').is_some_and(|(package, version)| {
                    version == value
                        && package.starts_with(|c: char| c.is_ascii_lowercase())
                        && package
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || matches!(b, b'-' | b'_'))
                })
        }
        _ => false,
    }
}

pub(super) fn validate_values(setup: &McpSetup, values: &Values) -> Result<()> {
    if !setup.variables.iter().eq(values.keys()) {
        return Err("Enter a value for each variable or header.");
    }
    for (key, value) in values {
        for secret in super::credential_parts(key, value.as_str()) {
            let exposed = |field: &String| super::exposes(field, secret);
            if exposed(&setup.name)
                || setup.variables.iter().any(exposed)
                || match &setup.target {
                    McpTarget::Http { address } => exposed(address),
                    McpTarget::Command { program, args } => {
                        exposed(program)
                            || args
                                .iter()
                                .enumerate()
                                .any(|(i, arg)| exposed(arg) && !public_argument(key, value.as_str(), program, args, i))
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
