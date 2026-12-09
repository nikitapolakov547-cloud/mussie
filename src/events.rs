// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! The single event channel that connects worker threads, GStreamer, lyrics,
//! YouTube Music and MPRIS to the Iced update loop.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use async_channel::{Receiver, Sender};
use futures::stream::{self, Stream};

use crate::{
    cover::Cover,
    lyrics::Lyrics,
    model::Track,
    ytmusic::SearchPage,
};

#[derive(Debug, Clone)]
pub enum Event {
    Audio(AudioEvent),
    ScanFinished(Vec<Track>),
    ScanFailed(String),
    CoverLoaded {
        track_id: String,
        cover: Result<Arc<Cover>, String>,
    },
    CardReady {
        track_id: String,
        card: Arc<crate::card::CardTexture>,
    },
    WaveformReady {
        track_id: String,
        peaks: Arc<crate::waveform::Peaks>,
    },
    LyricsLoaded {
        track_id: String,
        lyrics: Option<Lyrics>,
    },
    LyricsPrefetched {
        track_id: String,
        lyrics: Option<Lyrics>,
    },
    YtSearchFinished {
        request: u64,
        query: String,
        result: Result<SearchPage, String>,
    },
    YtMoreFinished {
        request: u64,
        result: Result<SearchPage, String>,
    },
    YtDownloadFinished {
        video_id: String,
        result: Result<PathBuf, String>,
    },
    Mpris(MprisAction),
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    Position(f64),
    SeekDone(f64),
    Duration(f64),
    EndOfStream,
    Error(String),
    StateChanged(bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MprisAction {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekRelative(i64),
    SetPosition(i64),
    SetVolume(f64),
    SetLoop(i32),
    SetShuffle(bool),
    SetRate(f64),
    Raise,
    Quit,
}

static CHANNEL: OnceLock<(Sender<Event>, Receiver<Event>)> = OnceLock::new();

pub fn init() -> &'static (Sender<Event>, Receiver<Event>) {
    CHANNEL.get_or_init(|| async_channel::unbounded())
}

pub fn sender() -> Sender<Event> {
    init().0.clone()
}

pub fn send(event: Event) {
    let _ = sender().send_blocking(event);
}

pub fn subscription() -> iced::Subscription<Event> {
    iced::Subscription::run(|| event_stream())
}

fn event_stream() -> impl Stream<Item = Event> {
    let receiver = init().1.clone();
    stream::unfold(receiver, |receiver| async move {
        receiver.recv().await.ok().map(|event| (event, receiver))
    })
}
