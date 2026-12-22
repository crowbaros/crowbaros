//! Generates `fulcrum-wire`'s protocol modules from the XML in `protocols/`.
//!
//! The generated code is committed, so a Base build reads no XML. Run
//! `cargo run -p fulcrum-codegen` after changing a protocol file. A test fails
//! while the committed code differs from what this would write.

#![forbid(unsafe_code)]

mod xml;

use std::{
    fmt::{self, Write as _},
    path::{Path, PathBuf},
};

use xml::Element;

/// One protocol file, read.
#[derive(Debug)]
struct Protocol {
    name: String,
    /// The module the file becomes, from its file name.
    module: String,
    source: String,
    interfaces: Vec<Interface>,
}

#[derive(Debug)]
struct Interface {
    name: String,
    version: u32,
    requests: Vec<Message>,
    events: Vec<Message>,
    enums: Vec<Enum>,
}

#[derive(Debug)]
struct Message {
    name: String,
    since: u32,
    destructor: bool,
    summary: Option<String>,
    args: Vec<Arg>,
}

#[derive(Debug)]
struct Arg {
    name: String,
    kind: Kind,
    nullable: bool,
    interface: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Int,
    Uint,
    Fixed,
    String,
    Object,
    NewId,
    Array,
    Fd,
}

#[derive(Debug)]
struct Enum {
    name: String,
    entries: Vec<(String, u32)>,
}

fn number(text: &str) -> Result<u32, String> {
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.map_err(|_| format!("{text} is not a number"))
}

fn required<'a>(element: &'a Element, attribute: &str) -> Result<&'a str, String> {
    element
        .attribute(attribute)
        .ok_or_else(|| format!("<{}> has no {attribute}", element.name))
}

fn summary(element: &Element) -> Option<String> {
    let text = element.attribute("summary").map(str::to_string).or_else(|| {
        element
            .children_named("description")
            .next()?
            .attribute("summary")
            .map(str::to_string)
    })?;
    let words: Vec<&str> = text.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn message(element: &Element) -> Result<Message, String> {
    let mut args = Vec::new();
    for arg in element.children_named("arg") {
        let kind = match required(arg, "type")? {
            "int" => Kind::Int,
            "uint" => Kind::Uint,
            "fixed" => Kind::Fixed,
            "string" => Kind::String,
            "object" => Kind::Object,
            "new_id" => Kind::NewId,
            "array" => Kind::Array,
            "fd" => Kind::Fd,
            other => return Err(format!("unknown argument type {other}")),
        };
        let nullable = arg.attribute("allow-null") == Some("true");
        if nullable && !matches!(kind, Kind::String | Kind::Object) {
            return Err(format!(
                "{} allows null, which only strings and objects may",
                required(arg, "name")?
            ));
        }
        args.push(Arg {
            name: required(arg, "name")?.to_string(),
            kind,
            nullable,
            interface: arg.attribute("interface").map(str::to_string),
        });
    }
    Ok(Message {
        name: required(element, "name")?.to_string(),
        since: element.attribute("since").map(number).transpose()?.unwrap_or(1),
        destructor: element.attribute("type") == Some("destructor"),
        summary: summary(element),
        args,
    })
}

/// Reads one protocol file.
fn read(path: &Path) -> Result<Protocol, String> {
    let source = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let root = xml::parse(&source).map_err(|e| format!("{}: {e}", path.display()))?;
    if root.name != "protocol" {
        return Err(format!("{}: the root is not <protocol>", path.display()));
    }
    let mut interfaces = Vec::new();
    for interface in root.children_named("interface") {
        let mut enums = Vec::new();
        for item in interface.children_named("enum") {
            let mut entries = Vec::new();
            for entry in item.children_named("entry") {
                entries.push((required(entry, "name")?.to_string(), number(required(entry, "value")?)?));
            }
            enums.push(Enum {
                name: required(item, "name")?.to_string(),
                entries,
            });
        }
        interfaces.push(Interface {
            name: required(interface, "name")?.to_string(),
            version: number(required(interface, "version")?)?,
            requests: interface
                .children_named("request")
                .map(message)
                .collect::<Result<_, _>>()?,
            events: interface
                .children_named("event")
                .map(message)
                .collect::<Result<_, _>>()?,
            enums,
        });
    }
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("a protocol file needs a name")?;
    let source = path
        .file_name()
        .ok_or("a protocol file needs a name")?
        .to_string_lossy()
        .into_owned();
    Ok(Protocol {
        name: required(&root, "name")?.to_string(),
        module: stem.replace('-', "_"),
        source,
        interfaces,
    })
}

const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate", "do", "dyn", "else",
    "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro", "match", "mod",
    "move", "mut", "override", "priv", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true",
    "try", "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

fn field(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

fn camel(name: &str) -> String {
    name.split('_')
        .filter_map(|part| {
            let mut chars = part.chars();
            let first = chars.next()?.to_ascii_uppercase();
            Some(std::iter::once(first).chain(chars).collect::<String>())
        })
        .collect()
}

fn constant(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    if upper.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{upper}")
    } else {
        upper
    }
}

fn rust_type(arg: &Arg) -> &'static str {
    match (arg.kind, arg.nullable, arg.interface.is_some()) {
        (Kind::Int, ..) => "i32",
        (Kind::Uint, ..) => "u32",
        (Kind::Fixed, ..) => "Fixed",
        (Kind::String, false, _) => "String",
        (Kind::String, true, _) => "Option<String>",
        (Kind::Object, false, _) => "ObjectId",
        (Kind::Object, true, _) => "Option<ObjectId>",
        (Kind::NewId, _, true) => "NewId",
        (Kind::NewId, _, false) => "DynamicNewId",
        (Kind::Array, ..) => "Vec<u8>",
        (Kind::Fd, ..) => "OwnedFd",
    }
}

