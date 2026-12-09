// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! MPRIS integration. Runs on its own thread with the async-io reactor that
//! zbus expects, and talks to the UI through the global event channel.

use std::{
    path::PathBuf,
    sync::OnceLock,
    thread,
};

use async_channel::Sender;
use mpris_server::{
    LoopStatus, Metadata, PlaybackStatus, Player, Time, TrackId,
};
use once_cell::sync::OnceCell;

use crate::events::{Event, MprisAction};

#[derive(Debug, Clone)]
pub enum Command {
    Metadata {
        track_id: String,
        title: String,
        artist: String,
        album: String,
        duration: f64,
        uri: String,
        art_url: Option<PathBuf>,
    },
    PlaybackStatus(i32),
    Position(f64),
    Volume(f64),
    Loop(i32),
    Shuffle(bool),
    Rate(f64),
}

static COMMANDS: OnceLock<Sender<Command>> = OnceLock::new();
static STARTED: OnceCell<()> = OnceCell::new();

pub fn spawn() {
    let _ = STARTED.set(());
    let (tx, rx) = async_channel::unbounded();
    let _ = COMMANDS.set(tx);
    thread::Builder::new()
        .name("mussie-mpris".into())
        .spawn(move || run(rx))
        .ok();
}

pub fn send(command: Command) {
    if let Some(sender) = COMMANDS.get() {
        let _ = sender.send_blocking(command);
    }
}

fn run(commands: async_channel::Receiver<Command>) {
    async_io::block_on(async move {
        let player = match Player::builder(crate::APP_ID)
            .identity("Mussie")
            .desktop_entry(crate::APP_ID)
            .can_raise(true)
            .can_play(false)
            .can_pause(true)
            .can_seek(true)
            .can_go_next(true)
            .can_go_previous(true)
            .can_set_fullscreen(false)
            .build()
            .await
        {
            Ok(player) => player,
            Err(err) => {
                log::warn!("Unable to start MPRIS server: {err}");
                return;
            }
        };

        connect_signals(&player);

        let server = player.run();
        let command_loop = async {
            while let Ok(command) = commands.recv().await {
                if let Err(err) = apply(&player, command).await {
                    log::warn!("MPRIS update failed: {err}");
                }
            }
        };
        futures::future::join(server, command_loop).await;
    });
}

fn connect_signals(player: &Player) {
    let emit = |action: MprisAction| {
        let _ = crate::events::sender().send_blocking(Event::Mpris(action));
    };

    player.connect_play({
        let emit = emit;
        move |_| emit(MprisAction::Play)
    });
    player.connect_pause({
        let emit = emit;
        move |_| emit(MprisAction::Pause)
    });
    player.connect_play_pause({
        let emit = emit;
        move |_| emit(MprisAction::PlayPause)
    });
    player.connect_stop({
        let emit = emit;
        move |_| emit(MprisAction::Stop)
    });
    player.connect_next({
        let emit = emit;
        move |_| emit(MprisAction::Next)
    });
    player.connect_previous({
        let emit = emit;
        move |_| emit(MprisAction::Previous)
    });
    player.connect_seek({
        let emit = emit;
        move |_, offset| emit(MprisAction::SeekRelative(offset.as_micros()))
    });
    player.connect_set_position({
        let emit = emit;
        move |_, _, position| emit(MprisAction::SetPosition(position.as_micros()))
    });
    player.connect_set_volume({
        let emit = emit;
        move |_, volume| emit(MprisAction::SetVolume(volume.clamp(0.0, 1.0)))
    });
    player.connect_set_loop_status({
        let emit = emit;
        move |_, status| {
            let value = match status {
                LoopStatus::None => 0,
                LoopStatus::Playlist => 1,
                LoopStatus::Track => 2,
            };
            emit(MprisAction::SetLoop(value))
        }
    });
    player.connect_set_shuffle({
        let emit = emit;
        move |_, shuffle| emit(MprisAction::SetShuffle(shuffle))
    });
    player.connect_set_rate({
        let emit = emit;
        move |_, rate| emit(MprisAction::SetRate(rate.clamp(0.5, 2.0)))
    });
    player.connect_raise({
        let emit = emit;
        move |_| emit(MprisAction::Raise)
    });
    player.connect_quit({
        let emit = emit;
        move |_| emit(MprisAction::Quit)
    });
}

async fn apply(player: &Player, command: Command) -> mpris_server::zbus::Result<()> {
    match command {
        Command::Metadata {
            track_id,
            title,
            artist,
            album,
            duration,
            uri,
            art_url,
        } => {
            let track_path = TrackId::try_from(format!("/io/github/mussie/track/{track_id}"))
                .unwrap_or_default();
            let mut builder = Metadata::builder()
                .trackid(track_path)
                .title(title)
                .artist([artist])
                .length(Time::from_micros(
                    (duration.max(0.0) * 1_000_000.0) as i64,
                ))
                .url(uri);
            if !album.is_empty() {
                builder = builder.album(album);
            }
            if let Some(art_url) = art_url {
                if let Ok(uri) = glib::filename_to_uri(&art_url, None::<&str>) {
                    builder = builder.art_url(uri.to_string());
                }
            }
            player.set_metadata(builder.build()).await?;
            player.set_can_play(true).await?;
            player.set_can_go_next(true).await?;
            player.set_can_go_previous(true).await?;
        }
        Command::PlaybackStatus(status) => {
            player
                .set_playback_status(match status {
                    0 => PlaybackStatus::Playing,
                    1 => PlaybackStatus::Paused,
                    _ => PlaybackStatus::Stopped,
                })
                .await?;
        }
        Command::Position(seconds) => {
            let time = Time::from_micros((seconds.max(0.0) * 1_000_000.0) as i64);
            player.set_position(time);
        }
        Command::Volume(volume) => {
            player.set_volume(volume.clamp(0.0, 1.0)).await?;
        }
        Command::Loop(mode) => {
            player
                .set_loop_status(match mode {
                    1 => LoopStatus::Playlist,
                    2 => LoopStatus::Track,
                    _ => LoopStatus::None,
                })
                .await?;
        }
        Command::Shuffle(shuffle) => {
            player.set_shuffle(shuffle).await?;
        }
        Command::Rate(rate) => {
            player.set_rate(rate).await?;
        }
    }
    Ok(())
}
