// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, empty_input_schema};
use crate::system_copy::{ID_PATTERN, MAX_SECONDS, MAX_WORDS};
use serde_json::{Value, json};

pub(super) enum Action {
    Create,
    List,
    Run,
    Changes,
    Discard,
}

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

pub(super) fn describe(id: ActionId, action: Action) -> ActionDescriptor {
    let (summary, description, mutates, input_schema, output_schema) = match action {
        Action::Create => (
            "Make a disposable copy of the system, to act as root in with no ask and no effect on the real one.",
            "The copy shares its disk blocks with the system, so it takes seconds and little room. It leaves out home folders, logs, running services and what this account cannot read. It never falls back to a full copy: a disk that cannot share blocks is refused. A thread may have two and use only its own. Discard each when done.",
            true,
            empty_input_schema(),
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
    };
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: description.into(),
        mutates,
        needs_root: false,
        input_schema,
        output_schema,
    }
}
