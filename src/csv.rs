// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! A small, dependency-free CSV reader for playlist exports.
//!
//! Handles the column layouts produced by common services:
//! - Exportify / Spotify: `Track Name`, `Artist Name(s)`, `Album Name`, ...
//! - TuneMyMusic / Soundiiz: `Title`, `Artist`, `Album`, `URL`
//! - hand-made files: `path` or `file` column with local files, or plain
//!   `title,artist` rows.

#[derive(Debug, Clone, Default)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub url: String,
    pub path: String,
    pub video_id: String,
    pub duration_ms: Option<u64>,
}

impl Track {
    pub fn duration_secs(&self) -> Option<u64> {
        self.duration_ms.map(|ms| ms / 1000)
    }
}

fn detect_delimiter(text: &str) -> char {
    // Look at a few lines, not just the header: some exports start with a
    // "sep=," hint or a metadata line that has no commas at all.
    let sample: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
    [',', ';', '\t']
        .iter()
        .copied()
        .max_by_key(|&delim| sample.chars().filter(|&c| c == delim).count())
        .unwrap_or(',')
}

/// Accept both `01:23`, `1:02:03` and plain millisecond/second values.
fn parse_duration(value: &str, header_is_ms: bool) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    if value.contains(':') {
        let mut secs = 0u64;
        for part in value.split(':') {
            let part = part.trim().replace(',', ".");
            let number: f64 = part.parse().ok()?;
            secs = secs * 60 + number as u64;
        }
        return Some(secs * 1000);
    }

    let number: f64 = value.replace(',', ".").parse().ok()?;
    if header_is_ms || number > 10_000.0 {
        Some(number as u64)
    } else {
        Some((number * 1000.0) as u64)
    }
}

/// RFC 4180-ish parser: quoted fields, doubled quotes inside quotes, CRLF.
fn parse_rows(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' => in_quotes = true,
            c if c == delim && !in_quotes => {
                row.push(std::mem::take(&mut field));
            }
            '\r' => (),
            '\n' if !in_quotes => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }

    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }

    rows
}

fn find_column(headers: &[String], names: &[&str]) -> Option<usize> {
    // Only exact header names count. Prefix matching made data rows such as
    // "Song A,Artist A" look like a header and silently skipped the first row.
    headers
        .iter()
        .position(|header| names.iter().any(|name| header == name))
}

fn looks_like_path(value: &str) -> bool {
    value.starts_with('/')
        || value.starts_with("file://")
        || value.starts_with("~/")
        || value.contains("youtube.com/")
        || value.contains("youtu.be/")
}

fn looks_like_url(value: &str) -> bool {
    value.starts_with("http://")
        || value.starts_with("https://")
        || value.contains("youtube.com/")
        || value.contains("youtu.be/")
}