fn read_call(arg: &Arg) -> &'static str {
    match (arg.kind, arg.nullable, arg.interface.is_some()) {
        (Kind::Int, ..) => "int",
        (Kind::Uint, ..) => "uint",
        (Kind::Fixed, ..) => "fixed",
        (Kind::String, false, _) => "string",
        (Kind::String, true, _) => "string_opt",
        (Kind::Object, false, _) => "object",
        (Kind::Object, true, _) => "object_opt",
        (Kind::NewId, _, true) => "new_id",
        (Kind::NewId, _, false) => "dynamic_new_id",
        (Kind::Array, ..) => "array",
        (Kind::Fd, ..) => "fd",
    }
}

fn write_call(arg: &Arg, value: &str) -> String {
    let call = read_call(arg);
    match (arg.kind, arg.nullable) {
        (Kind::String, false) => format!("{call}(&{value})"),
        (Kind::String, true) => format!("{call}({value}.as_deref())"),
        (Kind::Array, _) => format!("{call}(&{value})"),
        (Kind::NewId, _) if arg.interface.is_none() => format!("{call}(&{value})"),
        _ => format!("{call}({value})"),
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Int => "Int",
        Kind::Uint => "Uint",
        Kind::Fixed => "Fixed",
        Kind::String => "String",
        Kind::Object => "Object",
        Kind::NewId => "NewId",
        Kind::Array => "Array",
        Kind::Fd => "Fd",
    }
}

fn push_fmt(out: &mut String, args: fmt::Arguments<'_>) {
    let _ = out.write_fmt(args);
}

fn push_line(out: &mut String, args: fmt::Arguments<'_>) {
    let _ = out.write_fmt(args);
    out.push('\n');
}

fn emit_infos(out: &mut String, messages: &[Message]) {
    out.push_str("&[");
    for message in messages {
        push_fmt(
            out,
            format_args!(
                "MessageInfo {{ name: {:?}, since: {}, destructor: {}, args: &[",
                message.name, message.since, message.destructor
            ),
        );
        for arg in &message.args {
            push_fmt(
                out,
                format_args!(
                    "ArgInfo {{ name: {:?}, kind: ArgKind::{}, nullable: {}, interface: {:?} }}, ",
                    arg.name,
                    kind_name(arg.kind),
                    arg.nullable,
                    arg.interface.as_deref()
                ),
            );
        }
        out.push_str("] }, ");
    }
    out.push(']');
}

