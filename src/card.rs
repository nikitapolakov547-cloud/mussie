// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! CPU-rasterised queue cards for the GPU carousel.
//!
//! The GTK carousel used one widget per row, which forced a layout pass for
//! every animation frame. Here each row is rasterised once into a texture
//! (cover, title, artist and album) and the shader draws all of them in a
//! single pass. Nothing in this module runs per frame.

use std::{path::Path, sync::Arc};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use image::{Rgba, RgbaImage};
use std::sync::OnceLock;

use crate::{cover::Cover, model::Track};

pub const CARD_WIDTH: u32 = 512;
pub const CARD_HEIGHT: u32 = 240;
/// Horizontal start of the text column, in texture pixels.
pub const TEXT_X: f32 = 246.0;
const COVER_SIZE: u32 = 208;
const COVER_X: u32 = 12;
const COVER_Y: u32 = 16;
const COVER_RADIUS: f32 = 27.0;

#[derive(Debug)]
pub struct CardTexture {
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Monotonic id so the shader texture cache can tell a freshly baked card
    /// from the placeholder it replaced.
    pub revision: u64,
}

impl CardTexture {
    /// A fully transparent 1x1 texture used until the real card is baked.
    /// Keeping a slot for every queue position is important: the carousel's
    /// offset is an index into this list.
    #[cfg(test)]
    pub fn empty() -> Self {
        Self {
            rgba: Arc::new(vec![0, 0, 0, 0]),
            width: 1,
            height: 1,
            revision: 0,
        }
    }

    /// A neutral card silhouette shown while real artwork and text are being
    /// baked.  Keeping the correct card dimensions avoids an empty hole in the
    /// carousel during a playlist switch.
    pub fn placeholder() -> Self {
        let mut image = RgbaImage::new(CARD_WIDTH, CARD_HEIGHT);

        fill_round_rect(
            &mut image,
            COVER_X as f32 - 1.0,
            COVER_Y as f32 + 4.0,
            COVER_SIZE as f32 + 2.0,
            COVER_SIZE as f32 + 2.0,
            COVER_RADIUS + 1.0,
            [0, 0, 0, 90],
        );
        fill_round_rect(
            &mut image,
            COVER_X as f32,
            COVER_Y as f32,
            COVER_SIZE as f32,
            COVER_SIZE as f32,
            COVER_RADIUS,
            [38, 40, 48, 255],
        );
        fill_round_rect(
            &mut image,
            COVER_X as f32 + 8.0,
            COVER_Y as f32 + 8.0,
            COVER_SIZE as f32 - 16.0,
            COVER_SIZE as f32 - 16.0,
            COVER_RADIUS - 5.0,
            [51, 53, 63, 255],
        );

        let centre_x = COVER_X as f32 + COVER_SIZE as f32 / 2.0;
        let centre_y = COVER_Y as f32 + COVER_SIZE as f32 / 2.0;
        fill_round_rect(
            &mut image,
            centre_x - 29.0,
            centre_y - 29.0,
            58.0,
            58.0,
            29.0,
            [91, 94, 108, 220],
        );
        fill_round_rect(
            &mut image,
            centre_x - 9.0,
            centre_y - 9.0,
            18.0,
            18.0,
            9.0,
            [47, 49, 58, 255],
        );

        fill_round_rect(
            &mut image,
            TEXT_X,
            76.0,
            214.0,
            26.0,
            7.0,
            [90, 92, 105, 180],
        );
        fill_round_rect(
            &mut image,
            TEXT_X,
            124.0,
            154.0,
            18.0,
            6.0,
            [72, 74, 86, 155],
        );
        fill_round_rect(
            &mut image,
            TEXT_X,
            164.0,
            120.0,
            14.0,
            6.0,
            [58, 60, 70, 120],
        );

        Self {
            rgba: Arc::new(image.into_raw()),
            width: CARD_WIDTH,
            height: CARD_HEIGHT,
            revision: 0,
        }
    }
}

static REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Rasterise a queue row. Returns `None` only when the image buffer cannot be
/// allocated, which in practice never happens.
pub fn bake(track: &Track, cover: &Cover) -> Option<Arc<CardTexture>> {
    let mut image = RgbaImage::new(CARD_WIDTH, CARD_HEIGHT);

    // Soft shadow behind the artwork.
    fill_round_rect(
        &mut image,
        COVER_X as f32 - 1.0,
        COVER_Y as f32 + 4.0,
        COVER_SIZE as f32 + 2.0,
        COVER_SIZE as f32 + 2.0,
        COVER_RADIUS + 1.0,
        [0, 0, 0, 90],
    );

    draw_cover(&mut image, cover);

    if let Some(fonts) = fonts() {
        let title = if track.title.trim().is_empty() {
            "Unknown title"
        } else {
            &track.title
        };
        draw_text(
            &mut image,
            &fonts.bold,
            title,
            TEXT_X,
            94.0,
            35.0,
            [244, 244, 248, 255],
            CARD_WIDTH as f32 - TEXT_X - 14.0,
        );

        let artist = if track.artist.trim().is_empty() {
            "Unknown artist"
        } else {
            &track.artist
        };
        draw_text(
            &mut image,
            &fonts.regular,
            artist,
            TEXT_X,
            139.0,
            27.0,
            [196, 198, 210, 245],
            CARD_WIDTH as f32 - TEXT_X - 14.0,
        );

        if !track.album.trim().is_empty() && track.album != track.title {
            draw_text(
                &mut image,
                &fonts.regular,
                &track.album,
                TEXT_X,
                177.0,
                23.0,
                [128, 130, 143, 205],
                CARD_WIDTH as f32 - TEXT_X - 14.0,
            );
        }
    }

    let revision = REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(Arc::new(CardTexture {
        rgba: Arc::new(image.into_raw()),
        width: CARD_WIDTH,
        height: CARD_HEIGHT,
        revision,
    }))
}

fn draw_cover(target: &mut RgbaImage, cover: &Cover) {
    let Some(source) = RgbaImage::from_raw(cover.width, cover.height, cover.rgba.as_ref().clone())
    else {
        return;
    };
    let scaled = image::imageops::resize(
        &source,
        COVER_SIZE,
        COVER_SIZE,
        image::imageops::FilterType::Lanczos3,
    );

    for (x, y, pixel) in scaled.enumerate_pixels() {
        let dx = x as f32 + 0.5;
        let dy = y as f32 + 0.5;
        let mask = rounded_mask(dx, dy, COVER_SIZE as f32, COVER_SIZE as f32, COVER_RADIUS);
        if mask <= 0.0 {
            continue;
        }
        let alpha = pixel[3] as f32 / 255.0 * mask;
        blend(
            target,
            COVER_X + x,
            COVER_Y + y,
            [pixel[0], pixel[1], pixel[2], (alpha * 255.0) as u8],
        );
    }

    // A 1px glass edge, like the GTK `.cover` shadow ring.
    stroke_round_rect(
        target,
        COVER_X as f32,
        COVER_Y as f32,
        COVER_SIZE as f32,
        COVER_SIZE as f32,
        COVER_RADIUS,
        1.0,
        [255, 255, 255, 28],
    );
}

struct Fonts {
    bold: FontArc,
    regular: FontArc,
}

fn fonts() -> Option<&'static Fonts> {
    static FONTS: OnceLock<Option<Fonts>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let bold = load_font("/usr/share/fonts/noto/NotoSans-Bold.ttf")
                .or_else(|| load_font("/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf"))
                .or_else(|| fontconfig_font("sans:bold"))
                .or_else(|| load_font("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"))?;
            let regular = load_font("/usr/share/fonts/noto/NotoSans-Regular.ttf")
                .or_else(|| load_font("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf"))
                .or_else(|| fontconfig_font("sans"))
                .or_else(|| load_font("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"))
                .unwrap_or_else(|| bold.clone());
            Some(Fonts { bold, regular })
        })
        .as_ref()
}

