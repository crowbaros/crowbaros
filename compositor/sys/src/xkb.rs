//! libxkbcommon: keymaps and keyboard state.
//!
//! The compositor compiles one keymap, shares its text with every client
//! through a sealed memfd, and keeps the state of the keys and modifiers
//! itself. The guard on what Fulcrum links allows this library; Fulcrum binds the
//! few functions it uses here, and nothing else.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    io,
    os::fd::OwnedFd,
    ptr::NonNull,
};

#[repr(C)]
struct RuleNames {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

#[expect(non_camel_case_types, reason = "C type names match libxkbcommon headers")]
type xkb_keycode_t = u32;
#[expect(non_camel_case_types, reason = "C type names match libxkbcommon headers")]
type xkb_mod_mask_t = u32;
#[expect(non_camel_case_types, reason = "C type names match libxkbcommon headers")]
type xkb_layout_index_t = u32;

const XKB_KEYMAP_FORMAT_TEXT_V1: c_int = 1;
const XKB_KEY_UP: c_int = 0;
const XKB_KEY_DOWN: c_int = 1;
const XKB_STATE_MODS_DEPRESSED: c_int = 1 << 0;
const XKB_STATE_MODS_LATCHED: c_int = 1 << 1;
const XKB_STATE_MODS_LOCKED: c_int = 1 << 2;
const XKB_STATE_LAYOUT_EFFECTIVE: c_int = 1 << 7;
const XKB_KEYSYM_CASE_INSENSITIVE: c_int = 1 << 0;
const XKB_COMPOSE_FEED_ACCEPTED: c_int = 1;
const XKB_COMPOSE_NOTHING: c_int = 0;
const XKB_COMPOSE_COMPOSED: c_int = 2;
const XKB_COMPOSE_CANCELLED: c_int = 3;
const COMPOSE_LOCALE: &CStr = c"en_US.UTF-8";
const CAPS_LOCK: &CStr = c"Lock";

#[link(name = "xkbcommon")]
unsafe extern "C" {
    fn xkb_context_new(flags: c_int) -> *mut c_void;
    fn xkb_context_unref(context: *mut c_void);
    fn xkb_keymap_new_from_names(context: *mut c_void, names: *const RuleNames, flags: c_int) -> *mut c_void;
    fn xkb_keymap_new_from_buffer(
        context: *mut c_void,
        buffer: *const c_char,
        length: usize,
        format: c_int,
        flags: c_int,
    ) -> *mut c_void;
    fn xkb_keymap_get_as_string(keymap: *mut c_void, format: c_int) -> *mut c_char;
    fn xkb_keymap_unref(keymap: *mut c_void);
    fn xkb_keymap_min_keycode(keymap: *mut c_void) -> xkb_keycode_t;
    fn xkb_keymap_max_keycode(keymap: *mut c_void) -> xkb_keycode_t;
    fn xkb_keymap_num_levels_for_key(keymap: *mut c_void, key: xkb_keycode_t, layout: xkb_layout_index_t) -> u32;
    fn xkb_keymap_key_get_syms_by_level(
        keymap: *mut c_void,
        key: xkb_keycode_t,
        layout: xkb_layout_index_t,
        level: u32,
        syms_out: *mut *const u32,
    ) -> c_int;
    fn xkb_utf32_to_keysym(ucs: u32) -> u32;
    fn xkb_keysym_from_name(name: *const c_char, flags: c_int) -> u32;
    fn xkb_state_new(keymap: *mut c_void) -> *mut c_void;
    fn xkb_state_unref(state: *mut c_void);
    fn xkb_state_update_key(state: *mut c_void, key: xkb_keycode_t, direction: c_int) -> c_int;
    fn xkb_state_serialize_mods(state: *mut c_void, components: c_int) -> xkb_mod_mask_t;
    fn xkb_state_serialize_layout(state: *mut c_void, components: c_int) -> xkb_layout_index_t;
    fn xkb_state_key_get_one_sym(state: *mut c_void, key: xkb_keycode_t) -> u32;
    fn xkb_state_key_get_utf8(state: *mut c_void, key: xkb_keycode_t, buffer: *mut c_char, size: usize) -> c_int;
    fn xkb_state_mod_name_is_active(state: *mut c_void, name: *const c_char, components: c_int) -> c_int;
    fn xkb_compose_table_new_from_locale(context: *mut c_void, locale: *const c_char, flags: c_int) -> *mut c_void;
    fn xkb_compose_table_unref(table: *mut c_void);
    fn xkb_compose_state_new(table: *mut c_void, flags: c_int) -> *mut c_void;
    fn xkb_compose_state_unref(state: *mut c_void);
    fn xkb_compose_state_feed(state: *mut c_void, keysym: u32) -> c_int;
    fn xkb_compose_state_reset(state: *mut c_void);
    fn xkb_compose_state_get_status(state: *mut c_void) -> c_int;
    fn xkb_compose_state_get_utf8(state: *mut c_void, buffer: *mut c_char, size: usize) -> c_int;
}

unsafe extern "C" {
    fn free(pointer: *mut c_void);
}

/// The names that choose a keymap. Empty fields take libxkbcommon's
/// defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeymapNames {
    pub rules: String,
    pub model: String,
    pub layout: String,
    pub variant: String,
    pub options: String,
}

