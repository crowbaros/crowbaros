//! Which pictures an ACP tool call holds, whether Lever may show them, and
//! which files the call changed.

use crate::harness::{HarnessEvent, MAX_IMAGES_IN_ACT, ViewedImage};
use crate::{fulcrum, mcp};
use agent_client_protocol_schema::v1::{
    ContentBlock, EmbeddedResourceResource, ToolCall, ToolCallContent, ToolCallLocation, ToolCallStatus, ToolKind,
};
use crowbar_protocol::lever::{MCP_SERVER_NAME, MCP_TOOL_PREFIX};
use serde_json::Value;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(super) struct CallFacts {
    pub(super) share: bool,
    pub(super) tool_name: Option<String>,
    named: bool,
    ours: bool,
    read: bool,
    edits: bool,
    edited: BTreeSet<PathBuf>,
    file: Option<PathBuf>,
    file_told: bool,
    told: bool,
}

impl CallFacts {
    pub(super) fn of(title: &str, call: &ToolCall) -> Self {
        let mut facts = Self::default();
        facts.learn(
            Some(title),
            Some(call.kind),
            &call.locations,
            call.raw_input.as_ref(),
            &call.content,
        );
        facts
    }

    pub(super) fn learn(
        &mut self,
        title: Option<&str>,
        kind: Option<ToolKind>,
        locations: &[ToolCallLocation],
        input: Option<&Value>,
        content: &[ToolCallContent],
    ) {
        if let Some(title) = title {
            self.named |= !mcp::is_placeholder_act_title(title);
            self.share |= fulcrum::share_tool_kind(title).is_some();
            self.ours |= self.share || our_tool_title(title);
        }
        self.ours |= input.is_some_and(|input| input["ServerName"] == MCP_SERVER_NAME);
        if let Some(kind) = kind {
            self.read = kind == ToolKind::Read;
            self.edits = matches!(kind, ToolKind::Edit | ToolKind::Delete | ToolKind::Move);
        }
        let changed = content.iter().filter_map(|content| match content {
            ToolCallContent::Diff(diff) => Some(diff.path.clone()),
            _ => None,
        });
        self.edited.extend(
            changed
                .chain(locations.iter().map(|location| location.path.clone()))
                .chain(opened_file(&[], input, &[])),
        );
        if let Some(file) = opened_file(locations, input, content)
            && self.file.as_ref() != Some(&file)
        {
            self.file = Some(file);
            self.file_told = false;
        }
    }

    /// The files the call changed, once it has.
    pub(super) fn edited(&mut self, thread: &str, status: Option<ToolCallStatus>) -> Option<HarnessEvent> {
        if self.ours || !self.edits || status != Some(ToolCallStatus::Completed) || self.edited.is_empty() {
            return None;
        }
        Some(HarnessEvent::FilesEdited {
            thread_id: thread.to_owned(),
            paths: std::mem::take(&mut self.edited).into_iter().collect(),
        })
    }

    /// What to report after an update, if anything. A call that turns out to
    /// be one of Lever's own takes back what it reported.
    pub(super) fn report(
        &mut self,
        status: Option<ToolCallStatus>,
        content: Vec<ToolCallContent>,
    ) -> Option<Vec<ViewedImage>> {
        let pictures = self.pictures(status, content);
        let taken_back = self.ours && self.told;
        self.told = !self.ours && (self.told || !pictures.is_empty());
        (taken_back || !pictures.is_empty()).then_some(pictures)
    }

    fn pictures(&mut self, status: Option<ToolCallStatus>, content: Vec<ToolCallContent>) -> Vec<ViewedImage> {
        if self.ours || !self.named || status == Some(ToolCallStatus::Failed) {
            return Vec::new();
        }
        let file = self.file.as_ref().filter(|_| self.read);
        let mut pictures: Vec<_> = content
            .into_iter()
            .filter_map(returned_picture)
            .take(MAX_IMAGES_IN_ACT)
            .map(|data| ViewedImage {
                path: file.cloned(),
                data_base64: Some(data),
            })
            .collect();
        if pictures.is_empty()
            && !self.file_told
            && let Some(file) = file.filter(|file| file.is_absolute() && names_a_picture(file))
        {
            pictures.push(ViewedImage {
                path: Some(file.clone()),
                data_base64: None,
            });
        }
        self.file_told |= !pictures.is_empty();
        pictures
    }
}

pub(super) fn act_images(
    thread: &str,
    child: Option<&str>,
    call: &str,
    images: Option<Vec<ViewedImage>>,
) -> Option<HarnessEvent> {
    Some(HarnessEvent::ActImages {
        thread_id: thread.to_owned(),
        harness_subagent_id: child.map(str::to_owned),
        harness_call_id: call.to_owned(),
        images: images?,
    })
}

fn our_tool_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    let spelled = fulcrum::tool_spelling(&lower);
    let after_server = || {
        let rest = spelled.strip_prefix(MCP_SERVER_NAME)?;
        let tool = rest.trim_start_matches(['_', ':', '/', '.', '-', ' ']);
        (tool.len() < rest.len()).then_some(tool)
    };
    fulcrum::is_input_tool_title(title)
        || mcp::image_tool_title(title)
        || spelled
            .strip_prefix(MCP_TOOL_PREFIX)
            .or_else(after_server)
            .is_some_and(|tool| !tool.is_empty() && tool.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

fn returned_picture(content: ToolCallContent) -> Option<String> {
    let ToolCallContent::Content(content) = content else {
        return None;
    };
    let data = match content.content {
        ContentBlock::Image(image) => image.data,
        ContentBlock::Resource(resource) => match resource.resource {
            EmbeddedResourceResource::BlobResourceContents(blob)
                if blob.mime_type.as_deref().is_some_and(|mime| mime.starts_with("image/")) =>
            {
                blob.blob
            }
            _ => return None,
        },
        _ => return None,
    };
    (!data.is_empty()).then_some(data)
}

fn opened_file(locations: &[ToolCallLocation], input: Option<&Value>, content: &[ToolCallContent]) -> Option<PathBuf> {
    let location = locations.first().map(|location| location.path.clone());
    let named = ["path", "filePath", "AbsolutePath", "Path"]
        .into_iter()
        .find_map(|key| input?.get(key)?.as_str())
        .map(PathBuf::from);
    let linked = content.iter().find_map(|content| {
        let ToolCallContent::Content(content) = content else {
            return None;
        };
        let uri = match &content.content {
            ContentBlock::ResourceLink(link) => &link.uri,
            ContentBlock::Image(image) => image.uri.as_ref()?,
            _ => return None,
        };
        crowbar_fs::parse_file_uri(OsStr::new(uri)).ok().flatten()
    });
    let said: Vec<_> = [location, named, linked]
        .into_iter()
        .flatten()
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    said.iter().find(|path| path.is_absolute()).or(said.first()).cloned()
}

fn names_a_picture(file: &Path) -> bool {
    file.extension().and_then(OsStr::to_str).is_some_and(|extension| {
        ["png", "jpg", "jpeg", "webp"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

#[cfg(test)]
mod tests;
