use super::app::App;
use super::entry::{Entry, Source};
use super::model::{Checksum, Field, Recipe, Removal, RootCommand};
use super::next::Next;
use std::fmt::Write as _;

impl Entry {
    /// Renders this entry as canonical TOML in the same layout as CrowbarOS's
    /// shipped recipes.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "description = {}", toml_str(&self.description));
        match &self.source {
            Source::Download(recipe) => {
                recipe.write_keys(&mut out);
                self.app.write_table(&mut out);
                recipe.write_tables(&mut out);
            }
            Source::Void(void) => {
                self.app.write_table(&mut out);
                let _ = writeln!(out, "\n[void]\npackages = {}", toml_str_array(&void.packages));
                if let Some(entry) = &void.entry {
                    let _ = writeln!(out, "entry = {}", toml_str(entry));
                }
                if !void.services.is_empty() {
                    let _ = writeln!(out, "services = {}", toml_str_array(&void.services));
                }
                if let Some(stays) = &void.stays {
                    let _ = writeln!(out, "stays = {}", toml_str(stays));
                }
                write_commands(&mut out, "void.setup", &void.setup);
                write_commands(&mut out, "void.undo", &void.undo);
                if let Some(removal) = &void.removal {
                    removal.write_table(&mut out);
                }
            }
            Source::Web(web) => {
                self.app.write_table(&mut out);
                let _ = writeln!(out, "\n[web]\naddress = {}", toml_str(&web.address));
            }
        }
        if let Some(next) = &self.next {
            next.write_table(&mut out);
        }
        out
    }
}

impl Next {
    fn write_table(&self, out: &mut String) {
        out.push_str("\n[next]\n");
        let _ = writeln!(out, "label = {}", toml_str(&self.label));
        let _ = writeln!(out, "says = {}", toml_str(&self.says));
        let _ = writeln!(out, "done = {}", toml_str_array(&self.done));
        if !self.done_says.is_empty() {
            let _ = writeln!(out, "done_says = {}", toml_str_array(&self.done_says));
        }
        let _ = writeln!(out, "run = {}", toml_str_array(&self.run));
        let _ = writeln!(out, "link = {}", toml_str(&self.link));
    }
}

impl Removal {
    fn write_table(&self, out: &mut String) {
        out.push_str("\n[remove]\n");
        for (key, values) in [("before", &self.before), ("keeps", &self.keeps), ("work", &self.work)] {
            if !values.is_empty() {
                let _ = writeln!(out, "{key} = {}", toml_str_array(values));
            }
        }
        if let Some(holds) = &self.holds {
            let _ = writeln!(out, "holds = {}", toml_str(holds));
        }
    }
}

fn write_commands(out: &mut String, key: &str, commands: &[RootCommand]) {
    for command in commands {
        let _ = writeln!(out, "\n[[{key}]]\nargv = {}", toml_str_array(&command.argv));
        if command.cwd != "/" {
            let _ = writeln!(out, "cwd = {}", toml_str(&command.cwd));
        }
    }
}

impl App {
    pub(super) fn write_table(&self, out: &mut String) {
        out.push_str("\n[app]\n");
        let _ = writeln!(out, "name = {}", toml_str(&self.name));
        if let Some(group) = self.group {
            let _ = writeln!(out, "group = {}", toml_str(group.as_str()));
        }
        for (key, value) in [("maker", &self.maker), ("about", &self.about)] {
            if let Some(value) = value {
                let _ = writeln!(out, "{key} = {}", toml_str(value));
            }
        }
        for (key, values) in [("notes", &self.notes), ("words", &self.words)] {
            if !values.is_empty() {
                let _ = writeln!(out, "{key} = {}", toml_str_array(values));
            }
        }
        if let Some(homepage) = &self.homepage {
            let _ = writeln!(out, "homepage = {}", toml_str(homepage));
        }
        if self.plate {
            out.push_str("plate = true\n");
        }
        if let Some(thread) = &self.thread {
            let _ = writeln!(out, "thread = {}", toml_str(thread));
        }
    }
}

impl Recipe {
    fn write_keys(&self, out: &mut String) {
        let _ = writeln!(out, "format = {}", toml_str(self.format.as_str()));
        let _ = writeln!(out, "updates_itself = {}", self.updates_itself);
        if !self.version.is_empty() {
            let _ = writeln!(out, "version = {}", toml_str_array(&self.version));
        }
        if !self.version_env.is_empty() {
            let set: Vec<String> = self
                .version_env
                .iter()
                .map(|(name, value)| format!("{} = {}", toml_key(name), toml_str(value)))
                .collect();
            let _ = writeln!(out, "version_env = {{ {} }}", set.join(", "));
        }
    }

