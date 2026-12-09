// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Waveform peak extraction.
//!
//! This is a direct port of the GTK frontend's `waveform_generator`: a
//! throw-away GStreamer pipeline decodes the file with `level` in the chain
//! and collects one peak pair every 250 ms. Peaks are cached next to the
//! lyrics cache, keyed by the same identity hash GTK Amberol uses, so both
//! frontends share their waveforms.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use gst::prelude::*;

pub type Peaks = Vec<(f64, f64)>;

const INTERVAL_NS: u64 = 250_000_000;
const MAX_SECONDS: u64 = 15 * 60;

static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();

fn cache_dir() -> &'static Path {
    CACHE_DIR.get_or_init(|| {
        let base = glib::user_cache_dir().join("amberol").join("waveforms");
        let _ = std::fs::create_dir_all(&base);
        base
    })
}

fn cache_path(key: &str) -> PathBuf {
    cache_dir().join(format!("{key}.json"))
}

/// Load cached peaks, if present.
pub fn load_cached(key: &str) -> Option<Peaks> {
    let data = std::fs::read(cache_path(key)).ok()?;
    serde_json::from_slice(&data).ok()
}

/// Generate peaks for `uri`, using (and filling) the disk cache when a
/// waveform key is available.
pub fn peaks_for(uri: &str, key: Option<&str>) -> Peaks {
    if let Some(key) = key {
        if let Some(peaks) = load_cached(key) {
            return peaks;
        }
    }

    let peaks = generate(uri).unwrap_or_default();

    if let (Some(key), false) = (key, peaks.is_empty()) {
        if let Ok(data) = serde_json::to_vec(&peaks) {
            let _ = std::fs::write(cache_path(key), data);
        }
    }
    peaks
}

fn generate(uri: &str) -> Option<Peaks> {
    gst::init().ok()?;

    let pipeline = gst::Pipeline::new();
    let source = gst::ElementFactory::make("uridecodebin").build().ok()?;
    source.set_property("uri", uri);

    let convert = gst::ElementFactory::make("audioconvert").build().ok()?;
    let caps = gst::Caps::builder("audio/x-raw")
        .field("channels", 2i32)
        .build();
    let filter = gst::ElementFactory::make("capsfilter").build().ok()?;
    filter.set_property("caps", &caps);
    let level = gst::ElementFactory::make("level").build().ok()?;
    level.set_property("interval", INTERVAL_NS);
    level.set_property("post-messages", true);
    let sink = gst::ElementFactory::make("fakesink").build().ok()?;
    sink.set_property("sync", false);
    sink.set_property("qos", false);

    pipeline.add_many([&source, &convert, &filter, &level, &sink]).ok()?;
    gst::Element::link_many([&convert, &filter, &level, &sink]).ok()?;

    let convert_sink = convert.static_pad("sink")?;
    source.connect_pad_added(move |_source, pad| {
        let caps = pad.current_caps().or_else(|| Some(pad.query_caps(None)));
        let is_audio = caps
            .map(|caps| caps.structure(0).is_some_and(|s| s.name().starts_with("audio/")))
            .unwrap_or(false);
        if is_audio && convert_sink.is_linked() == false {
            let _ = pad.link(&convert_sink);
        }
    });

    if pipeline.set_state(gst::State::Playing).is_err() {
        let _ = pipeline.set_state(gst::State::Null);
        return None;
    }

    let bus = pipeline.bus()?;
    let mut peaks = Peaks::new();
    let deadline = gst::ClockTime::from_seconds(MAX_SECONDS);

    while let Some(message) = bus.timed_pop_filtered(
        Some(deadline),
        &[
            gst::MessageType::Element,
            gst::MessageType::Eos,
            gst::MessageType::Error,
        ],
    ) {
        match message.view() {
            gst::MessageView::Eos(_) => break,
            gst::MessageView::Error(error) => {
                log::debug!(
                    "waveform pipeline error: {} ({:?})",
                    error.error(),
                    error.debug()
                );
                break;
            }
            gst::MessageView::Element(element) => {
                let Some(structure) = element.structure() else {
                    continue;
                };
                if structure.name() != "level" {
                    continue;
                }
                let Some(values) = structure.get::<glib::ValueArray>("peak").ok() else {
                    continue;
                };
                let mut channels = [0.0f64, 0.0f64];
                for (index, value) in values.as_slice().iter().take(2).enumerate() {
                    let db = value.get::<f64>().unwrap_or(-90.0);
                    channels[index] = 10f64.powf(db / 20.0).clamp(0.0, 1.0);
                }
                peaks.push((channels[0], channels[1]));
            }
            _ => {}
        }
    }

    let _ = pipeline.set_state(gst::State::Null);
    Some(peaks)
}
