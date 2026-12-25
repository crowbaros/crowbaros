use super::copies::{CopyExclusion, CopyStart, ThreadCopy};
use super::harness::Switches;
use super::serde_helpers::is_false;
use super::words::ThreadState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where new work goes. A launch, a first message and an assignment take the
/// same choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LaunchWorkspace {
    /// The project's folder itself, or another of its folders.
    Root {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
    },
    Copy(Box<LaunchCopy>),
    ExistingCopy {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchCopy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<CopyStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub start_from_origin: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    /// The full ID of a commit to compare the copy with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare_with: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// One of the project's folders. Naming it chooses no `workspace`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain_talk: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub create_folder: bool,
    /// Where to work, or none for what the project starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<LaunchWorkspace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Switches to start with, over the defaults. Every switch starts off when
    /// the field is left out. Only the person can choose them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switches: Option<Switches>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadLaunch {
    pub thread_id: String,
    pub title: String,
    pub link: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub cwd: String,
    #[serde(flatten)]
    pub copy: Option<Box<ThreadCopy>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_start: Option<CopyStart>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub copy_exclusions: BTreeMap<CopyExclusion, u64>,
    pub instance: String,
    pub harness_name: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Switches::is_empty")]
    pub switches: Switches,
    pub mode: String,
    pub state: ThreadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lever::{LinkTarget, thread_link};

    #[test]
    fn a_title_cannot_end_the_link_or_insert_a_second_destination() {
        let link = thread_link("t-abc", "A ](other) [link] *bold*\n\\").unwrap();
        assert_eq!(link, r"[A \](other) \[link\] \*bold\* \\](crowbar-thread://t-abc)");
        let (_, destination) = link.rsplit_once("](").unwrap();
        assert_eq!(
            LinkTarget::parse(destination.trim_end_matches(')')),
            LinkTarget::Thread("t-abc")
        );
    }

    #[test]
    fn a_launch_carries_no_caller_identity_or_unrecognized_workspace_options() {
        for args in [
            r#"{"plain_talk":true,"thread":"t-forged"}"#,
            r#"{"project":"p-example","workspace":{"type":"root","branch":"ignored"}}"#,
            r#"{"project":"p-example","workspace":{"type":"copy","path":"/work"}}"#,
            r#"{"project":"p-example","workspace":{"type":"existing_copy","id":"c-work","exclude":[]}}"#,
            r#"{"project":"p-example","workspace":{"type":"copy","scripts":[]}}"#,
            r#"{"project":"p-example","shares":[]}"#,
        ] {
            assert!(serde_json::from_str::<LaunchThread>(args).is_err());
        }
    }

    #[test]
    fn a_launch_preserves_each_workspace_choice_and_the_original_root_request_digest_input() {
        for workspace in [
            r#"{"type":"root"}"#,
            r#"{"type":"root","folder":"/work"}"#,
            r#"{"type":"copy"}"#,
            r#"{"type":"copy","folder":"/work","start":{"branch":"main"},"branch":"draft","exclude":["notes"]}"#,
            r#"{"type":"copy","base_ref":"HEAD"}"#,
            r#"{"type":"copy","start_from_origin":true}"#,
            r#"{"type":"copy","compare_with":"0123456789012345678901234567890123456789"}"#,
            r#"{"type":"existing_copy","path":"/state/copies/c-work"}"#,
            r#"{"type":"existing_copy","id":"c-work"}"#,
        ] {
            let json = format!(r#"{{"project":"p-example","workspace":{workspace}}}"#);
            let args = serde_json::from_str::<LaunchThread>(&json).unwrap();
            assert_eq!(serde_json::to_string(&args).unwrap(), json);
        }
    }
}
