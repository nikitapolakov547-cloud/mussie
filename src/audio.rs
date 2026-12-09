// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! GStreamer playback on a dedicated thread.
//!
//! Keeping `gst_play::Play` off the UI thread means the Iced app state stays
//! `Send`, and a slow URI change can never block a frame. Bus messages come
//! back through the global event channel.

use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

use async_channel::{Receiver, Sender};
use gst::prelude::*;
use log::{debug, error, warn};

use crate::events::{AudioEvent, Event};

#[derive(Debug, Clone)]
pub enum AudioCommand {
    SetUri(String),
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetVolume(f64),
    SetRate(f64),
    SetBassBoost(f64),
    SetReplayGain(i32),
    #[allow(dead_code)]
    Quit,
}

/// Spawn the audio thread and return its command channel.
pub fn spawn() -> Sender<AudioCommand> {
    let (commands_tx, commands_rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("mussie-audio".into())
        .spawn(move || audio_thread(commands_rx))
        .expect("unable to spawn audio thread");
    commands_tx
}

fn send_event(event: AudioEvent) {
    crate::events::send(Event::Audio(event));
}

struct GstReplayGain {
    rg_filter_bin: gst::Element,
    id_filter_bin: gst::Element,
    rg_volume: gst::Element,
    rg_equalizer: gst::Element,
    id_equalizer: gst::Element,
    rg_boost_volume: gst::Element,
    id_boost_volume: gst::Element,
    rg_pitch: gst::Element,
    id_pitch: gst::Element,
    tempo: f64,
}

impl GstReplayGain {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let rg_volume = gst::ElementFactory::make_with_name("rgvolume", Some("rg volume"))?;
        let rg_limiter = gst::ElementFactory::make_with_name("rglimiter", Some("rg limiter"))?;
        let id_limiter = gst::ElementFactory::make_with_name("rglimiter", Some("id limiter"))?;
        let identity = gst::ElementFactory::make_with_name("identity", Some("identity"))?;
        let rg_equalizer =
            gst::ElementFactory::make_with_name("equalizer-10bands", Some("rg equalizer"))?;
        let id_equalizer =
            gst::ElementFactory::make_with_name("equalizer-10bands", Some("id equalizer"))?;
        for equalizer in [&rg_equalizer, &id_equalizer] {
            for band in 0..10 {
                equalizer.set_property(&format!("band{band}"), 0.0f64);
            }
        }
        let rg_boost_volume =
            gst::ElementFactory::make_with_name("volume", Some("rg boost volume"))?;
        let id_boost_volume =
            gst::ElementFactory::make_with_name("volume", Some("id boost volume"))?;
        for volume in [&rg_boost_volume, &id_boost_volume] {
            volume.set_property("volume", 1.0f64);
        }
        let rg_pitch = gst::ElementFactory::make_with_name("pitch", Some("rg pitch"))?;
        let id_pitch = gst::ElementFactory::make_with_name("pitch", Some("id pitch"))?;
        for pitch in [&rg_pitch, &id_pitch] {
            pitch.set_property("pitch", 1.0f32);
            pitch.set_property("rate", 1.0f32);
            pitch.set_property("tempo", 1.0f32);
        }

        let rg_filter_bin = gst::Bin::builder().name("replaygain filter bin").build();
        rg_filter_bin.add(&rg_volume)?;
        rg_filter_bin.add(&rg_equalizer)?;
        rg_filter_bin.add(&rg_boost_volume)?;
        rg_filter_bin.add(&rg_limiter)?;
        rg_filter_bin.add(&rg_pitch)?;
        gst::Element::link_many(&[
            &rg_volume,
            &rg_equalizer,
            &rg_boost_volume,
            &rg_limiter,
            &rg_pitch,
        ])?;

        let id_filter_bin = gst::Bin::builder().name("pitch filter bin").build();
        id_filter_bin.add(&identity)?;
        id_filter_bin.add(&id_equalizer)?;
        id_filter_bin.add(&id_boost_volume)?;
        id_filter_bin.add(&id_limiter)?;
        id_filter_bin.add(&id_pitch)?;
        gst::Element::link_many(&[
            &identity,
            &id_equalizer,
            &id_boost_volume,
            &id_limiter,
            &id_pitch,
        ])?;

        for (bin, first, last) in [
            (&rg_filter_bin, &rg_volume, &rg_pitch),
            (&id_filter_bin, &identity, &id_pitch),
        ] {
            let pad_src = last.static_pad("src").unwrap();
            pad_src.set_active(true).unwrap();
            let ghost_src = gst::GhostPad::with_target(&pad_src)?;
            bin.add_pad(&ghost_src)?;

            let pad_sink = first.static_pad("sink").unwrap();
            pad_sink.set_active(true).unwrap();
            let ghost_sink = gst::GhostPad::with_target(&pad_sink)?;
            bin.add_pad(&ghost_sink)?;
        }

        Ok(Self {
            rg_filter_bin: rg_filter_bin.upcast(),
            id_filter_bin: id_filter_bin.upcast(),
            rg_volume,
            rg_equalizer,
            id_equalizer,
            rg_boost_volume,
            id_boost_volume,
            rg_pitch,
            id_pitch,
            tempo: 1.0,
        })
    }

    fn set_mode(&self, playbin: gst::Element, mode: i32) {
        let use_rg = matches!(mode, 0 | 1);
        let filter = if use_rg {
            &self.rg_filter_bin
        } else {
            &self.id_filter_bin
        };
        self.rg_volume.set_property("album-mode", mode == 0);
        playbin.set_property("audio-filter", filter);
        self.set_tempo(self.tempo);
    }

    fn set_tempo(&self, rate: f64) {
        for pitch in [&self.rg_pitch, &self.id_pitch] {
            pitch.set_property("tempo", rate as f32);
            pitch.set_property("pitch", rate as f32);
        }
    }

    fn set_bass_boost(&self, amount: f64) {
        let amount = amount.clamp(0.0, 5.0);
        let gains = [
            (12.0 * amount).min(12.0),
            (10.0 * amount).min(12.0),
            (8.0 * amount).min(12.0),
            (5.0 * amount).min(12.0),
            (2.0 * amount).min(12.0),
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ];
        for equalizer in [&self.rg_equalizer, &self.id_equalizer] {
            for (band, gain) in gains.iter().enumerate() {
                equalizer.set_property(&format!("band{band}"), *gain);
            }
        }
        let makeup = 10f64.powf((3.0 * amount) / 20.0);
        for volume in [&self.rg_boost_volume, &self.id_boost_volume] {
            volume.set_property("volume", makeup);
        }
    }
}

