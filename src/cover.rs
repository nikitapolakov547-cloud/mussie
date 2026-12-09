// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Album art decoding and the cover cache used by both the Iced widgets and
//! the GPU carousel.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use image::{imageops::FilterType, ImageFormat, RgbaImage};
use lofty::file::TaggedFileExt;

use crate::model::Track;

pub const COVER_SIDE: u32 = 512;
const BLUR_SIDE: u32 = 64;
const CORNER_RADIUS: f32 = 30.0;
const PANEL_BLUR_SIGMAS: [f32; 10] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 9.0, 12.0, 16.0];

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub accent: [u8; 3],
    pub accent2: [u8; 3],
    pub bright: [u8; 3],
}

impl Palette {
    pub fn fallback(seed: &str) -> Self {
        let hash = seed
            .bytes()
            .fold(2166136261u32, |acc, byte| acc.wrapping_mul(16777619) ^ byte as u32);
        let hue = (hash % 360) as f32;
        Self {
            accent: hsl_to_rgb(hue, 0.62, 0.52),
            accent2: hsl_to_rgb((hue + 42.0) % 360.0, 0.55, 0.38),
            bright: hsl_to_rgb(hue, 0.75, 0.72),
        }
    }

    pub fn to_iced(&self) -> iced::Color {
        iced::Color::from_rgb8(self.accent[0], self.accent[1], self.accent[2])
    }

    pub fn to_iced_bright(&self) -> iced::Color {
        iced::Color::from_rgb8(self.bright[0], self.bright[1], self.bright[2])
    }

    /// The GTK lyrics palette: rank the swatches by saturation/luminance,
    /// then reverse and lift the two strongest ones so the gradient keeps the
    /// artwork's hue but stays readable over the album wash.
    pub fn lyrics_pair(&self) -> ([u8; 3], [u8; 3]) {
        let mut colors = [self.accent, self.accent2, self.bright];
        colors.sort_by(|a, b| {
            let score = |color: &[u8; 3]| {
                let max = color[0].max(color[1]).max(color[2]) as f32;
                let min = color[0].min(color[1]).min(color[2]) as f32;
                (max - min) * 4.0
                    + (0.2126 * color[0] as f32
                        + 0.7152 * color[1] as f32
                        + 0.0722 * color[2] as f32)
                        * 0.35
            };
            score(b).total_cmp(&score(a))
        });
        (brighten(colors[1], 0.66), brighten(colors[0], 0.52))
    }
}

fn brighten(color: [u8; 3], amount: f32) -> [u8; 3] {
    let amount = amount.clamp(0.0, 1.0);
    [
        (color[0] as f32 * (1.0 - amount) + 255.0 * amount) as u8,
        (color[1] as f32 * (1.0 - amount) + 255.0 * amount) as u8,
        (color[2] as f32 * (1.0 - amount) + 255.0 * amount) as u8,
    ]
}

fn blur_textures(
    image: &RgbaImage,
) -> [iced::widget::image::Handle; PANEL_BLUR_SIGMAS.len()] {
    std::array::from_fn(|index| {
        let sigma = PANEL_BLUR_SIGMAS[index];
        let blurred = if sigma <= f32::EPSILON {
            image.clone()
        } else {
            image::imageops::blur(image, sigma)
        };
        iced::widget::image::Handle::from_rgba(
            blurred.width(),
            blurred.height(),
            blurred.into_raw(),
        )
    })
}

fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let h = hue / 60.0;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = lightness - c / 2.0;
    [
        ((r + m) * 255.0).clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).clamp(0.0, 255.0) as u8,
    ]
}

#[derive(Clone)]
pub struct Cover {
    /// Rounded 512x512 pixels for the carousel shader.
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Iced image handle for regular widgets.
    pub handle: iced::widget::image::Handle,
    /// Small, heavily blurred version used as the window backdrop.
    pub blur_handle: iced::widget::image::Handle,
    /// The same cover at increasing blur radii, used by the side panels.
    panel_textures: [iced::widget::image::Handle; PANEL_BLUR_SIGMAS.len()],
    pub palette: Palette,
    /// Square PNG on disk, used as the MPRIS art URL.
    pub art_path: Option<PathBuf>,
}

impl std::fmt::Debug for Cover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cover")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("palette", &self.palette)
            .field("art_path", &self.art_path)
            .finish()
    }
}

