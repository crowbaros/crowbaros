// SPDX-License-Identifier: MIT
//! A folder that stands in for the marketplace and GitHub, and a script that stands in for the
//! `curl` that reads them.

use crate::appearance::library::source::blob_id;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const CDN: &str = "https://cdn.themes.omarchy.org/v1";

/// Answers as `curl` does: the body and the asked trailer, 304 without a body, exit 22 for a
/// refusal, some words with a redirect, exit 63 for an answer over the limit, exit 6 without a
/// network. A held address waits until it is released.
const SCRIPT: &str = r#"#!/bin/sh
root=ROOT
tag= trailer= known= url= most=
while [ $# -gt 0 ]; do
  case $1 in
    --write-out) trailer=$2; shift ;;
    --max-filesize) most=$2; shift ;;
    --header) case $2 in 'If-None-Match: '*) known=${2#If-None-Match: } ;; esac; shift ;;
    --) url=$2; shift ;;
  esac
  shift
done
end() {
  case $trailer in *etag*) printf '\n%s\n%s' "$tag" "$1" ;; *) printf '%s' "$1" ;; esac
  exit "$2"
}
printf '%s\n' "$url" >> "$root/requests"
[ -e "$root/away" ] && end 000 6
file=$root/${url#https://}
while [ -e "$file.held" ]; do /bin/sleep 0.02; done
[ -e "$file.status" ] && { read -r status < "$file.status"; [ "$status" -ge 400 ] && end "$status" 22; [ "$most" -lt 100 ] && end "$status" 63; printf '%0100d' 0; end "$status" 0; }
[ -f "$file" ] || end 404 22
[ -e "$file.etag" ] && read -r tag < "$file.etag"
[ -n "$known" ] && [ "$known" = "$tag" ] && end 304 0
[ "$(/usr/bin/wc -c < "$file")" -gt "$most" ] && end 200 63
/bin/cat "$file"
end 200 0
"#;

fn digest(text: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(text));
    digest[..40].to_owned()
}

/// A marketplace theme to publish on a [`Site`].
#[derive(Clone, Debug)]
pub struct Published {
    pub slug: String,
    pub name: String,
    pub owner: String,
    /// The end of the repository's name, if it is not the slug's.
    pub project_slug: Option<String>,
    /// Counts the commits.
    pub revision: usize,
    pub author: String,
    pub dark: bool,
    pub license: Option<String>,
    pub notice: Option<String>,
    pub tags: Vec<String>,
    pub stars: u32,
    pub featured: bool,
    /// Without one the repository has no `colors.toml` and only the site knows the colors.
    pub palette: Option<String>,
    pub pictures: Vec<(String, Vec<u8>)>,
    /// Sizes to list in place of the real ones.
    pub sizes: Vec<(String, u64)>,
    pub videos: usize,
    /// Files of the repository that are only links.
    pub links: Vec<String>,
}

impl Published {
    pub fn new(slug: &str, name: &str) -> Self {
        Self {
            slug: slug.into(),
            name: name.into(),
            owner: "tidewright".into(),
            project_slug: None,
            revision: 0,
            author: "tidewright".into(),
            dark: true,
            license: Some("MIT".into()),
            notice: Some("MIT License\n\nCopyright (c) 2026 Tide Wright\n".into()),
            tags: vec!["sea".into(), "calm".into()],
            stars: 1,
            featured: false,
            palette: Some(
                "accent = '#7fc8d8'\nbackground = '#101820'\nforeground = '#e8eef2'\nred = '#e58a8a'\n".into(),
            ),
            pictures: Vec::new(),
            sizes: Vec::new(),
            videos: 0,
            links: Vec::new(),
        }
    }

    pub fn project(&self) -> String {
        match &self.project_slug {
            Some(slug) => format!("{}/{slug}", self.owner),
            None => format!("{}/omarchy-{}-theme", self.owner, self.slug),
        }
    }

    pub fn commit(&self) -> String {
        match self.revision {
            0 => digest(&self.slug),
            later => digest(&format!("{} {later}", self.slug)),
        }
    }

    fn listed(&self) -> Value {
        json!({
            "slug": self.slug, "name": self.name, "repo": format!("https://github.com/{}", self.project()),
            "mode": if self.dark { "dark" } else { "light" }, "commit": self.commit(), "author": self.author,
            "background": "#101820", "foreground": "#e8eef2", "accent": "#7fc8d8",
            "stars": self.stars, "added_at": "2026-11-05", "tags": self.tags, "featured": self.featured,
            "has_video": self.videos > 0, "hue": "blue", "thumb": "https://example.org/unused.webp",
        })
    }
}

#[derive(Clone, Debug)]
pub struct Site {
    root: PathBuf,
}

impl Site {
    /// `root` is an empty folder for the published files and the script.
    pub fn new(root: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&root)?;
        let site = Self { root };
        let quoted = format!("'{}'", site.root.display());
        let mut child = Command::new("/bin/sh")
            .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
            .arg(site.curl())
            .stdin(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().ok_or_else(|| io::Error::other("no input"))?;
        input.write_all(SCRIPT.replace("ROOT", &quoted).as_bytes())?;
        drop(input);
        child.wait()?;
        Ok(site)
    }

    /// The script, for [`crate::appearance::AppearancePaths::with_curl`].
    pub fn curl(&self) -> String {
        self.root.join("curl").display().to_string()
    }

