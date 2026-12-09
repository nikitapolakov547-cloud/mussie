// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

mod app;
mod audio;
mod card;
mod carousel;
mod cover;
#[path = "csv.rs"]
#[allow(dead_code)]
mod csv_import;
mod events;
mod lyrics;
mod model;
mod mpris;
mod playlists;
mod settings;
mod storage;
mod waveform;
mod waveform_view;
mod ytmusic;

/// Desktop/application id, also the MPRIS bus name and desktop entry.
pub const APP_ID: &str = "io.github.nikitapolakov547_cloud.Mussie";

fn main() -> iced::Result {
    pretty_env_logger::init();

    let settings = settings::Settings::load();
    let size = iced::Size::new(settings.window_width as f32, settings.window_height as f32);

    iced::application(app::App::boot, app::App::update, app::App::view)
        .title("Mussie")
        .theme(app::App::theme)
        .subscription(app::App::subscription)
        .antialiasing(true)
        .window(iced::window::Settings {
            size,
            min_size: Some(iced::Size::new(900.0, 620.0)),
            exit_on_close_request: false,
            platform_specific: iced::window::settings::PlatformSpecific {
                // The test hook runs under its own id so a sandboxed instance
                // never gets mistaken for the installed player.
                application_id: if std::env::var_os("MUSSIE_DEMO").is_some() {
                    format!("{APP_ID}.test")
                } else {
                    APP_ID.to_string()
                },
                ..Default::default()
            },
            ..Default::default()
        })
        .run()
}