fn load_font(path: &str) -> Option<FontArc> {
    let data = std::fs::read(Path::new(path)).ok()?;
    // Collections (.ttc, e.g. Noto CJK) load their first face.
    ab_glyph::FontVec::try_from_vec_and_index(data, 0)
        .ok()
        .map(FontArc::new)
}

/// Ask fontconfig for the file that best matches `pattern`.
fn fontconfig_font(pattern: &str) -> Option<FontArc> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    load_font(path.trim())
}

/// Fonts for scripts the Latin/Cyrillic face lacks (Japanese, Chinese,
/// Korean, Arabic, Hebrew, Thai...), found through fontconfig once.
fn fallback_fonts() -> &'static [FontArc] {
    static FALLBACKS: OnceLock<Vec<FontArc>> = OnceLock::new();
    FALLBACKS.get_or_init(|| {
        let mut seen = std::collections::HashSet::new();
        ["sans:lang=ja", "sans:lang=zh-cn", "sans:lang=ko", "sans:lang=ar", "sans:lang=he", "sans:lang=th", "sans:lang=hi"]
            .iter()
            .filter_map(|pattern| {
                let output = std::process::Command::new("fc-match")
                    .args(["-f", "%{file}", pattern])
                    .output()
                    .ok()?;
                let path = String::from_utf8(output.stdout).ok()?.trim().to_string();
                seen.insert(path.clone()).then_some(path)
            })
            .filter_map(|path| load_font(&path))
            .collect()
    })
}

/// The font that actually has `character`: the requested one, else the
/// first fallback that covers it.
fn font_for<'a>(font: &'a FontArc, character: char) -> &'a FontArc {
    if font.glyph_id(character).0 != 0 || character.is_whitespace() {
        return font;
    }
    fallback_fonts()
        .iter()
        .find(|fallback| fallback.glyph_id(character).0 != 0)
        .unwrap_or(font)
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    target: &mut RgbaImage,
    font: &FontArc,
    text: &str,
    x: f32,
    baseline: f32,
    size: f32,
    color: [u8; 4],
    max_width: f32,
) {
    let text = fit_text(font, text, size, max_width);
    let mut caret = x;

    for character in text.chars() {
        let font = font_for(font, character);
        let scaled = font.as_scaled(PxScale::from(size));
        let glyph_id = scaled.glyph_id(character);
        let advance = scaled.h_advance(glyph_id);
        if character == ' ' {
            caret += advance;
            continue;
        }
        let glyph = ab_glyph::Glyph {
            id: glyph_id,
            scale: PxScale::from(size),
            position: ab_glyph::point(caret, baseline),
        };
        if let Some(glyph) = font.outline_glyph(glyph) {
            let bounds = glyph.px_bounds();
            glyph.draw(|gx, gy, coverage| {
                let px = bounds.min.x.round().max(0.0) as u32 + gx;
                let py = bounds.min.y.round().max(0.0) as u32 + gy;
                let alpha = (coverage * color[3] as f32 / 255.0).clamp(0.0, 1.0);
                if alpha > 0.002 {
                    blend(
                        target,
                        px,
                        py,
                        [color[0], color[1], color[2], (alpha * 255.0) as u8],
                    );
                }
            });
        }
        caret += advance;
    }
}

fn text_width(font: &FontArc, text: &str, size: f32) -> f32 {
    text.chars()
        .map(|character| {
            let scaled = font_for(font, character).as_scaled(PxScale::from(size));
            scaled.h_advance(scaled.glyph_id(character))
        })
        .sum()
}

fn fit_text(font: &FontArc, text: &str, size: f32, max_width: f32) -> String {
    if text_width(font, text, size) <= max_width {
        return text.to_string();
    }
    let mut result = String::new();
    let ellipsis = "…";
    let ellipsis_width = text_width(font, ellipsis, size);
    let mut width = 0.0f32;
    for character in text.chars() {
        let advance = text_width(font, &character.to_string(), size);
        if width + advance + ellipsis_width > max_width {
            break;
        }
        width += advance;
        result.push(character);
    }
    result.push_str(ellipsis);
    result
}

