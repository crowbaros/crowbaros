#![forbid(unsafe_code)]

//! Wayland clients for looking at a compositor from outside.

use std::{io::Write, time::Instant};

use crowbar_probe::{
    self as probe, Client, Error, KeyEvent, LayerRequest,
    apps::{App, Role},
};
use fulcrum_wire::{Arg, protocol::wayland};

const USAGE: &str = "\
crowbar-probe: Wayland clients for testing a compositor. Base's image carries
it for its desktop check.

Each connects as any client does: WAYLAND_DISPLAY names the socket, by path or
by a name in XDG_RUNTIME_DIR.

  globals            List the globals this client is offered.
  keylog [TITLE] [--app-id ID]
                     Open a window and print every keyboard event it gets.
  inputlog [TITLE] [--app-id ID]
                     Open a window and print every keyboard and pointer button event it gets.
  layer              Try to create a layer surface and say what happened.
  agent-surface      Open a crowbaros-agent overlay surface and stay mapped until closed.
  agent-driver WAYLAND_SOCK CTL_SOCK
                     Connect to Fulcrum's Agent Wayland socket and serve test ops on CTL_SOCK.
  animate [TITLE]    Open a window that animates on every frame callback.
  latency frames|input [--count N] [--size WxH] [--damage WxH] [--work-ms MS]
                     Time frame-callback animation or key-press presentation via wp_presentation.
  stream-watch TARGET [--seconds SECS] [--mode auto|dmabuf|shm] [--hold-ms MS] [--quiet-ms MS]
                     Watch a display or 0x... window over ext-image-copy-capture-v1 on a thread socket.
  guess INTERFACE... Ask for each interface by guessing its global number,
                     without being offered it. Fails if any bind is accepted.

These four open a maximized window with an app ID of their own, print
`focused` each time it gains the keyboard, and print one line for each other
thing that happens, until the compositor closes the connection:

  copy TEXT          org.crowbaros.ProbeCopy. On the keyboard, sets the
                     clipboard and the primary selection to TEXT: `copied`.
  paste              org.crowbaros.ProbePaste. On the keyboard, reads both:
                     `pasted clipboard=TEXT` and `pasted primary=TEXT`.
  drag TEXT          org.crowbaros.ProbeDrag. A button pressed on the window
                     starts a drag of TEXT: `drag started`, then
                     `drag finished` or `drag cancelled`.
  drop               org.crowbaros.ProbeDrop. Takes text dropped on the
                     window: `dropped TEXT`.
";

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("globals") => globals(),
        Some("keylog") => run_log(&args[1..], "crowbar-probe keylog", false),
        Some("inputlog") => run_log(&args[1..], "crowbar-probe inputlog", true),
        Some("layer") => layer(),
        Some("agent-surface") => agent_surface(),
        Some("agent-driver") if args.len() == 3 => {
            probe::agent_driver::run(std::path::Path::new(&args[1]), std::path::Path::new(&args[2]))
        }
        Some("animate") => {
            probe::stream_watch::run_animate(args.get(1).map_or("crowbar-probe animate", String::as_str))
        }
        Some("latency") => run_latency(&args[1..]),
        Some("stream-watch") if args.len() >= 2 => run_stream_watch_cli(&args[1..]),
        Some("guess") if args.len() > 1 => guess(&args[1..]),
        Some("copy") if args.len() == 2 => app(Role::Copy(args[1].clone())),
        Some("paste") if args.len() == 1 => app(Role::Paste),
        Some("drag") if args.len() == 2 => app(Role::Drag(args[1].clone())),
        Some("drop") if args.len() == 1 => app(Role::Drop),
        _ => {
            eprint!("{USAGE}");
            return std::process::ExitCode::from(2);
        }
    };
    if let Err(error) = result {
        eprintln!("crowbar-probe: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn client() -> Result<Client, Error> {
    Client::connect(&probe::display_path()?)
}

fn globals() -> Result<(), Error> {
    let client = client()?;
    let mut globals = client.globals.clone();
    globals.sort_by(|a, b| a.interface.cmp(&b.interface));
    for global in globals {
        println!("{} v{} (global {})", global.interface, global.version, global.name);
    }
    Ok(())
}

fn run_log(args: &[String], default_title: &str, with_pointer: bool) -> Result<(), Error> {
    let (title, app_id) = parse_log_args(args, default_title)?;
    log_window_input(&title, &app_id, with_pointer)
}

fn parse_log_args(args: &[String], default_title: &str) -> Result<(String, String), Error> {
    let mut title: Option<String> = None;
    let mut app_id = "org.crowbaros.Probe".to_string();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--app-id" {
            let Some(val) = args.get(i + 1) else {
                return Err("--app-id requires a value".into());
            };
            app_id.clone_from(val);
            i += 2;
        } else if title.is_none() {
            title = Some(args[i].clone());
            i += 1;
        } else {
            return Err(format!("unexpected argument {}", args[i]).into());
        }
    }
    Ok((title.unwrap_or_else(|| default_title.to_string()), app_id))
}

