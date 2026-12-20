use std::path::{Path, PathBuf};

use fulcrum_sys::libinput::{Input, InputEvent};

use super::Tty;
use crate::{State, geometry::Rect, log};

const KEY_LEFTCTRL: u32 = 29;
const KEY_RIGHTCTRL: u32 = 97;
const KEY_LEFTALT: u32 = 56;
const KEY_RIGHTALT: u32 = 100;
const KEY_F1: u32 = 59;
const KEY_F10: u32 = 68;
const KEY_F11: u32 = 87;
const KEY_F12: u32 = 88;
const KEY_DELETE: u32 = 111;

/// What a key does before any client hears it, with the Ctrl and Alt held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chord {
    /// Ctrl+Alt+F1 to F12: the virtual terminal to switch to.
    SwitchTo(u32),
    /// Ctrl+Alt+Del.
    CtrlAltDel,
}

/// The backend's chord a key press makes, with the keys already held.
fn chord(held: &[u32], key: u32, pressed: bool) -> Option<Chord> {
    let control = held.iter().any(|key| [KEY_LEFTCTRL, KEY_RIGHTCTRL].contains(key));
    let alt = held.iter().any(|key| [KEY_LEFTALT, KEY_RIGHTALT].contains(key));
    if !(pressed && control && alt) {
        return None;
    }
    match key {
        KEY_F1..=KEY_F10 => Some(Chord::SwitchTo(key - KEY_F1 + 1)),
        KEY_F11 => Some(Chord::SwitchTo(11)),
        KEY_F12 => Some(Chord::SwitchTo(12)),
        KEY_DELETE => Some(Chord::CtrlAltDel),
        _ => None,
    }
}

/// Says `ctrl-alt-del` at Base's socket, on a thread of its own, so that a
/// slow listener never holds up a frame.
fn say_ctrl_alt_del(socket: &Path) {
    let socket = socket.to_owned();
    let said = std::thread::Builder::new().name("ctrl-alt-del".into()).spawn(move || {
        use std::io::Write;
        let result = std::os::unix::net::UnixStream::connect(&socket).and_then(|mut stream| {
            stream.set_write_timeout(Some(std::time::Duration::from_secs(2)))?;
            stream.write_all(b"ctrl-alt-del\n")
        });
        if let Err(error) = result {
            log::warning!("could not say ctrl-alt-del at {}: {error}", socket.display());
        }
    });
    if let Err(error) = said {
        log::warning!("could not say ctrl-alt-del: {error}");
    }
}

/// Every `/dev/input/event*`, in order.
fn input_devices() -> Vec<PathBuf> {
    let mut devices: Vec<PathBuf> = std::fs::read_dir("/dev/input").map_or_default(|entries| {
        entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("event"))
            })
            .collect()
    });
    devices.sort();
    devices
}

/// Adds every input device libinput does not have yet, and returns the ones
/// it would not take.
pub(super) fn add_input_devices(input: &mut Input) -> Vec<PathBuf> {
    input_devices()
        .into_iter()
        .filter(|path| {
            let sysname = path.file_name().map(|name| name.to_string_lossy().into_owned());
            !sysname.is_some_and(|sysname| input.has_device(&sysname)) && !input.add_device(path)
        })
        .collect()
}

