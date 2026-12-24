use crate::appearance::AppearancePaths;
use crowbar_ipc::frames::{DEFAULT_MAX_FRAME, FrameError, FramedStream, VERSION_1, states_version};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    os::unix::net::UnixListener,
    path::PathBuf,
    time::{Duration, Instant},
};

pub fn bind(paths: &mut AppearancePaths, socket: PathBuf) -> io::Result<UnixListener> {
    let listener = UnixListener::bind(&socket)?;
    paths.agent_socket = Some(socket);
    Ok(listener)
}

pub fn provider() -> Value {
    json!({"reply":"capability-status","image_generation":{
        "state":"ready","configured":{"mode":"auto"},
        "resolved":{"kind":"provider","provider":"studio","provider_name":"Studio Images","model":"coast-1"},
        "providers":[{"id":"studio","kind":"openai-images","name":"Studio Images","base_url":"https://example.org",
            "default_model":"coast-1","enabled":true,"key_status":"set"}]
    }})
}

pub fn harness() -> Value {
    json!({"reply":"capability-status","image_generation":{
        "state":"ready","configured":{"mode":"harness","instance":"work"},
        "resolved":{"kind":"harness","instance":"work","name":"Work","model":"gemini-4-neon","capability_label":"image-generator"},
        "harnesses":[{"instance":"work","name":"Work","model":"gemini-4-neon","capability_label":"image-generator","ready":true}]
    }})
}

pub fn inactive(state: &str) -> Value {
    json!({"reply":"capability-status","image_generation":{"state":state,"configured":{"mode":"auto"}}})
}

pub fn status(listener: &UnixListener, reply: &Value) -> Result<FramedStream, FrameError> {
    let wait = Duration::from_secs(5);
    let mut fds = [PollFd::new(listener, PollFlags::IN)];
    let timeout = Timespec::try_from(wait).map_err(|_| FrameError::TimedOut)?;
    if poll(&mut fds, Some(&timeout)).map_err(io::Error::from)? == 0 {
        return Err(FrameError::TimedOut);
    }
    let mut stream = FramedStream::from_stream(listener.accept()?.0, DEFAULT_MAX_FRAME);
    let until = Instant::now() + wait;
    assert!(states_version(&stream.read_frame_bytes_before(until)?, VERSION_1));
    stream.write_version_before(VERSION_1, until)?;
    assert_eq!(
        stream.read_frame_before::<Value>(until)?,
        json!({"op":"capability-status"})
    );
    stream.write_frame_before(reply, until)?;
    Ok(stream)
}

pub fn generated(request: &Value, bytes: &[u8], width: u32, height: u32) -> io::Result<Value> {
    let output = request["output_path"]
        .as_str()
        .ok_or_else(|| io::Error::other("missing output path"))?;
    fs::write(output, bytes)?;
    Ok(json!({
        "reply":"generated-image","request_id":request["request_id"],"path":output,
        "mime_type":"image/png","width":width,"height":height,
        "bytes":bytes.len(),"sha256":format!("{:x}", Sha256::digest(bytes)),
        "provider":request["provider"],"model":request["model"]
    }))
}
