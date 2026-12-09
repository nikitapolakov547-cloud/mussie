// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! YouTube Music search and download.
//!
//! Search talks to YouTube Music's `youtubei` endpoint directly (fast and
//! structured); downloads are delegated to `yt-dlp` and imported back into
//! the local library. The search cache is shared with the GTK frontend.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use once_cell::sync::Lazy;
use serde_json::Value;
use sha2::{Digest, Sha256};

const SEARCH_URL: &str = "https://music.youtube.com/youtubei/v1/search?prettyPrint=false";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub video_id: String,
    pub title: String,
    pub subtitle: String,
    pub thumbnail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchFilter {
    #[default]
    Songs,
    Videos,
    All,
}

impl SearchFilter {
    pub fn id(self) -> &'static str {
        match self {
            Self::Songs => "songs",
            Self::Videos => "videos",
            Self::All => "all",
        }
    }

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Songs => "Songs",
            Self::Videos => "Videos",
            Self::All => "All",
        }
    }

    fn params(self) -> Option<&'static str> {
        match self {
            Self::Songs => Some("EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"),
            Self::Videos => Some("EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D"),
            Self::All => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchPage {
    pub entries: Vec<Entry>,
    pub continuation: Option<String>,
}

pub fn download_dir() -> PathBuf {
    music_dir().join("Imported")
}

pub fn music_dir() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Music)
        .unwrap_or_else(|| {
            let mut home = glib::home_dir();
            home.push("Music");
            home
        })
}

fn program(name: &str) -> Result<PathBuf, String> {
    glib::find_program_in_path(name).ok_or_else(|| format!("{name} was not found in PATH"))
}

fn post_search(body: &Value) -> Result<SearchPage, String> {
    let curl = program("curl")?;
    let mut child = Command::new(curl)
        .args([
            "-sS",
            "--max-time",
            "12",
            "-X",
            "POST",
            SEARCH_URL,
            "-H",
            "Content-Type: application/json",
            "-H",
            &format!("User-Agent: {USER_AGENT}"),
            "--data-binary",
            "@-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Unable to start curl: {err}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        stdin
            .write_all(body.to_string().as_bytes())
            .map_err(|err| format!("Unable to send search request: {err}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|err| format!("YouTube Music request failed: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if stdout.trim().is_empty() {
        return Err(if stderr.trim().is_empty() {
            "YouTube Music returned an empty response".to_string()
        } else {
            stderr.trim().to_string()
        });
    }
    let page = parse_page(&stdout);
    if page.entries.is_empty() && page.continuation.is_none() {
        return Err("No results".to_string());
    }
    Ok(page)
}

fn request_body(query: &str, filter: SearchFilter) -> Value {
    let mut request = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20250101.00.00",
                "hl": "en",
                "gl": "US",
            }
        },
        "query": query,
    });
    if let Some(params) = filter.params() {
        request["params"] = serde_json::json!(params);
    }
    request
}

pub fn search(query: &str, filter: SearchFilter) -> Result<SearchPage, String> {
    if query.trim().is_empty() {
        return Ok(SearchPage::default());
    }
    if let Some(page) = cached_search(query, filter) {
        return Ok(page);
    }
    let page = post_search(&request_body(query, filter))?;
    store_cache(query, filter, &page);
    Ok(page)
}

pub fn search_continuation(token: &str) -> Result<SearchPage, String> {
    let body = serde_json::json!({
        "context": {
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": "1.20250101.00.00",
                "hl": "en",
                "gl": "US",
            }
        },
        "continuation": token,
    });
    post_search(&body)
}

fn text_of(node: &Value) -> String {
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        runs.iter()
            .filter_map(|run| run.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("")
    } else {
        node.get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

fn collect_renderers<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    match node {
        Value::Object(map) => {
            if let Some(item) = map.get("musicResponsiveListItemRenderer") {
                out.push(item);
            }
            for value in map.values() {
                collect_renderers(value, out);
            }
        }
        Value::Array(values) => {
            for value in values {
                collect_renderers(value, out);
            }
        }
        _ => (),
    }
}

fn thumbnail_of(item: &Value) -> String {
    item.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|thumbnails| {
            thumbnails
                .iter()
                .filter_map(|thumbnail| thumbnail.get("url").and_then(Value::as_str))
                .next()
        })
        .unwrap_or_default()
        .to_string()
}

