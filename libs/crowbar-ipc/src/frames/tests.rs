// SPDX-License-Identifier: MIT

use super::*;
use serde_json::{Value, json};
use std::io::{self, ErrorKind, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[test]
fn a_secret_frame_goes_straight_through_and_a_frame_sent_early_is_refused() {
    let (a, b) = UnixStream::pair().unwrap();
    let mut sender = FramedStream::from_stream(a, 64);
    let mut receiver = FramedStream::from_stream(b, 64);
    let deadline = Instant::now() + Duration::from_secs(2);
    sender.write_secret_frame_before(b"test-only-pw", deadline).unwrap();
    let got = receiver.read_secret_frame_before(64, deadline).unwrap();
    assert_eq!(got.as_bytes(), b"test-only-pw");
    assert_eq!(got.capacity(), got.len(), "read into exactly its own room");

    sender.write_secret_frame_before(b"0123456789", deadline).unwrap();
    assert!(matches!(
        receiver.read_secret_frame_before(4, deadline),
        Err(FrameError::TooLong { len: 10, limit: 4 })
    ));

    let (a, b) = UnixStream::pair().unwrap();
    let mut early_sender = FramedStream::from_stream(a, 64);
    let mut early = FramedStream::from_stream(b, 64);
    early.decoder.push(&[0, 0]);
    early_sender.write_secret_frame_before(b"later", deadline).unwrap();
    assert!(matches!(
        early.read_secret_frame_before(64, deadline),
        Err(FrameError::Io(e)) if e.kind() == ErrorKind::InvalidData
    ));
    drop(sender);
    let (a, b) = UnixStream::pair().unwrap();
    let mut receiver = FramedStream::from_stream(b, 64);
    drop(a);
    assert!(matches!(
        receiver.read_secret_frame_before(64, deadline),
        Err(FrameError::Closed)
    ));
}

fn temp_sock(label: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    PathBuf::from("/tmp").join(format!("crowbar-ipc-frames-{}-{label}-{id}.sock", std::process::id()))
}

#[test]
fn private_frames_keep_the_wire_format_and_hide_unconsumed_input() {
    let data = json!({"example":"sample text \"in quotes\""});
    let mut single = Vec::new();
    write_private_frame(&mut single, &data, 128).unwrap();
    assert_eq!(single, encode_frame(&data));
    let mut short = Vec::new();
    assert!(write_private_frame(&mut short, &data, 8).is_err());
    assert!(short.is_empty());
    let parts = try_encode_frame_parts(&data, 8).unwrap();
    let bytes = [single, parts].concat();
    for width in 1..=bytes.len() {
        let mut decoder = FrameDecoder::new_private(128);
        let mut decoded = Vec::new();
        for block in bytes.chunks(width) {
            decoder.push(block);
            assert!(!format!("{decoder:?}").contains("sample"));
            while let Some(frame) = decoder.next_frame().unwrap() {
                decoded.push(serde_json::from_slice::<Value>(&frame).unwrap());
            }
        }
        assert!(decoder.is_empty());
        assert_eq!(decoded, [data.clone(), data.clone()]);
    }
}

#[test]
fn decoder_reassembles_byte_by_byte_and_enforces_limit_immediately() {
    let mut dec = FrameDecoder::new(64);
    let f1 = encode_frame(&json!({ "reply": "ok" }));
    let f2 = encode_frame(&json!({ "event": "done" }));
    let combined = [f1, f2].concat();
    let mut out = Vec::new();
    for b in &combined {
        dec.push(&[*b]);
        while let Some(frame) = dec.next_frame().unwrap() {
            out.push(serde_json::from_slice::<Value>(&frame).unwrap());
        }
    }
    assert_eq!(out, [json!({ "reply": "ok" }), json!({ "event": "done" })]);
    assert!(dec.is_empty());

    let mut dec = FrameDecoder::new(32);
    dec.push(&100u32.to_be_bytes());
    assert_eq!(dec.next_frame(), Err(FrameTooLong { len: 100, limit: 32 }));
}

#[test]
fn states_version_accepts_only_exact_single_field_object() {
    assert!(states_version(br#"{"version":1}"#, 1));
    assert!(!states_version(br#"{"version":2}"#, 1));
    assert!(!states_version(br#"{"version":1,"extra":true}"#, 1));
    assert!(!states_version(br#"not json"#, 1));
}

#[test]
fn framed_stream_handshake_and_exchange() {
    let path = temp_sock("handshake");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let hello = read_frame_bytes(&mut peer, 1024).unwrap();
        assert!(states_version(&hello, VERSION_1));
        write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
        let req: Value = read_frame(&mut peer, 1024).unwrap();
        assert_eq!(req, json!({ "op": "status" }));
        write_frame(&mut peer, &json!({ "reply": "ok" })).unwrap();
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut client = FramedStream::connect_before(&path, 4096, deadline).unwrap();
    client.handshake_before(VERSION_1, deadline).unwrap();
    client.write_frame_before(&json!({ "op": "status" }), deadline).unwrap();
    let reply: Value = client.read_frame_before(deadline).unwrap();
    assert_eq!(reply, json!({ "reply": "ok" }));
    server.join().unwrap();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn framed_stream_enforces_monotonic_deadline_on_drip_replies() {
    let path = temp_sock("drip");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let frame = encode_frame(&json!({ "version": VERSION_1 }));
        for b in &frame {
            if peer.write_all(&[*b]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });

    let started = Instant::now();
    let deadline = started + Duration::from_millis(90);
    let mut client = FramedStream::connect_before(&path, 4096, deadline).unwrap();
    let err = client.handshake_before(VERSION_1, deadline).unwrap_err();
    assert!(matches!(err, FrameError::TimedOut), "{err:?}");
    assert!(
        started.elapsed() < Duration::from_millis(240),
        "drip reply overran deadline: {:?}",
        started.elapsed()
    );
    let _ = server.join();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn connect_before_rejects_embedded_and_leading_nul_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let deadline = Instant::now() + Duration::from_secs(1);
    for raw in [b"\0abstract".as_slice(), b"/tmp/crowbar\0nul.sock".as_slice()] {
        let path = Path::new(OsStr::from_bytes(raw));
        let err = FramedStream::connect_before(path, 1024, deadline)
            .err()
            .expect("NUL path must fail");
        assert!(
            matches!(err, FrameError::Io(ref e) if e.kind() == ErrorKind::InvalidInput),
            "expected InvalidInput for {raw:?}, got {err:?}"
        );
    }
}

#[test]
#[expect(unsafe_code, reason = "test shrinks listener backlog with libc::listen")]
fn connect_before_times_out_when_listener_backlog_is_full() {
    let path = temp_sock("backlog");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    // Shrink bind()'s default backlog to 1 so a few unaccepted clients fill it.
    // SAFETY: `listener` owns a valid listening socket fd.
    let rc = unsafe { libc::listen(listener.as_raw_fd(), 1) };
    assert_eq!(rc, 0);

    let mut held = Vec::new();
    let mut hit_full = false;
    for _ in 0..32 {
        let deadline = Instant::now() + Duration::from_millis(30);
        match FramedStream::connect_before(&path, 1024, deadline) {
            Ok(stream) => held.push(stream),
            Err(FrameError::TimedOut) => {
                hit_full = true;
                break;
            }
            Err(other) => panic!("expected TimedOut on full backlog, got {other:?}"),
        }
    }
    assert!(hit_full, "expected connect_before to time out once backlog filled");
    drop(held);
    drop(listener);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn would_block_maps_to_timed_out() {
    let err = FrameError::from(io::Error::new(ErrorKind::WouldBlock, "timeout"));
    assert!(matches!(err, FrameError::TimedOut));
}

#[test]
fn framed_stream_preserves_partial_frame_across_timeout() {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    let mut client = FramedStream::from_stream(reader, 1024);
    let frame = encode_frame(&json!({ "reply": "late", "ok": true }));
    let split = 7;

    let sender = std::thread::spawn(move || {
        writer.write_all(&frame[..split]).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        writer.write_all(&frame[split..]).unwrap();
        write_frame(&mut writer, &json!({ "reply": "next", "n": 2 })).unwrap();
    });

    let first = client.read_frame_before::<Value>(Instant::now() + Duration::from_millis(30));
    assert!(
        matches!(first, Err(FrameError::TimedOut)),
        "expected mid-frame timeout: {first:?}"
    );

    let resumed: Value = client
        .read_frame_before(Instant::now() + Duration::from_secs(2))
        .expect("mid-frame timeout must preserve already-read bytes");
    assert_eq!(resumed, json!({ "reply": "late", "ok": true }));

    let second: Value = client
        .read_frame_before(Instant::now() + Duration::from_secs(2))
        .expect("subsequent frame stays aligned");
    assert_eq!(second, json!({ "reply": "next", "n": 2 }));
    sender.join().unwrap();
}

#[test]
fn framed_stream_blocking_read_frame_preserves_partial_frame_across_timeout() {
    let (mut writer, reader) = UnixStream::pair().unwrap();
    reader.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
    let mut client = FramedStream::from_stream(reader, 1024);
    let frame = encode_frame(&json!({ "reply": "blocking", "ok": true }));
    let split = 7;

    let sender = std::thread::spawn(move || {
        writer.write_all(&frame[..split]).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        writer.write_all(&frame[split..]).unwrap();
    });

    let first = client.read_frame::<Value>();
    assert!(
        matches!(first, Err(FrameError::TimedOut)),
        "expected timeout: {first:?}"
    );

    client.stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let resumed: Value = client
        .read_frame()
        .expect("blocking read_frame must preserve partial bytes across SO_RCVTIMEO timeout");
    assert_eq!(resumed, json!({ "reply": "blocking", "ok": true }));
    sender.join().unwrap();
}

#[test]
fn framed_stream_detects_peer_close_without_blocking() {
    let (writer, reader) = UnixStream::pair().unwrap();
    let client = FramedStream::from_stream(reader, 1024);
    assert!(!client.is_peer_closed());
    drop(writer);
    assert!(client.is_peer_closed());
}

#[test]
fn framed_stream_exposes_borrowed_and_raw_fd() {
    let (_a, b) = UnixStream::pair().unwrap();
    let expected = b.as_raw_fd();
    let client = FramedStream::from_stream(b, 1024);
    assert_eq!(client.as_fd().as_raw_fd(), expected);
    assert_eq!(client.as_raw_fd(), expected);
    assert_eq!(client.raw_fd(), expected);
}

macro_rules! frame_contract {
    ($frame:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../compositor/tests/fixtures/frames/",
            $frame,
            ".hex"
        ))
        .split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).unwrap())
        .collect::<Vec<u8>>()
    };
}

const CONTRACT_MESSAGE: &str = "no op \"café\"";

#[test]
fn the_frame_that_states_the_version_is_the_bytes_of_fulcrums_contract() {
    let written = frame_contract!("version");

    assert_eq!(encode_frame(&json!({ "version": VERSION_1 })), written);
    assert_eq!(version_frame(VERSION_1), written);

    let payload = read_frame_bytes(&mut written.as_slice(), 64).unwrap();
    assert!(states_version(&payload, VERSION_1));

    let (mut ours, mut fulcrums) = UnixStream::pair().unwrap();
    fulcrums.write_all(&written).unwrap();
    state_version(&mut ours, VERSION_1, 64).unwrap();
    let mut stated = vec![0u8; written.len()];
    io::Read::read_exact(&mut fulcrums, &mut stated).unwrap();
    assert_eq!(stated, written);

    let (ours, mut fulcrums) = UnixStream::pair().unwrap();
    fulcrums.write_all(&written).unwrap();
    let mut ours = FramedStream::from_stream(ours, 64);
    ours.handshake_before(VERSION_1, Instant::now() + Duration::from_secs(5))
        .unwrap();
    drop(ours);
    let mut stated = Vec::new();
    io::Read::read_to_end(&mut fulcrums, &mut stated).unwrap();
    assert_eq!(stated, written);
}

#[test]
fn the_frame_that_states_a_version_is_that_version_under_its_name_and_reads_back_as_no_other() {
    for (version, message) in [
        (0, r#"{"version":0}"#),
        (1, r#"{"version":1}"#),
        (2, r#"{"version":2}"#),
        (u32::MAX, r#"{"version":4294967295}"#),
    ] {
        let frame = version_frame(version);
        assert_eq!(
            frame,
            [&(message.len() as u32).to_be_bytes(), message.as_bytes()].concat()
        );
        assert_eq!(frame, encode_frame(&json!({ "version": version })));

        let mut decoder = FrameDecoder::new(64);
        decoder.push(&frame);
        let payload = decoder.next_frame().unwrap().unwrap();
        assert!(decoder.is_empty());
        assert!(states_version(&payload, version));
        assert!(!states_version(&payload, version.wrapping_add(1)));
    }
}

#[test]
fn the_end_that_answers_a_handshake_writes_the_frame_that_states_the_version() {
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    let mut ours = FramedStream::from_stream(ours, 64);
    ours.write_version_before(VERSION_1, Instant::now() + Duration::from_secs(5))
        .unwrap();
    drop(ours);
    let mut stated = Vec::new();
    io::Read::read_to_end(&mut theirs, &mut stated).unwrap();
    assert_eq!(stated, frame_contract!("version"));
}

#[test]
fn a_message_is_framed_as_the_bytes_of_fulcrums_contract_and_read_back_from_them() {
    let written = frame_contract!("message");
    let message = crate::root_helper::FulcrumAskReply::Error {
        message: CONTRACT_MESSAGE.into(),
    };

    assert_eq!(encode_frame(&message), written);

    let mut decoder = FrameDecoder::new(64);
    let (last, rest) = written.split_last().unwrap();
    for byte in rest {
        decoder.push(&[*byte]);
        assert_eq!(decoder.next_frame(), Ok(None));
    }
    decoder.push(&[*last]);
    let payload = decoder.next_frame().unwrap().unwrap();
    assert!(decoder.is_empty());
    assert_eq!(
        serde_json::from_slice::<crate::root_helper::FulcrumAskReply>(&payload).unwrap(),
        message
    );
    assert!(!states_version(&payload, VERSION_1));
    assert_eq!(
        read_frame::<Value>(&mut written.as_slice(), 64).unwrap(),
        json!({ "reply": "error", "message": CONTRACT_MESSAGE })
    );
}

#[test]
fn fulcrums_contract_holds_the_frames_the_tests_read_and_no_other() {
    let mut held: Vec<String> = std::fs::read_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../compositor/tests/fixtures/frames/"
    ))
    .unwrap()
    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
    .collect();
    held.sort();
    assert_eq!(held, ["README.md", "message.hex", "version.hex"]);
}

#[test]
fn a_message_longer_than_a_frame_goes_in_parts_each_within_the_limit_and_is_read_whole() {
    let message = json!({"reply": "text", "text": "é".repeat(100)});
    let whole = serde_json::to_vec(&message).unwrap();
    let encoded = try_encode_frame_parts(&message, 16).unwrap();

    let mut frames = Vec::new();
    let mut rest = encoded.as_slice();
    while !rest.is_empty() {
        let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        frames.push(rest[4..4 + len].to_vec());
        rest = &rest[4 + len..];
    }
    assert!(frames.len() > 1);
    assert!(frames.iter().all(|frame| frame.len() <= 16));
    let (last, parts) = frames.split_last().unwrap();
    assert!(parts.iter().all(|frame| frame[0] == PART_MARK));
    assert_ne!(last.first(), Some(&PART_MARK));

    let mut decoder = FrameDecoder::new(whole.len());
    for byte in &encoded {
        assert!(decoder.next_frame().unwrap().is_none());
        decoder.push(&[*byte]);
    }
    assert_eq!(decoder.next_frame().unwrap(), Some(whole.clone()));
    assert!(decoder.is_empty());

    assert_eq!(read_frame_bytes(&mut encoded.as_slice(), whole.len()).unwrap(), whole);
}

#[test]
fn a_message_that_fits_is_one_frame_and_parts_past_the_limit_are_refused() {
    let message = json!({"a": 1});
    assert_eq!(try_encode_frame_parts(&message, 64).unwrap(), encode_frame(&message));

    let long = json!({"text": "x".repeat(200)});
    let encoded = try_encode_frame_parts(&long, 32).unwrap();
    let mut decoder = FrameDecoder::new(100);
    decoder.push(&encoded);
    assert!(decoder.next_frame().is_err());
    assert!(matches!(
        read_frame_bytes(&mut encoded.as_slice(), 100),
        Err(FrameError::TooLong { limit: 100, .. })
    ));
}

#[test]
fn a_frame_of_the_part_mark_alone_is_no_part_and_ends_the_message() {
    let mark_alone = [0, 0, 0, 1, PART_MARK];
    let mut decoder = FrameDecoder::new(64);
    decoder.push(&mark_alone.repeat(3));
    for _ in 0..3 {
        assert_eq!(decoder.next_frame().unwrap(), Some(vec![PART_MARK]));
    }
    assert!(decoder.is_empty());
    assert_eq!(
        read_frame_bytes(&mut mark_alone.as_slice(), 64).unwrap(),
        vec![PART_MARK]
    );

    let encoded = try_encode_frame_parts(&json!({"text": "x".repeat(10)}), 1).unwrap();
    let mut decoder = FrameDecoder::new(64);
    decoder.push(&encoded);
    assert!(
        decoder.next_frame().unwrap().is_some(),
        "a limit below two still makes parts"
    );
}
