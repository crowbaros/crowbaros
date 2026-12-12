// SPDX-License-Identifier: MIT

use crate::ActionError;
use crowbar_fs::ReadError;
pub use crowbar_theme::validation::ValidationReport;
use crowbar_theme::validation::{ValidationError, validate_bundle};
use serde::{Deserialize, Deserializer, Serialize};
use std::{io::ErrorKind, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeValidateArgs {
    pub path: PathBuf,
    #[serde(default, deserialize_with = "parent_path", skip_serializing_if = "Option::is_none")]
    pub parent: Option<PathBuf>,
}

fn parent_path<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<PathBuf>, D::Error> {
    PathBuf::deserialize(decoder).map(Some)
}

/// Validate a local theme without installing it or consulting personal settings.
pub fn validate(args: &ThemeValidateArgs) -> Result<ValidationReport, ActionError> {
    for (name, path) in [("path", Some(&args.path)), ("parent", args.parent.as_ref())] {
        if let Some(path) = path
            && (!path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0))
        {
            return Err(ActionError::invalid_input(format!(
                "{name}: expected an absolute local path"
            )));
        }
    }
    validate_bundle(&args.path, args.parent.as_deref()).map_err(|error| match &error {
        ValidationError::Read {
            source: ReadError::PermissionDenied(_),
            ..
        } => ActionError::permission_denied(error.to_string()),
        ValidationError::Read {
            source: ReadError::Io(e),
            ..
        } if e.kind() != ErrorKind::NotADirectory => ActionError::io(error.to_string()),
        _ => ActionError::invalid_input(error.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActionId, ErrorKind, appearance::AppearancePaths, describe::descriptor_for, dispatch};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn theme_validation_dispatches_as_a_read_only_action_without_appearance_state() {
        let descriptor = descriptor_for(ActionId::ThemeValidate);
        assert!(!descriptor.mutates);
        assert!(!descriptor.needs_root);
        assert_eq!(descriptor.input_schema["required"], json!(["path"]));
        assert_eq!(descriptor.input_schema["additionalProperties"], false);
        for name in ["path", "parent"] {
            assert_eq!(descriptor.input_schema["properties"][name]["pattern"], "^/");
        }
        let temp = tempfile::tempdir().unwrap();
        let paths = AppearancePaths::in_dir(temp.path().join("config"), temp.path().join("system"));
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../crowbar-theme/tests/fixtures/theme-v2/valid");
        let args = ThemeValidateArgs {
            path: fixtures.join("low-contrast.json"),
            parent: Some(fixtures.join("harbor")),
        };
        let report = validate(&args).unwrap();
        let (id, output) = dispatch::run_json(&descriptor.thing, &descriptor.act, json!(args), &paths).unwrap();
        assert_eq!(id, ActionId::ThemeValidate);
        assert_eq!(output, json!(report));
        assert!(dispatch::format_human(id, &output).contains("warning: variants.dark.colors.text"));
        let properties = &descriptor.output_schema["properties"];
        for key in output.as_object().unwrap().keys() {
            assert!(properties.get(key).is_some(), "{key}");
        }
        for input in [
            json!({}),
            json!({"path": ""}),
            json!({"path": args.path, "parent": null}),
            json!({"path": args.path, "parent": 1}),
            json!({"path": args.path, "parent": args.parent, "install": true}),
        ] {
            let error = dispatch::run_json("theme", "validate", input, &paths).unwrap_err();
            assert_eq!(error.kind, ErrorKind::InvalidInput);
        }
        for (key, input) in [
            ("path", json!({"path":"themes/harbor"})),
            ("parent", json!({"path":args.path, "parent":"themes/harbor"})),
        ] {
            let error = dispatch::run_json("theme", "validate", input, &paths).unwrap_err();
            assert_eq!(error.kind, ErrorKind::InvalidInput);
            assert!(
                error
                    .message
                    .contains(&format!("{key}: expected an absolute local path"))
            );
        }
        assert!(temp.path().read_dir().unwrap().next().is_none());
    }
}
