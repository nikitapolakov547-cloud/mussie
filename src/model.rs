// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pure data model: tracks and the play queue.
//!
//! This module deliberately has no GUI or GStreamer dependency so the queue
//! and shuffle semantics can be unit-tested with `cargo test`.

use std::path::{Path, PathBuf};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::Accessor;
use rand::seq::SliceRandom;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Track {
    /// Stable id derived from the absolute path. Used for cover caching and
    /// as the MPRIS track id.
    pub id: String,
    pub path: PathBuf,
    pub uri: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    /// Identity hash used by the GTK frontend for its waveform cache. Kept
    /// separately from `id` so the existing 449 cached waveforms are reused.
    pub waveform_key: Option<String>,
}

impl Track {
    pub fn from_path(path: impl AsRef<Path>) -> Option<Self> {
        let path = path.as_ref();
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !is_audio_extension(&extension) {
            return None;
        }

        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut title = String::new();
        let mut artist = String::new();
        let mut album = String::new();
        let mut duration = 0.0;

        if let Ok(tagged) = lofty::read_from_path(&path) {
            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                title = tag.title().map(|value| value.to_string()).unwrap_or_default();
                artist = tag
                    .artist()
                    .map(|value| value.to_string())
                    .unwrap_or_default();
                album = tag
                    .album()
                    .map(|value| value.to_string())
                    .unwrap_or_default();
                if artist.is_empty() {
                    let artists: Vec<&str> = tag
                        .get_strings(lofty::tag::ItemKey::TrackArtists)
                        .collect();
                    if !artists.is_empty() {
                        artist = artists.join(", ");
                    }
                }
            }
            duration = tagged.properties().duration().as_secs_f64();
        }

        let wave_artist = artist.clone();
        let wave_title = title.clone();
        let wave_album = album.clone();

        if title.trim().is_empty() {
            title = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Unknown title")
                .to_string();
        }
        if artist.trim().is_empty() {
            artist = "Unknown artist".to_string();
        }

        // GTK Amberol builds its waveform cache key from the raw tag values,
        // before the display fallbacks. Emulate that exactly so both
        // frontends share `~/.cache/amberol/waveforms`.
        let waveform_key = {
            let mut hasher = Sha256::new();
            if let Some(name) = path.file_name() {
                hasher.update(name.to_string_lossy().as_bytes());
            }
            if !wave_artist.is_empty() {
                hasher.update(wave_artist.as_bytes());
            }
            if !wave_title.is_empty() {
                hasher.update(wave_title.as_bytes());
            }
            if !wave_album.is_empty() {
                hasher.update(wave_album.as_bytes());
            }
            Some(
                hasher
                    .finalize()
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>(),
            )
        };

        let mut hasher = Sha256::new();
        hasher.update(path.to_string_lossy().as_bytes());
        let digest = hasher.finalize();
        let id = digest[..12]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();

        let uri = glib::filename_to_uri(&path, None::<&str>)
            .map(|uri| uri.to_string())
            .unwrap_or_else(|_| format!("file://{}", path.display()));

        Some(Self {
            id,
            uri,
            path,
            title,
            artist,
            album,
            duration,
            waveform_key,
        })
    }

    #[allow(dead_code)]
    pub fn subtitle(&self) -> String {
        if self.album.trim().is_empty() || self.album == self.title {
            self.artist.clone()
        } else {
            format!("{} — {}", self.artist, self.album)
        }
    }
}

pub fn is_audio_extension(extension: &str) -> bool {
    matches!(
        extension,
        "mp3" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wav" | "wv" | "mka" | "mp4"
    )
}

/// Recursively collect audio files below `root`, in a stable, human-friendly
/// order. Hidden directories are skipped.
pub fn scan_folder(root: &Path) -> Vec<Track> {
    let mut files = Vec::new();
    collect_files(root, &mut files, 0);
    files.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    files.iter().filter_map(|path| Track::from_path(path)).collect()
}

fn collect_files(directory: &Path, output: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if !path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with('.'))
                .unwrap_or(false)
            {
                collect_files(&path, output, depth + 1);
            }
        } else if file_type.is_file() {
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if is_audio_extension(&extension) {
                output.push(path);
            }
        }
    }
}

pub fn scan_paths(paths: &[PathBuf]) -> Vec<Track> {
    paths.iter().filter_map(|path| Track::from_path(path)).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Consecutive,
    RepeatAll,
    RepeatOne,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Consecutive => Self::RepeatAll,
            Self::RepeatAll => Self::RepeatOne,
            Self::RepeatOne => Self::Consecutive,
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Consecutive => "Repeat off",
            Self::RepeatAll => "Repeat all",
            Self::RepeatOne => "Repeat one",
        }
    }

    pub fn from_gsettings(value: i32) -> Self {
        match value {
            1 => Self::RepeatAll,
            2 => Self::RepeatOne,
            _ => Self::Consecutive,
        }
    }

    pub fn to_gsettings(self) -> i32 {
        match self {
            Self::Consecutive => 0,
            Self::RepeatAll => 1,
            Self::RepeatOne => 2,
        }
    }
}