/// The modifiers and layout as a client is told them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub depressed: u32,
    pub latched: u32,
    pub locked: u32,
    pub group: u32,
}

/// A compiled keymap, its text in a sealed memfd, and the keyboard's state.
pub struct Keyboard {
    context: NonNull<c_void>,
    keymap: NonNull<c_void>,
    state: NonNull<c_void>,
    /// The keymap's text, NUL-terminated, sealed so no client can change or
    /// shrink it.
    keymap_file: OwnedFd,
    keymap_size: u32,
}

impl Keyboard {
    pub fn new(names: &KeymapNames) -> io::Result<Self> {
        let field = |text: &str| {
            CString::new(text).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL in a keymap name"))
        };
        let (rules, model, layout, variant, options) = (
            field(&names.rules)?,
            field(&names.model)?,
            field(&names.layout)?,
            field(&names.variant)?,
            field(&names.options)?,
        );
        let pointer = |text: &CString| {
            if text.as_bytes().is_empty() {
                std::ptr::null()
            } else {
                text.as_ptr()
            }
        };
        let rule_names = RuleNames {
            rules: pointer(&rules),
            model: pointer(&model),
            layout: pointer(&layout),
            variant: pointer(&variant),
            options: pointer(&options),
        };
        // SAFETY: each call gets valid arguments or null where the library
        // allows it, and each result is checked for null before use. The
        // three objects are freed in `Drop`.
        unsafe {
            let context = NonNull::new(xkb_context_new(0)).ok_or_else(|| io::Error::other("no xkb context"))?;
            let Some(keymap) = NonNull::new(xkb_keymap_new_from_names(context.as_ptr(), &rule_names, 0)) else {
                xkb_context_unref(context.as_ptr());
                return Err(io::Error::other(format!("the keymap {names:?} did not compile")));
            };
            let Some(state) = NonNull::new(xkb_state_new(keymap.as_ptr())) else {
                xkb_keymap_unref(keymap.as_ptr());
                xkb_context_unref(context.as_ptr());
                return Err(io::Error::other("no xkb state"));
            };
            let text = xkb_keymap_get_as_string(keymap.as_ptr(), XKB_KEYMAP_FORMAT_TEXT_V1);
            if text.is_null() {
                xkb_state_unref(state.as_ptr());
                xkb_keymap_unref(keymap.as_ptr());
                xkb_context_unref(context.as_ptr());
                return Err(io::Error::other("the keymap has no text"));
            }
            let bytes = CStr::from_ptr(text).to_bytes_with_nul().to_vec();
            free(text.cast());
            let (keymap_file, keymap_size) = match sealed_file(&bytes) {
                Ok(file) => file,
                Err(error) => {
                    xkb_state_unref(state.as_ptr());
                    xkb_keymap_unref(keymap.as_ptr());
                    xkb_context_unref(context.as_ptr());
                    return Err(error);
                }
            };
            Ok(Keyboard {
                context,
                keymap,
                state,
                keymap_file,
                keymap_size,
            })
        }
    }

    /// A descriptor of the keymap's text, for one client, and its size.
    pub fn keymap(&self) -> io::Result<(OwnedFd, u32)> {
        Ok((self.keymap_file.try_clone()?, self.keymap_size))
    }

    /// A key went down or up. `keycode` is the XKB keycode, the evdev code
    /// plus 8. Returns whether the modifiers or layout changed.
    pub fn update(&mut self, keycode: u32, pressed: bool) -> bool {
        let direction = if pressed { XKB_KEY_DOWN } else { XKB_KEY_UP };
        // SAFETY: the state is valid for as long as `self`.
        unsafe { xkb_state_update_key(self.state.as_ptr(), keycode, direction) != 0 }
    }

