use super::common::{
    RunningLever, TempDir, ask_lever, handshake, my_uid, read_until, text_of, turn_events, wait_until, write_script,
};
use base64::Engine as _;
use image::{ImageBuffer, ImageFormat, Rgb};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

fn receive(listener: &TcpListener) -> TcpStream {
    let mut stream = None;
    wait_until("image generation HTTP request", || {
        stream = listener.accept().ok().map(|(s, _)| s);
        stream.is_some()
    });
    let stream = stream.unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(stream);
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    assert!(first.starts_with("POST /v1/images/generations "));
    let mut length = 0;
    for header in reader.by_ref().lines() {
        let header = header.unwrap().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(n) = header.strip_prefix("content-length: ") {
            length = n.parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let input: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(input["prompt"], "Draw a cat");
    assert_eq!(input["model"], "gpt-image-1");
    reader.into_inner()
}

#[test]
fn scripted_generate_image_crosses_the_stdio_bridge_and_stop_discards_late_output() {
    let mut png = Cursor::new(Vec::new());
    ImageBuffer::from_pixel(8, 8, Rgb([1u8, 2, 3]))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    let body =
        json!({"data":[{"b64_json":base64::engine::general_purpose::STANDARD.encode(png.get_ref())}]}).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    for (mode, stop) in [("ask-first", false), ("full-access", false), ("full-access", true)] {
        let dir = TempDir::new();
        let path = dir.0.join("picture.png");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let script = write_script(
            &dir.0,
            &json!({"modes":true, "turns":[{"match":"Draw","steps":[
                {"kind":"mcp_call","id":"picture","tool":"generate_image",
                  "arguments":{"prompt":"Draw a cat<shared-selection>private-marker</shared-selection>","output_path":path},"reply":"{mcp_result}"}
            ]}]}),
        );
        let mut lever = RunningLever::start_with_stub(&dir.0, my_uid(), &script, None, None);
        let mut person = handshake(&lever.person);
        let added = ask_lever(
            &mut person,
            json!({"op":"add-provider","provider":{"id":"local","name":"Local pictures",
            "kind":"openai-images","base_url":format!("http://{}",listener.local_addr().unwrap()),"default_model":"gpt-image-1"}}),
        );
        assert_eq!(added["reply"], "capability-status", "{added}");
        let sent = ask_lever(&mut person, json!({"op":"send","cwd":dir.0,"text":"Draw","mode":mode}));
        assert_eq!(sent["reply"], "sent", "{sent}");
        let thread = sent["thread"].as_str().unwrap();
        if mode == "ask-first" {
            let mut control = handshake(&lever.person);
            for title in ["crowbar_generate_image", "generate_image"] {
                let card = read_until(&mut person, |e| e["event"] == "request" && e["state"] == "waiting");
                assert_eq!(card["title"], title);
                let detail = card["detail"].as_str().unwrap();
                assert!(!detail.contains("private-marker"));
                if title == "generate_image" {
                    for field in ["Local pictures", "gpt-image-1", "Draw a cat", path.to_str().unwrap()] {
                        assert!(detail.contains(field));
                    }
                }
                assert!(listener.accept().is_err());
                let reply = ask_lever(
                    &mut control,
                    json!({"op":"answer","thread":thread,"request":card["request"],"answer":"once"}),
                );
                assert_eq!(reply["reply"], "ok");
            }
        }
        let mut stream = receive(&listener);
        if stop {
            let reply = ask_lever(&mut handshake(&lever.person), json!({"op":"stop","thread":thread}));
            assert_eq!(reply["reply"], "ok");
        }
        let sent_response = stream.write_all(response.as_bytes());
        drop(stream);
        let events = turn_events(&mut person, thread, 1);
        assert!(
            !events
                .iter()
                .any(|e| e["event"] == "request" && e["state"] == "waiting")
        );
        assert!(
            !events
                .iter()
                .any(|e| e.to_string().contains("private-marker") || e.to_string().contains("iVBORw0KGgo"))
        );
        let acts: Vec<_> = events
            .iter()
            .filter(|e| e["event"] == "act" && e["kind"] == "generate_image")
            .collect();
        assert_eq!(acts.len(), 1);
        let detail: Value = serde_json::from_str(acts[0]["detail"].as_str().unwrap()).unwrap();
        if stop {
            assert_eq!(detail["status"], "cancelled");
            assert_eq!(events.last().unwrap()["event"], "stopped");
            assert!(!path.exists());
        } else {
            sent_response.unwrap();
            let result: Value = serde_json::from_str(&text_of(&events)).unwrap();
            assert_eq!(result["path"], json!(path));
            assert_eq!(result["sha256"], detail["sha256"]);
            assert_eq!(detail["status"], "done");
            assert_eq!(std::fs::read(path).unwrap(), *png.get_ref());
        }
        lever.signal(libc::SIGTERM);
        assert!(lever.wait().success());
    }
}
