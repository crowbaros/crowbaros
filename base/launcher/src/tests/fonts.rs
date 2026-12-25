use super::*;
use crowbar_theme::{fontconfig, typography::FontName};

const MANROPE: &[u8] = include_bytes!("../../../../libs/crowbar-ui/fonts/Manrope-Regular.ttf");

fn named(family: &str) -> Vec<u8> {
    let wide = |name: &str| name.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    let mut font = MANROPE.to_vec();
    for (from, to) in [(wide("Manrope"), wide(family)), (b"Manrope".to_vec(), family.into())] {
        assert_eq!(from.len(), to.len());
        while let Some(at) = font.windows(from.len()).position(|part| part == from) {
            font[at..at + to.len()].copy_from_slice(&to);
        }
    }
    font
}

struct Desktop {
    home: Home,
    server: Arc<ShellServer>,
    _backlight: TempDir,
}

impl Desktop {
    fn new() -> Self {
        let home = Home::new();
        let backlight = TempDir::new().unwrap();
        let server = test_shell_server(&home, &backlight, MAX_IN_FLIGHT);
        Self {
            home,
            server,
            _backlight: backlight,
        }
    }

    fn choose(&self, interface: &str) {
        let mut lock = self.home.store().lock_appearance().unwrap();
        let interface = FontName::new(interface).unwrap();
        lock.save_preferences(|saved| saved.typography.interface = interface)
            .unwrap();
    }

    fn ask(&self, family: &str) -> (Value, Vec<u8>) {
        let (mut client, served) = UnixStream::pair().unwrap();
        line::write_json_line(&mut client, &json!({"op": "desktop_font", "family": family})).unwrap();
        let server = self.server.clone();
        let serving = std::thread::spawn(move || {
            server.serve_shell_connection(served, Path::new("/nonexistent"), &mut FakeRunner::new());
        });
        let mut reader = io::BufReader::new(client);
        let header = line::read_buffered_bounded_bytes(&mut reader, 1024, false).unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        serving.join().unwrap();
        (serde_json::from_slice(&header).unwrap(), bytes)
    }
}

#[test]
fn the_shell_gets_the_files_of_the_fonts_in_use_from_the_persons_home_and_of_no_other() {
    let desktop = Desktop::new();
    let not_used = json!({"ok": false, "error": "The desktop does not use this font."});
    assert_eq!(desktop.ask("Mankind").0, not_used);
    assert_eq!(desktop.ask("../x").0["ok"], false);
    if ![fontconfig::LIST_PATH, fontconfig::SCAN_PATH]
        .iter()
        .all(|program| Path::new(program).exists())
    {
        return;
    }
    desktop.choose("Mankind");
    assert_eq!(desktop.ask("Mankind"), (json!({"ok": true, "bytes": []}), Vec::new()));
    let fonts = desktop.home.path().join(fontconfig::PERSONAL_FONTS);
    std::fs::create_dir_all(fonts.join("mine")).unwrap();
    let font = named("Mankind");
    std::fs::write(fonts.join("mine/mankind.ttf"), &font).unwrap();
    let (header, bytes) = desktop.ask("Mankind");
    assert_eq!(header, json!({"ok": true, "bytes": [font.len()]}));
    assert!(bytes == font);
    desktop.choose("Manrope");
    assert_eq!(desktop.ask("Mankind").0, not_used);
}
