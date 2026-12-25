//! The layout of displays: each monitor's mode, place, and
//! scale, kept by the monitor's identity (see `edid.rs`), so that a monitor
//! keeps them on any port and after a restart. Two monitors connected at
//! once can report one identity, as a pair of one model without serials
//! does: the first keeps the identity, and each further one is kept by the
//! identity and its connector's name. Once the person has set the place of
//! one kept by its connector, it keeps that on that connector, and each
//! keeps its place whichever connects first. Until then, whichever connects
//! first takes the place kept under the identity (see `State::layout_key`).
//!
//! The layout is machine state. The compositor holds it, in a file of its
//! own that the binary names with `--layout`, and updates it when the
//! shell asks over its control channel (see `control/requests.rs`) or when
//! the person adjusts display scale interactively with `Super` + scroll. The file holds
//! one flat object per monitor, as the control channel speaks, with the
//! scale in 120ths as fractional scale counts:
//!
//! ```text
//! {"identity":"DEL DELL U4025QW ABC1234","width":5120,"height":2160,"refresh":59990,"x":0,"y":0,"scale":150}
//! ```
//!
//! A monitor it does not name takes its preferred mode, the place to the
//! right of the others, and a scale picked from its density (see
//! `default_scale.rs`), which is not kept here. A place more than 1,000,000
//! logical pixels from the desktop's origin on either axis is left out, and
//! that monitor's mode and scale still apply. A line that cannot be read is
//! left out, and the rest still apply.

use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{
    event_loop::TimerId,
    json::{Value, parse_object, quote},
    log,
    model::output::{Output, PLACE_LIMIT, valid_place},
};

/// The most monitors the file keeps.
const MAX_MONITORS: usize = 64;
/// The largest file read.
const MAX_FILE: u64 = 1024 * 1024;

/// What the person chose for one monitor. What is not chosen is the
/// compositor's to decide.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    /// Width, height, and refresh in millihertz.
    pub mode: Option<(i32, i32, i32)>,
    pub position: Option<(i32, i32)>,
    /// In 120ths.
    pub scale_120: Option<u32>,
}

