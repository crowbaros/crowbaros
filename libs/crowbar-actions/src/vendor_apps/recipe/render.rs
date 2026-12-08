use super::model::{Checksum, Field, Recipe};

impl Recipe {
    /// Renders this recipe as canonical TOML in the same layout as CrowbarOS's
    /// shipped recipes.
    pub(crate) fn to_toml(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("description = {}\n", toml_str(&self.description)));
        out.push_str(&format!("format = {}\n", toml_str(self.format.as_str())));
        out.push_str(&format!("updates_itself = {}\n", self.updates_itself));
        if !self.version.is_empty() {
            out.push_str(&format!("version = {}\n", toml_str_array(&self.version)));
        }

        out.push_str("\n[origin]\n");
        if let Some(v) = &self.origin.github {
            out.push_str(&format!("github = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.url {
            out.push_str(&format!("url = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.apt {
            out.push_str(&format!("apt = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.suite {
            out.push_str(&format!("suite = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.component {
            out.push_str(&format!("component = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.package {
            out.push_str(&format!("package = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.manifests {
            out.push_str(&format!("manifests = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.latest {
            out.push_str(&format!("latest = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.api {
            out.push_str(&format!("api = {}\n", toml_str(v)));
        }
        if let Some(v) = &self.origin.tag {
            out.push_str(&format!("tag = {}\n", toml_str(v)));
        }

        out.push_str("\n[assets]\n");
        for (k, v) in &self.assets {
            out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
        }

        out.push_str("\n[checksum]\n");
        match &self.checksum {
            Checksum::GithubDigest {} => out.push_str("source = \"github-digest\"\n"),
            Checksum::Apt {} => out.push_str("source = \"apt\"\n"),
            Checksum::Manifests {} => out.push_str("source = \"manifests\"\n"),
            Checksum::Sums { file } => {
                out.push_str("source = \"sums\"\n");
                out.push_str(&format!("file = {}\n", toml_str(file)));
            }
            Checksum::Manifest { file, field } => {
                out.push_str("source = \"manifest\"\n");
                out.push_str(&format!("file = {}\n", toml_str(file)));
                match field {
                    Field::One(f) => out.push_str(&format!("field = {}\n", toml_str(f))),
                    Field::ByMachine(map) => {
                        out.push_str("\n[checksum.field]\n");
                        for (k, v) in map {
                            out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
                        }
                    }
                }
            }
        }

        if !self.links.is_empty() {
            out.push_str("\n[links]\n");
            for (k, v) in &self.links {
                out.push_str(&format!("{} = {}\n", toml_key(k), toml_str(v)));
            }
        }

        if let Some(step) = &self.install {
            out.push_str("\n[install]\n");
            out.push_str(&format!("run = {}\n", toml_str_array(&step.run)));
            out.push_str(&format!("creates = {}\n", toml_str_array(&step.creates)));
        }

        if let Some(desktop) = &self.desktop {
            out.push_str("\n[desktop]\n");
            if let Some(entry) = &desktop.entry {
                out.push_str(&format!("entry = {}\n", toml_str(entry)));
            }
            if let Some(icons) = &desktop.icons {
                out.push_str(&format!("icons = {}\n", toml_str(icons)));
            }
        }

        if let Some(root) = &self.root {
            if !root.packages.is_empty() {
                out.push_str("\n[root]\n");
                out.push_str(&format!("packages = {}\n", toml_str_array(&root.packages)));
            }
            for cmd in &root.install {
                out.push_str("\n[[root.install]]\n");
                out.push_str(&format!("argv = {}\n", toml_str_array(&cmd.argv)));
                if cmd.cwd != "/" {
                    out.push_str(&format!("cwd = {}\n", toml_str(&cmd.cwd)));
                }
            }
            for cmd in &root.remove {
                out.push_str("\n[[root.remove]]\n");
                out.push_str(&format!("argv = {}\n", toml_str_array(&cmd.argv)));
                if cmd.cwd != "/" {
                    out.push_str(&format!("cwd = {}\n", toml_str(&cmd.cwd)));
                }
            }
        }

        if let Some(sig) = &self.signature
            && !sig.is_empty()
        {
            out.push_str("\n[signature]\n");
            for (k, v) in sig {
                if let Some(formatted) = toml_inline_value(v) {
                    out.push_str(&format!("{} = {formatted}\n", toml_key(k)));
                }
            }
        }

        out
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

fn toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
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
