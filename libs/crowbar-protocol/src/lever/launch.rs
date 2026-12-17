use super::serde_helpers::is_false;
use super::words::ThreadState;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchWorkspace {
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub plain_talk: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub create_folder: bool,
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
    pub instance: String,
    pub harness_name: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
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
            r#"{"project":"p-example","shares":[]}"#,
        ] {
            assert!(serde_json::from_str::<LaunchThread>(args).is_err());
        }
    }
}