    pub fn modifiers(&self) -> Modifiers {
        // SAFETY: the state is valid for as long as `self`.
        unsafe {
            let state = self.state.as_ptr();
            Modifiers {
                depressed: xkb_state_serialize_mods(state, XKB_STATE_MODS_DEPRESSED),
                latched: xkb_state_serialize_mods(state, XKB_STATE_MODS_LATCHED),
                locked: xkb_state_serialize_mods(state, XKB_STATE_MODS_LOCKED),
                group: xkb_state_serialize_layout(state, XKB_STATE_LAYOUT_EFFECTIVE),
            }
        }
    }

    /// Whether Caps Lock is on.
    pub fn caps_lock(&self) -> bool {
        // SAFETY: the state is valid for as long as `self`, and the name is
        // NUL-terminated.
        unsafe { xkb_state_mod_name_is_active(self.state.as_ptr(), CAPS_LOCK.as_ptr(), XKB_STATE_MODS_LOCKED) == 1 }
    }

    /// What a key types now, in UTF-8, into `text`: how many bytes, which is
    /// 0 for a key that types nothing, and for one that `composer` keeps as
    /// part of a character still to come. It goes into the caller's own
    /// buffer, for the caller to clear.
    pub fn typed(&self, keycode: u32, composer: Option<&mut Composer>, text: &mut [u8; TYPED_ROOM]) -> usize {
        if let Some(composer) = composer {
            match composer.feed(self.keysym(keycode), text) {
                Composed::Nothing => {}
                Composed::Waits => return 0,
                Composed::Text(length) => return length,
            }
        }
        // SAFETY: the state is valid for as long as `self`, and the library
        // writes at most `text.len()` bytes, the closing NUL among them.
        let length =
            unsafe { xkb_state_key_get_utf8(self.state.as_ptr(), keycode, text.as_mut_ptr().cast(), text.len()) };
        whole(length)
    }

    fn keysym(&self, keycode: u32) -> u32 {
        // SAFETY: the state is valid for as long as `self`.
        unsafe { xkb_state_key_get_one_sym(self.state.as_ptr(), keycode) }
    }
}

/// The room for what one key types, in bytes, with its closing NUL.
pub const TYPED_ROOM: usize = 64;

fn whole(length: c_int) -> usize {
    usize::try_from(length)
        .ok()
        .filter(|length| *length < TYPED_ROOM)
        .unwrap_or(0)
}

enum Composed {
    Nothing,
    Waits,
    Text(usize),
}

/// The keys pressed so far of a character that takes more than one, such as a
/// dead key and the letter after it.
pub struct Composer {
    context: NonNull<c_void>,
    table: NonNull<c_void>,
    state: NonNull<c_void>,
}

impl Composer {
    /// Reads the system's table of such characters, or `None` where it has
    /// none.
    pub fn new() -> Option<Self> {
        // SAFETY: each call gets valid arguments, and each result is checked
        // for null before use. The three objects are freed in `Drop`.
        unsafe {
            let context = NonNull::new(xkb_context_new(0))?;
            let Some(table) = NonNull::new(xkb_compose_table_new_from_locale(
                context.as_ptr(),
                COMPOSE_LOCALE.as_ptr(),
                0,
            )) else {
                xkb_context_unref(context.as_ptr());
                return None;
            };
            let Some(state) = NonNull::new(xkb_compose_state_new(table.as_ptr(), 0)) else {
                xkb_compose_table_unref(table.as_ptr());
                xkb_context_unref(context.as_ptr());
                return None;
            };
            Some(Composer { context, table, state })
        }
    }

    /// Forgets the keys pressed so far.
    pub fn reset(&mut self) {
        // SAFETY: the state is valid for as long as `self`.
        unsafe { xkb_compose_state_reset(self.state.as_ptr()) };
    }

