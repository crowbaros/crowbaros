use crowbar_actions::describe::{ActionId, descriptor_for};
use crowbar_actions::software;
use std::fmt::Write as _;

pub(crate) fn usage() -> String {
    let mut out = String::from(
        "Usage:\n\
         \x20 crowbar describe [<thing> [<act>]]\n\
         \x20 crowbar quote [text] [options]\n\
         \x20 crowbar web-app <address>\n\
         \x20 crowbar <thing> <act> [--json] [--input <json|->] [options]\n\
         \x20 crowbar --version | --help\n\n\
         Actions:\n",
    );
    for id in ActionId::ALL {
        let summary = descriptor_for(*id).summary;
        let _ = match id.words()[..] {
            [thing, group, act] => writeln!(out, "  {thing} {group} {act:<7} {summary}"),
            _ => writeln!(out, "  {} {:<12} {summary}", id.thing(), id.act()),
        };
    }
    out
}

pub(crate) fn action_help(id: ActionId) -> String {
    let desc = descriptor_for(id);
    match id {
        ActionId::ViewerInfo
        | ActionId::ViewerFrame
        | ActionId::ViewerPage
        | ActionId::ViewerText
        | ActionId::ViewerOpen
        | ActionId::ViewerCompare
        | ActionId::ViewerJump => format!(
            "Usage: crowbar viewer {0} {1} [--json]\n       crowbar viewer {0} --input <json|-> [--json]\n\n{2}\n",
            id.act(),
            crowbar_actions::describe::viewer_usage(id),
            desc.description
        ),
        ActionId::GitClone => format!(
            "Usage: crowbar git clone <remote> <destination> [--json]\n       crowbar git clone --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::AppearanceGet => format!("Usage: crowbar appearance get [--json]\n\n{}\n", desc.description),
        ActionId::AppearanceSet => format!(
            "Usage: crowbar appearance set [--theme <theme-id>] \\\n\
             \x20                            [--wallpaper <background>] \\\n\
             \x20                            [--interface-font <name>] \\\n\
             \x20                            [--monospace-font <name>] \\\n\
             \x20                            [--text-size <11|12|13|14|15|16|18|20>] \\\n\
             \x20                            [--icon-treatment <outline|solid|duotone>] \\\n\
             \x20                            [--folder-color <accent|blue|teal|gold|rose|violet|neutral>] \\\n\
             \x20                            [--app-icons <own|pack-id>] \\\n\
             \x20                            [--cursor-family <outline|solid|duotone>] \\\n\
             \x20                            [--cursor-size <20|24|32|40|48>] \\\n\
             \x20                            [--style <crowbar|sharp|soft|minimal>] \\\n\
             \x20                            [--density <compact|comfortable|spacious>] \\\n\
             \x20                            [--corners <inherit|square|rounded|soft>] \\\n\
             \x20                            [--frame-border <inherit|none|thin|bold>] \\\n\
             \x20                            [--bar-and-dock <inherit|small|medium|large>] \\\n\
             \x20                            [--expected-revision <number>] \\\n\
             \x20                            [--reduced-motion <true|false>] \\\n\
             \x20                            [--lock-layout <centered|left|split|minimal>] \\\n\
             \x20                            [--lock-card-timeout <never|10s|30s|1m>] \\\n\
             \x20                            [--lock-card-reveal <keyboard|mouse|both>] \\\n\
             \x20                            [--lock-clock-dim <0-50>] \\\n\
             \x20                            [--lock-hide-clock <true|false>] \\\n\
             \x20                            [--lock-wallpaper <background|id|@solid|@gradient|@desktop>] \\\n\
             \x20                            [--lock-fit <fill|fit|center>] \\\n\
             \x20                            [--lock-dim <0-80>] \\\n\
             \x20                            [--lock-tint <on|off>] \\\n\
             \x20                            [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::AppearanceUndo => format!(
            "Usage: crowbar appearance undo [--expected-revision <number>] [--json]\n       crowbar appearance undo --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::AppearanceReset => format!(
            "Usage: crowbar appearance reset [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::AppearanceSync => format!(
            "Usage: crowbar appearance sync [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeShow | ActionId::ThemeRestore => format!(
            "Usage: crowbar theme {0} <id> [--json]\n       crowbar theme {0} --input <json|-> [--json]\n\n{1}\n",
            id.act(),
            desc.description
        ),
        ActionId::ThemeReset | ActionId::ThemeDelete => format!(
            "Usage: crowbar theme {0} <id> --expected-version <version> [--json]\n       crowbar theme {0} --input <json|-> [--json]\n\n{1}\n",
            id.act(),
            desc.description
        ),
        ActionId::ThemeCreate | ActionId::ThemeEdit => {
            let arguments = if id == ActionId::ThemeCreate {
                "<name> [--from <theme-id> | --counterpart <theme-id> | --image <path>\n        | --import omarchy <folder-or-colors.toml>\n        | --import omarchy https://themes.omarchy.org/themes/SLUG [--all-wallpapers]\n        | --import omarchy <marketplace-slug> [--all-wallpapers]\n        | --import omarchy https://github.com/OWNER/REPO[/tree/REF] [--all-wallpapers]\n        | --import base16 <scheme.yaml> | --import base24 <scheme.yaml>\n        | --import ghostty <theme-file>]\n       [--color <role>=#rrggbb]..."
            } else {
                "<id> --expected-version <version> [--name <name>]\n       [--image <path> | --add <path> | --select <index> | --remove <index>]\n       [(--color <role>=#rrggbb)... | --relink <role> | --correct]"
            };
            format!(
                "Usage: crowbar theme {} {arguments}\n       [--appearance dark|light] [--study natural|muted|vivid|monochrome]\n       [--accent '#rrggbb'] [--json]\n       crowbar theme {} --input <json|-> [--json]\n\n{}\n\nUse absolute paths in JSON input. Command arguments may use relative paths.\n",
                id.act(),
                id.act(),
                desc.description
            )
        }
        ActionId::ThemeArtwork => format!(
            "Usage: crowbar theme artwork [--json]\n       crowbar theme artwork --offer <offer> --prompt <text> [--reference <absolute-path>] [--json]\n       crowbar theme artwork --offer <offer> --image <absolute-path> [--json]\n       crowbar theme artwork --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeExport => format!(
            "Usage: crowbar theme export --theme <id> --expected-version <version> --author <credit> --license <terms> --to <folder> [--confirm <review>] [--json]\n\
             \x20      crowbar theme export --bundle <path> [--parent <path>]... [--include <wallpaper-id>]... --to <folder> [--confirm <review>] [--json]\n\
             \x20      crowbar theme export --bundle <v1-path> --author <credit> --license <terms> --to <folder> [--confirm <review>] [--json]\n\
             \x20      crowbar theme export --input <json|-> [--json]\n\n{}\n\nChoose CC-BY-4.0 or CC0-1.0 for your work. Use absolute paths in JSON input.\n",
            desc.description
        ),
        ActionId::ThemeFavorite => format!(
            "Usage: crowbar theme favorite <id> [--remove] [--json]\n       crowbar theme favorite --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeMarketplace => format!(
            "Usage: crowbar theme marketplace [<words>] [--appearance dark|light] [--offset <number>] [--json]\n       crowbar theme marketplace --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeList => format!(
            "Usage: crowbar theme list [--offset <number>] [--hidden] [--json]\n       crowbar theme list --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemePreview => format!(
            "Usage: crowbar theme preview <id> [<background>] [--json]\n       crowbar theme preview --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeCancel => format!(
            "Usage: crowbar theme cancel <trial-id> [--json]\n       crowbar theme cancel --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeApply => format!(
            "Usage: crowbar theme apply <id> [<background>] [--trial <trial-id>] [--json]\n       crowbar theme apply --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperSet => format!(
            "Usage: crowbar wallpaper set <background|id|@solid|@gradient> [--lock] [--json]\n       crowbar wallpaper set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperPin => format!(
            "Usage: crowbar wallpaper pin <image> [--lock] [--json]\n       crowbar wallpaper pin --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperFollow => format!(
            "Usage: crowbar wallpaper follow [--lock] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperList => format!(
            "Usage: crowbar wallpaper list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperAdd => format!(
            "Usage: crowbar wallpaper add <image> [--generated] [--json]\n       crowbar wallpaper add --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperRemove => format!(
            "Usage: crowbar wallpaper remove <id> [--json]\n       crowbar wallpaper remove --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperAdjust => format!(
            "Usage: crowbar wallpaper adjust [--lock] [--fit fill|fit|center] [--dim <0-80>] [--tint on|off] [--keep on|off] [--json]\n       crowbar wallpaper adjust --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::WallpaperNext => format!(
            "Usage: crowbar wallpaper next [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeUpdate => format!(
            "Usage: crowbar theme update ID [PATH | --download ID | --rollback | --pin | --unpin] [--accept CODE] [--json]\n\
             \x20      crowbar theme update --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeDownload => format!(
            "Usage: crowbar theme download REPOSITORY --revision COMMIT --sha256 DIGEST [--json]\n\
             \x20      crowbar theme download --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeInstall => format!(
            "Usage: crowbar theme install <folder|theme.json|tar|tar.gz|--download ID> [--as ID] [--review] [--sha256 DIGEST] [--json]\n\
             \x20      crowbar theme install --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::ThemeValidate => format!(
            "Usage: crowbar theme validate <path> [--parent <path>] [--json]\n\
             \x20      crowbar theme validate --input <json|-> [--json]\n\n{}\n\nUse absolute paths in JSON input. Command arguments may use relative paths.\n",
            desc.description
        ),
        ActionId::DefaultAppsGet => format!(
            "Usage: crowbar default-apps get [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::DefaultAppsSet => format!(
            "Usage: crowbar default-apps set <browser|terminal|file-manager|text-editor|viewer|media-player> <id> [--json]\n       crowbar default-apps set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::AppsList => format!(
            "Usage: crowbar apps list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::AppsOpenFolder => format!(
            "Usage: crowbar apps open-folder <files|terminal> <path> [--for <agent|person>] [--json]\n       crowbar apps open-folder --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::AppsStart => format!(
            "Usage: crowbar apps start <id> [file-or-link ...] [--for <agent|person>] [--json]\n\
             \x20      crowbar apps start --id <id> [--file <path>]... [--link <uri>] [--for <agent|person>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SpellingGet => format!(
            "Usage: crowbar spelling get [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SpellingSet => format!(
            "Usage: crowbar spelling set --enabled <true|false> [--json]\n       crowbar spelling set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::SpellingAdd | ActionId::SpellingRemove => format!(
            "Usage: crowbar spelling {0} <word> [--json]\n       crowbar spelling {0} --input <json|-> [--json]\n\n{1}",
            id.act(),
            desc.description
        ),
        ActionId::FontsList | ActionId::IconPacksList => format!(
            "Usage: crowbar {} list [--json] [--input <json|->]\n\n{}\n",
            id.thing(),
            desc.description
        ),
        ActionId::FontsInstall | ActionId::IconPacksInstall | ActionId::IconPacksRemove => format!(
            "Usage: crowbar {0} {1} <id> [--json]\n       crowbar {0} {1} --input <json|-> [--json]\n\n{2}\n",
            id.thing(),
            id.act(),
            desc.description
        ),
        ActionId::FontsAdd => format!(
            "Usage: crowbar fonts add <file>... [--json]\n       crowbar fonts add --input <json|-> [--json]\n\n{}\n\nUse absolute paths in JSON input. Command arguments may use relative paths.\n",
            desc.description
        ),
        ActionId::FontsRemove => format!(
            "Usage: crowbar fonts remove <name|id> [--json]\n       crowbar fonts remove --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::TimeFormatGet => format!(
            "Usage: crowbar time-format get [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::TimeFormatSet => format!(
            "Usage: crowbar time-format set <12-hour|24-hour> [--json]\n       crowbar time-format set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::InputGet => format!("Usage: crowbar input get [--json]\n\n{}\n", desc.description),
        ActionId::InputSet => format!(
            "Usage: crowbar input set [--layout <code>] \\\n\
             \x20                       [--repeat-rate <10..80>] \\\n\
             \x20                       [--repeat-delay <150..1000>] \\\n\
             \x20                       [--pointer-speed <-10..10>] \\\n\
             \x20                       [--natural-scroll <true|false>] \\\n\
             \x20                       [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::RemoteEnable => format!(
            "Usage: crowbar remote enable [--port <https-port>] [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::RemotePair => format!(
            "Usage: crowbar remote pair [--read-only | --scope <scope>...] [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::RemoteName => format!(
            "Usage: crowbar remote name <display-name> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::RemoteRevoke => format!("Usage: crowbar remote revoke <id> [--json]\n\n{}\n", desc.description),
        ActionId::RemoteDisable | ActionId::RemoteStatus | ActionId::RemoteDevices => {
            format!("Usage: crowbar remote {} [--json]\n\n{}\n", id.act(), desc.description)
        }
        ActionId::RecordStart => format!(
            "Usage: crowbar record start [--display <name> | --window <id> | --region <display>:<x>,<y>,<width>x<height>] \\\n\
             \x20                           [--no-pointer] [--no-sound] [--microphone] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::RecordStop
        | ActionId::RecordStatus
        | ActionId::RecordPause
        | ActionId::RecordResume
        | ActionId::RecordDiscard => {
            format!("Usage: crowbar record {} [--json]\n\n{}\n", id.act(), desc.description)
        }
        ActionId::SystemCopyCreate | ActionId::SystemCopyList | ActionId::SystemCopyApplied => {
            format!(
                "Usage: crowbar system-copy {} [--json]\n\n{}\n",
                id.act(),
                desc.description
            )
        }
        ActionId::SystemCopyRun => format!(
            "Usage: crowbar system-copy run <id> [--cwd <folder>] [--timeout-seconds <1..150>] [--json] -- <program> [<argument>...]\n       crowbar system-copy run --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::SystemCopyChanges => format!(
            "Usage: crowbar system-copy changes <id> [--from <number>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SystemCopyApply => format!(
            "Usage: crowbar system-copy apply <id> --digest <digest> [--json] [--prepare] -- <path> [<path>...]\n       crowbar system-copy apply --input <json|-> [--json] [--prepare]\n\n{}\n\n--prepare prints the act as root and asks for nothing.\n",
            desc.description
        ),
        ActionId::SystemCopyUndo => format!(
            "Usage: crowbar system-copy undo <record> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SystemCopyDiscard => format!(
            "Usage: crowbar system-copy discard <id> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::TimeZoneGet => format!("Usage: crowbar time-zone get [--json]\n\n{}\n", desc.description),
        ActionId::TimeZoneList => format!(
            "Usage: crowbar time-zone list [<search>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::TimeZoneSet => format!(
            "Usage: crowbar time-zone set <zone> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ClockStatus => format!("Usage: crowbar clock status [--json]\n\n{}\n", desc.description),
        ActionId::ZoneSuggestionsGet => {
            format!("Usage: crowbar zone-suggestions get [--json]\n\n{}\n", desc.description)
        }
        ActionId::ZoneSuggestionsSet => format!(
            "Usage: crowbar zone-suggestions set <on|off> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoundGet => format!("Usage: crowbar sound get [--json]\n\n{}\n", desc.description),
        ActionId::SoundSet => format!(
            "Usage: crowbar sound set <output|input> <id> <name> (--default | --volume <0..{}> | --mute <true|false>) [--json]\n       crowbar sound set --input <json|-> [--json]\n\n{}\n",
            crowbar_actions::sound::MAX_VOLUME_PERCENT,
            desc.description
        ),
        ActionId::BluetoothGet => format!("Usage: crowbar bluetooth get [--json]\n\n{}\n", desc.description),
        ActionId::BluetoothSet => format!(
            "Usage: crowbar bluetooth set --powered <true|false> [--adapter <address>] [--json]\n       crowbar bluetooth set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::BluetoothScan => format!(
            "Usage: crowbar bluetooth scan [--seconds <1..{}>] [--json]\n       crowbar bluetooth scan --input <json|-> [--json]\n\n{}\n",
            crowbar_actions::bluetooth::MAX_SCAN_SECONDS,
            desc.description
        ),
        ActionId::BluetoothPair
        | ActionId::BluetoothConnect
        | ActionId::BluetoothDisconnect
        | ActionId::BluetoothRemove => format!(
            "Usage: crowbar bluetooth {act} <address> [<name>] [--json]\n       crowbar bluetooth {act} --input <json|-> [--json]\n\n{}\n",
            desc.description,
            act = desc.act
        ),
        ActionId::NetworkGet => format!("Usage: crowbar network get [--json]\n\n{}\n", desc.description),
        ActionId::NetworkSet => format!(
            "Usage: crowbar network set --powered <true|false> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::NetworkScan => format!(
            "Usage: crowbar network scan [--adapter <name>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::NetworkConnect => format!(
            "Usage: crowbar network connect [--security <open|psk|8021x>] [--adapter <name>] \\\n\
             \x20                              [--passphrase-file <path>] [--json] [--] <ssid>\n\
             \x20      crowbar network connect --input <json|-> [--json]\n\n\
             Put -- before a name that starts with a dash.\n\n{}\n",
            desc.description
        ),
        ActionId::NetworkDisconnect => format!(
            "Usage: crowbar network disconnect [--security <security>] [--adapter <name>] [--json] [--] [<ssid>]\n       crowbar network disconnect --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::NetworkForget => format!(
            "Usage: crowbar network forget [--security <security>] [--adapter <name>] [--json] [--] <ssid>\n       crowbar network forget --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::DisplaysList => format!("Usage: crowbar displays list [--json]\n\n{}\n", desc.description),
        ActionId::DisplaysConfigure => format!(
            "Usage: crowbar displays configure <name> [--mode <width>x<height>[@<hz>]] \\\n\
             \x20                                 [--place <x>,<y>] [--scale <100..300>] \\\n\
             \x20                                 [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::DisplaysKeep | ActionId::DisplaysRevert => format!(
            "Usage: crowbar displays {} <name> <trial_id> [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::PowerGet => format!("Usage: crowbar power get [--json]\n\n{}\n", desc.description),
        ActionId::PowerSet => format!(
            "Usage: crowbar power set [--lock-after-secs <0..7200>] \\\n\
             \x20                       [--suspend-after-secs <0..14400>] \\\n\
             \x20                       [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::IdleArtGet => format!("Usage: crowbar idle-art get [--json]\n\n{}\n", desc.description),
        ActionId::IdleArtSet => format!(
            "Usage: crowbar idle-art set [--profile <automatic|eco|balanced>] \\
             \x20                         [--fixed <true|false>] [--gentle <true|false>] \\
             \x20                         [--dim <true|false>] [--natural <true|false>] \\
             \x20                         [--wake-on-mouse <true|false>] \\
             \x20                         [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::IdleArtDisable => format!(
            "Usage: crowbar idle-art disable [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::PowerLock | ActionId::PowerRestart | ActionId::PowerOff | ActionId::PowerSleep => format!(
            "Usage: crowbar power {} [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::SnapshotsList => format!(
            "Usage: crowbar snapshots list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SnapshotsCreate | ActionId::SnapshotsRestore => format!(
            "Usage: crowbar snapshots {} <label> [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::SoftwareSearch => format!(
            "Usage: crowbar software search <query> [--limit <1..{}>] [--json] [--input <json|->]\n\n{}\n",
            software::MAX_SEARCH_LIMIT,
            desc.description
        ),
        ActionId::SoftwareShow => format!(
            "Usage: crowbar software show <package> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareInstall => format!(
            "Usage: crowbar software install <pkg>... [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareRemove => format!(
            "Usage: crowbar software remove <pkg>... [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareCheck => format!(
            "Usage: crowbar software check [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareUpdateEverything => format!(
            "Usage: crowbar software update-everything [--without-snapshot] [--background] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareProgress => format!(
            "Usage: crowbar software progress [--wait <seconds>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::SoftwareUpdate => format!(
            "Usage: crowbar software update [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsList => format!(
            "Usage: crowbar windows list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ServicesList => format!(
            "Usage: crowbar services list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::ServicesShow
        | ActionId::ServicesStart
        | ActionId::ServicesStop
        | ActionId::ServicesRestart
        | ActionId::ServicesEnable
        | ActionId::ServicesDisable => format!(
            "Usage: crowbar services {} <name> [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::DiagnosticsCore => format!(
            "Usage: crowbar diagnostics core <name> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WorkspacesShow => format!(
            "Usage: crowbar workspaces show <1..9> [--json]\n\
             \x20      crowbar workspaces show --workspace <1..9> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsMove => format!(
            "Usage: crowbar windows move <window> <1..9> [--json]\n\
             \x20      crowbar windows move --window <0x...> --workspace <1..9> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsFocus => format!(
            "Usage: crowbar windows focus <window> [--json]\n\
             \x20      crowbar windows focus --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsClose => format!(
            "Usage: crowbar windows close <window> [--json]\n\
             \x20      crowbar windows close --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsMinimize => format!(
            "Usage: crowbar windows minimize <window> [--json]\n\
             \x20      crowbar windows minimize --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsUnminimize => format!(
            "Usage: crowbar windows unminimize <window> [--json]\n\
             \x20      crowbar windows unminimize --window <0x...> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsPlacementGet => format!(
            "Usage: crowbar windows placement get [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsPlacementSet => format!(
            "Usage: crowbar windows placement set [--app-id <id>] [--mode <custom|app_default>] [--x-bp <0..10000>] [--y-bp <0..10000>] [--width-bp <1..10000>] [--height-bp <1..10000>] [--apply-size <true|false>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsPlacementCapture => format!(
            "Usage: crowbar windows placement capture --window <0x...> [--app-id <id>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::WindowsPlacementReset => format!(
            "Usage: crowbar windows placement reset [--app-id <id> | --all] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsList => format!(
            "Usage: crowbar vendor-apps list [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsShow => format!(
            "Usage: crowbar vendor-apps show <name> [--release] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsSave => format!(
            "Usage: crowbar vendor-apps save <name> (--file <path> | --toml <toml>) [--check-release] [--json]\n\
             \x20      crowbar vendor-apps save --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsInstall => format!(
            "Usage: crowbar vendor-apps install <name> [--revision <sha256>] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsRemove => format!(
            "Usage: crowbar vendor-apps remove <name> [--trash] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsNext => format!(
            "Usage: crowbar vendor-apps next <name> [--begin] [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsDiscard => format!(
            "Usage: crowbar vendor-apps discard <name> [--json] [--input <json|->]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsAddWebsite => format!(
            "Usage: crowbar vendor-apps add-website <address> [--name <name>] [--icon <path>] [--json]\n\
             \x20      crowbar vendor-apps add-website --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::VendorAppsUpdate | ActionId::VendorAppsCheck => format!(
            "Usage: crowbar vendor-apps {} [<name>...] [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::TransferStatus | ActionId::TransferDevices => format!(
            "Usage: crowbar transfer {} [--json] [--input <json|->]\n\n{}\n",
            id.act(),
            desc.description
        ),
        ActionId::TransferSet => format!(
            "Usage: crowbar transfer set [--discoverable <true|false>] [--alias <name>] [--download-dir <folder>] [--revoke-peer <fingerprint>] [--json]\n       crowbar transfer set --input <json|-> [--json]\n\n{}\n",
            desc.description
        ),
        ActionId::TransferSend => format!(
            "Usage: crowbar transfer send <peer> [<path>...] [--text <text>] [--url <url>] [--json]\n       crowbar transfer send --input <json|-> [--json]\n\n{}\nSupply at least one path, text, or URL. JSON paths must be absolute.\n",
            desc.description
        ),
    }
}