fn log_window_input(title: &str, app_id: &str, with_pointer: bool) -> Result<(), Error> {
    let start = Instant::now();
    let mut client = client()?;
    client.listen_to_keyboard()?;
    if with_pointer {
        client.listen_to_pointer()?;
    }
    let _window = client.open_toplevel(title, app_id, (480, 320), 0xff1e_6f8c)?;
    let mut out = std::io::stdout();
    writeln!(out, "{:8.3} window mapped", start.elapsed().as_secs_f64())?;
    out.flush()?;
    loop {
        client.wait_for_events(std::time::Duration::from_secs(1))?;
        if client.is_closed() {
            return Ok(());
        }
        for event in client.take_keys()? {
            let text = match event {
                KeyEvent::Enter { keys } => format!("enter held={keys:?}"),
                KeyEvent::Leave => "leave".into(),
                KeyEvent::Key { key, pressed } => {
                    format!("key {key} {}", if pressed { "pressed" } else { "released" })
                }
            };
            writeln!(out, "{:8.3} {text}", start.elapsed().as_secs_f64())?;
        }
        if with_pointer {
            for event in client.take_pointer_events()? {
                if let ("button", [_, _, Arg::Uint(button), Arg::Uint(state)]) = (event.name, event.args.as_slice()) {
                    let kind = if *state == wayland::wl_pointer::button_state::PRESSED {
                        "pressed"
                    } else {
                        "released"
                    };
                    writeln!(out, "{:8.3} button {button} {kind}", start.elapsed().as_secs_f64())?;
                }
            }
        }
        out.flush()?;
    }
}

fn layer() -> Result<(), Error> {
    let mut client = client()?;
    let window = client.open_layer(
        LayerRequest {
            namespace: "crowbar-probe",
            layer: 3,
            anchor: 1 | 4 | 8,
            size: (0, 60),
            exclusive_zone: 60,
            keyboard: 1,
        },
        0xffc0_2020,
    )?;
    println!("layer surface created, size {:?}", window.size);
    Ok(())
}

fn agent_surface() -> Result<(), Error> {
    let mut client = client()?;
    client.listen_to_keyboard()?;
    let window = client.open_layer(
        LayerRequest {
            namespace: "crowbaros-agent",
            layer: 3,
            anchor: 1 | 8,
            size: (240, 240),
            exclusive_zone: -1,
            keyboard: 2,
        },
        0xff20_4060,
    )?;
    let mut out = std::io::stdout();
    writeln!(out, "agent surface mapped, size {:?}", window.size)?;
    out.flush()?;
    loop {
        client.wait_for_events(std::time::Duration::from_secs(1))?;
        if client.is_closed() {
            return Ok(());
        }
        let _ = client.take_keys()?;
    }
}

/// How far past the last global this client was told about the guesses go.
const GUESS_PAST: u32 = 16;

fn guess(interfaces: &[String]) -> Result<(), Error> {
    let mut bound = 0;
    for interface in interfaces {
        let accepted = probe::guess_everywhere(&client, interface, GUESS_PAST)?;
        if accepted.is_empty() {
            println!("{interface}: refused at every number it could guess");
        } else {
            println!("{interface}: BOUND at {accepted:?}");
            bound += 1;
        }
    }
    if bound > 0 {
        return Err(format!("{bound} interfaces were bound without being offered").into());
    }
    Ok(())
}

fn app(role: Role) -> Result<(), Error> {
    let mut app = App::open(client()?, role)?;
    let mut out = std::io::stdout();
    app.run(&mut |line| {
        // A closed stdout ends nothing: the app keeps serving its text.
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    })
}

fn run_latency(args: &[String]) -> Result<(), Error> {
    let (mode, config) = probe::latency::parse_cli(args)?;
    let mut client = client()?;
    let mut out = std::io::stdout().lock();
    match mode {
        probe::latency::LatencyMode::Frames => {
            probe::latency::run_frames_streaming(&mut client, &config, &mut out, |_| {})
        }
        probe::latency::LatencyMode::Input => probe::latency::run_input_streaming(
            &mut client,
            &config,
            &mut out,
            || {
                let _ = writeln!(std::io::stderr(), "ready");
                let _ = std::io::stderr().flush();
            },
            |_| {},
        ),
    }
}

fn run_stream_watch_cli(args: &[String]) -> Result<(), Error> {
    let target = &args[0];
    let mut seconds = 2.0_f64;
    let mut mode = probe::stream_watch::StreamMode::Auto;
    let mut hold_ms = 0_u64;
    let mut quiet_ms = 0_u64;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--seconds" if i + 1 < args.len() => {
                seconds = args[i + 1].parse().map_err(|e| format!("invalid --seconds: {e}"))?;
                i += 2;
            }
            "--mode" if i + 1 < args.len() => {
                mode = match args[i + 1].as_str() {
                    "auto" => probe::stream_watch::StreamMode::Auto,
                    "dmabuf" => probe::stream_watch::StreamMode::Dmabuf,
                    "shm" => probe::stream_watch::StreamMode::Shm,
                    other => return Err(format!("invalid --mode {other:?}").into()),
                };
                i += 2;
            }
            "--hold-ms" if i + 1 < args.len() => {
                hold_ms = args[i + 1].parse().map_err(|e| format!("invalid --hold-ms: {e}"))?;
                i += 2;
            }
            "--quiet-ms" if i + 1 < args.len() => {
                quiet_ms = args[i + 1].parse().map_err(|e| format!("invalid --quiet-ms: {e}"))?;
                i += 2;
            }
            other => return Err(format!("unknown stream-watch flag {other:?}").into()),
        }
    }
    probe::stream_watch::run_stream_watch(target, seconds, mode, hold_ms, quiet_ms)
}