    fn feed(&mut self, keysym: u32, text: &mut [u8; TYPED_ROOM]) -> Composed {
        // SAFETY: the state is valid for as long as `self`, and the library
        // writes at most `text.len()` bytes, the closing NUL among them.
        unsafe {
            if xkb_compose_state_feed(self.state.as_ptr(), keysym) != XKB_COMPOSE_FEED_ACCEPTED {
                return Composed::Waits;
            }
            match xkb_compose_state_get_status(self.state.as_ptr()) {
                XKB_COMPOSE_NOTHING => Composed::Nothing,
                XKB_COMPOSE_COMPOSED => {
                    let length = xkb_compose_state_get_utf8(self.state.as_ptr(), text.as_mut_ptr().cast(), text.len());
                    self.reset();
                    Composed::Text(whole(length))
                }
                XKB_COMPOSE_CANCELLED => {
                    self.reset();
                    Composed::Waits
                }
                _ => Composed::Waits,
            }
        }
    }
}

impl Drop for Composer {
    fn drop(&mut self) {
        // SAFETY: each was made in `new`, and nothing else frees them.
        unsafe {
            xkb_compose_state_unref(self.state.as_ptr());
            xkb_compose_table_unref(self.table.as_ptr());
            xkb_context_unref(self.context.as_ptr());
        }
    }
}

/// A keystroke resolved in layout 0 of an XKB keymap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyStroke {
    pub evdev: u32,
    pub shift: bool,
    pub level3: bool,
}

impl Keyboard {
    /// Finds an evdev keycode and shift/level3 modifiers to produce `keysym`
    /// in layout 0 of this keymap (scanning levels 0..4).
    fn lookup_keysym(&self, keysym: u32) -> Option<KeyStroke> {
        if keysym == 0 {
            return None;
        }
        // SAFETY: keymap is valid for as long as `self`; `syms_ptr` is only
        // read for the `count` elements libxkbcommon reports.
        unsafe {
            let min = xkb_keymap_min_keycode(self.keymap.as_ptr()).max(8);
            let max = xkb_keymap_max_keycode(self.keymap.as_ptr());
            for (level, shift, level3) in [
                (0u32, false, false),
                (1u32, true, false),
                (2u32, false, true),
                (3u32, true, true),
            ] {
                for keycode in min..=max {
                    if level >= xkb_keymap_num_levels_for_key(self.keymap.as_ptr(), keycode, 0) {
                        continue;
                    }
                    let mut syms_ptr: *const u32 = std::ptr::null();
                    let count =
                        xkb_keymap_key_get_syms_by_level(self.keymap.as_ptr(), keycode, 0, level, &mut syms_ptr);
                    if count > 0 && !syms_ptr.is_null() {
                        let syms = std::slice::from_raw_parts(syms_ptr, count as usize);
                        if syms.contains(&keysym) {
                            return Some(KeyStroke {
                                evdev: keycode - 8,
                                shift,
                                level3,
                            });
                        }
                    }
                }
            }
        }
        None
    }

    /// Finds an evdev keycode and shift/level3 modifiers to type `ch` in this
    /// keymap's first layout.
    pub fn lookup_char(&self, ch: char) -> Option<KeyStroke> {
        match ch {
            '\n' | '\r' => {
                return Some(KeyStroke {
                    evdev: 28, // KEY_ENTER
                    shift: false,
                    level3: false,
                });
            }
            '\t' => {
                return Some(KeyStroke {
                    evdev: 15, // KEY_TAB
                    shift: false,
                    level3: false,
                });
            }
            '\x08' => {
                return Some(KeyStroke {
                    evdev: 14, // KEY_BACKSPACE
                    shift: false,
                    level3: false,
                });
            }
            '\x1b' => {
                return Some(KeyStroke {
                    evdev: 1, // KEY_ESC
                    shift: false,
                    level3: false,
                });
            }
            _ => {}
        }
        // SAFETY: pure conversion from Unicode scalar value to XKB keysym.
        let sym = unsafe { xkb_utf32_to_keysym(ch as u32) };
        self.lookup_keysym(sym)
    }

    /// Resolves an XKB keysym name (case-insensitively) to a `KeyStroke` in
    /// this keymap's first layout.
    pub fn lookup_keysym_name(&self, name: &str) -> Option<KeyStroke> {
        let cname = CString::new(name).ok()?;
        // SAFETY: `cname` is a valid NUL-terminated string.
        let sym = unsafe { xkb_keysym_from_name(cname.as_ptr(), XKB_KEYSYM_CASE_INSENSITIVE) };
        self.lookup_keysym(sym)
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        // SAFETY: each was made in `new`, and nothing else frees them.
        unsafe {
            xkb_state_unref(self.state.as_ptr());
            xkb_keymap_unref(self.keymap.as_ptr());
            xkb_context_unref(self.context.as_ptr());
        }
    }
}

