// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::system_copy::{ID_PATTERN, MAX_SECONDS, MAX_WORDS};
use crowbar_ipc::root_helper::MAX_APPLIED_FILES;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Create,
    List,
    Run,
    Changes,
    Discard,
    Apply,
    Undo,
    Applied,
}

const RECORD_PATTERN: &str = "^a-[0-9a-z]{8}$";

fn id_property() -> Value {
    json!({"type":"string","pattern":ID_PATTERN,"description":"A system copy's ID from system-copy create or list."})
}

fn one_copy() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id"],
        "properties":{"id":id_property()}
    })
}

fn count(description: &str) -> Value {
    json!({"type":"integer","minimum":0,"description":description})
}

fn file(when: &str) -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["mode","text"],
        "description":format!("The whole file {when}. It is left out when there was none or it cannot be applied."),
        "properties":{
            "mode":{"type":"string","description":"Its permissions in octal, as 0644."},
            "text":{"type":"string"}
        }
    })
}

fn created() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id","holds","left_out"],
        "properties":{
            "id":{"type":"string"},
            "holds":count("Files, folders and links in the copy."),
            "left_out":{
                "type":"object","additionalProperties":false,
                "required":["unreadable","mounted","special","not_shared"],
                "description":"What the system has and the copy does not, beside home folders, logs and caches.",
                "properties":{
                    "unreadable":count("What this account cannot read, such as password hashes."),
                    "mounted":count("What another file system is mounted on."),
                    "special":count("Sockets, pipes, devices and what is nested too deep."),
                    "not_shared":count("Files whose disk blocks cannot be shared.")
                }
            }
        }
    })
}

fn list() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["copies"],
        "properties":{"copies":{"type":"array","items":{
            "type":"object","additionalProperties":false,"required":["id","in_use"],
            "properties":{
                "id":{"type":"string"},
                "created":{"type":"string","description":"When it was made, in UTC."},
                "thread":{"type":"string","description":"The thread that made it. It is left out for the person's own."},
                "delegated":{"type":"boolean","description":"Applying files from this experiment always needs the person’s own approval."},
                "in_use":{"type":"boolean","description":"Whether another action is using it now."}
            }
        }},
        "unfinished":{
            "type":"array","items":{"type":"string"},
            "description":"IDs of what a create or discard that was cut short left. The next one clears it. Discard an ID that stays to learn why. It is left out when there is none."
        }}
    })
}

fn run_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id","argv"],
        "properties":{
            "id":id_property(),
            "argv":{
                "type":"array","minItems":1,"maxItems":MAX_WORDS,"items":{"type":"string"},
                "description":"The program and its arguments, one string each. It is no shell string. Name a shell to use one."
            },
            "cwd":{"type":"string","pattern":"^/","description":"The folder in the copy to run it in. It is / when left out."},
            "timeout_seconds":{"type":"integer","minimum":1,"maximum":MAX_SECONDS,"description":"When to end it. It is 120 when left out."}
        }
    })
}

fn ran() -> Value {
    json!({
        "type":"object","additionalProperties":false,
        "required":["ending","stdout","stderr","stdout_left_out","stderr_left_out"],
        "properties":{
            "ending":{"type":"string","enum":["exited","timed_out"]},
            "exit_status":{"type":"integer","description":"The command's own. It is 128 and the signal's number when a signal ended it, and left out when it timed out."},
            "stdout":{"type":"string"},
            "stderr":{"type":"string"},
            "stdout_left_out":count("Bytes missing from the start of stdout."),
            "stderr_left_out":count("Bytes missing from the start of stderr.")
        }
    })
}

fn changes_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id"],
        "properties":{
            "id":id_property(),
            "from":count("Where to start, from an earlier answer's next.")
        }
    })
}

fn changes() -> Value {
    json!({
        "type":"object","additionalProperties":false,
        "required":["digest","can_be_applied","cannot_be_applied","changes"],
        "properties":{
            "digest":{"type":"string","description":"SHA-256 of every change that could be applied, on this page or not."},
            "can_be_applied":count("Changes that could be applied, on every page."),
            "cannot_be_applied":count("Changes that could not, on every page."),
            "changes":{"type":"array","items":{
                "type":"object","additionalProperties":false,"required":["path","change"],
                "properties":{
                    "path":{"type":"string"},
                    "change":{"type":"string","enum":["added","changed","removed"]},
                    "before":file("when the copy was made"),
                    "after":file("now"),
                    "reason":{"type":"string","description":"Why it cannot be applied. It is left out when it can."},
                    "holds":count("Paths in a folder that was added or removed.")
                }
            }},
            "next":count("Where the next page starts. It is left out on the last.")
        }
    })
}

fn paths(description: &str) -> Value {
    json!({"type":"array","items":{"type":"string"},"description":description})
}

