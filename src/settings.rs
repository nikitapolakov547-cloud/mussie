// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent preferences.
//!
//! The GTK build stores these in GSettings; the Iced build reuses the exact
//! same schema so both frontends share their configuration. A tiny JSON
//! session file holds the few values the schema does not cover (volume,
//! shuffle/repeat state, open panels).

use std::cell::RefCell;
use std::path::PathBuf;

use gio::prelude::*;
use serde::{Deserialize, Serialize};

pub const SCHEMA_ID: &str = "io.bassi.Amberol";

thread_local! {
    static SETTINGS: RefCell<Option<gio::Settings>> = RefCell::new(open_settings());
    static JSON: RefCell<serde_json::Map<String, serde_json::Value>> =
        RefCell::new(read_json());
}

fn open_settings() -> Option<gio::Settings> {
    let has_schema = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(SCHEMA_ID, true))
        .is_some();
    if !has_schema {
        log::info!("GSettings schema {SCHEMA_ID} is not installed; using {}", json_path().display());
        return None;
    }
    Some(gio::Settings::new(SCHEMA_ID))
}

fn with_settings<T>(f: impl FnOnce(&gio::Settings) -> T) -> Option<T> {
    SETTINGS.with(|slot| slot.borrow().as_ref().map(f))
}

/// Preferences file used when the Amberol GSettings schema is not installed
/// (a standalone Mussie install). With the schema present, Mussie shares its
/// configuration with GTK Amberol instead.
fn json_path() -> PathBuf {
    glib::user_config_dir().join("mussie").join("settings.json")
}

