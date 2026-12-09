// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! GPU queue carousel.
//!
//! Every queue row is baked once into a texture by [`crate::card`]; this
//! module only animates textured quads. Perspective, yaw, drop, fade and the
//! active cover ring are computed in the shaders from one continuous offset,
//! so there is exactly one draw pass, no per-card widget layout and no
//! CSS-style stepped classes.

use std::{collections::HashMap, sync::Arc};

use bytemuck::{Pod, Zeroable};
use iced::{
    mouse,
    widget::shader::{self, Primitive},
    Rectangle,
};

use crate::card::{CardTexture, CARD_HEIGHT, CARD_WIDTH};

#[allow(dead_code)]
pub const CAROUSEL_HEIGHT: f32 = 196.0;
#[allow(dead_code)]
pub const CAROUSEL_SIDE_WIDTH: f32 = 330.0;
const CARD_W: f32 = 250.0;
const CARD_H: f32 = CARD_W * CARD_HEIGHT as f32 / CARD_WIDTH as f32;
const SIDE_CARD_W: f32 = 262.0;
const SIDE_CARD_H: f32 = SIDE_CARD_W * CARD_HEIGHT as f32 / CARD_WIDTH as f32;
const SPACING: f32 = 192.0;
const CAMERA_DISTANCE: f32 = 760.0;
const SIDE_SPACING: f32 = 122.0;
/// Height of the bottom strip's arch: the cards ride a positive sine
/// half-wave, highest at the playing card and `ARCH` pixels lower at the
/// edge of the visible range.
const ARCH: f32 = 74.0;
/// How far the playing card bulges out of a side column towards the player,
/// along the same half-wave.
const SIDE_ARCH: f32 = 58.0;
/// Cards over which the half-wave falls from its crest to its foot.
const WAVE: f32 = 4.2;
const VISIBLE: f32 = 5.1;
const SIDE_VISIBLE: f32 = 6.2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    #[allow(dead_code)]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone)]
pub struct CardData {
    /// Texture-cache key: the baked card revision.
    pub key: u64,
    pub card: Arc<CardTexture>,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Fractional carousel steps.  Keeping the wheel continuous instead of
    /// truncating to whole cards is what makes the motion feel smooth.
    Scrolled(f32),
    Selected(usize),
}

#[derive(Debug, Clone)]
pub struct CarouselProgram {
    cards: Vec<CardData>,
    offset: f32,
    orientation: Orientation,
    /// Horizontal anchor as a fraction of the viewport width. Zero centres the
    /// active card; negative/positive move it towards the left/right quarter.
    anchor: f32,
}

impl CarouselProgram {
    pub fn new(
        cards: Vec<CardData>,
        offset: f32,
        orientation: Orientation,
        anchor: f32,
    ) -> Self {
        Self {
            cards,
            offset,
            orientation,
            anchor,
        }
    }

    fn vertical(&self) -> bool {
        self.orientation == Orientation::Vertical
    }

    fn card_size(&self) -> (f32, f32) {
        if self.vertical() {
            (SIDE_CARD_W, SIDE_CARD_H)
        } else {
            (CARD_W, CARD_H)
        }
    }

    fn visible(&self) -> f32 {
        if self.vertical() {
            SIDE_VISIBLE
        } else {
            VISIBLE
        }
    }

    fn anchor_x(&self, viewport_width: f32) -> f32 {
        if self.vertical() {
            0.0
        } else {
            self.anchor * viewport_width
        }
    }

    /// For a side column `anchor` carries the side instead: -1 left, +1 right.
    fn geometry(&self, delta: f32) -> CardGeometry {
        card_geometry(self.orientation, delta, self.anchor.signum())
    }

    /// Fade for a side-column card by how close it is to the column's edge.
    fn vertical_edge_fade(&self, center_y: f32, height: f32) -> f32 {
        let limit = height / 2.0 + SIDE_CARD_H * 0.15;
        ((limit - center_y.abs()) / (SIDE_CARD_H * 0.9)).clamp(0.0, 1.0)
    }

