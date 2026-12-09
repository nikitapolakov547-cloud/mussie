// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Named user playlists owned by the Iced frontend.
//!
//! The GTK application keeps only the current queue in its `.pls` cache.  The
//! Iced build additionally stores a small JSON document with named lists so
//! switching between them does not overwrite the queue behind the user's back.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::Track;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: u64,
    pub name: String,
    /// Index into the frontend colour palette.  Stored explicitly so a list
    /// keeps its identity when other lists are added or removed.
    #[serde(default)]
    pub tint: u8,
    #[serde(default)]
    pub paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Store {
    #[serde(default)]
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    pub active: Option<u64>,
    #[serde(default)]
    next_id: u64,
    /// Runtime-only flag: true when the JSON document already existed before
    /// this process loaded it.  The startup scan uses it to distinguish an
    /// intentionally empty playlist from a first launch.
    #[serde(skip)]
    loaded_from_disk: bool,
}

impl Store {
    pub fn load() -> Self {
        let mut store = match std::fs::read_to_string(data_path()) {
            Ok(json) => match serde_json::from_str::<Self>(&json) {
                Ok(store) => {
                    let mut store = store;
                    store.loaded_from_disk = true;
                    store
                }
                Err(error) => {
                    log::warn!("Unable to read playlists: {error}");
                    Self::default()
                }
            },
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("Unable to read playlists: {error}");
                Self::default()
            }
            Err(_) => Self::default(),
        };

        store.normalize();
        if store.playlists.is_empty() {
            let id = store.allocate_id();
            store.playlists.push(Playlist {
                id,
                name: "Моя музыка".into(),
                tint: 0,
                paths: Vec::new(),
            });
            store.active = Some(id);
        }
        if store.active.is_none() || store.find(store.active.unwrap_or(0)).is_none() {
            store.active = store.playlists.first().map(|playlist| playlist.id);
        }
        store
    }

    /// Paths that should be loaded by the startup scan.  `None` means this is
    /// a fresh installation and the legacy library scan should run.
    pub fn boot_paths(&self) -> Option<Vec<PathBuf>> {
        if !self.loaded_from_disk {
            return None;
        }
        Some(
            self.active()
                .map(|playlist| playlist.paths.clone())
                .unwrap_or_default(),
        )
    }

    pub fn save(&self) {
        let path = data_path();
        if let Some(directory) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(directory) {
                log::warn!("Unable to create playlist directory: {error}");
                return;
            }
        }
        let temporary = path.with_extension("json.tmp");
        let json = match serde_json::to_vec_pretty(self) {
            Ok(json) => json,
            Err(error) => {
                log::warn!("Unable to serialize playlists: {error}");
                return;
            }
        };
        if let Err(error) = std::fs::write(&temporary, json) {
            log::warn!("Unable to write playlists: {error}");
            return;
        }
        if let Err(error) = std::fs::rename(&temporary, &path) {
            log::warn!("Unable to replace playlists: {error}");
        }
    }

    pub fn active(&self) -> Option<&Playlist> {
        self.active.and_then(|id| self.find(id))
    }

    pub fn active_mut(&mut self) -> Option<&mut Playlist> {
        let id = self.active?;
        self.playlists.iter_mut().find(|playlist| playlist.id == id)
    }

    pub fn find(&self, id: u64) -> Option<&Playlist> {
        self.playlists.iter().find(|playlist| playlist.id == id)
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut Playlist> {
        self.playlists.iter_mut().find(|playlist| playlist.id == id)
    }

    pub fn create(&mut self, name: String, paths: Vec<PathBuf>) -> u64 {
        let id = self.allocate_id();
        let tint = ((id.saturating_sub(1)) % TINT_COUNT as u64) as u8;
        self.playlists.push(Playlist {
            id,
            name,
            tint,
            paths,
        });
        id
    }

    pub fn rename(&mut self, id: u64, name: String) {
        if let Some(playlist) = self.find_mut(id) {
            playlist.name = name;
        }
    }

    pub fn remove(&mut self, id: u64) -> Option<Playlist> {
        let position = self
            .playlists
            .iter()
            .position(|playlist| playlist.id == id)?;
        let removed = self.playlists.remove(position);
        if self.active == Some(id) {
            self.active = self
                .playlists
                .get(position.min(self.playlists.len().saturating_sub(1)))
                .or_else(|| self.playlists.first())
                .map(|playlist| playlist.id);
        }
        Some(removed)
    }

    pub fn set_active(&mut self, id: u64) -> bool {
        if self.find(id).is_none() {
            return false;
        }
        self.active = Some(id);
        true
    }

    pub fn set_active_paths(&mut self, paths: Vec<PathBuf>) {
        if let Some(playlist) = self.active_mut() {
            playlist.paths = paths;
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let highest = self
            .playlists
            .iter()
            .map(|playlist| playlist.id)
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(highest).saturating_add(1);
        self.next_id
    }

    fn normalize(&mut self) {
        let highest = self
            .playlists
            .iter()
            .map(|playlist| playlist.id)
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(highest);
        for playlist in &mut self.playlists {
            playlist.name = playlist.name.trim().to_string();
            if playlist.name.is_empty() {
                playlist.name = "Плейлист".into();
            }
        }
    }
}

pub const TINT_COUNT: usize = 6;

pub fn data_path() -> PathBuf {
    let mut path = glib::user_data_dir();
    path.push("amberol");
    path.push("playlists.json");
    path
}

pub fn paths_from_tracks(tracks: &[Track]) -> Vec<PathBuf> {
    tracks.iter().map(|track| track.path.clone()).collect()
}

pub fn resolve(paths: &[PathBuf]) -> Vec<Track> {
    crate::model::scan_paths(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_ids_are_stable_and_unique() {
        let mut store = Store::default();
        store.next_id = 3;
        let first = store.create("One".into(), Vec::new());
        let second = store.create("Two".into(), Vec::new());
        assert_eq!(first, 4);
        assert_eq!(second, 5);
        assert_eq!(store.playlists.len(), 2);
    }

    #[test]
    fn removing_active_playlist_selects_a_neighbour() {
        let mut store = Store::default();
        let first = store.create("One".into(), Vec::new());
        let second = store.create("Two".into(), Vec::new());
        store.active = Some(second);
        assert_eq!(store.remove(second).map(|list| list.id), Some(second));
        assert_eq!(store.active, Some(first));
    }

    #[test]
    fn tints_are_deterministic() {
        let mut store = Store::default();
        let first = store.create("One".into(), Vec::new());
        let second = store.create("Two".into(), Vec::new());
        assert_eq!(store.find(first).unwrap().tint, 0);
        assert_eq!(store.find(second).unwrap().tint, 1);
    }
}