fn emit_decode_body(out: &mut String, messages: &[Message]) {
    push_line(out, format_args!("            let message = match opcode {{"));
    for (opcode, message) in messages.iter().enumerate() {
        if message.args.is_empty() {
            push_line(
                out,
                format_args!("                {opcode} => Self::{},", camel(&message.name)),
            );
        } else {
            push_line(
                out,
                format_args!("                {opcode} => Self::{} {{", camel(&message.name)),
            );
            for arg in &message.args {
                push_line(
                    out,
                    format_args!("                    {}: args.{}()?,", field(&arg.name), read_call(arg)),
                );
            }
            push_line(out, format_args!("                }},"));
        }
    }
    push_line(
        out,
        format_args!("                _ => return Err(DecodeError::UnknownOpcode(opcode)),"),
    );
    push_line(out, format_args!("            }};"));
    push_line(out, format_args!("            args.finish()?;"));
    push_line(out, format_args!("            Ok(message)"));
    push_line(out, format_args!("        }}\n"));
}

fn emit_messages(out: &mut String, kind: &str, messages: &[Message]) {
    push_line(
        out,
        format_args!(
            "    /// Every {} of this interface, by opcode.",
            kind.to_ascii_lowercase()
        ),
    );
    push_line(out, format_args!("    #[derive(Debug)]"));
    push_line(out, format_args!("    pub enum {kind} {{"));
    for message in messages {
        if let Some(summary) = &message.summary {
            push_line(out, format_args!("        /// {summary}"));
        }
        if message.args.is_empty() {
            push_line(out, format_args!("        {},", camel(&message.name)));
        } else {
            push_line(out, format_args!("        {} {{", camel(&message.name)));
            for arg in &message.args {
                push_line(
                    out,
                    format_args!("            {}: {},", field(&arg.name), rust_type(arg)),
                );
            }
            push_line(out, format_args!("        }},"));
        }
    }
    push_line(out, format_args!("    }}\n"));

    push_line(out, format_args!("    impl {kind} {{"));
    push_line(out, format_args!("        pub fn opcode(&self) -> u16 {{"));
    if messages.is_empty() {
        push_line(out, format_args!("            match *self {{}}"));
    } else {
        push_line(out, format_args!("            match self {{"));
        for (opcode, message) in messages.iter().enumerate() {
            let pattern = if message.args.is_empty() { "" } else { " { .. }" };
            push_line(
                out,
                format_args!("                Self::{}{pattern} => {opcode},", camel(&message.name)),
            );
        }
        push_line(out, format_args!("            }}"));
    }
    push_line(out, format_args!("        }}\n"));

    push_line(
        out,
        format_args!("        pub fn decode(opcode: u16, args: &mut ArgReader<'_>) -> Result<Self, DecodeError> {{"),
    );
    if messages.is_empty() {
        push_line(out, format_args!("            let _ = args;"));
        push_line(out, format_args!("            Err(DecodeError::UnknownOpcode(opcode))"));
        push_line(out, format_args!("        }}\n"));
    } else {
        emit_decode_body(out, messages);
    }

    push_line(out, format_args!("        pub fn encode(self, out: &mut ArgWriter) {{"));
    if messages.is_empty() {
        push_line(out, format_args!("            let _ = out;"));
        push_line(out, format_args!("            match self {{}}"));
    } else if messages.iter().all(|message| message.args.is_empty()) {
        push_line(out, format_args!("            let _ = (self, out);"));
    } else {
        push_line(out, format_args!("            match self {{"));
        for message in messages {
            if message.args.is_empty() {
                push_line(
                    out,
                    format_args!("                Self::{} => {{}}", camel(&message.name)),
                );
                continue;
            }
            let fields: Vec<String> = message.args.iter().map(|arg| field(&arg.name)).collect();
            push_line(
                out,
                format_args!(
                    "                Self::{} {{ {} }} => {{",
                    camel(&message.name),
                    fields.join(", ")
                ),
            );
            for (arg, name) in message.args.iter().zip(&fields) {
                push_line(out, format_args!("                    out.{};", write_call(arg, name)));
            }
            push_line(out, format_args!("                }}"));
        }
        push_line(out, format_args!("            }}"));
    }
    push_line(out, format_args!("        }}"));
    push_line(out, format_args!("    }}\n"));

    push_line(out, format_args!("    impl Encode for {kind} {{"));
    push_line(out, format_args!("        fn opcode(&self) -> u16 {{"));
    push_line(out, format_args!("            {kind}::opcode(self)"));
    push_line(out, format_args!("        }}\n"));
    push_line(out, format_args!("        fn encode(self, out: &mut ArgWriter) {{"));
    push_line(out, format_args!("            {kind}::encode(self, out);"));
    push_line(out, format_args!("        }}"));
    push_line(out, format_args!("    }}\n"));
}