impl From<&Output> for Placement {
    fn from(output: &Output) -> Self {
        Self {
            mode: Some(output.mode()),
            position: Some(output.position),
            scale_120: output.scale_explicit.then_some(output.scale_120),
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Layout {
    path: Option<PathBuf>,
    monitors: BTreeMap<String, Placement>,
    pending_save: Vec<u64>,
    save_timer: Option<TimerId>,
    /// The wait before a change of scale is written, where a test sets
    /// another than `LAYOUT_SAVE_DEBOUNCE`.
    save_debounce: Option<Duration>,
}

impl Layout {
    /// The layout a file holds, kept there from now on. A file that does not
    /// exist yet is an empty layout.
    pub(crate) fn load(path: &Path) -> Layout {
        let mut layout = Layout {
            path: Some(path.to_owned()),
            monitors: BTreeMap::new(),
            pending_save: Vec::new(),
            save_timer: None,
            save_debounce: None,
        };
        let text = match std::fs::metadata(path) {
            Ok(metadata) if metadata.len() > MAX_FILE => {
                log::warning!("the layout file is too large to read path={}", path.display());
                return layout;
            }
            Ok(_) => std::fs::read_to_string(path).unwrap_or_default(),
            Err(_) => return layout,
        };
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            match parse_line(line) {
                Ok((identity, placement)) if layout.monitors.len() < MAX_MONITORS => {
                    layout.monitors.insert(identity, placement);
                }
                Ok(_) => break,
                Err(error) => log::warning!("a line of the layout file was left out: {error}"),
            }
        }
        layout
    }

    pub(crate) fn get(&self, identity: &str) -> Option<&Placement> {
        self.monitors.get(identity)
    }

    pub(crate) fn placement(&self, output: &Output) -> Placement {
        let mut placement = Placement::from(output);
        if output.mode_unconfirmed {
            placement.mode = self.get(&output.identity).and_then(|saved| saved.mode);
        }
        placement
    }

    /// Keeps what was chosen for a monitor in memory without writing disk yet.
    pub(crate) fn stage(&mut self, identity: &str, placement: Placement) {
        if !self.monitors.contains_key(identity) && self.monitors.len() >= MAX_MONITORS {
            // The oldest by name goes: a machine sees few monitors.
            let first = self.monitors.keys().next().cloned();
            if let Some(first) = first {
                self.monitors.remove(&first);
            }
        }
        self.monitors.insert(identity.to_owned(), placement);
    }

    /// Keeps what was chosen for a monitor, and writes the file.
    pub(crate) fn set(&mut self, identity: &str, placement: Placement) {
        self.stage(identity, placement);
        self.flush();
    }

    pub(crate) fn confirm<'a>(
        &mut self,
        output: &Output,
        shifted: impl Iterator<Item = &'a Output>,
    ) -> std::io::Result<()> {
        let before = self.monitors.clone();
        self.stage(&output.identity, output.into());
        for other in shifted {
            if let Some(saved) = self.monitors.get_mut(&other.identity)
                && saved.position.is_some()
            {
                saved.position = Some(other.position);
            }
        }
        if let Err(error) = self.save() {
            self.monitors = before;
            return Err(error);
        }
        Ok(())
    }

    /// Writes the current layout to disk, logging any error.
    pub(crate) fn flush(&self) {
        if let Err(error) = self.save() {
            log::warning!("could not keep the layout: {error}");
        }
    }

    pub(crate) fn mark_pending(&mut self, output: u64) {
        if !self.pending_save.contains(&output) {
            self.pending_save.push(output);
        }
    }

    pub(crate) fn clear_pending(&mut self, output: u64) {
        self.pending_save.retain(|&id| id != output);
    }

    pub(crate) fn take_pending(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.pending_save)
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.pending_save.is_empty()
    }

    pub(crate) fn save_timer(&self) -> Option<TimerId> {
        self.save_timer
    }

    pub(crate) fn replace_timer(&mut self, timer: TimerId) -> Option<TimerId> {
        self.save_timer.replace(timer)
    }

    pub(crate) fn take_timer(&mut self) -> Option<TimerId> {
        self.save_timer.take()
    }

    /// The wait before a change of scale is written, where a test set
    /// another.
    pub(crate) fn save_debounce(&self) -> Option<Duration> {
        self.save_debounce
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_save_debounce(&mut self, debounce: Option<Duration>) {
        self.save_debounce = debounce;
    }

    /// Writes the file whole, through a file beside it that takes its place,
    /// so a crash leaves the old layout or the new one.
    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut text = String::new();
        for (identity, placement) in &self.monitors {
            text.push_str(&line_of(identity, placement));
            text.push('\n');
        }
        let fresh = path.with_extension("new");
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&fresh)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        std::fs::rename(&fresh, path)
    }
}

fn parse_line(line: &str) -> Result<(String, Placement), String> {
    let mut object = parse_object(line)?;
    let identity = match object.get("identity") {
        Some(Value::String(identity)) if !identity.is_empty() => identity.clone(),
        _ => return Err("a monitor names its identity".into()),
    };
    if let (Some(Value::Number(x)), Some(Value::Number(y))) = (object.get("x"), object.get("y"))
        && let Err(error) = place(*x, *y)
    {
        log::warning!("a saved place was left out: {error}");
        object.remove("x");
        object.remove("y");
    }
    Ok((identity, placement_of(&object)?))
}

fn place(x: i64, y: i64) -> Result<(i32, i32), String> {
    valid_place(x, y)
        .ok_or_else(|| format!("a place is within {PLACE_LIMIT} pixels of the desktop's origin, not {x},{y}"))
}

