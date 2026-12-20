// SPDX-License-Identifier: MIT
use super::{ActionDescriptor, ActionId};
use serde_json::{Value, json};

pub fn viewer_usage(id: ActionId) -> &'static str {
    match id {
        ActionId::ViewerInfo => "<path>",
        ActionId::ViewerFrame => "<media> --at <time> -o <out.png>",
        ActionId::ViewerPage => "<pdf> --page <n> [--dpi <d>] [--region x,y,w,h] -o <out.png>",
        ActionId::ViewerText => "<pdf> [--page <n> | --search <query>]",
        ActionId::ViewerOpen => "<paths...> [--page <n> | --at <time>] [--for agent|person]",
        ActionId::ViewerCompare => {
            "<paths...> [--mode side-by-side|swipe|onion|grid] [--thread <id>] [--for agent|person]"
        }
        ActionId::ViewerJump => "<window> (--page <n> [--highlight <rect|query>] | --at <time>)",
        _ => "",
    }
}

pub(super) fn describe(id: ActionId) -> ActionDescriptor {
    let path = json!({"type":"string","pattern":"^/","maxLength":4096,"description":"Absolute local path."});
    let output = json!({"type":"string","pattern":"^/","maxLength":4096,"description":"New absolute PNG path. Existing files are never replaced."});
    let page = json!({"type":"integer","minimum":1,"maximum":2000,"description":"One-based PDF page."});
    let at = json!({"type":"string","minLength":1,"maxLength":24,"description":"Seconds or [HH:]MM:SS, up to six decimal places."});
    let query = json!({"type":"string","minLength":1,"maxLength":512});
    let target = json!({"type":"string","enum":["agent","person"],"description":"Defaults to the caller's workspace. A thread targeting the person offers a quiet Inspect in Viewer card."});
    let mut paths = json!({"type":"array","minItems":1,"maxItems":crate::apps::MAX_START_ARGS,"items":path});
    let png = json!({"type":"object","required":["kind","output","width","height"],"properties":{"kind":{"const":"png"},"output":output,"width":{"type":"integer"},"height":{"type":"integer"}}});
    let surface = json!({"type":"object","required":["status"],"properties":{"status":{"enum":["started","jumped","offered"]},"inspect":{"type":"object"},"target":{"enum":["agent","person"]},"window":{"type":"string"}}});
    let (summary, detail, required, properties, answer) = match id {
        ActionId::ViewerInfo => (
            "Inspect an image, PDF or media file without a display.",
            "Read image dimensions, animation and EXIF, PDF metadata and outline, or media streams, chapters and timing.",
            json!(["path"]),
            json!({"path":path}),
            json!({"type":"object","required":["kind"],"properties":{"kind":{"enum":["image","pdf","media"]},"pages":{"type":"integer"},"metadata":{"type":"object"},"width":{"type":"integer"},"height":{"type":"integer"},"animated":{"type":"boolean"},"outline":{"type":"array"},"streams":{"type":"array"},"chapters":{"type":"array"},"duration_ms":{"type":["integer","null"]},"resume_ms":{"type":["integer","null"]}}}),
        ),
        ActionId::ViewerFrame => (
            "Save a video frame to a new PNG.",
            "Give seconds or [HH:]MM:SS with optional fractional seconds.",
            json!(["path", "at", "output"]),
            json!({"path":path,"at":at,"output":output}),
            png,
        ),
        ActionId::ViewerPage => (
            "Render a PDF page or crop to a new PNG.",
            "Pages start at 1. DPI defaults to 144 (36–432). Regions are x,y,width,height in pixels from the rendered top left.",
            json!(["path", "page", "output"]),
            json!({"path":path,"page":page,"output":output,"dpi":{"type":"integer","minimum":36,"maximum":432},"region":{"type":"array","items":{"type":"integer","minimum":0,"maximum":16384},"minItems":4,"maxItems":4,"description":"x,y,width,height in rendered pixels from top left."}}),
            png,
        ),
        ActionId::ViewerText => (
            "Read PDF text or search across pages with layout boxes.",
            "Choose one page, all pages by default, or a search. Bounds are x,y,width,height in PDF points from the displayed top left.",
            json!(["path"]),
            json!({"path":path,"page":page,"search":query}),
            json!({"type":"object","required":["kind"],"properties":{"kind":{"enum":["text","search"]},"pages":{"type":"array"},"matches":{"type":"array"}}}),
        ),
        ActionId::ViewerOpen => (
            "Open files in Viewer or offer them for inspection.",
            "Open files in order or one folder. Choose a PDF page or a media time. A thread can offer the person a card with --for person.",
            json!(["paths"]),
            json!({"paths":paths,"page":page,"at":at,"for":target}),
            surface,
        ),
        ActionId::ViewerCompare => {
            paths["minItems"] = Value::from(2);
            paths["maxItems"] = Value::from(crate::viewer::MAX_VARIANTS);
            (
                "Compare visuals in Viewer or offer a comparison.",
                "Use two files for side-by-side (default), swipe or onion. Use grid for more. A thread can offer the person a card with --for person.",
                json!(["paths"]),
                json!({"paths":paths,"mode":{"type":"string","enum":["side-by-side","swipe","onion","grid"]},"thread":{"type":"string","minLength":1,"description":"Quote destination. An Agent can only name its own thread."},"for":target}),
                surface,
            )
        }
        ActionId::ViewerJump => (
            "Jump to a cited Viewer page or media time. A person's window gets a card from a thread.",
            "Choose a PDF page with optional highlight (query or x,y,width,height in points), or a media time.",
            json!(["window"]),
            json!({"window":{"type":"string","pattern":crate::windows::WINDOW_ID_PATTERN},"page":page,"at":at,"highlight":query}),
            surface,
        ),
        _ => unreachable!(),
    };
    ActionDescriptor {
        thing: id.thing().into(),
        act: id.act().into(),
        summary: summary.into(),
        description: detail.into(),
        mutates: !matches!(id, ActionId::ViewerInfo | ActionId::ViewerText),
        needs_root: false,
        input_schema: json!({"type":"object","additionalProperties":false,"required":required,"properties":properties}),
        output_schema: answer,
    }
}