fn read_json() -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(json_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_json(key: &str, value: serde_json::Value) {
    JSON.with(|map| {
        let mut map = map.borrow_mut();
        map.insert(key.to_string(), value);
        let path = json_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(&*map) {
            let _ = std::fs::write(path, text);
        }
    });
}

/// Reads a key from GSettings when available, else from the JSON file,
/// falling back to the built-in default.
struct Source;

impl Source {
    fn json(key: &str) -> Option<serde_json::Value> {
        JSON.with(|map| map.borrow().get(key).cloned())
    }

    fn boolean(&self, key: &str, default: bool) -> bool {
        with_settings(|s| s.boolean(key))
            .or_else(|| Self::json(key).and_then(|v| v.as_bool()))
            .unwrap_or(default)
    }

    fn double(&self, key: &str, default: f64) -> f64 {
        with_settings(|s| s.double(key))
            .or_else(|| Self::json(key).and_then(|v| v.as_f64()))
            .unwrap_or(default)
    }

    fn int(&self, key: &str, default: i32) -> i32 {
        with_settings(|s| s.int(key))
            .or_else(|| Self::json(key).and_then(|v| v.as_i64()).map(|v| v as i32))
            .unwrap_or(default)
    }

    fn enum_(&self, key: &str, default: i32) -> i32 {
        with_settings(|s| s.enum_(key))
            .or_else(|| Self::json(key).and_then(|v| v.as_i64()).map(|v| v as i32))
            .unwrap_or(default)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CarouselPosition {
    #[default]
    Center,
    Left,
    Right,
    SideLeft,
    SideRight,
}

impl CarouselPosition {
    /// Horizontal anchor of the playing card as a fraction of the bottom
    /// strip's width, measured from its centre. Side columns are not anchored.
    pub fn anchor(self) -> f32 {
        match self {
            Self::Left => -0.25,
            Self::Right => 0.25,
            Self::Center | Self::SideLeft | Self::SideRight => 0.0,
        }
    }

    pub fn is_side(self) -> bool {
        matches!(self, Self::SideLeft | Self::SideRight)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Center => "По центру",
            Self::Left => "Слева",
            Self::Right => "Справа",
            Self::SideLeft => "Слева",
            Self::SideRight => "Справа",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Center => "Лента под плеером, текущий трек посередине",
            Self::Left => "Лента под плеером, текущий трек в левой части",
            Self::Right => "Лента под плеером, текущий трек в правой части",
            Self::SideLeft => "Вертикальная колонка у левого края окна",
            Self::SideRight => "Вертикальная колонка у правого края окна",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub window_width: u32,
    pub window_height: u32,
    pub enable_recoloring: bool,
    pub cover_background: bool,
    pub playlist_hover_open: bool,
    pub background_opacity: f64,
    pub panel_blur: f64,
    pub carousel_position: CarouselPosition,
    pub bass_boost: f64,
    pub playback_rate: f64,
    pub replay_gain: i32,
    pub lyrics_font_size: u32,
    pub lyrics_active_scale: u32,
    pub lyrics_near_scale: u32,
    pub lyrics_offset_ms: i32,
    pub lyrics_gradient: bool,
    pub lyrics_glow: bool,
    pub lyrics_smooth_scroll: bool,
    pub lyrics_hide_when_missing: bool,
    pub sidebar_opacity: f64,
    pub button_size: u32,
    pub cover_size: u32,
    pub volume: f64,
    pub shuffle: bool,
    pub repeat: i32,
    pub queue_pos: Option<usize>,
    pub lyrics_open: bool,
    pub queue_open: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_width: 1280,
            window_height: 800,
            enable_recoloring: true,
            cover_background: false,
            playlist_hover_open: false,
            background_opacity: 0.34,
            panel_blur: 60.0,
            carousel_position: CarouselPosition::Center,
            bass_boost: 0.0,
            playback_rate: 1.0,
            replay_gain: 2,
            lyrics_font_size: 19,
            lyrics_active_scale: 118,
            lyrics_near_scale: 105,
            lyrics_offset_ms: 0,
            lyrics_gradient: true,
            lyrics_glow: true,
            lyrics_smooth_scroll: true,
            lyrics_hide_when_missing: true,
            sidebar_opacity: 0.18,
            button_size: 48,
            cover_size: 192,
            volume: 0.8,
            shuffle: false,
            repeat: 0,
            queue_pos: None,
            lyrics_open: false,
            queue_open: false,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Session {
    #[serde(default)]
    volume: Option<f64>,
    #[serde(default)]
    shuffle: Option<bool>,
    #[serde(default)]
    repeat: Option<i32>,
    #[serde(default)]
    queue_pos: Option<usize>,
    #[serde(default)]
    lyrics_open: Option<bool>,
    #[serde(default)]
    queue_open: Option<bool>,
    #[serde(default)]
    panel_blur: Option<f64>,
    #[serde(default)]
    carousel_position: Option<CarouselPosition>,
}

fn session_path() -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("iced-session.json");
    path
}

fn read_session() -> Session {
    std::fs::read_to_string(session_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        {
            let s = Source;
            settings.enable_recoloring = s.boolean("enable-recoloring", settings.enable_recoloring);
            settings.cover_background = s.boolean("cover-background", settings.cover_background);
            settings.playlist_hover_open = s.boolean("playlist-hover-open", settings.playlist_hover_open);
            settings.background_opacity = s.double("background-opacity", settings.background_opacity);
            settings.sidebar_opacity = s.double("sidebar-opacity", settings.sidebar_opacity);
            settings.bass_boost = s.double("bass-boost", settings.bass_boost);
            settings.playback_rate = s.double("playback-rate", settings.playback_rate);
            settings.replay_gain = s.enum_("replay-gain", settings.replay_gain as i32).clamp(0, 2);
            settings.lyrics_font_size = s.int("lyrics-font-size", settings.lyrics_font_size as i32).clamp(9, 42) as u32;
            settings.lyrics_active_scale = s.int("lyrics-active-scale", settings.lyrics_active_scale as i32).clamp(90, 180) as u32;
            settings.lyrics_near_scale = s.int("lyrics-near-scale", settings.lyrics_near_scale as i32).clamp(90, 140) as u32;
            settings.lyrics_offset_ms = s.int("lyrics-offset-ms", settings.lyrics_offset_ms as i32).clamp(-2000, 2000);
            settings.lyrics_gradient = s.boolean("lyrics-gradient", settings.lyrics_gradient);
            settings.lyrics_glow = s.boolean("lyrics-glow", settings.lyrics_glow);
            settings.lyrics_smooth_scroll = s.boolean("lyrics-smooth-scroll", settings.lyrics_smooth_scroll);
            settings.lyrics_hide_when_missing = s.boolean("lyrics-hide-when-missing", settings.lyrics_hide_when_missing);
            settings.button_size = s.int("button-size", settings.button_size as i32).clamp(32, 80) as u32;
            settings.cover_size = s.int("cover-size", settings.cover_size as i32).clamp(96, 360) as u32;

            // The schema defaults (600x300) predate this UI. Treat anything
            // that small as "unset" and start with a comfortable window.
            let width = s.int("window-width", 0);
            let height = s.int("window-height", 0);
            if width >= 900 && height >= 600 {
                settings.window_width = width as u32;
                settings.window_height = height as u32;
            }
        }

        let session = read_session();
        if let Some(volume) = session.volume {
            settings.volume = volume.clamp(0.0, 1.0);
        }
        if let Some(shuffle) = session.shuffle {
            settings.shuffle = shuffle;
        }
        if let Some(repeat) = session.repeat {
            settings.repeat = repeat.clamp(0, 2);
        }
        settings.queue_pos = session.queue_pos;
        if let Some(open) = session.lyrics_open {
            settings.lyrics_open = open;
        }
        if let Some(open) = session.queue_open {
            settings.queue_open = open;
        }
        if let Some(blur) = session.panel_blur {
            settings.panel_blur = blur.clamp(0.0, 100.0);
        }
        if let Some(position) = session.carousel_position {
            settings.carousel_position = position;
        }
        settings
    }

    fn save_session(&self) {
        let path = session_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let session = Session {
            volume: Some(self.volume),
            shuffle: Some(self.shuffle),
            repeat: Some(self.repeat),
            queue_pos: self.queue_pos,
            lyrics_open: Some(self.lyrics_open),
            queue_open: Some(self.queue_open),
            panel_blur: Some(self.panel_blur),
            carousel_position: Some(self.carousel_position),
        };
        if let Ok(text) = serde_json::to_string_pretty(&session) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn set_bool(&self, key: &str, value: bool) {
        if with_settings(|s| s.set_boolean(key, value)).is_none() {
            write_json(key, value.into());
        }
    }

    pub fn set_int(&self, key: &str, value: i32) {
        if with_settings(|s| s.set_int(key, value)).is_none() {
            write_json(key, value.into());
        }
    }

    pub fn set_replay_gain(&self, value: i32) {
        let value = value.clamp(0, 2);
        if with_settings(|s| s.set_enum("replay-gain", value)).is_none() {
            write_json("replay-gain", value.into());
        }
    }

    pub fn set_double(&self, key: &str, value: f64) {
        if with_settings(|s| s.set_double(key, value)).is_none() {
            write_json(key, value.into());
        }
    }

    pub fn save_window_size(&self) {
        self.set_int("window-width", self.window_width as i32);
        self.set_int("window-height", self.window_height as i32);
    }

    pub fn save_session_state(&self) {
        self.save_session();
    }
}