impl Cover {
    fn from_image(image: RgbaImage, art_path: Option<PathBuf>) -> Self {
        // YouTube thumbnails and some embedded pictures arrive letterboxed
        // onto a square canvas. Crop uniform bars, then centre-crop to a
        // square so the cover fills the card instead of showing gutters.
        let image = crop_letterbox(&image);
        let image = center_square(&image);
        let square = image::imageops::resize(&image, COVER_SIDE, COVER_SIDE, FilterType::Triangle);
        let mut rounded = square.clone();
        apply_rounded_alpha(&mut rounded, CORNER_RADIUS);
        let rgba = Arc::new(rounded.into_raw());
        let handle = iced::widget::image::Handle::from_rgba(COVER_SIDE, COVER_SIDE, rgba.as_ref().clone());

        let small = image::imageops::resize(&image, BLUR_SIDE, BLUR_SIDE, FilterType::Triangle);
        let panel_textures = blur_textures(&small);
        let blur_handle = panel_textures[5].clone();

        let palette = extract_palette(&square);
        Self {
            rgba,
            width: COVER_SIDE,
            height: COVER_SIDE,
            handle,
            blur_handle,
            panel_textures,
            palette,
            art_path,
        }
    }

    /// Pick the closest precomputed blur level for the side-panel texture.
    pub fn panel_texture(&self, blur: f64) -> iced::widget::image::Handle {
        let last = self.panel_textures.len() - 1;
        let index = ((blur.clamp(0.0, 100.0) / 100.0) * last as f64).round() as usize;
        self.panel_textures[index.min(last)].clone()
    }

