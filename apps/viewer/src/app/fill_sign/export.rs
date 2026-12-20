// SPDX-License-Identifier: MIT
use super::*;
use crate::pdf_document::run_pdf_tool;
use serde_json::{Value, json};
use std::{ffi::OsString, io::Write};
use tempfile::NamedTempFile;

const INVALID: &str = "Cannot read the PDF page geometry.";
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

pub(super) struct Page {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) rotation: i64,
    trim: Option<Value>,
    unit: Option<f64>,
}

fn metadata(path: &Path) -> Result<Value, String> {
    let bytes = run_pdf_tool(
        "qpdf",
        &[
            "--warning-exit-0".into(),
            "--no-warn".into(),
            "--json=2".into(),
            "--json-key=pages".into(),
            "--json-key=qpdf".into(),
            "--json-key=encrypt".into(),
            "--json-stream-data=none".into(),
            path.into(),
        ],
        8 * 1024 * 1024,
    )?;
    let data: Value = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if data["encrypt"]["encrypted"] != false {
        return Err("Choose an unencrypted PDF for Fill & Sign.".into());
    }
    Ok(data)
}

fn resolve<'a>(data: &'a Value, value: &'a Value) -> Result<&'a Value, String> {
    if let Some(id) = value.as_str().filter(|s| s.len() < 40 && s.ends_with(" R")) {
        data["qpdf"][1]
            .get(format!("obj:{id}"))
            .and_then(|obj| obj.get("value"))
            .ok_or_else(|| INVALID.into())
    } else {
        Ok(value)
    }
}

fn inherited<'a>(data: &'a Value, mut page: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    for _ in 0..64 {
        if let Some(val) = page.get(key) {
            return resolve(data, val).map(Some);
        }
        let Some(parent) = page.get("/Parent") else {
            return Ok(None);
        };
        page = resolve(data, parent)?;
    }
    Err(INVALID.into())
}

fn rect(data: &Value, value: &Value) -> Result<[f64; 4], String> {
    let values = value.as_array().filter(|v| v.len() == 4).ok_or(INVALID)?;
    let mut coords = [0.; 4];
    for (out, val) in coords.iter_mut().zip(values) {
        *out = resolve(data, val)?
            .as_f64()
            .filter(|n| n.abs() <= 1_000_000.)
            .ok_or(INVALID)?;
    }
    Ok(coords)
}

impl Page {
    fn read(data: &Value, page: &Value) -> Result<Self, String> {
        let [l, b, r, t] = rect(data, inherited(data, page, "/MediaBox")?.ok_or(INVALID)?)?;
        let width = (r - l).abs();
        let height = (t - b).abs();
        let rotation = inherited(data, page, "/Rotate")?
            .map_or(Ok(0), |v| v.as_i64().ok_or(INVALID))?
            .rem_euclid(360);
        if !(0.01..=1_000_000.).contains(&width) || !(0.01..=1_000_000.).contains(&height) || rotation % 90 != 0 {
            return Err(INVALID.into());
        }
        let trim = page
            .get("/TrimBox")
            .map(|v| rect(data, resolve(data, v)?).map(|coords| json!(coords)))
            .transpose()?;
        let unit = page
            .get("/UserUnit")
            .map(|v| {
                resolve(data, v)?
                    .as_f64()
                    .filter(|u| *u > 0. && *u <= 75000.)
                    .ok_or_else(|| INVALID.to_string())
            })
            .transpose()?;
        Ok(Self {
            width,
            height,
            rotation,
            trim,
            unit,
        })
    }
}

fn patch(path: &Path, pages: &mut BTreeMap<usize, Option<Page>>, restore: bool) -> Result<NamedTempFile, String> {
    let data = metadata(path)?;
    let mut updates = json!({"qpdf":[{"jsonversion":2},{}]});
    for (&index, settings) in pages {
        let reference = &data["pages"][index]["object"];
        let key = format!("obj:{}", reference.as_str().ok_or(INVALID)?);
        let mut page = resolve(&data, reference)?.clone();
        if !page.is_object() {
            return Err(INVALID.into());
        }
        if restore {
            let original = settings.as_ref().ok_or(INVALID)?;
            page["/Rotate"] = json!(original.rotation);
            for (key, value) in [
                ("/TrimBox", original.trim.clone()),
                ("/UserUnit", original.unit.map(|unit| json!(unit))),
            ] {
                if let Some(v) = value {
                    page[key] = v;
                } else if let Some(dict) = page.as_object_mut() {
                    dict.remove(key);
                }
            }
        } else {
            *settings = Some(Page::read(&data, &page)?);
            page["/TrimBox"] = inherited(&data, &page, "/MediaBox")?.ok_or(INVALID)?.clone();
            page["/Rotate"] = json!(0);
            page["/UserUnit"] = json!(1);
        }
        updates["qpdf"][1][key] = json!({"value":page});
    }
    let mut file = NamedTempFile::new().map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut file, &updates).map_err(|e| e.to_string())?;
    Ok(file)
}

fn update(file: &NamedTempFile) -> OsString {
    let mut arg = OsString::from("--update-from-json=");
    arg.push(file.path());
    arg
}

pub(super) fn save(doc: &PdfDocument, source: &Path, dest: &Path, items: &[Item]) -> Result<(), String> {
    if !dest.is_absolute() || source == dest || !dest.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        return Err("Choose a new PDF filename.".into());
    }
    let target = crowbar_fs::FileTarget::inspect(dest).map_err(|e| format!("Cannot create a signed copy. {e}"))?;
    if target.exists() {
        return Err("That file already exists. Choose a new name.".into());
    }
    if items.is_empty()
        || items.len() > MAX_ITEMS
        || items.iter().any(|i| i.page >= doc.page_count() || !i.area.valid())
    {
        return Err("Choose up to 256 items inside the PDF pages.".into());
    }
    let mut pages: BTreeMap<_, _> = items.iter().map(|i| (i.page, None)).collect();
    let original = doc.snapshot_path();
    let initial = patch(original, &mut pages, false)?;
    let overlay = overlay::build(&pages, items)?;
    let range = pages
        .keys()
        .map(|index| (index + 1).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut merged = NamedTempFile::new().map_err(|e| e.to_string())?;
    let bytes = run_pdf_tool(
        "qpdf",
        &[
            "--warning-exit-0".into(),
            "--no-warn".into(),
            original.into(),
            update(&initial),
            "--overlay".into(),
            overlay.path().into(),
            format!("--to={range}").into(),
            "--".into(),
            "-".into(),
        ],
        MAX_OUTPUT,
    )?;
    merged.write_all(&bytes).map_err(|e| e.to_string())?;
    drop(bytes);
    let restored = patch(merged.path(), &mut pages, true)?;
    let output = run_pdf_tool(
        "qpdf",
        &[merged.path().into(), update(&restored), "-".into()],
        MAX_OUTPUT,
    )?;
    if !output.starts_with(b"%PDF-") {
        return Err("Could not compose a valid PDF.".into());
    }
    target
        .write(&output)
        .map_err(|e| format!("Cannot save this copy. {e}"))?;
    Ok(())
}
