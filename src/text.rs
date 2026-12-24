//! Draws text that cosmic-text has laid out. Each glyph is rasterized once,
//! into a texture (the atlas) that every later frame copies it out of: one for
//! glyphs that are drawn in the text's colour and one for emoji, which bring
//! their own.

use std::collections::HashMap;
use std::ops::Range;

use cosmic_text::{Buffer, CacheKey, FontSystem, SwashCache, SwashContent, SwashImage};

use crate::error::Result;

const WGSL: &str = r#"
@group(0) @binding(0) var<uniform> screen: vec4<f32>;
@group(1) @binding(0) var mask_atlas: texture_2d<f32>;
@group(1) @binding(1) var color_atlas: texture_2d<f32>;

struct VsOut {
    @invariant @builtin(position) pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    // In texels, not from 0 to 1.
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) is_color: u32,
};

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) pos: vec2<i32>,
    @location(1) size_uv: vec4<u32>,
    @location(2) color: vec2<u32>,
) -> VsOut {
    let corner = vec2(vi & 1u, vi >> 1u) * size_uv.xy;
    let px = vec2<f32>(pos + vec2<i32>(corner));
    var out: VsOut;
    out.pos = vec4(2.0 * px / screen.xy - 1.0, 0.0, 1.0);
    out.pos.y *= -1.0;
    out.color = vec3(
        srgb_to_linear(f32((color.x >> 16u) & 0xffu) / 255.0),
        srgb_to_linear(f32((color.x >> 8u) & 0xffu) / 255.0),
        srgb_to_linear(f32(color.x & 0xffu) / 255.0),
    );
    out.uv = vec2<f32>(size_uv.zw + corner);
    out.is_color = color.y;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.uv);
    if in.is_color == 1u {
        return textureLoad(color_atlas, texel, 0);
    }
    return vec4(in.color, textureLoad(mask_atlas, texel, 0).x);
}
"#;

/// The pixels a text may cover, `right` and `bottom` excluded.
#[derive(Clone, Copy)]
pub struct TextBounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Laid out text and where to draw it.
pub struct TextArea<'a> {
    pub buffer: &'a Buffer,
    pub left: f32,
    pub top: f32,
    pub bounds: TextBounds,
    pub color: [u8; 3],
}

/// One glyph to draw: x and y (i32 bits), width, height, x and y in the
/// atlas, colour (0xrrggbb), and 1 for the colour atlas.
type Instance = [u32; 8];

const INSTANCE_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: size_of::<Instance>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![0 => Sint32x2, 1 => Uint32x4, 2 => Uint32x2],
};

/// The part of a glyph `w` by `h` at (x, y) that is within the bounds, as
/// (x, y, w, h) and how much of it is cut off on the left and the top.
fn clip(x: i32, y: i32, w: u32, h: u32, bounds: TextBounds) -> Option<([i32; 2], [u32; 2], [u32; 2])> {
    let (left, top) = (x.max(bounds.left), y.max(bounds.top));
    let (right, bottom) = ((x + w as i32).min(bounds.right), (y + h as i32).min(bounds.bottom));
    (left < right && top < bottom).then(|| {
        (
            [left, top],
            [(right - left) as u32, (bottom - top) as u32],
            [(left - x) as u32, (top - y) as u32],
        )
    })
}

/// Places rectangles in a square, in rows of similar height.
struct Packer {
    size: u32,
    rows: Vec<Row>,
}

struct Row {
    top: u32,
    height: u32,
    used: u32,
}

impl Packer {
    fn new(size: u32) -> Self {
        Self { size, rows: Vec::new() }
    }

    /// None if there is no room left.
    fn place(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        // Rounded up, or glyphs of every other height would each get a row.
        let height = h.next_multiple_of(8);
        let (size, end) = (self.size, self.rows.last().map_or(0, |row| row.top + row.height));
        let row = match self.rows.iter().position(|r| r.height == height && r.used + w <= size) {
            Some(i) => &mut self.rows[i],
            None if end + height <= size && w <= size => {
                self.rows.push(Row { top: end, height, used: 0 });
                self.rows.last_mut()?
            }
            None => return None,
        };
        let at = [row.used, row.top];
        row.used += w;
        Some(at)
    }
}

/// A texture full of glyphs.
struct Atlas {
    texture: wgpu::Texture,
    packer: Packer,
}