/// The Rust module for one protocol file.
fn emit(protocol: &Protocol) -> String {
    let mut out = String::new();
    push_line(
        &mut out,
        format_args!(
            "// Generated by fulcrum-codegen from protocols/{}. Do not edit: change the XML\n// and run `cargo run -p fulcrum-codegen`.\n",
            protocol.source
        ),
    );
    push_line(&mut out, format_args!("//! The `{}` protocol.\n", protocol.name));
    push_line(
        &mut out,
        format_args!(
            "#![allow(unused_imports, clippy::large_enum_variant, clippy::match_single_binding, clippy::module_inception, reason = \"generated Wayland protocol bindings\")]\n"
        ),
    );
    push_line(
        &mut out,
        format_args!(
            "use crate::codec::{{ArgInfo, ArgKind, ArgReader, ArgWriter, DecodeError, DynamicNewId, Encode, Fixed, InterfaceInfo, MessageInfo, NewId, ObjectId}};"
        ),
    );
    push_line(&mut out, format_args!("use std::os::fd::OwnedFd;\n"));
    for interface in &protocol.interfaces {
        push_line(&mut out, format_args!("pub mod {} {{", interface.name));
        push_line(&mut out, format_args!("    use super::*;\n"));
        push_line(
            &mut out,
            format_args!("    pub const NAME: &str = {:?};", interface.name),
        );
        push_line(
            &mut out,
            format_args!("    pub const VERSION: u32 = {};\n", interface.version),
        );
        push_fmt(
            &mut out,
            format_args!(
                "    pub static INFO: InterfaceInfo = InterfaceInfo {{ name: NAME, version: VERSION, requests: "
            ),
        );
        emit_infos(&mut out, &interface.requests);
        out.push_str(", events: ");
        emit_infos(&mut out, &interface.events);
        out.push_str(" };\n\n");
        emit_messages(&mut out, "Request", &interface.requests);
        emit_messages(&mut out, "Event", &interface.events);
        for item in &interface.enums {
            push_line(&mut out, format_args!("    pub mod {} {{", item.name));
            for (name, value) in &item.entries {
                push_line(
                    &mut out,
                    format_args!("        pub const {}: u32 = {value};", constant(name)),
                );
            }
            push_line(&mut out, format_args!("    }}\n"));
        }
        push_line(&mut out, format_args!("}}\n"));
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

/// The module that lists every protocol and every interface.
fn emit_index(protocols: &[Protocol]) -> String {
    let mut out = String::from(
        "// Generated by fulcrum-codegen. Do not edit: run `cargo run -p fulcrum-codegen`.\n\n//! Every protocol Fulcrum speaks, generated from `protocols/`.\n\n",
    );
    for protocol in protocols {
        push_line(&mut out, format_args!("pub mod {};", protocol.module));
    }
    out.push_str("\nuse crate::codec::InterfaceInfo;\n\n/// Every interface of every protocol.\npub static INTERFACES: &[&InterfaceInfo] = &[\n");
    for protocol in protocols {
        for interface in &protocol.interfaces {
            push_line(
                &mut out,
                format_args!("    &{}::{}::INFO,", protocol.module, interface.name),
            );
        }
    }
    out.push_str("];\n\n/// The interface with this name.\npub fn interface(name: &str) -> Option<&'static InterfaceInfo> {\n    INTERFACES.iter().copied().find(|info| info.name == name)\n}\n");
    out.push_str(
        "\n/// Reads a message with its interface's typed decoder and writes it back\n/// with the typed encoder. The property tests use it to check every message\n/// of every interface. `request` picks requests, or else events.\n#[doc(hidden)]\npub fn reencode(\n    interface: &str,\n    request: bool,\n    opcode: u16,\n    args: &mut crate::codec::ArgReader<'_>,\n) -> Option<Result<crate::codec::ArgWriter, crate::codec::DecodeError>> {\n    let mut out = crate::codec::ArgWriter::default();\n    let decoded = match (interface, request) {\n",
    );
    for protocol in protocols {
        for interface in &protocol.interfaces {
            for (request, kind) in [(true, "Request"), (false, "Event")] {
                push_line(
                    &mut out,
                    format_args!(
                        "        ({:?}, {request}) => {}::{}::{kind}::decode(opcode, args).map(|message| message.encode(&mut out)),",
                        interface.name, protocol.module, interface.name
                    ),
                );
            }
        }
    }
    out.push_str("        _ => return None,\n    };\n    Some(decoded.map(|()| out))\n}\n");
    out
}

/// Every file to write under `wire/src/protocol/`, from every `.xml` file in
/// `protocols`.
pub fn generate(protocols: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(protocols)
        .map_err(|e| format!("{}: {e}", protocols.display()))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "xml"))
        .collect();
    paths.sort();
    let read: Vec<Protocol> = paths.iter().map(|path| read(path)).collect::<Result<_, _>>()?;
    let mut files: Vec<(PathBuf, String)> = read
        .iter()
        .map(|protocol| (PathBuf::from(format!("{}.rs", protocol.module)), emit(protocol)))
        .collect();
    files.push((PathBuf::from("mod.rs"), emit_index(&read)));
    Ok(files)
}