fn continuation_of(node: &Value) -> Option<String> {
    match node {
        Value::Object(map) => {
            if let Some(continuation) = map
                .get("nextContinuationData")
                .and_then(|data| data.get("continuation"))
                .and_then(Value::as_str)
            {
                return Some(continuation.to_string());
            }
            for value in map.values() {
                if let Some(continuation) = continuation_of(value) {
                    return Some(continuation);
                }
            }
            None
        }
        Value::Array(values) => values.iter().find_map(continuation_of),
        _ => None,
    }
}

pub fn parse_page(json: &str) -> SearchPage {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return SearchPage::default();
    };
    let mut renderers = Vec::new();
    collect_renderers(&root, &mut renderers);

    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for item in renderers {
        let Some(video_id) = item
            .get("playlistItemData")
            .and_then(|data| data.get("videoId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let mut columns = Vec::new();
        if let Some(flex) = item.get("flexColumns").and_then(Value::as_array) {
            for column in flex {
                if let Some(text) = column
                    .get("musicResponsiveListItemFlexColumnRenderer")
                    .and_then(|renderer| renderer.get("text"))
                {
                    columns.push(text_of(text));
                }
            }
        }
        let title = columns.first().cloned().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let subtitle = columns.get(1).cloned().unwrap_or_default();
        if seen.insert(video_id.to_string()) {
            entries.push(Entry {
                video_id: video_id.to_string(),
                title,
                subtitle,
                thumbnail: thumbnail_of(item),
            });
        }
    }

    SearchPage {
        entries,
        continuation: continuation_of(&root),
    }
}

fn normalize(value: &str) -> String {
    let lower = value.to_lowercase();
    let mut without_brackets = String::with_capacity(lower.len());
    let mut depth = 0usize;
    for ch in lower.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => without_brackets.push(ch),
            _ => (),
        }
    }
    without_brackets
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const VERSION_TAGS: &[&str] = &[
    "sped up",
    "speed up",
    "slowed",
    "nightcore",
    "reverb",
    "reverbed",
    "remix",
    "hardstyle",
    "hardtekk",
    "hoodtrap",
    "mylancore",
    "phonk",
    "jersey club",
    "bass boost",
    "bass boosted",
    "instrumental",
    "karaoke",
    "cover",
    "live",
    "extended",
    "radio edit",
    "8d audio",
    "tiktok",
];

fn tag_present(haystack: &str, tag: &str) -> bool {
    let mut offset = 0usize;
    while let Some(found) = haystack[offset..].find(tag) {
        let index = offset + found;
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + tag.len()..].chars().next();
        if before.is_none_or(|ch| !ch.is_alphanumeric())
            && after.is_none_or(|ch| !ch.is_alphanumeric())
        {
            return true;
        }
        offset = index + tag.len();
    }
    false
}

fn version_tags(value: &str) -> Vec<&'static str> {
    let lower = value.to_lowercase();
    VERSION_TAGS
        .iter()
        .copied()
        .filter(|tag| tag_present(&lower, tag))
        .collect()
}