/// The fields of a placement in an object: each optional, none other.
pub(crate) fn placement_of(object: &BTreeMap<String, Value>) -> Result<Placement, String> {
    let number = |key: &str| -> Result<Option<i64>, String> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(value)) => Ok(Some(*value)),
            Some(_) => Err(format!("{key} is a whole number")),
        }
    };
    let fits = |value: i64| i32::try_from(value).map_err(|_| format!("{value} is out of range"));
    let mode = match (number("width")?, number("height")?, number("refresh")?) {
        (Some(width), Some(height), refresh) => Some((fits(width)?, fits(height)?, fits(refresh.unwrap_or(0))?)),
        (None, None, None) => None,
        _ => return Err("a mode names its width and height".into()),
    };
    let position = match (number("x")?, number("y")?) {
        (Some(x), Some(y)) => Some(place(x, y)?),
        (None, None) => None,
        _ => return Err("a place names its x and y".into()),
    };
    let scale_120 = number("scale")?
        .map(|scale| u32::try_from(scale).map_err(|_| format!("{scale} is not a scale")))
        .transpose()?;
    Ok(Placement {
        mode,
        position,
        scale_120,
    })
}

fn line_of(identity: &str, placement: &Placement) -> String {
    let mut fields = vec![format!("\"identity\":{}", quote(identity))];
    if let Some((width, height, refresh)) = placement.mode {
        fields.push(format!("\"width\":{width},\"height\":{height},\"refresh\":{refresh}"));
    }
    if let Some((x, y)) = placement.position {
        fields.push(format!("\"x\":{x},\"y\":{y}"));
    }
    if let Some(scale) = placement.scale_120 {
        fields.push(format!("\"scale\":{scale}"));
    }
    format!("{{{}}}", fields.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fulcrum-layout-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("layout")
    }

    #[test]
    fn a_layout_kept_is_the_layout_read_back() {
        let path = file("kept");
        let mut layout = Layout::load(&path);
        let placement = Placement {
            mode: Some((2560, 1440, 59951)),
            position: Some((-2560, 0)),
            scale_120: Some(150),
        };
        layout.set("CRB Studio 27 SN0042", placement.clone());
        layout.set("CRB Pocket 1", Placement::default());

        let again = Layout::load(&path);
        assert_eq!(again.get("CRB Studio 27 SN0042"), Some(&placement));
        assert_eq!(again.get("CRB Pocket 1"), Some(&Placement::default()));
        assert_eq!(again.get("anything else"), None);
    }

    #[test]
    fn a_line_that_cannot_be_read_is_left_out_and_the_rest_apply() {
        let path = file("broken");
        std::fs::write(
            &path,
            "not json\n{\"identity\":\"A\",\"width\":800}\n{\"identity\":\"B\",\"scale\":180}\n{\"x\":1,\"y\":2}\n",
        )
        .unwrap();
        let layout = Layout::load(&path);
        assert_eq!(layout.get("A"), None, "a mode with no height");
        assert_eq!(layout.get("B").and_then(|placement| placement.scale_120), Some(180));
        assert_eq!(layout.monitors.len(), 1);
    }

    #[test]
    fn a_place_is_taken_exactly_when_both_axes_are_in_range() {
        let edges = [
            i64::MIN,
            i64::from(i32::MIN),
            -1_000_001,
            -1_000_000,
            0,
            1_000_000,
            1_000_001,
            i64::from(i32::MAX),
            1 << 31,
            i64::MAX,
        ];
        let in_range = |at: i64| (-1_000_000..=1_000_000).contains(&at);
        for (x, y) in edges.into_iter().flat_map(|x| edges.map(|y| (x, y))) {
            let object = BTreeMap::from([("x".into(), Value::Number(x)), ("y".into(), Value::Number(y))]);
            let taken = placement_of(&object).ok().and_then(|placement| placement.position);
            assert_eq!(
                taken,
                (in_range(x) && in_range(y)).then_some((x as i32, y as i32)),
                "{x},{y}"
            );
        }
    }
}
