//! A `crowbar` command of the test's, with one action of each kind: one that
//! only reads and one that changes, each as the person and as root. It logs
//! the thread each call was made for and the control group it ran in.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const FOUR_KINDS_DESCRIBE: &str = r#"{
  "schema_version": 1,
  "actions": [
    {
      "thing": "appearance",
      "act": "get",
      "summary": "Read appearance.",
      "description": "Read-only non-root action.",
      "mutates": false,
      "needs_root": false,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "appearance",
      "act": "set",
      "summary": "Change appearance.",
      "description": "Mutating non-root action.",
      "mutates": true,
      "needs_root": false,
      "input_schema": {
        "type": "object",
        "properties": { "theme": { "type": "string" } },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "snapshots",
      "act": "list",
      "summary": "List system snapshots.",
      "description": "Read-only root action.",
      "mutates": false,
      "needs_root": true,
      "input_schema": { "type": "object", "properties": {}, "additionalProperties": false },
      "output_schema": { "type": "object", "properties": {} }
    },
    {
      "thing": "software",
      "act": "install",
      "summary": "Install a package.",
      "description": "Mutating root action.",
      "mutates": true,
      "needs_root": true,
      "input_schema": {
        "type": "object",
        "properties": { "name": { "type": "string" } },
        "additionalProperties": false
      },
      "output_schema": { "type": "object", "properties": {} }
    }
  ]
}"#;

pub(crate) fn write_four_kind_crowbar(path: &Path, describe_env_log: &Path, call_log: &Path) {
    let tmp = path.with_extension("tmp");
    let script = format!(
        r#"#!/bin/sh
set -eu
if [ "$1" = "describe" ]; then
  printf '%s\n' "${{CROWBAR_THREAD_ID:-UNSET}}" >> "{desc_log}"
  cat <<'EOF'
{describe}
EOF
  exit 0
fi
THING="$1"
ACT="$2"
shift 2
INPUT=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --input)
      shift
      if [ "$1" = "-" ]; then
        INPUT=$(cat)
      else
        INPUT="$1"
      fi
      ;;
  esac
  shift || true
done
CG=$(sed -n 's/^0:://p' /proc/self/cgroup 2>/dev/null || true)
TID="${{CROWBAR_THREAD_ID:-UNSET}}"
MCP_LEAK="${{CROWBAR_MCP_SOCKET:-}}${{CROWBAR_MCP_AUTH:-}}${{CROWBAR_MCP_SESSION:-}}${{CROWBAR_MCP_META_SESSION_KEY:-}}"
printf '%s %s thread=%s cgroup=%s leak=%s\n' "$THING" "$ACT" "$TID" "$CG" "${{MCP_LEAK:-NONE}}" >> "{calls}"
printf '{{"action":"%s_%s","thread":"%s","cgroup":"%s","leak":"%s"}}\n' "$THING" "$ACT" "$TID" "$CG" "${{MCP_LEAK:-NONE}}"
"#,
        desc_log = describe_env_log.display(),
        calls = call_log.display(),
        describe = FOUR_KINDS_DESCRIBE
    );
    fs::write(&tmp, script).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&tmp, path).unwrap();
}
