// SPDX-License-Identifier: MIT
//! What CrowbarOS knows of PipeWire's monitor, `pw-mon`: its name, the
//! arguments it is run with, and which of the lines it prints tell of a
//! change to the sound.
//!
//! Nothing here runs a process. A caller takes the program's name
//! ([`PROGRAM`]) from here, runs it itself, and decides when to read the
//! sound again.

/// The program's name, for a caller that finds it on `PATH`.
pub const PROGRAM: &str = "pw-mon";

/// The arguments that print every change to PipeWire's graph as plain text,
/// with no color codes, until the program is ended: `--no-colors`.
pub fn watch_args() -> Vec<String> {
    vec!["--no-colors".to_owned()]
}

/// Whether a line the program printed tells of a change that the sound may
/// have taken part in.
///
/// It does where, with the space at both ends put aside, the line opens with
/// `changed:`, `added:`, or `removed:`, or holds `default.audio.`, `Props`,
/// `:volume`, or `:mute` anywhere.
pub fn names_a_change(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("changed:")
        || trimmed.starts_with("added:")
        || trimmed.starts_with("removed:")
        || trimmed.contains("default.audio.")
        || trimmed.contains("Props")
        || trimmed.contains(":volume")
        || trimmed.contains(":mute")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_has_one_name_and_one_argument() {
        assert_eq!(PROGRAM, "pw-mon");
        assert_eq!(watch_args(), vec!["--no-colors".to_owned()]);
    }

    #[test]
    fn a_line_tells_of_a_change_or_does_not() {
        for (line, tells) in LINES {
            assert_eq!(names_a_change(line), *tells, "{line:?}");
        }
    }

    const LINES: &[(&str, bool)] = &[
        ("added:\n", true),
        ("changed:\n", true),
        ("removed:\n", true),
        ("changed:", true),
        ("changed:   \n", true),
        ("removed: \t\r\n", true),
        ("  added:\n", true),
        ("\tchanged: 3\n", true),
        ("Changed:\n", false),
        ("not changed:\n", false),
        ("unchanged:\n", false),
        ("", false),
        ("\n", false),
        ("   \n", false),
        ("\tid: 54\n", false),
        ("\tpermissions: rwxm-\n", false),
        ("\ttype: PipeWire:Interface:Node (version 3)\n", false),
        ("\ttype: PipeWire:Interface:Link (version 3)\n", false),
        ("\ttype: PipeWire:Interface:Client (version 3)\n", false),
        ("*\tinfo:\n", false),
        ("\tprops:\n", false),
        ("*\tproperties:\n", false),
        ("\t\tobject.serial = \"31\"\n", false),
        ("*\t\tmedia.class = \"Audio/Sink\"\n", false),
        ("*\t\tstate: \"running\"\n", false),
        ("*\t\t  3 (Spa:Enum:ParamId:Props) rw\n", true),
        ("*\t\t  2 (Spa:Enum:ParamId:PropInfo) r-\n", false),
        (
            "\t\t  Prop: key Spa:Pod:Object:Param:Props:volume (65539), flags 00000000\n",
            true,
        ),
        (
            "\t\t  Prop: key Spa:Pod:Object:Param:Props:mute (65540), flags 00000000   \n",
            true,
        ),
        ("\t\t  key Route:volume\n", true),
        ("\t\t  key Route:mute\n", true),
        ("\t\t  volume 0.65\n", false),
        ("\t\t  mute false\n", false),
        ("*\t\tdefault.audio.sink = \"alsa_output.example\"\n", true),
        ("*\t\tdefault.audio.source = \"alsa_input.example\"   \n", true),
        ("*\t\tdefault.video.source = \"v4l2_input.example\"\n", false),
        ("*\t\tdefault.audio\n", false),
    ];
}
