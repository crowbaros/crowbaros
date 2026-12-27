// SPDX-License-Identifier: MIT
//! Client for Base's unlock helper (`CROWBAR_UNLOCK_SOCKET`).

use anyhow::{Context, Result, bail};
use crowbar_ipc::line::{LineError, read_bounded_line, write_json_line};
use crowbar_ipc::secret::wipe;
use crowbar_ipc::unlock::{UnlockReply, UnlockRequest};
use gpui::EntityId;
use std::{os::unix::net::UnixStream, path::PathBuf, time::Duration};

use crate::channel::Sender;

/// The unlock helper's answer to the person's password: `Ok` once the
/// compositor unlocked, or why not.
#[derive(Clone, Debug)]
pub(crate) struct Answer {
    pub(crate) asked_by: EntityId,
    pub(crate) result: Result<(), String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UnlockClient {
    socket: Option<PathBuf>,
}

impl UnlockClient {
    pub(crate) fn from_env() -> Self {
        Self {
            socket: std::env::var_os("CROWBAR_UNLOCK_SOCKET").map(PathBuf::from),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_socket(socket: PathBuf) -> Self {
        Self { socket: Some(socket) }
    }

    /// Whether an unlock helper checks the person's password. Where one does,
    /// the compositor takes its word to unlock, and not the shell's.
    pub(crate) fn unlocks_with_password(&self) -> bool {
        self.socket.is_some()
    }

    /// Sends the person's password to the unlock helper, which checks it and
    /// tells the compositor to unlock; the answer comes back as an
    /// [`Answer`]. The password is not kept.
    pub(crate) fn unlock_with_password(&self, password: String, asked_by: EntityId, tx: Sender<Answer>) {
        let socket = self.socket.clone();
        std::thread::spawn(move || {
            let result = socket
                .context("No unlock helper")
                .and_then(|path| UnixStream::connect(path).context("The unlock helper is not running"))
                .and_then(|stream| ask_unlock_helper(stream, password));
            log::info!("SHELL unlock ok={}", result.is_ok());
            let _ = tx.send(Answer {
                asked_by,
                result: result.map_err(|e| e.to_string()),
            });
        });
    }
}

fn map_unlock_error(err: LineError) -> anyhow::Error {
    match err {
        LineError::Oversized { .. } | LineError::Incomplete => {
            anyhow::anyhow!("The unlock helper did not answer")
        }
        other => other.into(),
    }
}

/// One request to the unlock helper: the password, and its answer.
fn ask_unlock_helper(mut stream: UnixStream, password: String) -> Result<()> {
    // A wrong password costs a pause before the helper answers.
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;

    let sent = write_json_line(&mut stream, &UnlockRequest { password: &password });
    // Zeroize plaintext password before propagating write errors or waiting on the reply.
    let mut secret = password.into_bytes();
    wipe(&mut secret);
    drop(secret);
    sent.map_err(map_unlock_error)?;

    let line = read_bounded_line(&stream, 4096).map_err(map_unlock_error)?;
    let reply: UnlockReply = serde_json::from_str(&line)?;
    if !reply.ok {
        bail!("{}", reply.error.as_deref().unwrap_or("Could not unlock"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::unlock::PASSWORD_FIELD;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn the_unlock_helper_hears_the_password_and_its_answer_is_said() {
        for (reply, expected) in [
            ("{\"ok\":true}\n", Ok(())),
            ("{\"ok\":false,\"error\":\"Wrong password\"}\n", Err("Wrong password")),
            ("{\"ok\":true}", Err("The unlock helper did not answer")),
        ] {
            let (ours, theirs) = UnixStream::pair().unwrap();
            let helper = std::thread::spawn(move || {
                let mut line = String::new();
                BufReader::new(theirs.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                (&theirs).write_all(reply.as_bytes()).unwrap();
                line
            });
            let result = ask_unlock_helper(ours, "crowbar".into()).map_err(|e| e.to_string());
            assert_eq!(result, expected.map_err(str::to_string));
            let sent: serde_json::Value = serde_json::from_str(&helper.join().unwrap()).unwrap();
            assert_eq!(sent, serde_json::json!({ "password": "crowbar" }));
        }
    }

    macro_rules! unlock_contract {
        ($message:literal) => {
            (
                concat!($message, ".json"),
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../libs/crowbar-ipc/fixtures/unlock/",
                    $message,
                    ".json"
                )),
            )
        };
    }

    #[test]
    fn the_shell_sends_the_request_and_reads_every_reply_of_the_unlock_helpers_contract() {
        let (request_file, request) = unlock_contract!("unlock.request");
        let request: serde_json::Value = serde_json::from_str(request).unwrap();
        let password = request[PASSWORD_FIELD].as_str().unwrap();
        let mut read = std::collections::BTreeSet::from([request_file]);

        for (reply_file, reply) in [
            unlock_contract!("unlocked.reply"),
            unlock_contract!("wrong-password.reply"),
            unlock_contract!("not-the-shell.reply"),
            unlock_contract!("not-only-a-password.reply"),
            unlock_contract!("not-an-object.reply"),
            unlock_contract!("request-cut-short.reply"),
            unlock_contract!("request-too-long.reply"),
            unlock_contract!("compositor-refused.reply"),
        ] {
            let reply: serde_json::Value = serde_json::from_str(reply).unwrap();
            let expected = if reply_file == "unlocked.reply.json" {
                Ok(())
            } else {
                Err(reply["error"].as_str().unwrap().to_string())
            };
            let (ours, theirs) = UnixStream::pair().unwrap();
            let helper = std::thread::spawn(move || {
                let mut line = String::new();
                BufReader::new(theirs.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                (&theirs).write_all(format!("{reply}\n").as_bytes()).unwrap();
                line
            });
            let result = ask_unlock_helper(ours, password.into()).map_err(|e| e.to_string());
            assert_eq!(result, expected, "{reply_file}");
            let sent: serde_json::Value = serde_json::from_str(&helper.join().unwrap()).unwrap();
            assert_eq!(sent, request, "{request_file}");
            read.insert(reply_file);
        }

        let held: std::collections::BTreeSet<String> = std::fs::read_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../libs/crowbar-ipc/fixtures/unlock/"
        ))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file != "README.md")
        .collect();
        assert_eq!(held, read.into_iter().map(str::to_string).collect());
    }
}
