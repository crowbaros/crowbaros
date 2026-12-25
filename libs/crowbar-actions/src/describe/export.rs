// SPDX-License-Identifier: MIT

use super::{ActionDescriptor, ActionId, theme};
use crowbar_theme::MAX_CREDITS;
use serde_json::json;

pub(super) fn describe(id: ActionId) -> ActionDescriptor {
    let path = json!({"type":"string","pattern":"^/"});
    let author = json!({"type":"string","minLength":1,"maxLength":128});
    let license = json!({"type":"string","enum":["CC-BY-4.0","CC0-1.0"]});
    let slug = json!({"type":"string","minLength":1,"maxLength":64,"pattern":"^[a-z0-9]([a-z0-9-]*[a-z0-9])?$"});
    let ids = json!({"type":"array","maxItems":16,"items":slug});
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let source = json!({"oneOf":[
        {"type":"object","additionalProperties":false,"required":["theme","expected_version","author","license"],
            "properties":{"theme":super::theme_id_schema(),"expected_version":theme::version(),"author":author,"license":license}},
        {"type":"object","additionalProperties":false,"required":["bundle"],
            "properties":{"bundle":path,"parents":{"type":"array","maxItems":7,"items":path},"include":ids}},
        {"type":"object","additionalProperties":false,"required":["bundle","author","license"],
            "properties":{"bundle":path,"author":author,"license":license}}
    ]});
    let metadata = json!({"type":"object","additionalProperties":false,"required":["license"],
        "properties":{"author":author,"credits":{"type":"string","minLength":1,"maxLength":MAX_CREDITS},"license":{"type":"string"}}});
    let selection = json!({"type":"object","additionalProperties":false,"required":["variant","wallpapers","original","default"],
        "properties":{"variant":slug,"wallpapers":ids,"original":{"type":["string","null"]},"default":{"type":["string","null"]}}});
    let art = json!({"type":"object","additionalProperties":false,"required":["id","file","bytes","attribution"],
        "properties":{"id":slug,"file":{"type":"string"},"bytes":{"type":"integer","minimum":1},"attribution":metadata}});
    let exclusion = json!({"type":"object","additionalProperties":false,"required":["item","reason"],
        "properties":{"item":{"type":"string"},"reason":{"type":"string"}}});
    ActionDescriptor {
        thing:id.thing().into(),
        act:id.act().into(),
        summary:"Review or export a self-contained v2 theme to a new folder.".into(),
        description:"Without confirm, review credits, exclusions and default wallpapers without writing. Supply exact local parents nearest first. For v2, include only named wallpapers you have permission to redistribute. For a theme of the library or v1, give public author and terms. The wallpapers of a library theme stay private. Repeat the same arguments with the review code as confirm to publish a verified copy. No installation or desktop changes.".into(),
        mutates:true,
        needs_root:false,
        input_schema:json!({"type":"object","required":["source","destination"],"additionalProperties":false,
            "properties":{"source":source,"destination":path,"confirm":hash}}),
        output_schema:json!({"type":"object","required":["id","name","version","default_variant","attribution","variants","included","notices","excluded","review","written"],"additionalProperties":false,
            "properties":{"id":slug,"name":author,"version":{"type":"string"},"default_variant":slug,
            "attribution":metadata,"variants":{"type":"array","maxItems":16,"items":selection},
            "notices":{"type":"array","items":{"type":"string"}},
            "included":{"type":"array","maxItems":16,"items":art},"excluded":{"type":"array","maxItems":96,"items":exclusion},
            "review":hash,"written":{"type":"boolean"}}}),
    }
}