fn result_score(entry: &Entry, query: &str) -> i64 {
    let query_norm = normalize(query);
    let title = normalize(&entry.title);
    let full = normalize(&format!("{} {}", entry.title, entry.subtitle));
    let mut score = 0i64;

    if !query_norm.is_empty() && title == query_norm {
        score += 320;
    } else if !query_norm.is_empty() && title.starts_with(&query_norm) {
        score += 200;
    } else if !query_norm.is_empty() && full.contains(&query_norm) {
        score += 130;
    }

    let tokens: Vec<&str> = query_norm
        .split_whitespace()
        .filter(|token| token.chars().count() > 1)
        .collect();
    for token in &tokens {
        if title.contains(token) {
            score += 45;
        } else if full.contains(token) {
            score += 18;
        } else {
            score -= 25;
        }
    }
    if !tokens.is_empty() && tokens.iter().all(|token| full.contains(token)) {
        score += 70;
    }

    let query_tags = version_tags(query);
    let entry_tags = version_tags(&entry.title);
    score -= query_tags
        .iter()
        .filter(|tag| !entry_tags.contains(tag))
        .count() as i64
        * 140;
    score -= entry_tags
        .iter()
        .filter(|tag| !query_tags.contains(tag))
        .count() as i64
        * 70;
    if !entry.thumbnail.is_empty() {
        score += 2;
    }
    score
}

pub fn prepare_results(entries: &[Entry], query: &str) -> Vec<Entry> {
    let mut scored: Vec<(i64, Entry)> = entries
        .iter()
        .cloned()
        .map(|entry| (result_score(&entry, query), entry))
        .collect();
    scored.sort_by_key(|(score, _)| -(*score));
    scored.into_iter().map(|(_, entry)| entry).collect()
}