/// The repository root, from this crate's manifest directory.
pub fn repository() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "codegen crate has no parent directory".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_committed_protocol_code_is_what_the_xml_generates() {
        let root = repository().unwrap();
        let generated = generate(&root.join("protocols")).unwrap();
        let mut stale = Vec::new();
        for (name, contents) in &generated {
            let path = root.join("wire/src/protocol").join(name);
            if std::fs::read_to_string(&path).ok().as_deref() != Some(contents.as_str()) {
                stale.push(name.display().to_string());
            }
        }
        assert!(stale.is_empty(), "run `cargo run -p fulcrum-codegen`; stale: {stale:?}");
    }

    #[test]
    fn no_committed_protocol_file_is_left_from_xml_that_is_gone() {
        let root = repository().unwrap();
        let generated: std::collections::BTreeSet<String> = generate(&root.join("protocols"))
            .unwrap()
            .iter()
            .map(|(name, _)| name.display().to_string())
            .collect();
        let committed: std::collections::BTreeSet<String> = std::fs::read_dir(root.join("wire/src/protocol"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            committed, generated,
            "a file under wire/src/protocol has no XML it is generated from"
        );
    }

    #[test]
    fn app_and_agent_trees_use_the_same_state_and_action_bits() {
        let protocols = repository().unwrap().join("protocols");
        let entries = |file: &str, interface: &str, name: &str| {
            read(&protocols.join(file))
                .unwrap()
                .interfaces
                .into_iter()
                .find(|i| i.name == interface)
                .unwrap()
                .enums
                .into_iter()
                .find(|e| e.name == name)
                .unwrap()
                .entries
        };
        for name in ["state", "action"] {
            assert_eq!(
                entries("crowbar-app-tree-v1.xml", "crowbar_app_tree_v1", name),
                entries("crowbar-agent-v1.xml", "crowbar_agent_tree_v1", name),
                "{name}"
            );
        }
    }

    #[test]
    fn every_protocol_file_is_read() {
        let generated = generate(&repository().unwrap().join("protocols")).unwrap();
        let names: Vec<String> = generated.iter().map(|(name, _)| name.display().to_string()).collect();
        assert!(names.contains(&"wayland.rs".to_string()));
        assert!(names.contains(&"xdg_shell.rs".to_string()));
    }

    #[test]
    fn names_become_rust() {
        assert_eq!(camel("set_buffer_transform"), "SetBufferTransform");
        assert_eq!(field("type"), "r#type");
        assert_eq!(constant("90"), "_90");
        assert_eq!(constant("argb8888"), "ARGB8888");
    }
}