impl Atlas {
    const START_SIZE: u32 = 256;
    /// Grown up to this size when full, holding glyphs no longer on screen.
    /// Past it, only for a single frame that needs even more.
    const USUAL_SIZE: u32 = 2048;

    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Self { texture, packer: Packer::new(size) }
    }

    fn view(&self) -> wgpu::TextureView {
        self.texture.create_view(&Default::default())
    }

    /// Copies the image in and returns where it is; None if the atlas is full.
    fn add(&mut self, queue: &wgpu::Queue, image: &SwashImage) -> Option<[u32; 2]> {
        let (width, height) = (image.placement.width, image.placement.height);
        let [x, y] = self.packer.place(width, height)?;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &image.data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: self.texture.format().block_copy_size(None).map(|bytes| bytes * width),
                rows_per_image: None,
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        Some([x, y])
    }
}

/// A glyph in the atlas.
#[derive(Clone, Copy)]
struct Glyph {
    /// Its corner, seen from the point on the baseline it is drawn at.
    left: i32,
    top: i32,
    size: [u32; 2],
    at: [u32; 2],
    is_color: bool,
}

/// The atlas that ran out of room.
struct Full {
    is_color: bool,
}

pub struct TextRenderer {
    pipeline: wgpu::RenderPipeline,
    atlas_layout: wgpu::BindGroupLayout,
    atlas_bind: wgpu::BindGroup,
    mask: Atlas,
    color: Atlas,
    max_size: u32,
    /// What is in the atlases. None = nothing to draw, a space for example.
    glyphs: HashMap<CacheKey, Option<Glyph>>,
    instances: Vec<Instance>,
    buffer: wgpu::Buffer,
    /// The instances of each layer.
    layers: Vec<Range<u32>>,
}

impl TextRenderer {
    /// `screen` is the layout of a bind group whose only entry is a uniform
    /// that starts with the size of the screen in pixels (as two floats).
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        screen: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("text"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let atlas_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glyph atlases"),
            entries: &[texture(0), texture(1)],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text"),
            bind_group_layouts: &[Some(screen), Some(&atlas_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(INSTANCE_LAYOUT)],
            },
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
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let max_size = device.limits().max_texture_dimension_2d;
        let mask = Atlas::new(device, wgpu::TextureFormat::R8Unorm, Atlas::START_SIZE);
        let color = Atlas::new(device, wgpu::TextureFormat::Rgba8UnormSrgb, Atlas::START_SIZE);
        Self {
            atlas_bind: bind_atlases(device, &atlas_layout, &mask, &color),
            pipeline,
            atlas_layout,
            mask,
            color,
            max_size,
            glyphs: HashMap::new(),
            instances: Vec::new(),
            buffer: instance_buffer(device, 4096),
            layers: Vec::new(),
        }
    }

