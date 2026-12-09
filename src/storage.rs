// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Playlist persistence in the same `.pls` format used by the GTK build.

use std::path::PathBuf;

use crate::model::Track;

fn cache_playlist_path() -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("playlists");
    path.push("current.pls");
    path
}

pub fn store_playlist(tracks: &[Track]) {
    let path = cache_playlist_path();
    if let Some(directory) = path.parent() {
        let _ = std::fs::create_dir_all(directory);
    }
    let key_file = glib::KeyFile::new();
    let _ = key_file.set_string("playlist", "X-GNOME-Title", "Amberol");
    let _ = key_file.set_integer("playlist", "NumberOfEntries", tracks.len() as i32);
    for (index, track) in tracks.iter().enumerate() {
        let _ = key_file.set_string(
            "playlist",
            &format!("File{index}"),
            &track.path.to_string_lossy(),
        );
    }
    if let Err(err) = key_file.save_to_file(&path) {
        log::warn!("Unable to save playlist: {err}");
    }
}

pub fn load_playlist() -> Vec<PathBuf> {
    let path = cache_playlist_path();
    let key_file = glib::KeyFile::new();
    if key_file.load_from_file(&path, glib::KeyFileFlags::NONE).is_err() {
        return Vec::new();
    }
    let count = key_file
        .integer("playlist", "NumberOfEntries")
        .unwrap_or(0)
        .max(0);
    let mut files = Vec::new();
    for index in 0..count {
        if let Ok(value) = key_file.string("playlist", &format!("File{index}")) {
            let path = PathBuf::from(value.to_string());
            if path.is_file() {
                files.push(path);
            }
        }
    }
    files
}

    #[allow(dead_code)]
pub fn has_cached_playlist() -> bool {
    !load_playlist().is_empty()
}

pub fn music_dir() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Music).unwrap_or_else(|| {
        let mut home = glib::home_dir();
        home.push("Music");
        home
    })
}

pub fn default_music_folder() -> PathBuf {
    let imported = music_dir().join("Imported");
    if imported.is_dir() {
        imported
    } else {
        music_dir()
    }
}

    #[allow(dead_code)]
pub fn find_youtube_downloads(tracks: &[Track]) -> Vec<Track> {
    let _ = tracks;
    Vec::new()
}