struct PlayerCore {
    play: gst_play::Play,
    replaygain: Option<GstReplayGain>,
    rate_bits: Arc<AtomicU64>,
    replaygain_mode: i32,
}

impl PlayerCore {
    fn new() -> Self {
        let play = gst_play::Play::default();
        play.set_video_track_enabled(false);
        let mut config = play.config();
        config.set_position_update_interval(100);
        play.set_config(config).unwrap();

        let rate_bits = Arc::new(AtomicU64::new(1.0f64.to_bits()));
        let replaygain = GstReplayGain::new().ok();
        if let Some(rg) = &replaygain {
            rg.set_mode(play.pipeline(), 2);
            rg.set_tempo(1.0);
        }

        let core = Self {
            play,
            replaygain,
            rate_bits,
            replaygain_mode: 2,
        };
        core.setup_bus();
        core
    }

    fn rate(&self) -> f64 {
        f64::from_bits(self.rate_bits.load(Ordering::Relaxed))
    }

    fn setup_bus(&self) {
        let bus = self.play.message_bus();
        let rate_bits = self.rate_bits.clone();
        bus.set_sync_handler(move |_bus, message| {
            let Ok(play_message) = gst_play::PlayMessage::parse(message) else {
                return gst::BusSyncReply::Drop;
            };
            let rate = f64::from_bits(rate_bits.load(Ordering::Relaxed));
            match play_message {
                gst_play::PlayMessage::Error(message) => {
                    let text = message.error().to_string();
                    error!("GStreamer error: {text}");
                    send_event(AudioEvent::Error(text));
                }
                gst_play::PlayMessage::Warning(message) => {
                    warn!("GStreamer warning: {}", message.error());
                }
                gst_play::PlayMessage::EndOfStream(_) => {
                    send_event(AudioEvent::EndOfStream);
                }
                gst_play::PlayMessage::PositionUpdated(message) => {
                    if let Some(position) = message.position() {
                        let secs = position.nseconds() as f64 / 1_000_000_000.0 * rate;
                        send_event(AudioEvent::Position(secs));
                    }
                }
                gst_play::PlayMessage::SeekDone(message) => {
                    if let Some(position) = message.position() {
                        let secs = position.nseconds() as f64 / 1_000_000_000.0 * rate;
                        send_event(AudioEvent::SeekDone(secs));
                    }
                }
                gst_play::PlayMessage::DurationChanged(message) => {
                    if let Some(duration) = message.duration() {
                        send_event(AudioEvent::Duration(
                            duration.nseconds() as f64 / 1_000_000_000.0,
                        ));
                    }
                }
                gst_play::PlayMessage::StateChanged(message) => {
                    if message.state() == gst_play::PlayState::Playing {
                        send_event(AudioEvent::StateChanged(true));
                    }
                }
                _ => {}
            }
            gst::BusSyncReply::Drop
        });
    }