    /// Gets the frame's text ready to draw, in layers that [`Self::render`]
    /// draws one at a time.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        font_system: &mut FontSystem,
        swash: &mut SwashCache,
        layers: &[&[TextArea]],
    ) -> Result<()> {
        // Whether the atlases hold nothing but this frame's glyphs.
        let mut fresh = false;
        while let Err(Full { is_color }) = self.lay_out(queue, font_system, swash, layers) {
            // Start over, with an atlas emptied of what is no longer on screen
            // or a larger one.
            for (atlas, full) in [(&mut self.mask, !is_color), (&mut self.color, is_color)] {
                let size = atlas.packer.size;
                if full && (fresh || size < Atlas::USUAL_SIZE) {
                    if size >= self.max_size {
                        return Err("the glyphs of one frame do not fit in the atlas".into());
                    }
                    let size = (size * 2).min(self.max_size);
                    *atlas = Atlas::new(device, atlas.texture.format(), size);
                } else {
                    atlas.packer = Packer::new(size);
                }
            }
            self.glyphs.clear();
            self.atlas_bind = bind_atlases(device, &self.atlas_layout, &self.mask, &self.color);
            fresh = true;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&self.instances);
        if bytes.len() as u64 > self.buffer.size() {
            self.buffer = instance_buffer(device, (bytes.len() as u64).next_power_of_two());
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
        Ok(())
    }

    /// Fills `instances` and `layers`.
    fn lay_out(
        &mut self,
        queue: &wgpu::Queue,
        font_system: &mut FontSystem,
        swash: &mut SwashCache,
        layers: &[&[TextArea]],
    ) -> std::result::Result<(), Full> {
        self.instances.clear();
        self.layers.clear();
        for areas in layers {
            let start = self.instances.len() as u32;
            for area in *areas {
                let [r, g, b] = area.color;
                let color = u32::from_be_bytes([0, r, g, b]);
                for run in area.buffer.layout_runs() {
                    for glyph in run.glyphs {
                        let physical = glyph.physical((area.left, area.top), 1.0);
                        let Some(glyph) =
                            self.glyph(queue, font_system, swash, physical.cache_key)?
                        else {
                            continue;
                        };
                        let x = physical.x + glyph.left;
                        let y = run.line_y.round() as i32 + physical.y - glyph.top;
                        let [w, h] = glyph.size;
                        if let Some(([x, y], [w, h], [cut_x, cut_y])) = clip(x, y, w, h, area.bounds)
                        {
                            let [u, v] = [glyph.at[0] + cut_x, glyph.at[1] + cut_y];
                            let is_color = u32::from(glyph.is_color);
                            self.instances.push([x as u32, y as u32, w, h, u, v, color, is_color]);
                        }
                    }
                }
            }
            self.layers.push(start..self.instances.len() as u32);
        }
        Ok(())
    }

    /// The glyph's place in the atlas, where it is put if it is new.
    fn glyph(
        &mut self,
        queue: &wgpu::Queue,
        font_system: &mut FontSystem,
        swash: &mut SwashCache,
        key: CacheKey,
    ) -> std::result::Result<Option<Glyph>, Full> {
        if let Some(glyph) = self.glyphs.get(&key) {
            return Ok(*glyph);
        }
        let image = swash.get_image_uncached(font_system, key).filter(|image| {
            let (w, h) = (image.placement.width, image.placement.height);
            // One larger than any atlas could only stop everything else.
            w > 0 && h > 0 && w.max(h).next_multiple_of(8) <= self.max_size
        });
        let glyph = match image {
            None => None,
            Some(image) => {
                let is_color = image.content == SwashContent::Color;
                let atlas = if is_color { &mut self.color } else { &mut self.mask };
                let at = atlas.add(queue, &image).ok_or(Full { is_color })?;
                let placement = image.placement;
                Some(Glyph {
                    left: placement.left,
                    top: placement.top,
                    size: [placement.width, placement.height],
                    at,
                    is_color,
                })
            }
        };
        self.glyphs.insert(key, glyph);
        Ok(glyph)
    }

    /// Draws one of the layers given to [`Self::prepare`]. The bind group for
    /// the screen (see [`Self::new`]) has to be set already.
    pub fn render(&self, pass: &mut wgpu::RenderPass, layer: usize) {
        let Some(instances) = self.layers.get(layer).filter(|layer| !layer.is_empty()) else {
            return;
        };
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.atlas_bind, &[]);
        pass.set_vertex_buffer(0, self.buffer.slice(..));
        pass.draw(0..4, instances.clone());
    }
}

fn instance_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("glyph instances"),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bind_atlases(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    mask: &Atlas,
    color: &Atlas,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("glyph atlases"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&mask.view()),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&color.view()),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_are_cut_at_the_bounds() {
        let bounds = TextBounds { left: 10, top: 20, right: 30, bottom: 40 };
        assert_eq!(clip(12, 22, 5, 6, bounds), Some(([12, 22], [5, 6], [0, 0])));
        assert_eq!(clip(8, 17, 5, 6, bounds), Some(([10, 20], [3, 3], [2, 3])));
        assert_eq!(clip(28, 38, 5, 6, bounds), Some(([28, 38], [2, 2], [0, 0])));
        assert_eq!(clip(0, 0, 100, 100, bounds), Some(([10, 20], [20, 20], [10, 20])));
        for (x, y) in [(5, 22), (30, 22), (12, 14), (12, 40)] {
            assert_eq!(clip(x, y, 5, 6, bounds), None, "({x}, {y})");
        }
    }

    #[test]
    fn nothing_in_the_atlas_overlaps() {
        let mut packer = Packer::new(256);
        let mut placed: Vec<[u32; 4]> = Vec::new();
        let mut area = 0;
        for i in 0.. {
            // All sizes from 1 to 24 by 1 to 31, in no particular order.
            let (w, h) = (i * 7 % 24 + 1, i * 13 % 31 + 1);
            let Some([x, y]) = packer.place(w, h) else { break };
            assert!(x + w <= 256 && y + h <= 256);
            for &[px, py, pw, ph] in &placed {
                assert!(x >= px + pw || px >= x + w || y >= py + ph || py >= y + h);
            }
            placed.push([x, y, w, h]);
            area += w * h;
        }
        assert!(area > 256 * 256 / 2, "only {area} pixels used");
        assert_eq!(packer.place(257, 1), None);
    }
}