/// Parse a playlist export into a list of tracks.
pub fn parse(text: &str) -> Result<Vec<Track>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    // Excel-style "sep=;" hint followed by the actual table.
    let (text, forced_delim) = match text.strip_prefix("sep=") {
        Some(rest) => {
            let delim = rest.chars().next().unwrap_or(',');
            let body = rest
                .split_once('\n')
                .map(|(_, body)| body)
                .unwrap_or_default();
            (body, Some(delim))
        }
        None => (text, None),
    };

    let delim = forced_delim.unwrap_or_else(|| detect_delimiter(text));
    let rows = parse_rows(text, delim);

    let rows: Vec<Vec<String>> = rows
        .into_iter()
        .map(|row| row.into_iter().map(|field| field.trim().to_string()).collect())
        .filter(|row: &Vec<String>| row.iter().any(|field| !field.is_empty()))
        .collect();

    let Some(first) = rows.first() else {
        return Err("The file is empty".to_string());
    };

    let headers: Vec<String> = first.iter().map(|h| h.to_lowercase()).collect();
    let path_col = find_column(
        &headers,
        &["path", "file path", "filepath", "file", "local path", "location"],
    );
    let url_col = find_column(
        &headers,
        &["url", "link", "web url", "track url", "spotify url", "youtube url", "web address"],
    );
    let video_id_col = find_column(
        &headers,
        &[
            "youtube video id",
            "youtube id",
            "yt id",
            "video id",
            "video_id",
            "videoid",
            "youtube_video_id",
            "youtube videoid",
        ],
    );
    let album_col = find_column(&headers, &["album name", "album", "release name", "release"]);
    let title_col = find_column(
        &headers,
        &["title", "track name", "track title", "song title", "song name", "name", "song", "track"],
    );
    let artist_col = find_column(
        &headers,
        &[
            "artist name(s)",
            "artist name",
            "artist(s)",
            "artists",
            "artist",
            "album artist",
            "performer",
        ],
    );
    let duration_col = find_column(
        &headers,
        &[
            "track duration (ms)",
            "duration (ms)",
            "duration_ms",
            "duration",
            "length",
            "track duration",
        ],
    );
    let duration_is_ms = duration_col
        .map(|index| headers[index].contains("ms"))
        .unwrap_or(false);

    let has_header = path_col.is_some()
        || url_col.is_some()
        || video_id_col.is_some()
        || title_col.is_some();
    let data = if has_header { &rows[1..] } else { &rows[..] };

    let mut tracks = Vec::new();

    for row in data {
        let get = |index: Option<usize>| {
            index
                .and_then(|i| row.get(i))
                .map(|value| value.to_string())
                .unwrap_or_default()
        };

        let duration_raw = get(duration_col);
        let mut track = Track {
            title: get(title_col),
            artist: get(artist_col),
            album: get(album_col),
            url: get(url_col),
            path: get(path_col),
            video_id: get(video_id_col),
            duration_ms: parse_duration(&duration_raw, duration_is_ms),
        };

        // Header-less fallback: one column is a path/URL, otherwise the first
        // two columns are title and artist.
        if !has_header {
            match row.len() {
                0 => continue,
                1 => {
                    if looks_like_url(&row[0]) {
                        track.url = row[0].clone();
                    } else if looks_like_path(&row[0]) {
                        track.path = row[0].clone();
                    } else {
                        track.title = row[0].clone();
                    }
                }
                _ => {
                    track.title = row[0].clone();
                    track.artist = row[1].clone();
                }
            }
        }

        // Some exports put a URL into the "path" column and others put the
        // whole YouTube link into the video-id column.  Normalise both here so
        // the resolver always sees the most precise information available.
        if track.video_id.starts_with("http") {
            if track.url.is_empty() {
                track.url = track.video_id.clone();
            }
            track.video_id.clear();
        }

        if track.title.is_empty() && track.path.is_empty() && track.url.is_empty() && track.video_id.is_empty() {
            continue;
        }

        tracks.push(track);
    }

    if tracks.is_empty() {
        return Err(
            "No tracks found. Expected columns such as Title, Artist, URL, Path".to_string(),
        );
    }

    Ok(tracks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exportify_header_is_not_confused_by_track_uri() {
        let text = "Track URI,Track Name,Album Name,Artist Name(s)\n\
                    spotify:track:1,Murder In My Mind,Album,Kordhell\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Murder In My Mind");
        assert_eq!(tracks[0].artist, "Kordhell");
        assert!(tracks[0].url.is_empty());
    }

    #[test]
    fn quoted_fields_and_semicolons() {
        let text = "Title;Artist;URL\n\"Song, with comma\";\"Artist; name\";https://youtu.be/abc\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks[0].title, "Song, with comma");
        assert_eq!(tracks[0].artist, "Artist; name");
        assert_eq!(tracks[0].url, "https://youtu.be/abc");
    }

    #[test]
    fn headerless_two_columns() {
        let tracks = parse("Song A,Artist A\nSong B,Artist B\n").unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1].title, "Song B");
        assert_eq!(tracks[1].artist, "Artist B");
    }

    #[test]
    fn path_column() {
        let text = "Path\n/home/user/Music/a.mp3\nrelative/b.flac\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks[0].path, "/home/user/Music/a.mp3");
        assert_eq!(tracks[1].path, "relative/b.flac");
    }

    #[test]
    fn exportify_duration_is_read() {
        let text = "Track Name,Artist Name(s),Track Duration (ms)\n\
                    Song,Kordhell,201000\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks[0].title, "Song");
        assert_eq!(tracks[0].artist, "Kordhell");
        assert_eq!(tracks[0].duration_ms, Some(201_000));
        assert_eq!(tracks[0].duration_secs(), Some(201));
    }

    #[test]
    fn sep_hint_is_honoured() {
        let text = "sep=;\nTitle;Artist\nSong;Artist\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Song");
        assert_eq!(tracks[0].artist, "Artist");
    }

    #[test]
    fn youtube_video_id_column_is_read() {
        let text = "Title,Artist,Album,YouTube Video ID\n\
                    \"MONTAGEM TOMA\",\"sk3tch01\",\"\",mUjNEsrXAqI\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "MONTAGEM TOMA");
        assert_eq!(tracks[0].artist, "sk3tch01");
        assert_eq!(tracks[0].album, "");
        assert_eq!(tracks[0].video_id, "mUjNEsrXAqI");
    }

    #[test]
    fn youtube_video_id_can_be_a_full_url() {
        let text = "Title,YouTube Video ID\n\
                    Song,https://music.youtube.com/watch?v=abc123\n";
        let tracks = parse(text).unwrap();
        assert_eq!(tracks[0].video_id, "");
        assert_eq!(tracks[0].url, "https://music.youtube.com/watch?v=abc123");
    }

    #[test]
    fn headerless_single_url_is_a_url() {
        let tracks = parse("https://youtu.be/abc123\n").unwrap();
        assert_eq!(tracks[0].url, "https://youtu.be/abc123");
        assert!(tracks[0].path.is_empty());
    }
}
