// SPDX-License-Identifier: MIT

use crowbar_theme::icons::{FolderColor, Treatment};
use serde_json::{Value, json};

fn treatment() -> Value {
    json!({"type":"string","enum":Treatment::ALL})
}

fn folder() -> Value {
    json!({"type":"string","enum":FolderColor::ALL})
}

pub(super) fn edits() -> Value {
    json!({
        "type":"object","additionalProperties":false,"minProperties":1,
        "description":"Clear local choices with reset, then set the treatment or folder color. Lock both across themes. Local edits leave the lock alone unless lock is supplied.",
        "properties":{
            "treatment":treatment(),"folder":folder(),
            "lock":{"type":"boolean"},"reset":{"type":"string","enum":["treatment","folder","both"]}
        }
    })
}

pub(super) fn resolved(values: Value, studio: bool) -> Value {
    let sources = ["default", "adjustment", "locked"];
    let mut displayed = sources.to_vec();
    if studio {
        displayed.push("studio");
    }
    json!({
        "type":"object","additionalProperties":false,"required":["value","choice","source","choice_source"],
        "properties":{
            "choice":values,"value":values,"source":{"enum":displayed},"choice_source":{"enum":sources}
        }
    })
}

pub(super) fn adjustment() -> Value {
    let optional = |values: Value| json!({"anyOf":[values,{"type":"null"}]});
    json!({
        "type":"object","additionalProperties":false,"required":["treatment","folder"],
        "properties":{"treatment":optional(treatment()),"folder":optional(folder())}
    })
}

pub(super) fn lock() -> Value {
    json!({
        "type":["object","null"],"additionalProperties":false,"required":["treatment","folder"],
        "properties":{"treatment":treatment(),"folder":folder()}
    })
}

pub(super) fn stored() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["adjustment","locked"],
        "properties":{"adjustment":adjustment(),"locked":lock()}
    })
}

pub(super) fn choices() -> Value {
    json!({
        "type":"object","additionalProperties":false,"required":["treatment","folder","adjustment"],
        "properties":{"treatment":resolved(treatment(), false),"folder":resolved(folder(), true),"adjustment":adjustment()}
    })
}
