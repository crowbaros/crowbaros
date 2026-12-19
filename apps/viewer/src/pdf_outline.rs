// SPDX-License-Identifier: MIT
//! Bounded PDF outline/bookmark parser for `qpdf --json --json-key=outlines`.

const MAX_OUTLINE_DEPTH: usize = 32;
const MAX_OUTLINE_ITEMS: usize = 4_096;
const MAX_OUTLINE_TITLE_BYTES: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutlineItem {
    pub(crate) title: String,
    pub(crate) page: Option<usize>,
    pub(crate) depth: usize,
}

/// Parse the `outlines` tree emitted by `qpdf --json --json-key=outlines` into
/// a flattened, depth-bounded list of bookmark entries.
pub(crate) fn parse_qpdf_outlines_json(json: &str, page_count: usize) -> Result<Vec<OutlineItem>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("Cannot read PDF outline JSON: {error}"))?;
    let Some(root) = value.as_object() else {
        return Err("PDF outline JSON must be an object.".into());
    };
    let Some(outlines) = root.get("outlines") else {
        return Ok(Vec::new());
    };
    let Some(entries) = outlines.as_array() else {
        return Err("PDF outline JSON contains an invalid outlines field.".into());
    };
    let mut items = Vec::new();
    collect_outline_entries(entries, 0, page_count, &mut items);
    Ok(items)
}

/// Index of the outline item covering `current_page` (the last entry whose
/// destination page is at or before `current_page`).
pub(crate) fn active_outline_index(items: &[OutlineItem], current_page: usize) -> Option<usize> {
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| item.page.filter(|&page| page <= current_page).map(|_| index))
        .next_back()
}

fn collect_outline_entries(entries: &[serde_json::Value], depth: usize, page_count: usize, out: &mut Vec<OutlineItem>) {
    if depth >= MAX_OUTLINE_DEPTH || out.len() >= MAX_OUTLINE_ITEMS {
        return;
    }
    for entry in entries {
        if out.len() >= MAX_OUTLINE_ITEMS {
            break;
        }
        let Some(object) = entry.as_object() else {
            continue;
        };
        let page = object
            .get("destpageposfrom1")
            .and_then(serde_json::Value::as_u64)
            .and_then(|one_based| usize::try_from(one_based).ok())
            .and_then(|one_based| one_based.checked_sub(1))
            .filter(|&zero_based| zero_based < page_count);
        let kids = object
            .get("kids")
            .and_then(serde_json::Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let title = object
            .get("title")
            .and_then(serde_json::Value::as_str)
            .map_or_default(normalize_title);
        if title.is_empty() && page.is_none() && kids.is_empty() {
            continue;
        }
        let display_title = if title.is_empty() {
            "Untitled section".to_string()
        } else {
            title
        };
        out.push(OutlineItem {
            title: display_title,
            page,
            depth,
        });
        if !kids.is_empty() {
            collect_outline_entries(kids, depth + 1, page_count, out);
        }
    }
}

fn normalize_title(raw: &str) -> String {
    let mut normalized = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !normalized.is_empty() {
                pending_space = true;
            }
            continue;
        }
        let needed = usize::from(pending_space) + ch.len_utf8();
        if normalized.len() + needed > MAX_OUTLINE_TITLE_BYTES {
            break;
        }
        if pending_space {
            normalized.push(' ');
            pending_space = false;
        }
        normalized.push(ch);
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested_qpdf_outlines_unicode_and_invalid_destinations() {
        let json = r#"{
            "version": 2,
            "outlines": [
                {
                    "title": "  Chapter 1:\tÜberblick  ",
                    "destpageposfrom1": 1,
                    "kids": [
                        {
                            "title": "Section 1.1",
                            "destpageposfrom1": 2,
                            "kids": []
                        },
                        {
                            "title": "Out of range",
                            "destpageposfrom1": 99,
                            "kids": []
                        }
                    ]
                },
                {
                    "title": "Grouping header",
                    "destpageposfrom1": null,
                    "kids": [
                        {
                            "title": "Appendix — 日本語",
                            "destpageposfrom1": 3,
                            "kids": []
                        }
                    ]
                }
            ]
        }"#;
        let items = parse_qpdf_outlines_json(json, 5).unwrap();
        assert_eq!(
            items,
            vec![
                OutlineItem {
                    title: "Chapter 1: Überblick".into(),
                    page: Some(0),
                    depth: 0,
                },
                OutlineItem {
                    title: "Section 1.1".into(),
                    page: Some(1),
                    depth: 1,
                },
                OutlineItem {
                    title: "Out of range".into(),
                    page: None,
                    depth: 1,
                },
                OutlineItem {
                    title: "Grouping header".into(),
                    page: None,
                    depth: 0,
                },
                OutlineItem {
                    title: "Appendix — 日本語".into(),
                    page: Some(2),
                    depth: 1,
                },
            ]
        );
        assert_eq!(parse_qpdf_outlines_json(r#"{"version":2}"#, 5).unwrap(), Vec::new());
        assert!(parse_qpdf_outlines_json("not json", 5).is_err());
        assert!(parse_qpdf_outlines_json("[]", 5).is_err());
        assert!(parse_qpdf_outlines_json(r#"{"outlines":"bad"}"#, 5).is_err());
    }

    #[test]
    fn enforces_outline_depth_and_item_caps() {
        let mut nested = serde_json::json!({
            "title": "Leaf",
            "destpageposfrom1": 1,
            "kids": []
        });
        for i in (0..40).rev() {
            nested = serde_json::json!({
                "title": format!("Level {i}"),
                "destpageposfrom1": 1,
                "kids": [nested]
            });
        }
        let doc = serde_json::json!({ "outlines": [nested] }).to_string();
        let items = parse_qpdf_outlines_json(&doc, 10).unwrap();
        assert_eq!(items.len(), MAX_OUTLINE_DEPTH);
        assert_eq!(items.last().unwrap().depth, MAX_OUTLINE_DEPTH - 1);

        let many: Vec<_> = (0..5_000)
            .map(|i| serde_json::json!({ "title": format!("Item {i}"), "destpageposfrom1": 1 }))
            .collect();
        let capped = parse_qpdf_outlines_json(&serde_json::json!({ "outlines": many }).to_string(), 10).unwrap();
        assert_eq!(capped.len(), MAX_OUTLINE_ITEMS);
    }

    #[test]
    fn active_outline_index_tracks_current_section() {
        let items = vec![
            OutlineItem {
                title: "Cover".into(),
                page: Some(0),
                depth: 0,
            },
            OutlineItem {
                title: "Part I".into(),
                page: None,
                depth: 0,
            },
            OutlineItem {
                title: "Chapter 1".into(),
                page: Some(2),
                depth: 1,
            },
            OutlineItem {
                title: "Chapter 2".into(),
                page: Some(5),
                depth: 1,
            },
        ];
        assert_eq!(active_outline_index(&items, 0), Some(0));
        assert_eq!(active_outline_index(&items, 1), Some(0));
        assert_eq!(active_outline_index(&items, 2), Some(2));
        assert_eq!(active_outline_index(&items, 4), Some(2));
        assert_eq!(active_outline_index(&items, 5), Some(3));
        assert_eq!(active_outline_index(&items, 10), Some(3));
        assert_eq!(active_outline_index(&[], 0), None);
    }
}
