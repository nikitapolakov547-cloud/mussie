// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lyrics lookup, parsing and the on-disk cache shared with the GTK build.
//!
//! Everything in this module is synchronous; the Iced layer runs network
//! requests on its executor and only parses in the update loop.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use log::debug;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::model::Track;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lyrics {
    pub synced: Vec<(f64, String)>,
    pub plain: Option<String>,
    pub instrumental: bool,
}

impl Lyrics {
    pub fn has_text(&self) -> bool {
        !self.synced.is_empty() || self.plain.is_some() || self.instrumental
    }

    #[allow(dead_code)]
    pub fn active_line(&self, position: f64) -> Option<usize> {
        if self.synced.is_empty() {
            return None;
        }
        let mut active = None;
        for (index, (time, _)) in self.synced.iter().enumerate() {
            if *time <= position + 0.001 {
                active = Some(index);
            } else {
                break;
            }
        }
        active
    }

    #[allow(dead_code)]
    pub fn as_plain(&self) -> String {
        if let Some(plain) = &self.plain {
            return plain.clone();
        }
        self.synced
            .iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn hex_digest(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn cache_key(artist: &str, title: &str, album: &str, duration: f64) -> String {
    hex_digest(&format!("v4|{artist}|{title}|{album}|{duration:.2}"))
}

pub fn cache_path(key: &str) -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("lyrics");
    path.push(format!("{key}.json"));
    path
}

pub fn load_cache(key: &str) -> Option<Lyrics> {
    let text = std::fs::read_to_string(cache_path(key)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;

    if value
        .get("missing")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }

    let synced: Vec<(f64, String)> = value
        .get("synced")
        .and_then(Value::as_array)
        .map(|lines| {
            lines
                .iter()
                .filter_map(|line| {
                    let pair = line.as_array()?;
                    let time = pair.first()?.as_f64()?;
                    let text = pair.get(1)?.as_str()?.to_string();
                    Some((time, text))
                })
                .collect()
        })
        .unwrap_or_default();

    let plain = value
        .get("plain")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let instrumental = value
        .get("instrumental")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if synced.is_empty() && plain.is_none() && !instrumental {
        return None;
    }

    Some(Lyrics {
        synced,
        plain,
        instrumental,
    })
}

fn missing_cached(key: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(cache_path(key)) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return false;
    };
    if !value
        .get("missing")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return false;
    }
    let checked = value.get("checked").and_then(Value::as_u64).unwrap_or(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    now.saturating_sub(checked) < 24 * 60 * 60
}

fn save_missing(key: &str) {
    if load_cache(key).is_some() {
        return;
    }
    let path = cache_path(key);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let _ = std::fs::write(
        path,
        serde_json::json!({ "missing": true, "checked": now }).to_string(),
    );
}

fn save_cache(key: &str, lyrics: &Lyrics) {
    let path = cache_path(key);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let synced: Vec<Value> = lyrics
        .synced
        .iter()
        .map(|(time, text)| Value::Array(vec![serde_json::json!(time), serde_json::json!(text)]))
        .collect();
    let value = serde_json::json!({
        "synced": synced,
        "plain": lyrics.plain,
        "instrumental": lyrics.instrumental,
    });
    if let Err(err) = std::fs::write(path, value.to_string()) {
        debug!("Unable to cache lyrics: {err}");
    }
}

pub fn parse_timestamp(tag: &str) -> Option<f64> {
    let mut parts = tag.split(':');
    let minutes: f64 = parts.next()?.trim().parse().ok()?;
    let seconds: f64 = parts.next()?.trim().replace(',', ".").parse().ok()?;
    Some(minutes * 60.0 + seconds)
}

fn is_credit_line(text: &str) -> bool {
    let lower = text.to_lowercase();
    let has_separator = text.contains(':') || text.contains('：');
    has_separator
        && [
            "作词",
            "作曲",
            "编曲",
            "制作人",
            "producer",
            "composer",
            "lyricist",
            "written by",
            "arranged by",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
}

pub fn parse_lrc(text: &str) -> Vec<(f64, String)> {
    let mut lines = Vec::new();
    let mut offset_ms = 0.0f64;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[offset:") {
            if let Some(end) = rest.find(']') {
                if let Ok(value) = rest[..end].trim().parse::<f64>() {
                    offset_ms = value;
                }
                continue;
            }
        }

        let mut rest = line.trim_start();
        let mut times = Vec::new();
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else { break };
            let tag = &stripped[..end];
            let Some(time) = parse_timestamp(tag) else { break };
            times.push(time);
            rest = &stripped[end + 1..];
        }

        let text = rest.trim();
        if times.is_empty() || text.is_empty() || is_credit_line(text) {
            continue;
        }
        for time in times {
            lines.push((time, text.to_string()));
        }
    }