/// The queue owns the insertion order and a separate playback order. The
/// latter is either the identity mapping or a shuffled permutation, which
/// keeps "no repeats" trivial: every source track appears exactly once.
#[derive(Clone, Debug, Default)]
pub struct Queue {
    songs: Vec<Track>,
    order: Vec<usize>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffled: bool,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.songs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.songs.is_empty()
    }

    pub fn songs(&self) -> &[Track] {
        &self.songs
    }

    pub fn current_pos(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&Track> {
        self.current.map(|pos| &self.songs[self.order[pos]])
    }

    pub fn current_source_index(&self) -> Option<usize> {
        self.current.map(|pos| self.order[pos])
    }

    pub fn track_at(&self, pos: usize) -> Option<&Track> {
        self.order.get(pos).map(|index| &self.songs[*index])
    }

    #[allow(dead_code)]
    pub fn source_at(&self, pos: usize) -> Option<usize> {
        self.order.get(pos).copied()
    }

    /// Position in playback order for a source index.
    #[allow(dead_code)]
    pub fn pos_of_source(&self, source: usize) -> Option<usize> {
        self.order.iter().position(|index| *index == source)
    }

    pub fn repeat_mode(&self) -> RepeatMode {
        self.repeat
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    pub fn is_shuffled(&self) -> bool {
        self.shuffled
    }

    pub fn contains_path(&self, path: &Path) -> bool {
        self.songs.iter().any(|song| song.path == path)
    }

    pub fn add(&mut self, tracks: impl IntoIterator<Item = Track>) -> usize {
        let mut added = 0;
        for track in tracks {
            if self.contains_path(&track.path) {
                continue;
            }
            let source = self.songs.len();
            self.songs.push(track);
            self.order.push(source);
            added += 1;
        }
        added
    }

    pub fn clear(&mut self) {
        self.songs.clear();
        self.order.clear();
        self.current = None;
    }

    /// Load a saved list. Unlike `add`, this replaces the queue.
    pub fn replace(&mut self, tracks: Vec<Track>) {
        self.clear();
        self.add(tracks);
    }

    /// Choose a playback position without touching GStreamer.
    pub fn set_current(&mut self, pos: usize) -> Option<usize> {
        if pos >= self.order.len() {
            return None;
        }
        self.current = Some(pos);
        Some(pos)
    }

    /// Move to the next position. At the end this either wraps (repeat all),
    /// reshuffles (shuffle), or returns `None` (consecutive).
    pub fn advance(&mut self) -> Option<usize> {
        if self.order.is_empty() {
            return None;
        }
        if self.repeat == RepeatMode::RepeatOne {
            if self.current.is_none() {
                self.current = Some(0);
            }
            return self.current;
        }

        let next = match self.current {
            Some(pos) if pos + 1 < self.order.len() => pos + 1,
            _ if self.repeat == RepeatMode::RepeatAll => 0,
            _ if self.shuffled => {
                let last_source = self.current.map(|pos| self.order[pos]);
                self.shuffle_order_avoid_first(last_source);
                0
            }
            _ => return None,
        };

        self.current = Some(next);
        Some(next)
    }

    /// Previous position, without wrapping. The caller decides whether to
    /// restart the current track at the beginning instead.
    pub fn retreat(&mut self) -> Option<usize> {
        let pos = self.current?;
        if pos == 0 {
            return None;
        }
        self.current = Some(pos - 1);
        self.current
    }

    /// Enable/disable shuffle while keeping the currently playing track.
    pub fn set_shuffled(&mut self, shuffled: bool) {
        if self.shuffled == shuffled {
            return;
        }
        self.shuffled = shuffled;
        if shuffled {
            let keep = self.current_source_index();
            self.shuffle_order(keep);
            self.current = (!self.order.is_empty()).then_some(0);
        } else {
            let keep = self.current_source_index();
            self.order = (0..self.songs.len()).collect();
            self.current = keep;
        }
    }

    /// Reshuffle everything and start from the top. Used by the toolbar
    /// shuffle action: the caller then loads position 0.
    pub fn shuffle_now(&mut self) {
        self.shuffled = true;
        self.shuffle_order(None);
        self.current = None;
    }

    fn shuffle_order_avoid_first(&mut self, avoid: Option<usize>) {
        let mut indices: Vec<usize> = (0..self.songs.len()).collect();
        indices.shuffle(&mut rand::rng());
        if indices.len() > 1 && indices.first().copied() == avoid {
            indices.swap(0, 1);
        }
        self.order = indices;
    }

    fn shuffle_order(&mut self, keep: Option<usize>) {
        let mut indices: Vec<usize> = (0..self.songs.len()).collect();
        indices.shuffle(&mut rand::rng());
        if let Some(keep) = keep.filter(|index| *index < self.songs.len()) {
            indices.retain(|index| *index != keep);
            indices.insert(0, keep);
        }
        self.order = indices;
    }

    /// Remove a position in playback order. Returns the position that should
    /// play next when the removed track was the current one.
    pub fn remove_pos(&mut self, pos: usize) -> Option<usize> {
        if pos >= self.order.len() {
            return None;
        }
        let was_current = self.current == Some(pos);
        let source = self.order.remove(pos);

        self.songs.remove(source);
        for index in &mut self.order {
            if *index > source {
                *index -= 1;
            }
        }

        self.current = match self.current {
            Some(current) if current > pos => Some(current - 1),
            Some(current) if current == pos => {
                if self.order.is_empty() {
                    None
                } else {
                    Some(pos.min(self.order.len() - 1))
                }
            }
            other => other,
        };

        if was_current {
            self.current
        } else {
            None
        }
    }

    /// Playback order as source indices. Used by persistence and tests.
    #[allow(dead_code)]
    pub fn playback_order(&self) -> &[usize] {
        &self.order
    }

    /// Source song list in insertion order.
    pub fn source_songs(&self) -> &[Track] {
        &self.songs
    }

    pub fn set_duration(&mut self, duration: f64) {
        if let Some(source) = self.current_source_index() {
            if let Some(song) = self.songs.get_mut(source) {
                if duration > 0.0 {
                    song.duration = duration;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str) -> Track {
        Track {
            id: name.to_string(),
            path: PathBuf::from(format!("/music/{name}.mp3")),
            uri: format!("file:///music/{name}.mp3"),
            title: name.to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            duration: 180.0,
            waveform_key: None,
        }
    }

    fn queue(names: &[&str]) -> Queue {
        let mut queue = Queue::new();
        queue.add(names.iter().map(|name| track(name)));
        queue
    }

    #[test]
    fn add_deduplicates_by_path() {
        let mut queue = queue(&["a", "b"]);
        let added = queue.add([track("a"), track("c")]);
        assert_eq!(added, 1);
        assert_eq!(queue.len(), 3);
    }

    #[test]
    fn consecutive_stops_at_end() {
        let mut queue = queue(&["a", "b"]);
        assert_eq!(queue.set_current(1), Some(1));
        assert_eq!(queue.advance(), None);
        assert_eq!(queue.current_pos(), Some(1));
    }

    #[test]
    fn repeat_all_wraps() {
        let mut queue = queue(&["a", "b", "c"]);
        queue.set_repeat_mode(RepeatMode::RepeatAll);
        queue.set_current(2);
        assert_eq!(queue.advance(), Some(0));
    }

    #[test]
    fn repeat_one_stays() {
        let mut queue = queue(&["a", "b"]);
        queue.set_repeat_mode(RepeatMode::RepeatOne);
        queue.set_current(1);
        assert_eq!(queue.advance(), Some(1));
        assert_eq!(queue.current().unwrap().title, "b");
    }

    #[test]
    fn shuffle_keeps_current_and_has_no_duplicates() {
        let mut queue = queue(&["a", "b", "c", "d", "e"]);
        queue.set_current(3);
        let playing = queue.current().unwrap().title.clone();
        queue.set_shuffled(true);
        assert_eq!(queue.current_pos(), Some(0));
        assert_eq!(queue.current().unwrap().title, playing);

        let mut order = queue.playback_order().to_vec();
        order.sort_unstable();
        assert_eq!(order, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn unshuffle_keeps_current_track() {
        let mut queue = queue(&["a", "b", "c", "d"]);
        queue.set_shuffled(true);
        let playing = queue.current().unwrap().title.clone();
        queue.set_shuffled(false);
        assert_eq!(queue.current().unwrap().title, playing);
        assert_eq!(queue.playback_order(), &[0, 1, 2, 3]);
    }

    #[test]
    fn shuffled_queue_reshuffles_at_end_without_stopping() {
        let mut queue = queue(&["a", "b", "c", "d"]);
        queue.shuffle_now();
        queue.set_current(3);
        let last = queue.current().unwrap().title.clone();
        let next = queue.advance().expect("shuffle must continue");
        assert_eq!(next, 0);
        assert_ne!(queue.current().unwrap().title, last);
    }

    #[test]
    fn retreat_does_not_wrap() {
        let mut queue = queue(&["a", "b"]);
        queue.set_current(0);
        assert_eq!(queue.retreat(), None);
        assert_eq!(queue.current_pos(), Some(0));
    }

    #[test]
    fn removing_current_keeps_a_valid_position() {
        let mut queue = queue(&["a", "b", "c"]);
        queue.set_current(1);
        assert_eq!(queue.remove_pos(1), Some(1));
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.current().unwrap().title, "c");
    }

    #[test]
    fn removing_before_current_adjusts_position() {
        let mut queue = queue(&["a", "b", "c"]);
        queue.set_current(2);
        queue.remove_pos(0);
        assert_eq!(queue.current().unwrap().title, "c");
        assert_eq!(queue.current_pos(), Some(1));
    }
}