    fn card_at_position(&self, position: mouse::Cursor, bounds: Rectangle) -> Option<usize> {
        let point = position.position_in(bounds)?;
        let local = if self.vertical() {
            iced::Point::new(point.x - bounds.width / 2.0, point.y - bounds.height / 2.0)
        } else {
            iced::Point::new(
                point.x - bounds.width / 2.0 - self.anchor_x(bounds.width),
                point.y,
            )
        };
        let (card_w, card_h) = self.card_size();
        let mut best: Option<(f32, usize)> = None;

        for (index, _) in self.cards.iter().enumerate() {
            let delta = index as f32 - self.offset;
            if delta.abs() > self.visible() {
                continue;
            }
            let geometry = self.geometry(delta);
            let perspective = CAMERA_DISTANCE / (CAMERA_DISTANCE - geometry.z);
            let (center_x, center_y) = (geometry.center_x, geometry.center_y);
            if self.vertical() && self.vertical_edge_fade(center_y, bounds.height) <= 0.05 {
                continue;
            }
            let half_w = card_w * perspective * geometry.yaw.cos().abs().max(0.45) / 2.0;
            let half_h = card_h * perspective * geometry.pitch.cos().abs().max(0.45) / 2.0;
            let screen_y = if self.vertical() {
                center_y
            } else {
                bounds.height / 2.0 + center_y
            };
            if (local.x - center_x).abs() <= half_w
                && (local.y - screen_y).abs() <= half_h
            {
                let distance = delta.abs();
                if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                    best = Some((distance, index));
                }
            }
        }
        best.map(|(_, index)| index)
    }
}

/// Positive sine half-wave over the visible range: 1 at the playing card,
/// falling to 0 at `visible` cards away (and staying there beyond).
fn half_wave(delta: f32, visible: f32) -> f32 {
    let phase = (delta.abs() / visible).min(1.0) * std::f32::consts::FRAC_PI_2;
    phase.cos()
}

struct CardGeometry {
    center_x: f32,
    center_y: f32,
    yaw: f32,
    pitch: f32,
    z: f32,
}

/// Position of a card `delta` steps away from the playing one, relative to
/// the anchor point. Shared by the shader instances and the hit test so the
/// two can never drift apart.
fn card_geometry(orientation: Orientation, delta: f32, side: f32) -> CardGeometry {
    match orientation {
        // The same drum as the bottom strip, turned on its side: cards tilt
        // away around a horizontal axis and the column bows towards the
        // player (`side` is -1 for a left column, +1 for a right one).
        Orientation::Vertical => CardGeometry {
            center_x: -side * SIDE_ARCH * (half_wave(delta, WAVE) - 0.5),
            center_y: delta * SIDE_SPACING,
            yaw: 0.0,
            pitch: (delta * 0.30).clamp(-1.15, 1.15),
            z: -delta.abs() * 300.0,
        },
        Orientation::Horizontal => CardGeometry {
            center_x: delta * SPACING,
            // Centre the arch in the strip: crest a little above the middle,
            // feet a little below.
            center_y: ARCH * (0.62 - half_wave(delta, WAVE)),
            yaw: (delta * 0.30).clamp(-1.15, 1.15),
            pitch: 0.0,
            z: -delta.abs() * 300.0,
        },
    }
}

/// Convert a raw wheel delta into at most one card step.  Scrolling a wheel
/// notch is one line and moves one card; a touchpad emits fractional lines and
/// has to accumulate roughly three quarters of a line per step.  Doing this
/// before the target is changed avoids the "half a card then spring back"
/// wobble of a fractional target.
fn accumulate_wheel(accumulator: &mut f32, lines: f32) -> Option<f32> {
    if lines.abs() <= f32::EPSILON {
        return None;
    }
    *accumulator = (*accumulator + lines).clamp(-3.0, 3.0);
    if accumulator.abs() >= 0.75 {
        let direction = accumulator.signum();
        *accumulator -= direction;
        Some(direction)
    } else {
        None
    }
}

#[derive(Default)]
pub struct CarouselState {
    /// Fractional wheel distance.  A physical wheel notch is one line, a
    /// touchpad produces many sub-line events.  Accumulating here gives one
    /// smooth card step per notch instead of a fractional target that wobbles
    /// back to the centre when the gesture stops.
    accumulator: f32,
}