/// Compiles a keymap a client gave as text, such as a virtual keyboard's,
/// and returns libxkbcommon's own text of it in a sealed memfd, with its
/// size. What another client is then sent is the text the library wrote,
/// never the bytes it was given, and a keymap that does not compile is an
/// error.
pub fn recompile_keymap(text: &[u8]) -> io::Result<(OwnedFd, u32)> {
    // A client's size often counts the closing NUL; the parser wants none.
    let end = text.iter().rposition(|&byte| byte != 0).map_or(0, |last| last + 1);
    let text = &text[..end];
    if text.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an empty keymap"));
    }
    // SAFETY: the buffer is valid for `text.len()` bytes for the call, each
    // result is checked for null before use, and each object made here is
    // freed before returning.
    unsafe {
        let context = NonNull::new(xkb_context_new(0)).ok_or_else(|| io::Error::other("no xkb context"))?;
        let keymap = xkb_keymap_new_from_buffer(
            context.as_ptr(),
            text.as_ptr().cast(),
            text.len(),
            XKB_KEYMAP_FORMAT_TEXT_V1,
            0,
        );
        let Some(keymap) = NonNull::new(keymap) else {
            xkb_context_unref(context.as_ptr());
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the keymap did not compile"));
        };
        let written = xkb_keymap_get_as_string(keymap.as_ptr(), XKB_KEYMAP_FORMAT_TEXT_V1);
        let result = if written.is_null() {
            Err(io::Error::other("the keymap has no text"))
        } else {
            let bytes = CStr::from_ptr(written).to_bytes_with_nul().to_vec();
            free(written.cast());
            sealed_file(&bytes)
        };
        xkb_keymap_unref(keymap.as_ptr());
        xkb_context_unref(context.as_ptr());
        result
    }
}