    pub fn placeholder(seed: &str) -> Self {
        let _ = seed;
        // Neutral, near-black artwork for the short window before the real
        // cover is decoded. A saturated fallback here used to flash bright
        // green in the queue and carousel.
        let palette = Palette {
            accent: [46, 49, 58],
            accent2: [20, 22, 28],
            bright: [150, 154, 166],
        };
        let mut image = RgbaImage::new(COVER_SIDE, COVER_SIDE);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            let fx = x as f32 / COVER_SIDE as f32;
            let fy = y as f32 / COVER_SIDE as f32;
            let blend = (fx * 0.45 + fy * 0.55).clamp(0.0, 1.0);
            let base = mix(palette.accent, palette.accent2, blend);
            let vignette = 1.0 - 0.35 * ((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt();
            // A soft, abstract record-ish circle keeps empty cards from
            // looking like an error state.
            let dx = fx - 0.5;
            let dy = fy - 0.5;
            let radius = (dx * dx + dy * dy).sqrt();
            let ring = (1.0 - ((radius - 0.28).abs() * 22.0).min(1.0)) * 0.16;
            let bright = mix(base, palette.bright, ring);
            let shade = |value: u8| ((value as f32) * vignette).clamp(0.0, 255.0) as u8;
            *pixel = image::Rgba([shade(bright[0]), shade(bright[1]), shade(bright[2]), 255]);
        }
        apply_rounded_alpha(&mut image, CORNER_RADIUS);
        let small = image::imageops::resize(&image, BLUR_SIDE, BLUR_SIDE, FilterType::Triangle);
        let panel_textures = blur_textures(&small);
        let rgba = Arc::new(image.into_raw());
        let handle = iced::widget::image::Handle::from_rgba(
            COVER_SIDE,
            COVER_SIDE,
            rgba.as_ref().clone(),
        );
        Self {
            rgba,
            width: COVER_SIDE,
            height: COVER_SIDE,
            handle,
            blur_handle: panel_textures[5].clone(),
            panel_textures,
            palette,
            art_path: None,
        }
    }
}

fn column_luma(image: &RgbaImage, x: u32, step: u32) -> (f64, f64) {
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut count = 0.0f64;
    for y in (0..image.height()).step_by(step as usize) {
        let pixel = image.get_pixel(x, y);
        let luma = 0.2126 * pixel[0] as f64 + 0.7152 * pixel[1] as f64 + 0.0722 * pixel[2] as f64;
        sum += luma;
        sum_sq += luma * luma;
        count += 1.0;
    }
    let mean = sum / count.max(1.0);
    let variance = (sum_sq / count.max(1.0) - mean * mean).max(0.0);
    (mean, variance.sqrt())
}

fn row_luma(image: &RgbaImage, y: u32, step: u32) -> (f64, f64) {
    let mut sum = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut count = 0.0f64;
    for x in (0..image.width()).step_by(step as usize) {
        let pixel = image.get_pixel(x, y);
        let luma = 0.2126 * pixel[0] as f64 + 0.7152 * pixel[1] as f64 + 0.0722 * pixel[2] as f64;
        sum += luma;
        sum_sq += luma * luma;
        count += 1.0;
    }
    let mean = sum / count.max(1.0);
    let variance = (sum_sq / count.max(1.0) - mean * mean).max(0.0);
    (mean, variance.sqrt())
}

fn crop_letterbox(image: &RgbaImage) -> RgbaImage {
    let width = image.width();
    let height = image.height();
    if width < 16 || height < 16 {
        return image.clone();
    }

    let (left_reference, _) = column_luma(image, 0, 4);
    let mut left = 0;
    while left + 1 < width / 3 {
        let (mean, spread) = column_luma(image, left, 4);
        if spread > 2.5 || (mean - left_reference).abs() > 8.0 {
            break;
        }
        left += 1;
    }

    let (right_reference, _) = column_luma(image, width - 1, 4);
    let mut right = width;
    while right > width * 2 / 3 + 1 {
        let (mean, spread) = column_luma(image, right - 1, 4);
        if spread > 2.5 || (mean - right_reference).abs() > 8.0 {
            break;
        }
        right -= 1;
    }

    let (top_reference, _) = row_luma(image, 0, 4);
    let mut top = 0;
    while top + 1 < height / 3 {
        let (mean, spread) = row_luma(image, top, 4);
        if spread > 2.5 || (mean - top_reference).abs() > 8.0 {
            break;
        }
        top += 1;
    }

    let (bottom_reference, _) = row_luma(image, height - 1, 4);
    let mut bottom = height;
    while bottom > height * 2 / 3 + 1 {
        let (mean, spread) = row_luma(image, bottom - 1, 4);
        if spread > 2.5 || (mean - bottom_reference).abs() > 8.0 {
            break;
        }
        bottom -= 1;
    }

    if right.saturating_sub(left) < width / 2 || bottom.saturating_sub(top) < height / 2 {
        return image.clone();
    }
    if left == 0 && top == 0 && right == width && bottom == height {
        return image.clone();
    }
    image::imageops::crop_imm(image, left, top, right - left, bottom - top).to_image()
}

fn center_square(image: &RgbaImage) -> RgbaImage {
    let width = image.width();
    let height = image.height();
    let side = width.min(height);
    if width == height {
        return image.clone();
    }
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    image::imageops::crop_imm(image, x, y, side, side).to_image()
}

fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 * (1.0 - t) + b[0] as f32 * t) as u8,
        (a[1] as f32 * (1.0 - t) + b[1] as f32 * t) as u8,
        (a[2] as f32 * (1.0 - t) + b[2] as f32 * t) as u8,
    ]
}

fn apply_rounded_alpha(image: &mut RgbaImage, radius: f32) {
    let width = image.width() as f32;
    let height = image.height() as f32;
    let center_x = width / 2.0;
    let center_y = height / 2.0;
    let half_w = width / 2.0 - radius;
    let half_h = height / 2.0 - radius;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let px = x as f32 + 0.5 - center_x;
        let py = y as f32 + 0.5 - center_y;
        let qx = px.abs() - half_w;
        let qy = py.abs() - half_h;
        let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
        let inside = qx.max(qy).min(0.0);
        let distance = outside + inside - radius;
        let alpha = (0.5 - distance).clamp(0.0, 1.0);
        pixel[3] = (pixel[3] as f32 * alpha) as u8;
    }
}