    fn set_uri(&mut self, uri: &str) {
        self.play.set_uri(Some(uri));
        if let Some(rg) = &self.replaygain {
            rg.set_tempo(self.rate());
        }
    }

    fn set_rate(&mut self, rate: f64) {
        let rate = rate.clamp(0.5, 2.0);
        let old_rate = self.rate();
        if (rate - old_rate).abs() < 0.0001 {
            return;
        }
        let position = self.play.position();
        let state = self.play.pipeline().current_state();
        self.rate_bits.store(rate.to_bits(), Ordering::Relaxed);
        if let Some(rg) = &self.replaygain {
            rg.set_tempo(rate);
        }
        if !matches!(state, gst::State::Null | gst::State::Ready) {
            if let Some(output) = position {
                let source = output.nseconds() as f64 / 1_000_000_000.0 * old_rate;
                let new_output = (source / rate * 1_000_000_000.0) as u64;
                self.play.seek(gst::ClockTime::from_nseconds(new_output));
            }
        }
        debug!("Playback rate changed from {old_rate} to {rate}");
    }

    fn seek(&self, seconds: f64) {
        let output = seconds.max(0.0) / self.rate();
        self.play
            .seek(gst::ClockTime::from_nseconds((output * 1_000_000_000.0) as u64));
    }

    fn set_volume(&self, volume: f64) {
        let linear = gst_audio::StreamVolume::convert_volume(
            gst_audio::StreamVolumeFormat::Cubic,
            gst_audio::StreamVolumeFormat::Linear,
            volume.clamp(0.0, 1.0),
        );
        self.play.set_volume(linear);
    }

    fn set_replaygain(&mut self, mode: i32) {
        self.replaygain_mode = mode;
        if let Some(rg) = &self.replaygain {
            rg.set_mode(self.play.pipeline(), mode);
            rg.set_tempo(self.rate());
        }
    }

    fn handle(&mut self, command: AudioCommand) -> bool {
        match command {
            AudioCommand::SetUri(uri) => self.set_uri(&uri),
            AudioCommand::Play => self.play.play(),
            AudioCommand::Pause => self.play.pause(),
            AudioCommand::Stop => self.play.stop(),
            AudioCommand::Seek(seconds) => self.seek(seconds),
            AudioCommand::SetVolume(volume) => self.set_volume(volume),
            AudioCommand::SetRate(rate) => self.set_rate(rate),
            AudioCommand::SetBassBoost(amount) => {
                if let Some(rg) = &self.replaygain {
                    rg.set_bass_boost(amount);
                }
            }
            AudioCommand::SetReplayGain(mode) => self.set_replaygain(mode),
            AudioCommand::Quit => return false,
        }
        true
    }
}

fn audio_thread(commands: Receiver<AudioCommand>) {
    if let Err(err) = gst::init() {
        error!("Unable to initialise GStreamer: {err}");
        send_event(AudioEvent::Error(format!(
            "Unable to initialise GStreamer: {err}"
        )));
        return;
    }
    let mut core = PlayerCore::new();
    while let Ok(command) = commands.recv_blocking() {
        if !core.handle(command) {
            break;
        }
    }
    let _ = core.play.pipeline().set_state(gst::State::Null);
    debug!("Audio thread stopped");
}
