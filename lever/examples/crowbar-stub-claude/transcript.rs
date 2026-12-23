use crowbar_lever::sys::random_hex;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;

pub(super) fn uuid() -> String {
    let hex = random_hex(16);
    format!(
        "{}-{}-4{}-8{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..]
    )
}

fn project(cwd: &str) -> String {
    let mut key = cwd.replace(|c: char| !c.is_ascii_alphanumeric(), "-");
    if key.len() > 200 {
        key.truncate(200);
        let mut hash = cwd
            .encode_utf16()
            .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
            .unsigned_abs();
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit(hash % 36, 36).unwrap());
            hash /= 36;
            if hash == 0 {
                break;
            }
        }
        key.push('-');
        key.extend(digits.into_iter().rev());
    }
    key
}

pub(super) struct Transcript {
    project: PathBuf,
    cwd: String,
    session: String,
    entrypoint: String,
    last: HashMap<String, String>,
    rows: usize,
    pub(super) prompts: usize,
    pub(super) model: Option<String>,
}

impl Transcript {
    pub(super) fn open(cwd: &str, session: &str, resume: bool) -> Option<Self> {
        if session.is_empty() || !session.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return None;
        }
        let mut transcript = Self {
            project: super::config_dir_path()?.join("projects").join(project(cwd)),
            cwd: cwd.into(),
            session: session.into(),
            entrypoint: std::env::var("CLAUDE_CODE_ENTRYPOINT").unwrap_or_else(|_| "cli".into()),
            last: HashMap::new(),
            rows: 0,
            prompts: 0,
            model: None,
        };
        if resume {
            let (file, meta) = crowbar_fs::open_regular_beneath_nofollow(
                &transcript.project,
                &PathBuf::from(format!("{session}.jsonl")),
                Some(64 * 1024 * 1024),
            )
            .ok()?;
            let mut folder = None;
            for line in BufReader::new(file.take(meta.len())).lines() {
                let row: Value = serde_json::from_str(&line.ok()?).ok()?;
                if row["sessionId"].as_str().is_some_and(|id| id != session) {
                    return None;
                }
                transcript.rows += 1;
                if let Some(model) = row["message"]["model"].as_str() {
                    transcript.model = Some(model.to_owned());
                }
                if let Some(id) = row["uuid"].as_str() {
                    transcript.last.insert(String::new(), id.into());
                }
                if row["type"] == "relocated" && row["sessionId"] == session {
                    folder = Some(row["relocatedCwd"].as_str()?.to_owned());
                }
                if row["type"] == "user"
                    && row["isMeta"] != true
                    && row["isSidechain"] != true
                    && row["isCompactSummary"] != true
                    && !super::extract_prompt_text(&row).is_empty()
                {
                    if folder.is_none() {
                        folder = Some(row["cwd"].as_str()?.to_owned());
                    }
                    transcript.prompts += 1;
                }
            }
            if transcript.prompts == 0 || folder.as_deref() != Some(cwd) {
                return None;
            }
        }
        Some(transcript)
    }

    pub(super) fn append(&mut self, agent: Option<&str>, frame: &Value, model: &str) {
        let path = if let Some(id) = agent {
            if !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return;
            }
            self.project
                .join(&self.session)
                .join("subagents")
                .join(format!("agent-{id}.jsonl"))
        } else {
            self.project.join(format!("{}.jsonl", self.session))
        };
        let id = uuid();
        let parent = self.last.insert(agent.unwrap_or_default().into(), id.clone());
        let timestamp = format!("2026-01-01T00:{:02}:{:02}.000Z", self.rows / 60 % 60, self.rows % 60);
        self.rows += 1;
        let mut row = json!({
            "sessionId":self.session,"cwd":self.cwd,"entrypoint":self.entrypoint,"timestamp":timestamp,
            "uuid":id,"parentUuid":parent,"isSidechain":agent.is_some(),
            "type":frame["type"],"message":frame["message"]
        });
        if let Some(agent) = agent {
            row["agentId"] = json!(agent);
        }
        if row["type"] == "assistant" {
            row["message"]["model"] = json!(model);
        }
        for key in ["toolUseResult", "promptId"] {
            if let Some(value) = frame.get(key) {
                row[key] = value.clone();
            }
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = OpenOptions::new().create(true).append(true).open(path).unwrap();
        let mut bytes = serde_json::to_vec(&row).unwrap();
        bytes.push(b'\n');
        file.write_all(&bytes).unwrap();
    }
}
