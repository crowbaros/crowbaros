// SPDX-License-Identifier: MIT
use anyhow::{Result, anyhow};
use crowbar_protocol::{
    quote::{QuoteImage, QuoteMetadata, QuoteRequest},
    viewer::Still,
};

use super::mark::clock;
use crate::quote_intake::PreparedQuote;

/// Below this length two stills can fall in one second.
const SHORT_MS: u64 = 10_000;

fn moment(at_ms: u64, length_ms: Option<u64>) -> String {
    let whole = clock(at_ms / 1000);
    if length_ms.is_some_and(|length| length < SHORT_MS) {
        format!("{whole}.{}", at_ms % 1000 / 100)
    } else {
        whole
    }
}

fn request(path: &str, length_ms: Option<u64>, stills: &[Still]) -> QuoteRequest {
    let mut text = match length_ms {
        Some(length) => format!("Screen recording, {} long.", moment(length, length_ms)),
        None => "Screen recording.".into(),
    };
    let moments: Vec<_> = stills.iter().map(|still| moment(still.at_ms, length_ms)).collect();
    if !moments.is_empty() {
        text = format!("{text} Stills from {}.", moments.join(", "));
    }
    let images = stills
        .iter()
        .zip(moments)
        .map(|(still, moment)| QuoteImage {
            mime_type: "image/png".into(),
            data_base64: still.png_base64.clone(),
            label: Some(format!("At {moment}")),
        })
        .collect();
    QuoteRequest::Submit {
        destination: None,
        text: Some(text),
        images,
        metadata: QuoteMetadata {
            app: Some("Recording".into()),
            file_path: Some(path.to_owned()),
            ..Default::default()
        },
    }
}

/// A quote of the recording at `path`, with its length and stills. It goes without stills that
/// cannot be read.
pub(super) fn prepare(path: &str, length_ms: Option<u64>, stills: Vec<Still>) -> Result<PreparedQuote> {
    PreparedQuote::local(request(path, length_ms, &stills))
        .or_else(|_| PreparedQuote::local(request(path, length_ms, &[])))
        .map_err(|refusal| anyhow!("{refusal:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn stills(at: &[u64]) -> Vec<Still> {
        let png = crowbar_ui::quote::png(&image::RgbaImage::new(4, 3), "")
            .unwrap()
            .data_base64;
        at.iter()
            .map(|at_ms| Still {
                at_ms: *at_ms,
                png_base64: png.clone(),
            })
            .collect()
    }

    proptest! {
        #[test]
        fn every_still_has_a_moment_of_its_own_in_the_text_and_on_its_picture(length in 1_000..20_000_000_u64) {
            let at: Vec<_> = (0..4).map(|n| length * n / 4).collect();
            let quote = prepare("/v.mp4", Some(length), stills(&at)).unwrap();
            let text = quote.text.unwrap();
            let mut labels = std::collections::BTreeSet::new();
            for image in &quote.images {
                let label = image.label.clone().unwrap();
                prop_assert!(text.contains(label.strip_prefix("At ").unwrap()), "{text} {label}");
                prop_assert!(labels.insert(label));
            }
            prop_assert_eq!(labels.len(), 4);
            prop_assert_eq!(quote.metadata.file_path.as_deref(), Some("/v.mp4"));
        }
    }

    #[test]
    fn a_recording_is_quoted_without_what_could_not_be_read() {
        let mut broken = stills(&[0, 1_000]);
        broken[1].png_base64 = "bm90IGEgcG5n".into();
        for (length, stills, text) in [
            (Some(12_000), broken, "Screen recording, 00:12 long."),
            (Some(2_500), Vec::new(), "Screen recording, 00:02.5 long."),
            (None, Vec::new(), "Screen recording."),
        ] {
            let quote = prepare("/v.mp4", length, stills).unwrap();
            assert_eq!(quote.text.as_deref(), Some(text));
            assert!(quote.images.is_empty());
        }
    }
}
