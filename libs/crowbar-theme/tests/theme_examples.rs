// SPDX-License-Identifier: MIT

use serde_json::Value;
use std::{fs, path::Path};

#[test]
fn documentation_examples_match_the_validated_bundles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = fs::read_to_string(root.join("../../docs/appearance/theme-spec.md")).unwrap();
    let examples = spec
        .split("```json\n")
        .skip(1)
        .map(|block| {
            let text = block.split_once("```").unwrap().0;
            (serde_json::from_str::<Value>(text).unwrap(), text)
        })
        .collect::<Vec<_>>();
    for name in ["harbor", "harbor-amber"] {
        let matches = examples.iter().filter(|(v, _)| v["id"] == name).collect::<Vec<_>>();
        assert_eq!(matches.len(), 1, "expected one example for {name}");
        let manifest = root.join(format!("tests/fixtures/theme-v2/valid/{name}/theme.json"));
        assert_eq!(matches[0].1, fs::read_to_string(manifest).unwrap());
    }
}
