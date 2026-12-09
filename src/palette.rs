//! Colors and widget styles for the prototype.
//!
//! Everything here is static and cheap to reuse: no per-frame allocation and
//! no dependency on the active GTK/libadwaita theme.

use iced::widget::{button, container, progress_bar};
use iced::{Background, Border, Color, Theme};

pub const BG: Color = Color::from_rgb8(0x0b, 0x0d, 0x13);
pub const SURFACE: Color = Color::from_rgb8(0x14, 0x18, 0x24);
pub const SURFACE_ALT: Color = Color::from_rgb8(0x1c, 0x21, 0x31);
pub const TEXT: Color = Color::from_rgb8(0xf2, 0xf3, 0xf7);
pub const MUTED: Color = Color::from_rgb8(0x93, 0x99, 0xae);
pub const DIM: Color = Color::from_rgb8(0x5c, 0x63, 0x79);

pub const ACCENT: Color = Color::from_rgb8(0xf2, 0xa5, 0x3c);
pub const ACCENT_HOVER: Color = Color::from_rgb8(0xff, 0xbc, 0x5c);
pub const ACCENT_DARK: Color = Color::from_rgb8(0x24, 0x18, 0x08);
pub const ACCENT_10: Color = Color::from_rgba8(0xf2, 0xa5, 0x3c, 0.12);
pub const ACCENT_30: Color = Color::from_rgba8(0xf2, 0xa5, 0x3c, 0.30);
pub const BORDER: Color = Color::from_rgba8(255, 255, 255, 0.07);

/// Root window background.
pub fn background(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT),
        background: Some(Background::Color(BG)),
        ..container::Style::default()
    }
}

/// The large central placeholder artwork.
pub fn cover(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT),
        background: Some(cover_gradient()),
        border: Border::default().rounded(22.0).width(1.0).color(BORDER),
        shadow: iced::Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.42),
            offset: iced::Vector::new(0.0, 14.0),
            blur_radius: 32.0,
        },
        ..container::Style::default()
    }
}

/// Diagonal gradient used as the generated album artwork.
pub fn cover_gradient() -> Background {
    Background::Gradient(iced::Gradient::Linear(
        iced::gradient::Linear::new(iced::Degrees(138.0))
            .add_stop(0.0, Color::from_rgb8(0x25, 0x1a, 0x5c))
            .add_stop(0.46, Color::from_rgb8(0x77, 0x3e, 0xa6))
            .add_stop(0.78, Color::from_rgb8(0xcf, 0x5f, 0x7e))
            .add_stop(1.0, ACCENT),
    ))
}

/// Small "ICED · WGPU" badge in the header.
pub fn pill(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(ACCENT),
        background: Some(Background::Color(ACCENT_10)),
        border: Border::default().rounded(20.0).width(1.0).color(ACCENT_30),
        ..container::Style::default()
    }
}

/// Generic rounded surface used for the now-playing info panel.
pub fn surface(_theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(TEXT),
        background: Some(Background::Color(SURFACE)),
        border: Border::default().rounded(20.0).width(1.0).color(BORDER),
        ..container::Style::default()
    }
}

/// Secondary transport buttons (previous, next, shuffle, repeat).
pub fn icon_button(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Some(Background::Color(SURFACE_ALT)),
        button::Status::Pressed => Some(Background::Color(ACCENT_10)),
        _ => Some(Background::Color(Color::TRANSPARENT)),
    };

    button::Style {
        background,
        text_color: TEXT,
        border: Border::default().rounded(20.0),
        ..button::Style::default()
    }
}

/// A secondary transport button that can appear toggled on.
pub fn toggle_button(
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = icon_button(theme, status);

        if active {
            style.background = Some(Background::Color(ACCENT_10));
        }

        style
    }
}

/// The primary play/pause button.
pub fn play_button(_theme: &Theme, status: button::Status) -> button::Style {
    let (background, text_color) = match status {
        button::Status::Hovered => (ACCENT_HOVER, ACCENT_DARK),
        button::Status::Pressed => (Color::from_rgb8(0xd8, 0x8f, 0x2f), ACCENT_DARK),
        _ => (ACCENT, ACCENT_DARK),
    };

    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border::default().rounded(28.0),
        shadow: iced::Shadow {
            color: Color::from_rgba(0.95, 0.65, 0.24, 0.24),
            offset: iced::Vector::new(0.0, 5.0),
            blur_radius: 16.0,
        },
        ..button::Style::default()
    }
}

/// Thin playback progress bar.
pub fn progress(_theme: &Theme) -> progress_bar::Style {
    progress_bar::Style {
        background: Background::Color(SURFACE_ALT),
        bar: Background::Color(ACCENT),
        border: Border::default().rounded(3.0),
    }
}
