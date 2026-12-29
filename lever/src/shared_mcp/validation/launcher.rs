// SPDX-License-Identifier: MIT

use super::private;
use std::path::Path;

pub(super) struct Package<'a> {
    pub(super) index: usize,
    pub(super) name: &'a str,
    pub(super) stem: &'a str,
    pub(super) version: Option<&'a str>,
}

fn label(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
        && !name.contains("..")
        && !name.contains("private")
        && !private(name)
}

fn numeric(version: &str) -> bool {
    !version.is_empty() && version.len() <= 6 && version.bytes().all(|b| b.is_ascii_digit())
}

fn release(version: &str) -> bool {
    if version == "latest" {
        return true;
    }
    let (numbers, tag) = version
        .split_once('-')
        .map_or((version, None), |(n, tag)| (n, Some(tag)));
    numbers.split('.').count() <= 3
        && numbers.split('.').all(numeric)
        && tag.is_none_or(|tag| {
            let mut parts = tag.split('.');
            matches!(parts.next(), Some("alpha" | "beta" | "rc" | "dev" | "next" | "preview")) && parts.all(numeric)
        })
}

pub(super) fn package<'a>(program: &str, args: &'a [String]) -> Option<Package<'a>> {
    let launcher = Path::new(program).file_name()?.to_str()?;
    let mut index = args.iter().position(|s| !matches!(s.as_str(), "-y" | "--yes"))?;
    let option = match launcher {
        "npx" | "bunx" => "--package",
        "uvx" => "--from",
        _ => return None,
    };
    let name = if args[index] == option || (launcher != "uvx" && args[index] == "-p") {
        index += 1;
        args.get(index)?.as_str()
    } else {
        args[index]
            .strip_prefix(option)
            .and_then(|s| s.strip_prefix('='))
            .unwrap_or(&args[index])
    };
    let scoped = name.strip_prefix('@').unwrap_or(name);
    let split = scoped
        .split_once('@')
        .or_else(|| (launcher == "uvx").then(|| scoped.split_once("==")).flatten());
    let (package, version) = split.map_or((scoped, None), |(package, version)| (package, Some(version)));
    if name.len() > 96
        || !package.split('/').all(label)
        || package.matches('/').count() != usize::from(name.starts_with('@'))
        || !version.is_none_or(release)
    {
        return None;
    }
    Some(Package {
        index,
        name,
        stem: package,
        version,
    })
}

fn image(args: &[String]) -> Option<&str> {
    let (run, args) = args.split_first()?;
    if run != "run" {
        return None;
    }
    let image = args
        .iter()
        .find(|s| !matches!(s.as_str(), "-i" | "-t" | "-it" | "--rm" | "--interactive"))?;
    let (name, tag) = image
        .split_once(':')
        .map_or((image.as_str(), None), |(n, v)| (n, Some(v)));
    (image.len() <= 96 && name.split('/').all(label) && tag.is_none_or(release)).then_some(image)
}

fn script<'a>(program: &str, args: &'a [String]) -> Option<&'a str> {
    let arg = args.iter().find(|s| !matches!(s.as_str(), "-u" | "-I" | "-B"))?;
    if arg.starts_with('-') {
        return None;
    }
    let name = Path::new(arg).file_name()?.to_str()?;
    let (stem, ext) = name.rsplit_once('.')?;
    (label(stem)
        && matches!(
            (program, ext),
            ("node", "js" | "mjs" | "cjs") | ("python" | "python3", "py")
        ))
    .then_some(name)
}

pub(in crate::shared_mcp) fn summary(program: &str, args: &[String]) -> String {
    let name = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Program");
    let target = match name {
        "docker" => image(args),
        "node" | "python" | "python3" => script(name, args),
        _ => package(name, args).map(|p| p.name),
    };
    let mut summary = target.map_or_else(|| name.to_owned(), |item| format!("{name} {item}"));
    for flag in args
        .iter()
        .map(|arg| arg.split('=').next().unwrap_or_default())
        .filter(|flag| {
            matches!(
                *flag,
                "--transport"
                    | "--port"
                    | "--log-level"
                    | "--folder"
                    | "--headless"
                    | "--no-auth"
                    | "--token-limit"
                    | "--header-row"
            )
        })
        .take(4)
    {
        summary.push(' ');
        summary.push_str(flag);
    }
    summary
}