fn apply_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["id","paths","digest"],
        "properties":{
            "id":id_property(),
            "paths":{
                "type":"array","minItems":1,"maxItems":MAX_APPLIED_FILES,"items":{"type":"string"},
                "description":"The files to change on the real system, as system-copy changes names them. Each must be one that can be applied."
            },
            "digest":{"type":"string","description":"The digest from system-copy changes. If the copy changed since, nothing is asked for."}
        }
    })
}

fn undo_input() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["record"],
        "properties":{"record":{"type":"string","pattern":RECORD_PATTERN,"description":"The record that system-copy apply gave or system-copy applied lists."}}
    })
}

fn changed() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["record","changed"],
        "properties":{
            "record":{"type":"string","description":"What system-copy undo takes to go back."},
            "changed":paths("Files changed on the real system."),
            "left":paths("Files an undo left alone, since something else changed them. It is left out when there are none.")
        }
    })
}

fn applied() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["records"],
        "properties":{"records":{"type":"array","description":"The newest first.","items":{
            "type":"object","additionalProperties":false,"required":["record","created","state","files"],
            "properties":{
                "record":{"type":"string"},
                "created":{"type":"string","description":"When it began, in UTC."},
                "thread":{"type":"string","description":"The thread that asked. It is left out for the person's own."},
                "undoes":{"type":"string","description":"The record it undid. It is left out when it is no undo."},
                "state":{
                    "type":"string","enum":["applying","applied","partial","not_applied","undone"],
                    "description":"What took effect as a whole. partial says that some files were changed and others were not."
                },
                "files":{"type":"array","items":{
                    "type":"object","additionalProperties":false,"required":["path","state"],
                    "properties":{
                        "path":{"type":"string"},
                        "state":{"type":"string","enum":["waiting","applied","not_applied","undone","changed_since"]}
                    }
                }}
            }
        }}}
    })
}

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Create => (
            "Make a disposable copy of the system, to act as root in with no ask and no effect on the real one.",
            "The copy shares its disk blocks with the system, so it takes seconds and little room. It leaves out home folders, logs, running services and what this account cannot read. It never falls back to a full copy: a disk that cannot share blocks is refused. A thread may have two and use only its own. Discard each when done.",
            true,
            json!({
                "type":"object","additionalProperties":false,
                "properties":{"delegated":{"type":"boolean","description":"For a delegated experiment. Applying files always needs the person’s own approval."}}
            }),
            created(),
        ),
        Action::List => (
            "List the system copies you may use.",
            "A thread sees the copies it made. The person sees every one.",
            false,
            empty_input_schema(),
            list(),
        ),
        Action::Run => (
            "Run a command as root inside a system copy. It has no network and cannot change the real system.",
            "The command is root of the copy alone and changes only the copy's files, which stay for the next command. /home, /root, /run and /tmp start empty each time. There is no network, service, desktop or hardware. When the command ends or is stopped, so does all it started. An error says that nothing ran, unless it says the command was stopped or ended unexpectedly. A command that failed is an answer with its exit_status.",
            true,
            run_input(),
            ran(),
        ),
        Action::Changes => (
            "List what changed in a system copy, with both sides of each file that could be applied to the real system.",
            "Compare the copy with the system as it was when the copy was made. Plain text files under /etc come with their whole text before and after. Every other change comes with the reason it cannot be applied. This applies nothing.",
            false,
            changes_input(),
            changes(),
        ),
        Action::Discard => (
            "Delete a system copy and everything done in it.",
            "The real system stays as it is. This also clears what an interrupted create or discard left.",
            true,
            one_copy(),
            one_copy(),
        ),
        Action::Apply => (
            "Bring chosen changes from a system copy to the real system, after the person sees every changed line.",
            "Give the paths and the digest from system-copy changes. The person is shown each file, its permissions when they change and every line that goes or comes, and one yes covers them all. The files change right after the yes, one after another. If any real file is not what the copy began with, nothing changes. A program that already runs may need a restart to read a file again. An ask shows 120 changed lines at most, so choose fewer files for more.",
            true,
            apply_input(),
            changed(),
        ),
        Action::Undo => (
            "Take back what system-copy apply changed on the real system.",
            "Each file that is still as it was applied goes back to what it held before, behind an ask like that of apply. A file something else changed since is named and left alone. What a running program did with a file is not taken back.",
            true,
            undo_input(),
            changed(),
        ),
        Action::Applied => (
            "List what system-copy apply and undo changed on the real system, and what was cut short.",
            "Each record says which of its files took effect, also after a crash. Give its record to system-copy undo.",
            false,
            empty_input_schema(),
            applied(),
        ),
    };
    let needs_root = matches!(action, Action::Apply | Action::Undo | Action::Applied);
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates,
        needs_root,
        input_schema,
        output_schema,
    }
}