pub fn existing_download(video_id: &str) -> Option<PathBuf> {
    let dest = download_dir();
    let needle = format!("[{video_id}]");
    for item in std::fs::read_dir(&dest).ok()?.flatten() {
        if item.file_name().to_string_lossy().contains(&needle) {
            let path = item.path();
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

pub fn download(video_id: &str, dest: &Path) -> Result<PathBuf, String> {
    let url = format!("https://music.youtube.com/watch?v={video_id}");
    download_from_url(&url, dest)
}

pub fn download_from_url(url: &str, dest: &Path) -> Result<PathBuf, String> {
    download_from_url_with_progress(url, dest, |_| {})
}

/// What a running download is doing, parsed from yt-dlp's progress
/// templates.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    /// Bytes are arriving. `fraction` is `None` while yt-dlp has no size yet.
    Downloading {
        fraction: Option<f32>,
        speed: Option<f64>,
        eta: Option<u64>,
        title: Option<String>,
    },
    /// Audio extraction, tagging and cover embedding after the download.
    Converting,
}

const PROGRESS_MARK: &str = "[amberol] ";
const POSTPROCESS_MARK: &str = "[amberol-pp] ";

fn parse_number(field: &str) -> Option<f64> {
    let value = field.trim().parse::<f64>().ok()?;
    value.is_finite().then_some(value)
}

/// Parse one `--progress-template` line written by [`download_from_url_with_progress`].
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix(PROGRESS_MARK) {
        let mut fields = rest.splitn(6, '|');
        let downloaded = fields.next().and_then(parse_number);
        let total = fields.next().and_then(parse_number);
        let estimate = fields.next().and_then(parse_number);
        let speed = fields.next().and_then(parse_number);
        let eta = fields.next().and_then(parse_number).map(|eta| eta.max(0.0) as u64);
        let title = fields
            .next()
            .map(str::trim)
            .filter(|title| !title.is_empty() && *title != "NA")
            .map(str::to_string);
        let fraction = match (downloaded, total.or(estimate)) {
            (Some(done), Some(total)) if total > 0.0 => Some((done / total).clamp(0.0, 1.0) as f32),
            _ => None,
        };
        return Some(Progress::Downloading {
            fraction,
            speed,
            eta,
            title,
        });
    }
    if line.starts_with(POSTPROCESS_MARK) {
        return Some(Progress::Converting);
    }
    None
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Download with live progress. `on_progress` runs on the calling thread
/// for stdout lines and on a helper thread's behalf for stderr ones, so it
/// must be `Send`.
pub fn download_from_url_with_progress(
    url: &str,
    dest: &Path,
    on_progress: impl FnMut(Progress) + Send,
) -> Result<PathBuf, String> {
    use std::io::{BufRead, BufReader};
    use std::sync::{Arc, Mutex};

    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("Only http(s) links are supported".to_string());
    }
    let yt_dlp = program("yt-dlp")?;
    std::fs::create_dir_all(dest)
        .map_err(|err| format!("Unable to create {}: {err}", dest.display()))?;

    let mut child = Command::new(yt_dlp)
        .current_dir(dest)
        .args([
            "--no-playlist",
            // YouTube's own AAC stream, remuxed into .m4a without
            // re-encoding: noticeably faster than an MP3 transcode and with
            // no generation loss. Opus-only uploads fall back to a convert.
            "--format",
            "bestaudio[ext=m4a]/bestaudio/best",
            "--extract-audio",
            "--audio-format",
            "m4a",
            "--embed-thumbnail",
            "--embed-metadata",
            "--convert-thumbnails",
            "jpg",
            "--newline",
            "--progress",
            "--progress-template",
            "download:[amberol] %(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.speed)s|%(progress.eta)s|%(info.title)s",
            "--progress-template",
            "postprocess:[amberol-pp] %(progress.postprocessor)s|%(progress.status)s",
            "--concurrent-fragments",
            "8",
            "--print",
            "after_move:filepath",
            "-P",
            &dest.to_string_lossy(),
            "-o",
            "%(title)s [%(id)s].%(ext)s",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Unable to start yt-dlp: {err}"))?;

    let on_progress = Arc::new(Mutex::new(on_progress));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (stdout_text, stderr_text) = std::thread::scope(|scope| {
        let stderr_progress = Arc::clone(&on_progress);
        let errors = scope.spawn(move || {
            let mut kept = Vec::new();
            if let Some(stderr) = stderr {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    match parse_progress_line(&line) {
                        Some(progress) => {
                            if let Ok(mut callback) = stderr_progress.lock() {
                                callback(progress);
                            }
                        }
                        None => kept.push(strip_ansi(&line)),
                    }
                }
            }
            kept.join("\n")
        });

        let mut printed = Vec::new();
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match parse_progress_line(&line) {
                    Some(progress) => {
                        if let Ok(mut callback) = on_progress.lock() {
                            callback(progress);
                        }
                    }
                    None => printed.push(line),
                }
            }
        }
        (printed.join("\n"), errors.join().unwrap_or_default())
    });

    let status = child
        .wait()
        .map_err(|err| format!("yt-dlp did not finish: {err}"))?;
    if !status.success() {
        let reason = stderr_text
            .lines()
            .rev()
            .find(|line| line.trim_start().starts_with("ERROR"))
            .or_else(|| stderr_text.lines().rev().find(|line| !line.trim().is_empty()))
            .unwrap_or("yt-dlp failed")
            .trim()
            .trim_start_matches("ERROR:")
            .trim()
            .to_string();
        return Err(reason);
    }
    path_from_output(&stdout_text, dest)
        .or_else(|| {
            let last = stdout_text.lines().rev().find(|line| !line.trim().is_empty())?;
            let path = PathBuf::from(last.trim());
            path.is_file().then_some(path)
        })
        .ok_or_else(|| "yt-dlp did not report an output file".to_string())
}