fn rounded_mask(x: f32, y: f32, width: f32, height: f32, radius: f32) -> f32 {
    if x < 0.0 || y < 0.0 || x > width || y > height {
        return 0.0;
    }
    let cx = x.clamp(radius, width - radius);
    let cy = y.clamp(radius, height - radius);
    let dx = x - cx;
    let dy = y - cy;
    let distance = (dx * dx + dy * dy).sqrt() - radius;
    (0.5 - distance).clamp(0.0, 1.0)
}

fn fill_round_rect(
    target: &mut RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: [u8; 4],
) {
    let start_x = x.floor().max(0.0) as u32;
    let start_y = y.floor().max(0.0) as u32;
    let end_x = ((x + width).ceil() as u32).min(target.width());
    let end_y = ((y + height).ceil() as u32).min(target.height());
    for py in start_y..end_y {
        for px in start_x..end_x {
            let mask = rounded_mask(
                px as f32 + 0.5 - x,
                py as f32 + 0.5 - y,
                width,
                height,
                radius,
            );
            if mask > 0.0 {
                let alpha = (color[3] as f32 * mask) as u8;
                blend(target, px, py, [color[0], color[1], color[2], alpha]);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    target: &mut RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    thickness: f32,
    color: [u8; 4],
) {
    let start_x = x.floor().max(0.0) as u32;
    let start_y = y.floor().max(0.0) as u32;
    let end_x = ((x + width).ceil() as u32).min(target.width());
    let end_y = ((y + height).ceil() as u32).min(target.height());
    for py in start_y..end_y {
        for px in start_x..end_x {
            let mask = rounded_mask(
                px as f32 + 0.5 - x,
                py as f32 + 0.5 - y,
                width,
                height,
                radius,
            );
            let inner = rounded_mask(
                px as f32 + 0.5 - x - thickness,
                py as f32 + 0.5 - y - thickness,
                width - thickness * 2.0,
                height - thickness * 2.0,
                (radius - thickness).max(0.0),
            );
            let edge = (mask - inner).max(0.0);
            if edge > 0.0 {
                blend(
                    target,
                    px,
                    py,
                    [color[0], color[1], color[2], (color[3] as f32 * edge) as u8],
                );
            }
        }
    }
}

fn blend(target: &mut RgbaImage, x: u32, y: u32, source: [u8; 4]) {
    if x >= target.width() || y >= target.height() {
        return;
    }
    let alpha = source[3] as f32 / 255.0;
    if alpha <= 0.0 {
        return;
    }
    let destination = target.get_pixel_mut(x, y);
    let destination_alpha = destination[3] as f32 / 255.0;
    let out_alpha = alpha + destination_alpha * (1.0 - alpha);
    if out_alpha <= 0.0 {
        *destination = Rgba([0, 0, 0, 0]);
        return;
    }
    for channel in 0..3 {
        let value = (source[channel] as f32 * alpha
            + destination[channel] as f32 * destination_alpha * (1.0 - alpha))
            / out_alpha;
        destination[channel] = value.round().clamp(0.0, 255.0) as u8;
    }
    destination[3] = (out_alpha * 255.0).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_mask_corners_are_transparent() {
        assert_eq!(rounded_mask(1.0, 1.0, 100.0, 100.0, 20.0), 0.0);
        assert_eq!(rounded_mask(50.0, 50.0, 100.0, 100.0, 20.0), 1.0);
    }

    #[test]
    fn fit_text_ellipsises_long_titles() {
        let Some(fonts) = fonts() else {
            return;
        };
        let result = fit_text(
            &fonts.bold,
            "A very long title that definitely does not fit",
            35.0,
            180.0,
        );
        assert!(result.ends_with('…'));
        assert!(text_width(&fonts.bold, &result, 35.0) <= 190.0);
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::*;

    #[test]
    fn cjk_characters_find_a_fallback_font() {
        let Some(fonts) = fonts() else { return };
        if !fallback_fonts().iter().any(|font| font.glyph_id('私').0 != 0) {
            return; // no CJK font installed (e.g. CI runners)
        }
        let font = font_for(&fonts.regular, '私');
        assert_ne!(font.glyph_id('私').0, 0);
    }
}