/// A memfd holding `bytes`, sealed against writes, shrinking, and growing,
/// so that a client can map it and change nothing.
fn sealed_file(bytes: &[u8]) -> io::Result<(OwnedFd, u32)> {
    use rustix::fs::{MemfdFlags, SealFlags};
    let file = rustix::fs::memfd_create("fulcrum-keymap", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
    let mut written = 0;
    while written < bytes.len() {
        written += rustix::io::write(&file, &bytes[written..])?;
    }
    rustix::fs::fcntl_add_seals(
        &file,
        SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL,
    )?;
    let size = u32::try_from(bytes.len()).map_err(|_| io::Error::other("a keymap over 4 GiB"))?;
    Ok((file, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT_SHIFT: u32 = 42 + 8;
    const KEY_A: u32 = 30 + 8;
    const XKB_KEY_A: u32 = 0x41;
    const XKB_KEY_LOWER_A: u32 = 0x61;

    #[test]
    fn a_clients_keymap_is_recompiled_and_a_broken_one_is_refused() {
        let text = b"xkb_keymap {\n\
            xkb_keycodes \"t\" { minimum = 8; maximum = 10; <K1> = 9; <K2> = 10; };\n\
            xkb_types \"t\" { include \"complete\" };\n\
            xkb_compatibility \"t\" { include \"complete\" };\n\
            xkb_symbols \"t\" { key <K1> {[Greek_alpha]}; key <K2> {[a]}; };\n\
            };\n\0";
        let (file, size) = recompile_keymap(text).unwrap();
        let mut written = vec![0u8; size as usize];
        rustix::io::pread(&file, &mut written, 0).unwrap();
        let written = String::from_utf8_lossy(&written);
        assert!(written.starts_with("xkb_keymap"), "{written}");
        // The library may write the keysym by name or by number.
        assert!(
            written.contains("Greek_alpha") || written.contains("0x7e1"),
            "{written}"
        );
        assert!(rustix::io::write(&file, b"x").is_err(), "the copy is sealed");
        assert!(recompile_keymap(b"not a keymap").is_err());
        assert!(recompile_keymap(b"\0\0").is_err());
    }

    #[test]
    fn the_default_keymap_compiles_and_its_text_is_sealed() {
        let keyboard = Keyboard::new(&KeymapNames::default()).unwrap();
        let (file, size) = keyboard.keymap().unwrap();
        assert!(size > 1000);
        let mut start = [0u8; 16];
        rustix::io::pread(&file, &mut start, 0).unwrap();
        assert!(start.starts_with(b"xkb_keymap"));
        assert!(
            rustix::io::pwrite(&file, b"x", 0).is_err(),
            "a client could change the keymap"
        );
    }

    #[test]
    fn shift_changes_the_modifiers_and_the_keysym() {
        let mut keyboard = Keyboard::new(&KeymapNames::default()).unwrap();
        assert_eq!(keyboard.keysym(KEY_A), XKB_KEY_LOWER_A);
        assert!(keyboard.update(LEFT_SHIFT, true));
        assert_ne!(keyboard.modifiers().depressed, 0);
        assert_eq!(keyboard.keysym(KEY_A), XKB_KEY_A);
        assert!(keyboard.update(LEFT_SHIFT, false));
        assert_eq!(keyboard.modifiers(), Modifiers::default());
    }

    fn types(keyboard: &Keyboard, composer: Option<&mut Composer>, keycode: u32) -> String {
        let mut text = [0u8; TYPED_ROOM];
        let length = keyboard.typed(keycode, composer, &mut text);
        String::from_utf8(text[..length].to_vec()).unwrap()
    }

    #[test]
    fn a_key_types_what_the_modifiers_and_caps_lock_make_of_it() {
        const CAPS: u32 = 58 + 8;
        let mut keyboard = Keyboard::new(&KeymapNames::default()).unwrap();
        assert_eq!(types(&keyboard, None, KEY_A), "a");
        assert_eq!(types(&keyboard, None, LEFT_SHIFT), "");
        keyboard.update(LEFT_SHIFT, true);
        assert_eq!(types(&keyboard, None, KEY_A), "A");
        assert!(!keyboard.caps_lock());
        keyboard.update(LEFT_SHIFT, false);
        keyboard.update(CAPS, true);
        keyboard.update(CAPS, false);
        assert!(keyboard.caps_lock());
        assert_eq!(types(&keyboard, None, KEY_A), "A");
    }

    #[test]
    fn a_dead_key_and_the_letter_after_it_type_one_character() {
        const APOSTROPHE: u32 = 40 + 8;
        const KEY_E: u32 = 18 + 8;
        let Some(mut composer) = Composer::new() else {
            return crate::skip::skipped("no table of composed characters");
        };
        let keyboard = Keyboard::new(&KeymapNames {
            layout: "us".into(),
            variant: "intl".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(types(&keyboard, Some(&mut composer), KEY_A), "a");
        assert_eq!(types(&keyboard, Some(&mut composer), APOSTROPHE), "");
        assert_eq!(types(&keyboard, Some(&mut composer), KEY_E), "\u{e9}");
        assert_eq!(types(&keyboard, Some(&mut composer), APOSTROPHE), "");
        composer.reset();
        assert_eq!(types(&keyboard, Some(&mut composer), KEY_E), "e");
    }

    #[test]
    fn a_name_with_a_nul_is_refused() {
        let names = KeymapNames {
            layout: "u\0s".into(),
            ..Default::default()
        };
        assert!(Keyboard::new(&names).is_err());
    }

    #[test]
    fn looks_up_ascii_shifted_and_named_keys_in_default_keymap() {
        let keyboard = Keyboard::new(&KeymapNames::default()).unwrap();
        assert_eq!(
            keyboard.lookup_char('a'),
            Some(KeyStroke {
                evdev: 30,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_char('A'),
            Some(KeyStroke {
                evdev: 30,
                shift: true,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_char('!'),
            Some(KeyStroke {
                evdev: 2,
                shift: true,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_char('\n'),
            Some(KeyStroke {
                evdev: 28,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_keysym_name("Return"),
            Some(KeyStroke {
                evdev: 28,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_keysym_name("BackSpace"),
            Some(KeyStroke {
                evdev: 14,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_keysym_name("Tab"),
            Some(KeyStroke {
                evdev: 15,
                shift: false,
                level3: false
            })
        );
        assert_eq!(
            keyboard.lookup_keysym_name("Escape"),
            Some(KeyStroke {
                evdev: 1,
                shift: false,
                level3: false
            })
        );
        if let Ok(intl) = Keyboard::new(&KeymapNames {
            layout: "us".into(),
            variant: "altgr-intl".into(),
            ..Default::default()
        }) {
            let e_acute = intl.lookup_char('é').expect("altgr-intl defines é on level 2");
            assert!(e_acute.level3);
        }
    }
}
