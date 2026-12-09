// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU-friendly waveform seek bar.
//!
//! The peaks are produced once by [`crate::waveform`] and cached on disk.
//! Rendering only touches the canvas when the position, hover state or size
//! changes, which keeps idle CPU at zero.

use std::sync::Arc;

use iced::{
    mouse,
    widget::canvas::{self, Canvas, Frame, Geometry, Program},
    Color, Element, Length, Point, Rectangle, Size,
};

use crate::waveform::Peaks;

pub const HEIGHT: f32 = 42.0;

#[derive(Debug, Clone, Copy)]
pub enum Message {
    Preview(f64),
    Commit(f64),
}

#[derive(Debug, Default)]
pub struct State {
    hover: Option<f32>,
    dragging: bool,
}

#[derive(Clone)]
pub struct WaveformProgram {
    peaks: Arc<Peaks>,
    position: f64,
    duration: f64,
    accent: Color,
}

impl WaveformProgram {
    pub fn new(peaks: Arc<Peaks>, position: f64, duration: f64, accent: Color) -> Self {
        Self {
            peaks,
            position,
            duration,
            accent,
        }
    }

    fn fraction(&self, cursor: mouse::Cursor, bounds: Rectangle) -> Option<f32> {
        let point = cursor.position_in(bounds)?;
        if self.duration <= 0.0 {
            return None;
        }
        Some((point.x / bounds.width.max(1.0)).clamp(0.0, 1.0))
    }
}

impl Program<Message> for WaveformProgram {
    type State = State;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                state.hover = self.fraction(cursor, bounds);
                if state.dragging {
                    if let Some(fraction) = state.hover {
                        return Some(canvas::Action::publish(Message::Preview(
                            fraction as f64 * self.duration,
                        )));
                    }
                }
                Some(canvas::Action::request_redraw())
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let fraction = self.fraction(cursor, bounds)?;
                state.dragging = true;
                state.hover = Some(fraction);
                Some(
                    canvas::Action::publish(Message::Preview(
                        fraction as f64 * self.duration,
                    ))
                    .and_capture(),
                )
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.dragging {
                    state.dragging = false;
                    let fraction = self.fraction(cursor, bounds).unwrap_or(0.0);
                    return Some(
                        canvas::Action::publish(Message::Commit(
                            fraction as f64 * self.duration,
                        ))
                        .and_capture(),
                    );
                }
                None
            }
            iced::Event::Mouse(mouse::Event::CursorLeft) => {
                state.hover = None;
                Some(canvas::Action::request_redraw())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let width = bounds.width.max(1.0);
        let height = bounds.height.max(1.0);
        let center = height / 2.0;
        let progress = if self.duration > 0.0 {
            (self.position / self.duration).clamp(0.0, 1.0)
        } else {
            0.0
        } as f32;

        let peak_scale = self
            .peaks
            .iter()
            .map(|(left, right)| left.max(*right))
            .fold(0.0001f64, f64::max);

        let bar_width = 2.0;
        let gap = 2.0;
        let count = ((width + gap) / (bar_width + gap)).floor().max(1.0) as usize;
        let step = width / count as f32;

        for index in 0..count {
            let fraction = index as f32 / (count.saturating_sub(1).max(1)) as f32;
            let peak_index = ((fraction * (self.peaks.len().saturating_sub(1)) as f32)
                as usize)
                .min(self.peaks.len().saturating_sub(1));
            let (left, right) = self.peaks.get(peak_index).copied().unwrap_or((0.0, 0.0));
            let amplitude =
                ((left.max(right) / peak_scale).clamp(0.0, 1.0) as f32).powf(0.82);

            // A little floor makes quiet intros look like the GTK waveform.
            let bar_height = ((amplitude * 0.94 + 0.035) * (height - 4.0))
                .clamp(2.0, height - 2.0);
            let x = index as f32 * step;
            let color = if fraction <= progress {
                self.accent
            } else if state.hover.is_some_and(|hover| fraction <= hover) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.46)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.17)
            };
            frame.fill_rectangle(
                Point::new(x, center - bar_height / 2.0),
                Size::new(bar_width, bar_height),
                color,
            );
        }

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

pub fn view(
    peaks: Option<Arc<Peaks>>,
    position: f64,
    duration: f64,
    accent: Color,
) -> Element<'static, Message> {
    match peaks {
        Some(peaks) if !peaks.is_empty() => Canvas::new(WaveformProgram::new(
            peaks, position, duration, accent,
        ))
        .width(Length::Fill)
        .height(Length::Fixed(HEIGHT))
        .into(),
        _ => iced::widget::container(iced::widget::space::vertical())
            .height(Length::Fixed(HEIGHT))
            .into(),
    }
}