fn extract_palette(image: &RgbaImage) -> Palette {
    let rgb: Vec<u8> = image
        .pixels()
        .step_by(16)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();

    let colors = color_thief::get_palette(&rgb, color_thief::ColorFormat::Rgb, 6, 6)
        .unwrap_or_default();

    let mut accent = None;
    let mut accent2 = None;
    let mut bright = None;
    for color in &colors {
        let max = color.r.max(color.g).max(color.b) as f32;
        let min = color.r.min(color.g).min(color.b) as f32;
        let saturation = if max > 0.0 { (max - min) / max } else { 0.0 };
        let luminance = (0.2126 * color.r as f32 + 0.7152 * color.g as f32 + 0.0722 * color.b as f32) / 255.0;

        if accent.is_none() && saturation > 0.18 && luminance > 0.12 && luminance < 0.86 {
            accent = Some([color.r, color.g, color.b]);
        }
        if accent.is_some() && accent2.is_none() {
            if Some([color.r, color.g, color.b]) != accent && saturation > 0.1 {
                accent2 = Some([color.r, color.g, color.b]);
            }
        }
        if bright.is_none() && luminance > 0.55 {
            bright = Some([color.r, color.g, color.b]);
        }
    }

    let fallback = Palette::fallback("amberol");
    let accent = accent.unwrap_or(fallback.accent);
    let accent2 = accent2.unwrap_or_else(|| {
        let [r, g, b] = accent;
        [
            (r as f32 * 0.45 + 18.0) as u8,
            (g as f32 * 0.42 + 12.0) as u8,
            (b as f32 * 0.55 + 24.0) as u8,
        ]
    });
    let bright = bright.unwrap_or_else(|| mix(accent, [255, 255, 255], 0.55));
    Palette {
        accent,
        accent2,
        bright,
    }
}

fn cache_dir() -> PathBuf {
    let mut path = glib::user_cache_dir();
    path.push("amberol");
    path.push("iced-covers");
    path
}

fn embedded_picture(track: &Track) -> Option<Vec<u8>> {
    let tagged = lofty::read_from_path(&track.path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let mut pictures: Vec<_> = tag.pictures().iter().collect();
    pictures.sort_by_key(|picture| match picture.pic_type() {
        lofty::picture::PictureType::CoverFront => 0,
        lofty::picture::PictureType::Other => 1,
        _ => 2,
    });
    pictures.first().map(|picture| picture.data().to_vec())
}

fn external_picture(track: &Track) -> Option<Vec<u8>> {
    let directory = track.path.parent()?;
    let preferred = [
        "cover.jpg",
        "cover.jpeg",
        "folder.jpg",
        "folder.jpeg",
        "front.jpg",
        "front.jpeg",
        "album.jpg",
        "albumart.jpg",
        "cover.png",
        "folder.png",
        "front.png",
    ];
    for name in preferred {
        let candidate = directory.join(name);
        if candidate.is_file() {
            if let Ok(bytes) = std::fs::read(candidate) {
                return Some(bytes);
            }
        }
    }
    let entries = std::fs::read_dir(directory).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let is_cover = ["cover", "folder", "front", "album"]
            .iter()
            .any(|marker| name.contains(marker));
        let is_image = name.ends_with(".jpg")
            || name.ends_with(".jpeg")
            || name.ends_with(".png")
            || name.ends_with(".webp");
        if is_cover && is_image {
            if let Ok(bytes) = std::fs::read(entry.path()) {
                return Some(bytes);
            }
        }
    }
    None
}

/// Decode album art for `track`, using a persistent 512x512 PNG cache.
pub fn load_cover(track: &Track) -> Result<Cover, String> {
    let directory = cache_dir();
    let _ = std::fs::create_dir_all(&directory);
    let art_path = directory.join(format!("{}.png", track.id));

    if let Ok(image) = image::open(&art_path) {
        return Ok(Cover::from_image(image.to_rgba8(), Some(art_path)));
    }

    let bytes = embedded_picture(track)
        .or_else(|| external_picture(track))
        .ok_or_else(|| format!("no cover art for {}", track.title))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|err| format!("unable to decode cover for {}: {err}", track.title))?
        .to_rgba8();
    let image = center_square(&crop_letterbox(&image));
    let square = image::imageops::resize(&image, COVER_SIDE, COVER_SIDE, FilterType::Triangle);
    let _ = image::DynamicImage::ImageRgba8(square).save_with_format(&art_path, ImageFormat::Png);

    Ok(Cover::from_image(image, Some(art_path)))
}

pub fn cache_path_for(id: &str) -> PathBuf {
    cache_dir().join(format!("{id}.png"))
}

pub fn art_path_if_present(id: &str) -> Option<PathBuf> {
    let path = cache_path_for(id);
    path.is_file().then_some(path)
}



pub fn _path_exists(path: &Path) -> bool {
    path.exists()
}
