// SPDX-License-Identifier: MIT

use super::{Layout, Palette, Window, px};
use crate::agent::transport::SavedAction;
use gpui::TextRun;

pub(super) fn lines(action: &SavedAction, layout: Layout, p: Palette, w: &Window) -> Option<Vec<String>> {
    let width = px(layout.width - 2. * (layout.inset() + layout.row_start()) - 6.);
    let mut out = Vec::new();
    for text in [
        format!("Project · {}", action.project_name),
        format!("Folder · {}", action.folder),
        format!("Command · {}", action.command),
    ] {
        let run = TextRun {
            len: text.len(),
            font: p.mono.font(),
            ..Default::default()
        };
        let shaped = w
            .text_system()
            .shape_text(text.clone().into(), p.mono.px(12.5), &[run], Some(width), None)
            .ok()?;
        let [line] = shaped.as_slice() else { return None };
        let mut start = 0;
        for boundary in line.wrap_boundaries() {
            let end = line
                .unwrapped_layout
                .runs
                .get(boundary.run_ix)?
                .glyphs
                .get(boundary.glyph_ix)?
                .index;
            out.push(text.get(start..end)?.to_owned());
            start = end;
        }
        out.push(text.get(start..)?.to_owned());
    }
    Some(out)
}