pub fn path_from_output(stdout: &str, dest: &Path) -> Option<PathBuf> {
    for line in stdout.lines().rev() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let path = PathBuf::from(line);
        if path.is_file() {
            return Some(path);
        }
        let path = dest.join(&path);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

pub fn video_id_from_url(url: &str) -> Option<String> {
    let url = url.trim();
    if let Some(rest) = url.split("youtu.be/").nth(1) {
        let id = rest.split(['?', '&', '/']).next().unwrap_or_default();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if let Some(rest) = url.split("v=").nth(1) {
        let id = rest.split(['&', '?', '/']).next().unwrap_or_default();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    if let Some(rest) = url.split("/shorts/").nth(1) {
        let id = rest.split(['?', '&', '/']).next().unwrap_or_default();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    None
}

pub fn is_youtube_url(url: &str) -> bool {
    let url = url.to_lowercase();
    url.contains("youtube.com/") || url.contains("youtu.be/") || url.contains("music.youtube.com/")
}

// ---------------------------------------------------------------------------
// Thumbnails and search cache
// ---------------------------------------------------------------------------

fn thumb_dir() -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("ythumbs");
    path
}

pub fn thumbnail_path(video_id: &str) -> PathBuf {
    // `.sq` marks the square, larger thumbnails; older `.img` files were
    // 60 px song art or letterboxed video frames.
    thumb_dir().join(format!("{video_id}.sq.img"))
}

/// A thumbnail URL that crops well into a square: YouTube Music art at
/// 240 px instead of 60 px, and the borderless 16:9 `mqdefault` frame for
/// videos instead of the letterboxed `hqdefault`.
pub fn thumbnail_url(entry: &Entry) -> String {
    let url = entry.thumbnail.as_str();
    if url.contains("googleusercontent.com") {
        if let Some(index) = url.rfind('=') {
            return format!("{}=w240-h240-l90-rj", &url[..index]);
        }
    }
    if url.contains("i.ytimg.com/vi/") || url.is_empty() {
        return format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", entry.video_id);
    }
    url.to_string()
}

/// Download and cache a result thumbnail. Thumbnails are decorative, so any
/// failure is silently ignored by the UI.
pub fn fetch_thumbnail(entry: &Entry) -> Option<PathBuf> {
    let cached = thumbnail_path(&entry.video_id);
    if cached.is_file() {
        return Some(cached);
    }
    let url = thumbnail_url(entry);
    let directory = thumb_dir();
    std::fs::create_dir_all(&directory).ok()?;
    let output = Command::new(program("curl").ok()?)
        .args([
            "-sS",
            "--compressed",
            "--max-time",
            "6",
            "-H",
            &format!("User-Agent: {USER_AGENT}"),
            "-o",
            &cached.to_string_lossy(),
            &url,
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    (output.status.success() && cached.is_file()).then_some(cached)
}

const SEARCH_TTL_SECS: u64 = 24 * 60 * 60;

static SEARCH_MEMORY: Lazy<Mutex<HashMap<String, SearchPage>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

fn cache_key(query: &str, filter: SearchFilter) -> String {
    format!("{}|{}", filter.id(), query.trim().to_lowercase())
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

fn search_cache_path(key: &str) -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("ytsearch");
    path.push(format!("{}.json", hex_digest(key)));
    path
}

fn entry_from_json(item: &Value) -> Option<Entry> {
    Some(Entry {
        video_id: item.get("id")?.as_str()?.to_string(),
        title: item.get("title")?.as_str()?.to_string(),
        subtitle: item
            .get("subtitle")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        thumbnail: item
            .get("thumbnail")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    })
}

fn page_from_json(value: &Value) -> Option<SearchPage> {
    let array = value
        .get("entries")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())?;
    Some(SearchPage {
        entries: array.iter().filter_map(entry_from_json).collect(),
        continuation: value
            .get("continuation")
            .and_then(Value::as_str)
            .map(ToString::to_string),
    })
}

pub fn cached_search(query: &str, filter: SearchFilter) -> Option<SearchPage> {
    let key = cache_key(query, filter);
    if let Ok(memory) = SEARCH_MEMORY.lock() {
        if let Some(page) = memory.get(&key) {
            return Some(page.clone());
        }
    }

    let text = std::fs::read_to_string(search_cache_path(&key)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let cached_at = value.get("cached_at").and_then(Value::as_u64).unwrap_or(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(cached_at) > SEARCH_TTL_SECS {
        return None;
    }
    let page = page_from_json(&value)?;
    if let Ok(mut memory) = SEARCH_MEMORY.lock() {
        memory.insert(key, page.clone());
    }
    Some(page)
}

fn store_cache(query: &str, filter: SearchFilter, page: &SearchPage) {
    let key = cache_key(query, filter);
    if let Ok(mut memory) = SEARCH_MEMORY.lock() {
        memory.insert(key.clone(), page.clone());
    }
    let path = search_cache_path(&key);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    let entries: Vec<Value> = page
        .entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "id": entry.video_id,
                "title": entry.title,
                "subtitle": entry.subtitle,
                "thumbnail": entry.thumbnail,
            })
        })
        .collect();
    let value = serde_json::json!({
        "cached_at": now,
        "entries": entries,
        "continuation": page.continuation,
    });
    let _ = std::fs::write(path, value.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renderer_tree() {
        let json = r#"{
          "contents": {"x": {"musicResponsiveListItemRenderer": {
            "playlistItemData": {"videoId": "abc123"},
            "flexColumns": [
              {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Song"}]}}},
              {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Artist • Album"}]}}}
            ],
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://img"}]}}}
          }}},
          "continuationContents": {"musicShelfContinuation": {"continuations": [{"nextContinuationData": {"continuation": "token"}}]}}
        }"#;
        let page = parse_page(json);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.entries[0].video_id, "abc123");
        assert_eq!(page.entries[0].title, "Song");
        assert_eq!(page.entries[0].subtitle, "Artist • Album");
        assert_eq!(page.continuation.as_deref(), Some("token"));
    }

    #[test]
    fn extracts_video_ids_from_urls() {
        assert_eq!(
            video_id_from_url("https://youtu.be/abc123?t=10").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            video_id_from_url("https://www.youtube.com/watch?v=xyz&list=1").as_deref(),
            Some("xyz")
        );
        assert_eq!(
            video_id_from_url("https://www.youtube.com/shorts/short1").as_deref(),
            Some("short1")
        );
        assert!(is_youtube_url("https://music.youtube.com/watch?v=x"));
    }

    #[test]
    fn finds_path_from_yt_dlp_output() {
        let dir = std::env::temp_dir().join(format!("amberol-yt-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Song [id].mp3");
        std::fs::write(&file, b"x").unwrap();
        let stdout = format!("[download] stuff\n{}\n", file.display());
        assert_eq!(path_from_output(&stdout, &dir), Some(file));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "network: downloads a short public YouTube video"]
    fn downloads_a_video_end_to_end() {
        if program("yt-dlp").is_err() {
            return;
        }
        let dir = std::env::temp_dir().join("amberol-yt-e2e");
        let path = download("jNQXAC9IVRw", &dir).expect("yt-dlp download");
        assert!(path.is_file(), "downloaded file must exist: {}", path.display());
        let track = crate::model::Track::from_path(&path);
        assert!(track.is_some(), "downloaded file must be readable audio");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn original_beats_slowed_version() {
        let entries = vec![
            Entry {
                video_id: "slow".into(),
                title: "Song (Slowed)".into(),
                subtitle: "Artist".into(),
                thumbnail: String::new(),
            },
            Entry {
                video_id: "original".into(),
                title: "Song".into(),
                subtitle: "Artist".into(),
                thumbnail: String::new(),
            },
        ];
        let sorted = prepare_results(&entries, "Song Artist");
        assert_eq!(sorted[0].video_id, "original");
    }
    #[test]
    fn parses_download_progress_lines() {
        let progress =
            parse_progress_line("[amberol] 64512|252182|NA|2377622.4|3|Me at the zoo").unwrap();
        match progress {
            Progress::Downloading {
                fraction,
                speed,
                eta,
                title,
            } => {
                assert!((fraction.unwrap() - 0.2558).abs() < 0.001);
                assert!(speed.unwrap() > 2_000_000.0);
                assert_eq!(eta, Some(3));
                assert_eq!(title.as_deref(), Some("Me at the zoo"));
            }
            other => panic!("unexpected {other:?}"),
        }
        let unknown = parse_progress_line("[amberol] 1024|NA|NA|NA|NA|NA").unwrap();
        assert_eq!(
            unknown,
            Progress::Downloading {
                fraction: None,
                speed: None,
                eta: None,
                title: None
            }
        );
        assert_eq!(
            parse_progress_line("[amberol-pp] EmbedThumbnail|started"),
            Some(Progress::Converting)
        );
        assert_eq!(parse_progress_line("/music/song [id].mp3"), None);
    }

}