    if offset_ms != 0.0 {
        let offset = offset_ms / 1000.0;
        for (time, _) in &mut lines {
            *time = (*time - offset).max(0.0);
        }
    }

    lines.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

pub fn normalize_match(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn clean_title(title: &str) -> String {
    let mut cleaned = title.trim();
    if cleaned.ends_with(')') {
        if let Some(index) = cleaned.find('(') {
            cleaned = cleaned[..index].trim();
        }
    }
    if cleaned.ends_with(']') {
        if let Some(index) = cleaned.find('[') {
            cleaned = cleaned[..index].trim();
        }
    }
    let markers = [
        "sped up",
        "slowed",
        "speed up",
        "nightcore",
        "reverb",
        "remix",
    ];
    if let Some(index) = cleaned.rfind(" - ") {
        let suffix = cleaned[index + 3..].to_lowercase();
        if markers.iter().any(|marker| suffix.contains(marker)) {
            cleaned = cleaned[..index].trim();
        }
    }
    if cleaned.is_empty() {
        title.trim().to_string()
    } else {
        cleaned.to_string()
    }
}

pub fn clean_plain_lyrics(text: &str) -> Option<String> {
    let cleaned = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim_end)
        .filter(|line| {
            let line = line.trim();
            !line.is_empty()
                && !(line.starts_with('[')
                    && line.ends_with(']')
                    && line[1..line.len().saturating_sub(1)].contains(':'))
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn score_candidate(
    item_title: &str,
    item_artist: &str,
    item_duration: Option<f64>,
    title: &str,
    artist: &str,
    duration: f64,
    synced: bool,
) -> i64 {
    let item_title = normalize_match(&clean_title(item_title));
    let item_artist = normalize_match(item_artist);
    let title = normalize_match(&clean_title(title));
    let artist = normalize_match(artist);
    let mut score = 0i64;

    if !title.is_empty() {
        if item_title == title {
            score += 90;
        } else if item_title.contains(&title) || title.contains(&item_title) {
            score += 35;
        } else if title
            .split_whitespace()
            .any(|word| word.len() > 2 && item_title.contains(word))
        {
            score += 12;
        }
    }

    if !artist.is_empty() {
        if item_artist == artist {
            score += 70;
        } else if item_artist.contains(&artist) || artist.contains(&item_artist) {
            score += 30;
        } else if artist
            .split([',', '&', '/', ';', ' '])
            .any(|word| word.len() > 2 && item_artist.contains(word))
        {
            score += 15;
        }
    }

    if let Some(actual) = item_duration.filter(|_| duration > 0.0) {
        let diff = (actual - duration).abs();
        if diff <= 0.2 {
            score += 60;
        } else if diff <= 0.75 {
            score += 35;
        } else if diff <= 1.5 {
            score += 20;
        } else if diff <= 3.0 {
            score += 10;
        } else if diff > 8.0 && diff <= 20.0 {
            score -= 10;
        } else if diff > 20.0 {
            score -= 30;
        }
    }

    if synced {
        score += 15;
    }
    score
}

pub fn candidate_score(
    item_title: &str,
    item_artist: &str,
    item_duration: Option<f64>,
    title: &str,
    artist: &str,
    duration: f64,
    synced: bool,
) -> i64 {
    score_candidate(
        item_title,
        item_artist,
        item_duration,
        title,
        artist,
        duration,
        synced,
    )
    .max(score_candidate(
        item_title,
        item_artist,
        item_duration,
        artist,
        title,
        duration,
        synced,
    ))
}

pub fn parse_response(json: &str, expected_duration: f64) -> Option<Lyrics> {
    let value: Value = serde_json::from_str(json).ok()?;
    if value.get("code").and_then(Value::as_i64).is_some() {
        return None;
    }
    if expected_duration > 0.0 {
        if let Some(item_duration) = value.get("duration").and_then(Value::as_f64) {
            if (item_duration - expected_duration).abs() > 0.35 {
                debug!(
                    "LRCLIB exact match has duration {item_duration:.3}s, expected {expected_duration:.3}s"
                );
                return None;
            }
        }
    }
    let instrumental = value
        .get("instrumental")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let plain = value
        .get("plainLyrics")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(ToString::to_string);
    let synced = value
        .get("syncedLyrics")
        .and_then(Value::as_str)
        .map(parse_lrc)
        .unwrap_or_default();
    if synced.is_empty() && plain.is_none() && !instrumental {
        return None;
    }
    Some(Lyrics {
        synced,
        plain,
        instrumental,
    })
}

pub fn parse_search(
    json: &str,
    artist: &str,
    title: &str,
    duration: f64,
) -> Option<Lyrics> {
    let value: Value = serde_json::from_str(json).ok()?;
    let array = value.as_array()?;
    let mut best: Option<(i64, Lyrics)> = None;

    for item in array {
        let plain = item
            .get("plainLyrics")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(ToString::to_string);
        let synced = item
            .get("syncedLyrics")
            .and_then(Value::as_str)
            .map(parse_lrc)
            .unwrap_or_default();
        let instrumental = item
            .get("instrumental")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if synced.is_empty() && plain.is_none() && !instrumental {
            continue;
        }
        let item_title = item
            .get("trackName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let item_artist = item
            .get("artistName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let item_duration = item.get("duration").and_then(Value::as_f64);
        let score = candidate_score(
            item_title,
            item_artist,
            item_duration,
            title,
            artist,
            duration,
            !synced.is_empty(),
        );
        let lyrics = Lyrics {
            synced,
            plain,
            instrumental,
        };
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, lyrics));
        }
    }
    best.filter(|(score, _)| *score >= 50)
        .map(|(_, lyrics)| lyrics)
}

pub fn parse_netease_search(
    json: &str,
    artist: &str,
    title: &str,
    duration: f64,
) -> Option<u64> {
    let value: Value = serde_json::from_str(json).ok()?;
    let songs = value.pointer("/result/songs")?.as_array()?;
    let mut best: Option<(i64, u64)> = None;
    for song in songs {
        let id = song
            .get("id")
            .and_then(Value::as_u64)
            .or_else(|| song.get("id").and_then(Value::as_str)?.parse().ok())?;
        let name = song.get("name").and_then(Value::as_str).unwrap_or_default();
        let item_artist = song
            .get("artists")
            .and_then(Value::as_array)
            .map(|artists| {
                artists
                    .iter()
                    .filter_map(|artist| artist.get("name").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let item_duration = song
            .get("duration")
            .and_then(Value::as_f64)
            .map(|millis| millis / 1000.0);
        let score = candidate_score(
            name,
            &item_artist,
            item_duration,
            title,
            artist,
            duration,
            false,
        );
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, id));
        }
    }
    best.filter(|(score, _)| *score >= 50).map(|(_, id)| id)
}

pub fn parse_netease_lyric(json: &str) -> Option<Lyrics> {
    let value: Value = serde_json::from_str(json).ok()?;
    let text = value
        .pointer("/lrc/lyric")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())?;
    let synced = parse_lrc(text);
    let plain = if synced.is_empty() {
        clean_plain_lyrics(text)
    } else {
        None
    };
    if synced.is_empty() && plain.is_none() {
        return None;
    }
    Some(Lyrics {
        synced,
        plain,
        instrumental: false,
    })
}

pub fn parse_lyrics_ovh(json: &str) -> Option<Lyrics> {
    let value: Value = serde_json::from_str(json).ok()?;
    let plain = value
        .get("lyrics")
        .and_then(Value::as_str)
        .and_then(clean_plain_lyrics)?;
    Some(Lyrics {
        synced: Vec::new(),
        plain: Some(plain),
        instrumental: false,
    })
}

fn uri_escape(value: &str) -> String {
    glib::uri_escape_string(value, None::<&str>, false).to_string()
}

fn curl(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("curl")
        .args([
            "-sS",
            "--compressed",
            "--connect-timeout",
            "4",
            "--max-time",
            "8",
        ])
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("Unable to start curl: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if stdout.trim().is_empty() {
        return Err(if stderr.trim().is_empty() {
            "Lyrics service did not return any data".to_string()
        } else {
            stderr.trim().to_string()
        });
    }
    Ok(stdout)
}

fn curl_get(url: &str) -> Result<String, String> {
    curl(&[
        "-H",
        "User-Agent: Mussie (https://github.com/nikitapolakov547-cloud/mussie)",
        url,
    ])
}

fn curl_get_with_headers(url: &str, headers: &[(&str, &str)]) -> Result<String, String> {
    let mut arguments = Vec::new();
    let header_values: Vec<String> = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    for header in &header_values {
        arguments.push("-H");
        arguments.push(header.as_str());
    }
    arguments.push(url);
    curl(&arguments)
}

fn fetch_netease(artist: &str, title: &str, duration: f64) -> Result<Option<Lyrics>, String> {
    if artist.trim().is_empty() || title.trim().is_empty() {
        return Ok(None);
    }
    let query = format!("{artist} {title}");
    let search_url = format!(
        "https://music.163.com/api/search/get?s={}&type=1&offset=0&limit=10",
        uri_escape(&query)
    );
    let ua = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/120 Safari/537.36";
    let text = curl_get_with_headers(
        &search_url,
        &[("User-Agent", ua), ("Referer", "https://music.163.com/"), ("Accept", "application/json")],
    )?;
    let Some(id) = parse_netease_search(&text, artist, title, duration) else {
        return Ok(None);
    };
    let lyric_url = format!("https://music.163.com/api/song/lyric?id={id}&lv=1&kv=1&tv=-1");
    let text = curl_get_with_headers(
        &lyric_url,
        &[("User-Agent", ua), ("Referer", "https://music.163.com/"), ("Accept", "application/json")],
    )?;
    Ok(parse_netease_lyric(&text))
}

fn fetch_lyrics_ovh(artist: &str, title: &str) -> Result<Option<Lyrics>, String> {
    if artist.trim().is_empty() || title.trim().is_empty() {
        return Ok(None);
    }
    let url = format!(
        "https://api.lyrics.ovh/v1/{}/{}",
        uri_escape(artist),
        uri_escape(title)
    );
    Ok(parse_lyrics_ovh(&curl_get(&url)?))
}

fn fetch_for_title(
    artist: &str,
    title: &str,
    album: &str,
    duration: f64,
) -> Result<Option<Lyrics>, String> {
    let mut url = format!(
        "https://lrclib.net/api/get?artist_name={}&track_name={}",
        uri_escape(artist),
        uri_escape(title)
    );
    if !album.trim().is_empty() {
        url.push_str(&format!("&album_name={}", uri_escape(album)));
    }
    if duration > 0.0 {
        url.push_str(&format!("&duration={}", duration.round() as u64));
    }
    if let Ok(text) = curl_get(&url) {
        if let Some(lyrics) = parse_response(&text, duration) {
            return Ok(Some(lyrics));
        }
    }
    let query = format!("{artist} {title}").trim().to_string();
    let url = format!("https://lrclib.net/api/search?q={}", uri_escape(&query));
    let text = curl_get(&url)?;
    Ok(parse_search(&text, artist, title, duration))
}

fn fetch_sources(artist: &str, title: &str, album: &str, duration: f64) -> Option<Lyrics> {
    let mut plain_fallback = None;

    match fetch_for_title(artist, title, album, duration) {
        Ok(Some(lyrics)) if !lyrics.synced.is_empty() => return Some(lyrics),
        Ok(Some(lyrics)) => plain_fallback = Some(lyrics),
        Ok(None) => (),
        Err(err) => debug!("LRCLIB lyrics request failed: {err}"),
    }
    match fetch_netease(artist, title, duration) {
        Ok(Some(lyrics)) if !lyrics.synced.is_empty() => return Some(lyrics),
        Ok(Some(lyrics)) => {
            plain_fallback.get_or_insert(lyrics);
        }
        Ok(None) => (),
        Err(err) => debug!("NetEase lyrics request failed: {err}"),
    }
    if plain_fallback.is_some() {
        return plain_fallback;
    }
    match fetch_lyrics_ovh(artist, title) {
        Ok(Some(lyrics)) => Some(lyrics),
        Ok(None) => None,
        Err(err) => {
            debug!("lyrics.ovh request failed: {err}");
            None
        }
    }
}

fn fetch_lyrics(artist: &str, title: &str, album: &str, duration: f64) -> Option<Lyrics> {
    if let Some(lyrics) = fetch_sources(artist, title, album, duration) {
        return Some(lyrics);
    }
    let cleaned = clean_title(title);
    if cleaned != title {
        return fetch_sources(artist, &cleaned, album, duration);
    }
    None
}

/// Look up lyrics for a track, using and updating the disk cache. Safe to call
/// from a worker thread.
pub fn lyrics_for_track(track: &Track) -> Option<Lyrics> {
    let artist = track.artist.trim();
    let title = track.title.trim();
    let album = track.album.trim();
    let duration = track.duration;
    let key = cache_key(artist, title, album, duration);

    if let Some(lyrics) = load_cache(&key) {
        return Some(lyrics);
    }
    if missing_cached(&key) {
        return None;
    }

    let lyrics = fetch_lyrics(artist, title, album, duration);
    match &lyrics {
        Some(lyrics) => save_cache(&key, lyrics),
        None => save_missing(&key),
    }
    lyrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_timestamps_and_offset() {
        let lrc = "[offset:+500]\n[00:01.00][00:03.50]Hello\n[00:02.00]World\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 3);
        assert!((lines[0].0 - 0.5).abs() < 0.001);
        assert_eq!(lines[0].1, "Hello");
        assert!((lines[1].0 - 1.5).abs() < 0.001);
        assert_eq!(lines[1].1, "World");
        assert!((lines[2].0 - 3.0).abs() < 0.001);
    }

    #[test]
    fn skips_credit_metadata_lines() {
        let lrc = "[00:00.00]作词: Someone\n[00:01.00]Actual line\n[ar:Artist]\n";
        let lines = parse_lrc(lrc);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].1, "Actual line");
    }