    fn file(&self, url: &str, suffix: &str) -> PathBuf {
        let path = url.strip_prefix("https://").unwrap_or(url);
        self.root.join(format!("{path}{suffix}"))
    }

    fn write(&self, url: &str, suffix: &str, bytes: &[u8]) -> io::Result<()> {
        let file = self.file(url, suffix);
        fs::create_dir_all(file.parent().unwrap_or(Path::new("/")))?;
        fs::write(file, bytes)
    }

    pub fn put(&self, url: &str, bytes: &[u8]) -> io::Result<()> {
        self.write(url, "", bytes)
    }

    pub fn refuse(&self, url: &str, status: u16) -> io::Result<()> {
        self.write(url, ".status", format!("{status}\n").as_bytes())
    }

    /// Let answers for this address wait until [`Self::release`].
    pub fn hold(&self, url: &str) -> io::Result<()> {
        self.write(url, ".held", b"")
    }

    pub fn release(&self, url: &str) -> io::Result<()> {
        fs::remove_file(self.file(url, ".held"))
    }

    pub fn go_away(&self) -> io::Result<()> {
        fs::write(self.root.join("away"), "")
    }

    pub fn come_back(&self) -> io::Result<()> {
        fs::remove_file(self.root.join("away"))
    }

    /// Every address that was asked for, in order.
    pub fn requests(&self) -> Vec<String> {
        let log = fs::read_to_string(self.root.join("requests")).unwrap_or_default();
        log.lines().map(str::to_owned).collect()
    }

    pub fn catalog_url() -> String {
        format!("{CDN}/catalog.min.json")
    }

    pub fn entry_url(slug: &str) -> String {
        format!("{CDN}/themes/{slug}.json")
    }

    pub fn preview_url(theme: &Published) -> String {
        format!("{CDN}/previews/{}/{}/480.webp", theme.slug, theme.commit())
    }

    pub fn raw_url(theme: &Published, file: &str) -> String {
        let (project, commit) = (theme.project(), theme.commit());
        let file: Vec<_> = file.split('/').map(super::super::segment).collect();
        let file = file.join("/");
        format!("https://raw.githubusercontent.com/{project}/{commit}/{file}")
    }

    /// Publish the list with these themes, their entries and their repositories.
    pub fn publish(&self, themes: &[Published]) -> io::Result<()> {
        let listed: Vec<_> = themes.iter().map(Published::listed).collect();
        self.list(&json!({"schema_version": 1, "themes": listed, "collections": []}))?;
        themes.iter().try_for_each(|theme| self.repository(theme))
    }

    pub fn list(&self, catalog: &Value) -> io::Result<()> {
        let body = catalog.to_string();
        let url = Self::catalog_url();
        self.write(&url, ".etag", format!("W/\"{}\"\n", digest(&body)).as_bytes())?;
        self.put(&url, body.as_bytes())
    }

    fn repository(&self, theme: &Published) -> io::Result<()> {
        let mut entry = theme.listed();
        entry["author"] = json!({"login": theme.author, "url": "https://example.org/unused"});
        entry["license"] = json!(theme.license);
        entry["colors"] = json!({"accent": "#7fc8d8", "background": "#101820", "foreground": "#e8eef2"});
        self.put(&Self::entry_url(&theme.slug), entry.to_string().as_bytes())?;

        let commit = theme.commit();
        let api = format!("https://api.github.com/repos/{}", theme.project());
        for revision in ["HEAD", &commit] {
            self.put(&format!("{api}/commits/{revision}"), commit.as_bytes())?;
        }
        let blob = |name: &str, size: u64, id: String| {
            let is_link = theme.links.iter().any(|link| link == name);
            let mode = if is_link { "120000" } else { "100644" };
            json!({"path": name, "type": "blob", "mode": mode, "sha": id, "size": size})
        };
        let tree = |items: Vec<Value>| json!({"truncated": false, "tree": items}).to_string();
        let mut root = vec![blob("install.sh", 40, digest("install.sh"))];
        for (name, text) in [("colors.toml", &theme.palette), ("LICENSE", &theme.notice)] {
            if let Some(text) = text {
                root.push(blob(name, text.len() as u64, blob_id(text.as_bytes())));
                self.put(&Self::raw_url(theme, name), text.as_bytes())?;
            }
        }
        let folder = digest(&format!("{} backgrounds", theme.slug));
        root.push(if theme.links.iter().any(|link| link == "backgrounds") {
            blob("backgrounds", 9, digest("backgrounds"))
        } else {
            json!({"path": "backgrounds", "type": "tree", "mode": "040000", "sha": folder})
        });
        self.put(&format!("{api}/git/trees/{commit}"), tree(root).as_bytes())?;
        let mut art = Vec::new();
        for (name, bytes) in &theme.pictures {
            let listed = theme.sizes.iter().find(|(sized, _)| sized == name);
            let size = listed.map_or(bytes.len() as u64, |(_, size)| *size);
            art.push(blob(name, size, blob_id(bytes)));
            self.put(&Self::raw_url(theme, &format!("backgrounds/{name}")), bytes)?;
        }
        art.extend((0..theme.videos).map(|number| {
            let name = format!("loop-{number}.mp4");
            blob(&name, 9_000_000, digest(&name))
        }));
        self.put(&format!("{api}/git/trees/{folder}"), tree(art).as_bytes())
    }
}