impl Tty {
    pub(super) fn handle_input(&mut self, state: &mut State, event: InputEvent) {
        match event {
            InputEvent::DeviceAdded { sysname, name, .. } => {
                log::info!("input device added name={name} sysname={sysname}");
            }
            InputEvent::DeviceRemoved { sysname } => log::info!("input device removed sysname={sysname}"),
            InputEvent::Key { key, pressed, time, .. } => {
                if pressed {
                    self.modifiers.push(key);
                } else {
                    self.modifiers.retain(|held| *held != key);
                }
                match chord(&self.modifiers, key, pressed) {
                    Some(Chord::SwitchTo(terminal)) => {
                        log::info!("switching to virtual terminal {terminal}");
                        if let Err(error) = self.session.borrow_mut().switch_session(terminal as i32) {
                            log::warning!("could not switch: {error}");
                        }
                        return;
                    }
                    // Allow Ctrl-Alt-Del while locked: physical keyboard access equals power-button access.
                    Some(Chord::CtrlAltDel) if self.ctrl_alt_del.is_some() => {
                        if let Some(socket) = &self.ctrl_alt_del {
                            log::info!("ctrl-alt-del said socket={}", socket.display());
                            say_ctrl_alt_del(socket);
                        }
                        return;
                    }
                    _ => {}
                }
                state.handle_key(key, pressed, time);
            }
            InputEvent::Motion { time, dx, dy } => state.pointer_moved_by(dx, dy, time),
            InputEvent::MotionAbsolute { time, x, y } => {
                let bounds = state
                    .outputs()
                    .iter()
                    .map(crate::Output::rect)
                    .reduce(|a, b| a.union(&b))
                    .unwrap_or(Rect::new(0, 0, 1, 1));
                state.pointer_moved_at(
                    f64::from(bounds.x) + x * f64::from(bounds.width),
                    f64::from(bounds.y) + y * f64::from(bounds.height),
                    time,
                );
            }
            InputEvent::Button { time, button, pressed } => state.pointer_button(button, pressed, time),
            InputEvent::Scroll {
                time,
                horizontal,
                vertical,
            } => state.pointer_axis(horizontal, vertical, time),
            InputEvent::PinchBegin { time, fingers } => state.pointer_gesture_pinch_begin(time, fingers),
            InputEvent::PinchUpdate {
                time,
                dx,
                dy,
                scale,
                rotation,
            } => state.pointer_gesture_pinch_update(time, dx, dy, scale, rotation),
            InputEvent::PinchEnd { time, cancelled } => {
                state.pointer_gesture_pinch_end(time, cancelled);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn ctrl_alt_del_is_the_backends_chord_with_either_ctrl_and_alt() {
        for held in [
            [KEY_LEFTCTRL, KEY_LEFTALT],
            [KEY_RIGHTCTRL, KEY_RIGHTALT],
            [KEY_LEFTALT, KEY_RIGHTCTRL],
        ] {
            let mut keys = held.to_vec();
            keys.push(KEY_DELETE);
            assert_eq!(chord(&keys, KEY_DELETE, true), Some(Chord::CtrlAltDel), "{held:?}");
        }
    }

    #[test]
    fn delete_without_both_or_released_is_no_chord() {
        assert_eq!(chord(&[KEY_LEFTCTRL, KEY_DELETE], KEY_DELETE, true), None);
        assert_eq!(chord(&[KEY_LEFTALT, KEY_DELETE], KEY_DELETE, true), None);
        assert_eq!(chord(&[KEY_DELETE], KEY_DELETE, true), None);
        assert_eq!(chord(&[KEY_LEFTCTRL, KEY_LEFTALT], KEY_DELETE, false), None);
    }

    #[test]
    fn ctrl_alt_f_keys_still_switch_virtual_terminals() {
        let held = [KEY_LEFTCTRL, KEY_LEFTALT];
        assert_eq!(chord(&held, KEY_F1, true), Some(Chord::SwitchTo(1)));
        assert_eq!(chord(&held, KEY_F10, true), Some(Chord::SwitchTo(10)));
        assert_eq!(chord(&held, KEY_F12, true), Some(Chord::SwitchTo(12)));
    }

    #[test]
    fn ctrl_alt_del_is_said_at_the_socket() {
        let dir = std::env::temp_dir().join(format!("fulcrum-cad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("socket");
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        say_ctrl_alt_del(&socket);
        let (mut stream, _) = listener.accept().unwrap();
        let mut said = String::new();
        io::Read::read_to_string(&mut stream, &mut said).unwrap();
        assert_eq!(said, "ctrl-alt-del\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_said_at_the_socket_is_the_reboot_shortcuts_message() {
        let dir = std::env::temp_dir().join(format!("fulcrum-cad-message-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("socket");
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        say_ctrl_alt_del(&socket);
        let (mut stream, _) = listener.accept().unwrap();
        let mut said = Vec::new();
        io::Read::read_to_end(&mut stream, &mut said).unwrap();
        assert_eq!(
            said,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/ctrl-alt-del/ctrl-alt-del.request.txt"
            ))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