    #[test]
    fn active_line_tracks_position() {
        let lyrics = parse_response(
            r#"{"syncedLyrics":"[00:01.00]One\n[00:02.00]Two\n[00:05.00]Three"}"#,
            0.0,
        )
        .unwrap();
        assert_eq!(lyrics.active_line(0.5), None);
        assert_eq!(lyrics.active_line(1.2), Some(0));
        assert_eq!(lyrics.active_line(4.9), Some(1));
        assert_eq!(lyrics.active_line(5.0), Some(2));
    }

    #[test]
    fn clean_title_removes_versions() {
        assert_eq!(clean_title("Song (Slowed & Reverb)"), "Song");
        assert_eq!(clean_title("Song - sped up"), "Song");
        assert_eq!(clean_title("Song [Official Video]"), "Song");
        assert_eq!(clean_title("Plain Song"), "Plain Song");
    }

    #[test]
    fn exact_match_wins_search() {
        let json = r#"[
            {"trackName":"Song (Live)","artistName":"Other","duration":200.0,"plainLyrics":"x"},
            {"trackName":"Song","artistName":"Artist","duration":200.1,"syncedLyrics":"[00:01.00]yes"}
        ]"#;
        let lyrics = parse_search(json, "Artist", "Song", 200.0).unwrap();
        assert_eq!(lyrics.synced[0].1, "yes");
    }

    #[test]
    fn rejects_wrong_exact_match() {
        let json = r#"{"code":200,"duration":230.0,"plainLyrics":"wrong"}"#;
        assert!(parse_response(json, 200.0).is_none());
    }

    #[test]
    fn parses_netease_legacy_shape() {
        let json = r#"{"result":{"songs":[
            {"id":42,"name":"Song","artists":[{"name":"Artist"}],"duration":200000}
        ]}}"#;
        assert_eq!(parse_netease_search(json, "Artist", "Song", 200.0), Some(42));
    }

    #[test]
    fn instrumental_response_is_valid() {
        let lyrics = parse_response(r#"{"instrumental":true}"#, 0.0).unwrap();
        assert!(lyrics.instrumental);
        assert!(lyrics.has_text());
    }
}