    fn write_tables(&self, out: &mut String) {
        out.push_str("\n[origin]\n");
        if let Some(v) = &self.origin.github {
            let _ = writeln!(out, "github = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.url {
            let _ = writeln!(out, "url = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.apt {
            let _ = writeln!(out, "apt = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.suite {
            let _ = writeln!(out, "suite = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.component {
            let _ = writeln!(out, "component = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.package {
            let _ = writeln!(out, "package = {}", toml_str(v));
        }
        if !self.origin.packages.is_empty() {
            let _ = writeln!(out, "packages = {}", toml_str_array(&self.origin.packages));
        }
        if let Some(v) = &self.origin.manifests {
            let _ = writeln!(out, "manifests = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.latest {
            let _ = writeln!(out, "latest = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.api {
            let _ = writeln!(out, "api = {}", toml_str(v));
        }
        if let Some(v) = &self.origin.tag {
            let _ = writeln!(out, "tag = {}", toml_str(v));
        }
        if !self.origin.redirects.is_empty() {
            let _ = writeln!(out, "redirects = {}", toml_str_array(&self.origin.redirects));
        }

        out.push_str("\n[assets]\n");
        for (k, v) in &self.assets {
            let _ = writeln!(out, "{} = {}", toml_key(k), toml_str(v));
        }

        out.push_str("\n[checksum]\n");
        match &self.checksum {
            Checksum::GithubDigest {} => out.push_str("source = \"github-digest\"\n"),
            Checksum::Apt {} => out.push_str("source = \"apt\"\n"),
            Checksum::Manifests {} => out.push_str("source = \"manifests\"\n"),
            Checksum::Sums { file } => {
                out.push_str("source = \"sums\"\n");
                let _ = writeln!(out, "file = {}", toml_str(file));
            }
            Checksum::Manifest { file, field } => {
                out.push_str("source = \"manifest\"\n");
                let _ = writeln!(out, "file = {}", toml_str(file));
                match field {
                    Field::One(f) => {
                        let _ = writeln!(out, "field = {}", toml_str(f));
                    }
                    Field::ByMachine(map) => {
                        out.push_str("\n[checksum.field]\n");
                        for (k, v) in map {
                            let _ = writeln!(out, "{} = {}", toml_key(k), toml_str(v));
                        }
                    }
                }
            }
        }

        if !self.links.is_empty() {
            out.push_str("\n[links]\n");
            for (k, v) in &self.links {
                let _ = writeln!(out, "{} = {}", toml_key(k), toml_str(v));
            }
        }

        if let Some(step) = &self.install {
            out.push_str("\n[install]\n");
            let _ = writeln!(out, "run = {}", toml_str_array(&step.run));
            let _ = writeln!(out, "creates = {}", toml_str_array(&step.creates));
        }

        if let Some(desktop) = &self.desktop {
            out.push_str("\n[desktop]\n");
            if let Some(entry) = &desktop.entry {
                let _ = writeln!(out, "entry = {}", toml_str(entry));
            }
            if let Some(terminal) = &desktop.terminal {
                let _ = writeln!(out, "terminal = {}", toml_str(terminal));
            }
            if let Some(id) = &desktop.app_id {
                let _ = writeln!(out, "app_id = {}", toml_str(id));
            }
            if let Some(file) = &desktop.icon_file {
                let _ = writeln!(out, "icon_file = {}", toml_str(file));
            }
            if let Some(icons) = &desktop.icons {
                let _ = writeln!(out, "icons = {}", toml_str(icons));
            }
        }

        if let Some(start) = &self.start {
            out.push_str("\n[start]\n");
            let _ = writeln!(out, "with = {}", toml_str(&start.with));
            for action in &start.actions {
                out.push_str("\n[[start.actions]]\n");
                let _ = writeln!(out, "id = {}", toml_str(&action.id));
                let _ = writeln!(out, "name = {}", toml_str(&action.name));
                let _ = writeln!(out, "argument = {}", toml_str(&action.argument));
            }
        }

        if let Some(removal) = &self.remove {
            removal.write_table(out);
        }

        if let Some(root) = &self.root {
            if !root.packages.is_empty() {
                out.push_str("\n[root]\n");
                let _ = writeln!(out, "packages = {}", toml_str_array(&root.packages));
            }
            write_commands(out, "root.install", &root.install);
            write_commands(out, "root.remove", &root.remove);
        }

        if let Some(system) = &self.system {
            out.push_str("\n[system]\n");
            let _ = writeln!(out, "files = {}", toml_str(&system.files));
            let _ = writeln!(out, "from = {}", toml_str(&system.from));
            if !system.leave.is_empty() {
                let _ = writeln!(out, "leave = {}", toml_str_array(&system.leave));
            }
            if !system.also.is_empty() {
                out.push_str("\n[system.also]\n");
                for (k, v) in &system.also {
                    let _ = writeln!(out, "{} = {}", toml_key(k), toml_str(v));
                }
            }
        }

        if let Some(sig) = &self.signature
            && !sig.is_empty()
        {
            out.push_str("\n[signature]\n");
            for (k, v) in sig {
                if let Some(formatted) = toml_inline_value(v) {
                    let _ = writeln!(out, "{} = {formatted}", toml_key(k));
                }
            }
        }
    }
}

fn toml_inline_value(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(toml_str(s)),
        toml::Value::Integer(i) => Some(i.to_string()),
        toml::Value::Float(f) if f.is_finite() => Some(f.to_string()),
        toml::Value::Boolean(b) => Some(b.to_string()),
        toml::Value::Datetime(dt) => Some(dt.to_string()),
        toml::Value::Array(items) => {
            let parts: Option<Vec<String>> = items.iter().map(toml_inline_value).collect();
            Some(format!("[{}]", parts?.join(", ")))
        }
        toml::Value::Table(map) => {
            let mut parts = Vec::with_capacity(map.len());
            for (k, val) in map {
                parts.push(format!("{} = {}", toml_key(k), toml_inline_value(val)?));
            }
            Some(format!("{{ {} }}", parts.join(", ")))
        }
        toml::Value::Float(_) => None,
    }
}

pub(super) fn toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        k.to_string()
    } else {
        toml_str(k)
    }
}

fn toml_str_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&toml_str(item));
    }
    out.push(']');
    out
}
