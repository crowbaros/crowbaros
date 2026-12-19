use serde_json::{Value, json};
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::process::Command;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const SESSION: &str = "scripted-agy-ephem-1";
const MODEL: &str = "gemini-4-neon";

fn send(message: Value) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{message}")?;
    stdout.flush()
}

fn update(event: Value) -> io::Result<()> {
    send(json!({"jsonrpc":"2.0", "method":"session/update", "params":{"sessionId":SESSION,"update":event}}))
}

fn reply(id: &Value, result: Value) -> io::Result<()> {
    send(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn report(state: &Value) -> Result<()> {
    UnixDatagram::unbound()?.send_to(
        &serde_json::to_vec(state)?,
        env::current_exe()?.with_extension("report"),
    )?;
    Ok(())
}

fn denied<T>(action: io::Result<T>) -> bool {
    action.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
}

fn generate(gemini_dir: &Path, state: &mut Value, params: &Value) -> Result<()> {
    let program = env::current_exe()?;
    let reference = env::current_dir()?.join("refs/ref-1.jpg");
    let image = image::RgbImage::from_pixel(16, 12, image::Rgb([40, 180, 120]));
    let mut jpeg = io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image).write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
    state["reference_ok"] = json!(
        fs::read(&reference)? == *jpeg.get_ref()
            && params["prompt"]
                .to_string()
                .contains(reference.to_str().ok_or("invalid reference path")?)
            && fs::metadata(&reference)?.permissions().mode() & 0o777 == 0o400
    );
    let _ = fs::set_permissions(&reference, fs::Permissions::from_mode(0o600));
    state["denied"] = json!({
        "read": denied(fs::read(program.with_file_name("fixture.jpg"))),
        "write": denied(fs::write(program.with_file_name("unrelated"), b"unrelated")),
        "reference": denied(fs::write(&reference, b"changed")),
        "command": denied(Command::new("/bin/true").status()),
    });
    update(
        json!({"sessionUpdate":"tool_call","toolCallId":"img-1","title":"Run generate_image","kind":"other","status":"in_progress"}),
    )?;
    let brain = gemini_dir.join("antigravity-cli/brain").join(SESSION);
    fs::create_dir_all(&brain)?;
    let image_path = brain.join("generated.jpg");
    fs::write(&image_path, jpeg.get_ref())?;
    update(json!({"sessionUpdate":"tool_call_update","toolCallId":"img-1","status":"completed"}))?;
    let message = format!("IMAGE_PATH: {}\n", image_path.display());
    update(json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":message}}))?;
    report(state)
}

fn model_config(current: &str) -> Value {
    json!([{
        "id":"model","name":"Model","category":"model","type":"select","currentValue":current,
        "options":[{"value":"default-model","name":"Default"},{"value":MODEL,"name":"Gemini 4 Neon"}]
    }])
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--version") {
        println!("1.6.1");
        return Ok(());
    }
    let option = |flag: &str| {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| &pair[1])
            .ok_or("missing argument")
    };
    let gemini_dir = Path::new(option("--gemini-dir")?);
    let agent = gemini_dir
        .join("config/agents")
        .join(option("--agent")?)
        .join("agent.md");
    let settings: Value = serde_json::from_slice(&fs::read(gemini_dir.join("antigravity-cli/settings.json"))?)?;
    let cwd = env::current_dir()?;
    let mut state = json!({
        "args":args, "cwd":cwd, "cwd_mode":format!("{:#o}",cwd.metadata()?.permissions().mode() & 0o777),
        "home":env::var("HOME")?, "xdg_config":env::var("XDG_CONFIG_HOME")?,
        "xdg_cache":env::var("XDG_CACHE_HOME")?, "xdg_data":env::var("XDG_DATA_HOME")?,
        "has_crowbar_env":env::vars_os().any(|(key,_)| key.as_encoded_bytes().starts_with(b"CROWBAR_")),
        "has_wayland":env::var_os("WAYLAND_DISPLAY").is_some(),
        "settings":settings, "agent_md":fs::read_to_string(agent)?
    });
    let mut prompt_id = Value::Null;
    let program = env::current_exe()?;
    for raw in io::stdin().lock().lines() {
        let msg: Value = serde_json::from_str(&raw?)?;
        let id = &msg["id"];
        let params = &msg["params"];
        match msg["method"].as_str() {
            Some("initialize") => reply(
                id,
                json!({
                    "protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.6.1"},
                    "agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{},"close":{}}}
                }),
            )?,
            Some("session/new") => {
                state["mcp_servers"] = params["mcpServers"].clone();
                reply(
                    id,
                    json!({"sessionId":SESSION,"configOptions":model_config("default-model")}),
                )?;
            }
            Some("session/set_config_option") => {
                state["model_set"] = params["value"].clone();
                let options = match program.file_name().and_then(|name| name.to_str()) {
                    Some("wrong-model") => model_config("default-model"),
                    Some("missing-model") => json!([]),
                    _ => model_config(MODEL),
                };
                reply(id, json!({"configOptions":options}))?;
            }
            Some("session/prompt") if program.ends_with("request-shell") => {
                prompt_id = id.clone();
                send(
                    json!({"jsonrpc":"2.0","id":9001,"method":"session/request_permission","params":{
                        "sessionId":SESSION,
                        "toolCall":{"toolCallId":"bad-shell-1","title":"Run shell command","kind":"execute","rawInput":{"CommandLine":"cat /etc/passwd"}},
                        "options":[{"optionId":"allow_once","name":"Allow once","kind":"allow_once"},{"optionId":"reject_once","name":"Reject","kind":"reject_once"}]
                    }}),
                )?;
            }
            Some("session/prompt") if program.ends_with("wrong-model") || program.ends_with("missing-model") => {
                report(&state)?;
                reply(id, json!({"stopReason":"end_turn"}))?;
            }
            Some("session/prompt") => {
                generate(gemini_dir, &mut state, params)?;
                reply(id, json!({"stopReason":"end_turn"}))?;
            }
            None if *id == 9001 => {
                state["permission_outcome"] = msg["result"]["outcome"].clone();
                report(&state)?;
                reply(&prompt_id, json!({"stopReason":"cancelled"}))?;
            }
            Some("session/close") => reply(id, json!({}))?,
            _ => {}
        }
    }
    Ok(())
}