impl shader::Program<Message> for CarouselProgram {
    type State = CarouselState;
    type Primitive = CarouselPrimitive;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<shader::Action<Message>> {
        match event {
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let lines = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / 90.0,
                };
                if let Some(direction) =
                    accumulate_wheel(&mut state.accumulator, lines)
                {
                    return Some(
                        shader::Action::publish(Message::Scrolled(direction))
                            .and_capture(),
                    );
                }
                Some(shader::Action::capture())
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                self.card_at_position(cursor, bounds).map(|index| {
                    shader::Action::publish(Message::Selected(index)).and_capture()
                })
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        _cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        let mut cards: Vec<CarouselCard> = Vec::new();
        for (index, card) in self.cards.iter().enumerate() {
            let delta = index as f32 - self.offset;
            let opacity = if self.vertical() {
                if delta.abs() > self.visible() {
                    continue;
                }
                let fade = self.vertical_edge_fade(self.geometry(delta).center_y, bounds.height);
                if fade <= 0.0 {
                    continue;
                }
                (1.0 - delta.abs() * 0.15).clamp(0.18, 1.0) * fade
            } else {
                if delta.abs() > self.visible() {
                    continue;
                }
                let fade = (1.0 - (delta.abs() - 4.0).max(0.0) / 1.1).clamp(0.0, 1.0);
                (1.0 - delta.abs() * 0.15).clamp(0.18, 1.0) * fade
            };
            cards.push(CarouselCard {
                key: card.key,
                rgba: card.card.rgba.clone(),
                width: card.card.width,
                height: card.card.height,
                delta,
                opacity,
                active: card.active,
            });
        }
        // Back to front: the centred card is painted last and always overlaps
        // its neighbours.
        cards.sort_by(|a, b| {
            b.delta
                .abs()
                .partial_cmp(&a.delta.abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        CarouselPrimitive {
            cards,
            bounds,
            orientation: self.orientation,
            anchor: self.anchor,
        }
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.card_at_position(cursor, bounds).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[derive(Debug)]
pub struct CarouselCard {
    key: u64,
    rgba: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    delta: f32,
    opacity: f32,
    active: bool,
}

#[derive(Debug)]
pub struct CarouselPrimitive {
    cards: Vec<CarouselCard>,
    bounds: Rectangle,
    orientation: Orientation,
    anchor: f32,
}

impl Primitive for CarouselPrimitive {
    type Pipeline = CarouselPipeline;

    fn prepare(
        &self,
        pipeline: &mut Self::Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        _viewport: &shader::Viewport,
    ) {
        pipeline.frame += 1;
        for card in &self.cards {
            pipeline.ensure_texture(
                device,
                queue,
                card.key,
                card.width,
                card.height,
                card.rgba.as_ref(),
            );
        }

        let uniforms = Uniforms {
            viewport: [bounds.width.max(1.0), bounds.height.max(1.0), 0.0, 0.0],
        };
        queue.write_buffer(&pipeline.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let vertical = self.orientation == Orientation::Vertical;
        let (card_w, card_h) = if vertical {
            (SIDE_CARD_W, SIDE_CARD_H)
        } else {
            (CARD_W, CARD_H)
        };
        let instances: Vec<CardInstance> = self
            .cards
            .iter()
            .map(|card| {
                let geometry =
                    card_geometry(self.orientation, card.delta, self.anchor.signum());
                let anchor_x = if vertical { 0.0 } else { self.anchor * bounds.width };
                CardInstance {
                    center: [anchor_x + geometry.center_x, geometry.center_y],
                    size: [card_w, card_h],
                    yaw: geometry.yaw,
                    z: geometry.z,
                    pitch: geometry.pitch,
                    opacity: card.opacity,
                    active: if card.active { 1.0 } else { 0.0 },
                }
            })
            .collect();


        let bytes: &[u8] = bytemuck::cast_slice(&instances);
        pipeline.ensure_instance_capacity(device, bytes.len() as u64);
        if !bytes.is_empty() {
            queue.write_buffer(&pipeline.instance_buffer, 0, bytes);
        }
        pipeline.instance_count = instances.len() as u32;
        pipeline.last_used = self.cards.iter().map(|card| card.key).collect();
    }

    fn draw(
        &self,
        pipeline: &Self::Pipeline,
        render_pass: &mut wgpu::RenderPass<'_>,
    ) -> bool {
        if pipeline.instance_count == 0 {
            return true;
        }
        let _ = self.bounds;
        render_pass.set_pipeline(&pipeline.pipeline);
        render_pass.set_bind_group(0, &pipeline.uniform_bind_group, &[]);
        render_pass.set_vertex_buffer(0, pipeline.instance_buffer.slice(..));
        for (index, card) in self.cards.iter().enumerate() {
            let Some(texture) = pipeline.textures.get(&card.key) else {
                continue;
            };
            render_pass.set_bind_group(1, &texture.bind_group, &[]);
            render_pass.draw(0..6, index as u32..index as u32 + 1);
        }
        true
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Uniforms {
    viewport: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct CardInstance {
    center: [f32; 2],
    size: [f32; 2],
    yaw: f32,
    z: f32,
    opacity: f32,
    active: f32,
    pitch: f32,
}

struct TextureEntry {
    bind_group: wgpu::BindGroup,
    _texture: wgpu::Texture,
    _view: wgpu::TextureView,
    last_used: u64,
}

pub struct CarouselPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    instance_buffer: wgpu::Buffer,
    instance_capacity: u64,
    instance_count: u32,
    textures: HashMap<u64, TextureEntry>,
    last_used: Vec<u64>,
    frame: u64,
}

impl shader::Pipeline for CarouselPipeline {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mussie carousel shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mussie carousel uniforms layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mussie carousel texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mussie carousel pipeline layout"),
            bind_group_layouts: &[&uniform_layout, &texture_layout],
            push_constant_ranges: &[],
        });

        let instance_attributes = [
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 8,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 16,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32,
            },
            wgpu::VertexAttribute {
                offset: 20,
                shader_location: 3,
                format: wgpu::VertexFormat::Float32,
            },
            wgpu::VertexAttribute {
                offset: 24,
                shader_location: 4,
                format: wgpu::VertexFormat::Float32,
            },
            wgpu::VertexAttribute {
                offset: 28,
                shader_location: 5,
                format: wgpu::VertexFormat::Float32,
            },
            wgpu::VertexAttribute {
                offset: 32,
                shader_location: 6,
                format: wgpu::VertexFormat::Float32,
            },
        ];

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mussie carousel pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<CardInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &instance_attributes,
                }],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mussie carousel uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mussie carousel uniforms bind group"),
            layout: &uniform_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mussie carousel sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let instance_capacity = 32 * std::mem::size_of::<CardInstance>() as u64;
        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mussie carousel instances"),
            size: instance_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let _ = queue;
        Self {
            pipeline,
            uniform_buffer,
            uniform_bind_group,
            texture_layout,
            sampler,
            instance_buffer,
            instance_capacity,
            instance_count: 0,
            textures: HashMap::new(),
            last_used: Vec::new(),
            frame: 0,
        }
    }

    fn trim(&mut self) {
        if self.textures.len() <= 48 {
            return;
        }
        let mut keys: Vec<(u64, u64)> = self
            .textures
            .iter()
            .map(|(key, texture)| (*key, texture.last_used))
            .collect();
        keys.sort_by_key(|(_, used)| *used);
        let remove: Vec<u64> = keys
            .into_iter()
            .take(self.textures.len().saturating_sub(48))
            .map(|(key, _)| key)
            .collect();
        for key in remove {
            self.textures.remove(&key);
        }
    }
}

impl CarouselPipeline {
    fn ensure_instance_capacity(&mut self, device: &wgpu::Device, required: u64) {
        if required <= self.instance_capacity {
            return;
        }
        self.instance_capacity = required.next_power_of_two().max(32);
        self.instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mussie carousel instances"),
            size: self.instance_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
    }

    fn ensure_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: u64,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        if let Some(entry) = self.textures.get_mut(&key) {
            entry.last_used = self.frame;
            return;
        }

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mussie carousel card"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mussie carousel card bind group"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        self.textures.insert(
            key,
            TextureEntry {
                bind_group,
                _texture: texture,
                _view: view,
                last_used: self.frame,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::Point;

    fn cards(count: usize) -> Vec<CardData> {
        (0..count)
            .map(|index| CardData {
                key: index as u64,
                card: Arc::new(CardTexture::empty()),
                active: index == 1,
            })
            .collect()
    }

    #[test]
    fn centre_card_hit_tests_at_rest() {
        let program = CarouselProgram::new(
            cards(5),
            2.0,
            Orientation::Horizontal,
            0.0,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 960.0,
            height: CAROUSEL_HEIGHT,
        };
        let cursor = mouse::Cursor::Available(Point::new(480.0, CAROUSEL_HEIGHT / 2.0));
        assert_eq!(program.card_at_position(cursor, bounds), Some(2));
    }

    #[test]
    fn vertical_carousel_hit_tests_follow_the_side_wheel() {
        let program = CarouselProgram::new(cards(8), 4.0, Orientation::Vertical, 0.0);
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: CAROUSEL_SIDE_WIDTH,
            height: 1000.0,
        };
        let cursor = mouse::Cursor::Available(Point::new(
            CAROUSEL_SIDE_WIDTH / 2.0,
            500.0 + SIDE_SPACING,
        ));
        assert_eq!(program.card_at_position(cursor, bounds), Some(5));
    }

    #[test]
    fn bottom_carousel_anchor_moves_hit_testing() {
        let program = CarouselProgram::new(
            cards(5),
            2.0,
            Orientation::Horizontal,
            -0.25,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 960.0,
            height: CAROUSEL_HEIGHT,
        };
        let cursor = mouse::Cursor::Available(Point::new(
            480.0 - 240.0,
            CAROUSEL_HEIGHT / 2.0,
        ));
        assert_eq!(program.card_at_position(cursor, bounds), Some(2));
    }

    #[test]
    fn wheel_notch_advances_one_card_without_wobble() {
        let mut accumulator = 0.0;
        assert_eq!(accumulate_wheel(&mut accumulator, 1.0), Some(1.0));
        assert_eq!(accumulator, 0.0);
        assert_eq!(accumulate_wheel(&mut accumulator, -1.0), Some(-1.0));
        assert_eq!(accumulator, 0.0);
    }

    #[test]
    fn touchpad_wheel_accumulates_fractional_lines() {
        let mut accumulator = 0.0;
        assert_eq!(accumulate_wheel(&mut accumulator, 0.3), None);
        assert_eq!(accumulate_wheel(&mut accumulator, 0.3), None);
        assert_eq!(accumulate_wheel(&mut accumulator, 0.3), Some(1.0));
        assert!(accumulator < 0.3);
    }

    #[test]
    fn hit_test_follows_the_offset() {
        let program = CarouselProgram::new(
            cards(5),
            2.0,
            Orientation::Horizontal,
            0.0,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 960.0,
            height: CAROUSEL_HEIGHT,
        };
        let cursor = mouse::Cursor::Available(Point::new(
            480.0 + SPACING,
            CAROUSEL_HEIGHT / 2.0 + card_geometry(Orientation::Horizontal, 1.0, 0.0).center_y,
        ));
        assert_eq!(program.card_at_position(cursor, bounds), Some(3));
    }
}

const SHADER: &str = r#"
struct Uniforms {
    viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> uniforms: Uniforms;

@group(1) @binding(0) var card_texture: texture_2d<f32>;
@group(1) @binding(1) var card_sampler: sampler;

struct CardInstance {
    @location(0) center: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) yaw: f32,
    @location(3) z: f32,
    @location(4) opacity: f32,
    @location(5) is_current: f32,
    @location(6) pitch: f32,
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) opacity: f32,
    @location(3) yaw: f32,
    @location(4) is_current: f32,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    instance: CardInstance,
) -> VertexOut {
    var quad = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let corner = quad[vertex_index];
    let local = vec2<f32>(
        (corner.x - 0.5) * instance.size.x,
        (corner.y - 0.5) * instance.size.y,
    );

    let c = cos(instance.yaw);
    let s = sin(instance.yaw);
    let cp = cos(instance.pitch);
    let sp = sin(instance.pitch);
    // Yaw turns bottom-strip cards around a vertical axis, pitch turns
    // side-column cards around a horizontal one; one of them is always zero.
    let rotated = vec3<f32>(
        local.x * c,
        local.y * cp,
        local.x * s + local.y * sp + instance.z,
    );
    let camera = 760.0;
    let perspective = camera / (camera - rotated.z);
    let screen = instance.center + rotated.xy * perspective;

    let viewport = max(uniforms.viewport.xy, vec2<f32>(1.0, 1.0));
    let ndc = vec2<f32>(
        screen.x / viewport.x * 2.0,
        -screen.y / viewport.y * 2.0,
    );

    var out: VertexOut;
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = corner;
    out.size = instance.size;
    out.opacity = instance.opacity;
    out.yaw = instance.yaw + instance.pitch;
    out.is_current = instance.is_current;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSample(card_texture, card_sampler, in.uv);
    if (texel.a <= 0.002) {
        discard;
    }

    let shade = 1.0 - clamp(abs(in.yaw) * 0.9, 0.0, 0.30);
    var color = texel.rgb * shade;

    // The GTK queue row puts a white ring around the cover of the track that
    // is currently playing. The texture is 512x240 with the 208px cover at
    // (12,16), so we can trace the same rounded rect in texture space.
    if (in.is_current > 0.5) {
        let p = in.uv * vec2<f32>(512.0, 240.0);
        let local = p - vec2<f32>(12.0, 16.0);
        let half = vec2<f32>(104.0, 104.0);
        let radius = 27.0;
        let q = abs(local - half) - (half - vec2<f32>(radius));
        let distance = length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - radius;
        let ring = 1.0 - smoothstep(1.0, 4.5, abs(distance));
        if (distance >= -4.0 && distance <= 1.5) {
            color = mix(color, vec3<f32>(1.0), ring * 0.86);
        }
    }

    return vec4<f32>(color, texel.a * in.opacity);
}
"#;
