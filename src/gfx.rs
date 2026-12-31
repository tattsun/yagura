//! Puts everything on the screen: rectangles and other plain shapes via a small
//! wgpu pipeline, text via `text`.

#[cfg(any(not(any(windows, target_os = "macos")), test))]
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
mod monospace;

use std::collections::HashMap;
use std::ops::Range;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake};
use std::thread::Thread;
use std::time::{Duration, Instant};

use cosmic_text::{
    Attrs, Buffer, Ellipsize, EllipsizeHeightLimit, Family, FontSystem, Metrics, Shaping, Style,
    SwashCache, Weight, Wrap,
};
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::canvas::{Air, Cut, Font, Label, Layer, Measure, Metrics as Lengths, Picture, Shape};
use crate::color::Rgb;
use crate::diag;
use crate::error::{Result, chain};
use crate::text::{TextArea, TextBounds, TextRenderer};
use crate::theme::to_linear;

const SHAPE_WGSL: &str = r#"
struct Globals {
    screen: vec2<f32>,
    // How far what turns has turned, from 0 to 1.
    turn: f32,
    _pad: f32,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    // In pixels, from the middle of the shape.
    @location(1) at: vec2<f32>,
    @location(2) @interpolate(flat) half: vec2<f32>,
    // The radius of the corners, the kind (see `canvas::Kind`), and two numbers
    // whose meaning depends on it.
    @location(3) @interpolate(flat) form: vec4<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) form: vec4<f32>,
) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
        vec2(1.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    let c = corners[vi];
    let px = rect.xy + c * rect.zw;
    let ndc = vec2(px.x / globals.screen.x * 2.0 - 1.0, 1.0 - px.y / globals.screen.y * 2.0);
    var out: VsOut;
    out.pos = vec4(ndc, 0.0, 1.0);
    out.color = color;
    out.at = (c - 0.5) * rect.zw;
    out.half = rect.zw * 0.5;
    out.form = form;
    if form.y == 4.0 {
        out.form.w = globals.turn;
    }
    return out;
}

// How far `p` is from the edge of a box with round corners. Inside, it is less
// than 0.
fn from_box(p: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let q = abs(p) - half + radius;
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - radius;
}

fn from_line(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let along = clamp(dot(p - a, b - a) / dot(b - a, b - a), 0.0, 1.0);
    return length(p - a - (b - a) * along);
}

// The same for a circle drawn with a pen `line` wide, inside of `radius`.
fn from_circle(p: vec2<f32>, radius: f32, line: f32) -> f32 {
    let d = length(p);
    return max(d - radius, radius - line - d);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let radius = in.form.x;
    let kind = in.form.y;
    // Most of them by far: the background of characters.
    if kind == 0.0 && radius == 0.0 {
        return in.color;
    }
    var opacity = in.color.a;
    var outside: f32;
    if kind == 1.0 {
        // A check mark, drawn with a pen in a square of 13 by 13.
        let unit = in.half.x / 6.5;
        let p = in.at / unit;
        let low = vec2(-1.5, 3.5);
        let pen = min(from_line(p, vec2(-4.5, 0.5), low), from_line(p, low, vec2(4.5, -3.5)));
        outside = (pen - 1.0) * unit;
    } else if kind == 2.0 {
        // A quarter of a circle, whose middle is in one of the corners.
        outside = from_circle(in.at - in.form.zw * in.half, in.half.x * 2.0, radius);
    } else if kind == 3.0 {
        // A box without sharp edges: `reach` is how far it goes past them, or
        // twice the standard deviation of the blur. tanh stands in for erf.
        let reach = in.form.z;
        let edge = in.half - reach;
        let soft = 1.7 / reach;
        let cover = 0.5 * (tanh((in.at + edge) * soft) - tanh((in.at - edge) * soft));
        return vec4(in.color.rgb, opacity * cover.x * cover.y);
    } else if kind == 4.0 {
        // A ring with a quarter of it brighter, at the top to begin with.
        outside = from_circle(in.at, in.half.x, in.form.z);
        let around = atan2(in.at.x, -in.at.y) / 6.2831853;
        if fract(around - in.form.w + 0.125) > 0.25 {
            opacity *= 0.32;
        }
    } else if kind == 5.0 {
        // A cross, with the same pen as the check mark.
        let unit = in.half.x / 6.5;
        let p = abs(in.at / unit);
        outside = (from_line(p, vec2(0.0), vec2(3.7)) - 1.0) * unit;
    } else {
        outside = from_box(in.at, in.half, radius);
    }
    // A pixel that the edge goes through is covered in part.
    return vec4(in.color.rgb, opacity * clamp(0.5 - outside, 0.0, 1.0));
}
"#;

const SHAPE_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: size_of::<Shape>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
};

/// What works turns in so many steps, this far apart. Every step that nothing
/// else needs a frame for costs one, for as long as an agent works, which is
/// most of the time. So there are few: it only has to be seen to move. And it is
/// more than a second, so that the seconds next to a tab always come first and
/// take the step along.
const TURN_STEPS: u32 = 4;
const TURN_STEP: Duration = Duration::from_millis(1250);

/// How far what turns has turned.
struct Turning {
    step: u32,
    since: Instant,
    /// Off while the user is elsewhere.
    on: bool,
}

impl Turning {
    /// For a frame that is drawn now, for whatever reason.
    fn at(&mut self, now: Instant) -> u32 {
        if self.on && now - self.since >= TURN_STEP / 3 {
            self.step = (self.step + 1) % TURN_STEPS;
            self.since = now;
        }
        self.step
    }

    /// When it needs a frame of its own.
    fn due(&self) -> Option<Instant> {
        self.on.then(|| self.since + TURN_STEP)
    }
}

pub struct CellDraw {
    pub col: usize,
    pub row: usize,
    pub ch: char,
    pub fg: [u8; 3],
    pub bg: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
}

/// A line under cells next to each other.
pub struct Underline {
    pub col: usize,
    pub row: usize,
    pub count: usize,
    pub color: Rgb,
}

/// One pane's renderable content, positioned in window pixels.
pub struct PaneView {
    /// Top-left pixel of this pane's content area.
    pub origin: (f32, f32),
    /// Pixel size of the pane (text is clipped to it).
    pub size: (f32, f32),
    pub cells: Vec<CellDraw>,
    /// Under the link that the mouse is on. What a program wants to be underlined is not.
    pub underlines: Vec<Underline>,
    /// Cursor position in pane cells (col, row), and its color; None when hidden
    /// or the pane is not focused.
    pub cursor: Option<((usize, usize), Rgb)>,
    /// The cell where text goes, also if the program hides the cursor there; None if the
    /// pane is not focused. Only for what the input method shows.
    pub typing: Option<(usize, usize)>,
}

#[derive(PartialEq, Eq, Hash)]
struct CellKey {
    ch: char,
    bold: bool,
    italic: bool,
}

/// Runs a future to completion on this thread. wgpu's are ready at once
/// outside the browser; anything slower sleeps until it is woken.
pub fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(std::thread::current())).into();
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Everything that belongs to one wgpu device. wgpu never revives a lost
/// device (GPU reset, driver update, a display adapter going away), so after a
/// loss this whole set is dropped and built again from a fresh instance.
struct Gpu {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// What wgpu's device-lost callback reported, if it has fired.
    lost_reason: Arc<Mutex<Option<String>>>,

    shape_pipeline: wgpu::RenderPipeline,
    globals_buf: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    shape_buf: wgpu::Buffer,
    shape_capacity: u64,

    text: TextRenderer,
    /// What the buffers hold since the last frame, to draw it again. None before
    /// the first one.
    drawn: Option<Drawn>,
}

#[derive(Clone)]
struct Drawn {
    background: Rgb,
    /// The shapes of each layer. Its text is in `text`.
    layers: Vec<Range<u32>>,
    /// Some of it turns.
    turns: bool,
}

pub struct Gfx {
    /// None between a device loss and the rebuild that replaces it.
    gpu: Option<Gpu>,
    window: Arc<Window>,
    display: OwnedDisplayHandle,
    /// Surface size in physical px, kept here so layout works without a GPU.
    width: u32,
    height: u32,
    /// When the current GPU was built, and when to build the next one if
    /// that has to wait (a failed build, or a device lost right after one).
    built_at: Instant,
    rebuild_at: Option<Instant>,
    /// Frames that failed in a row, and the last error logged, so a streak of
    /// identical failures is logged once instead of every frame.
    failed_frames: u32,
    last_error: Option<String>,
    /// Test hook: `YAGURA_DEBUG_LOSE_GPU=<secs>` destroys each device that
    /// many seconds after it is created, to exercise the recovery path.
    debug_lose_after: Option<Duration>,
    debug_lose_at: Option<Instant>,

    pub texts: Texts,
    swash_cache: SwashCache,
    /// Each with how far to move it down, so that all letters are on one line
    /// (see `Lines::baselines`).
    cell_buffers: HashMap<CellKey, (Buffer, f32)>,
    turning: Turning,

    pub cell_w: f32,
    pub cell_h: f32,
    /// Window scale factor the metrics above were computed for.
    scale: f32,
}

/// The lines of text around the terminals, laid out. Most are the same from one
/// frame to the next.
pub struct Texts {
    system: FontSystem,
    family: String,
    lines: Lines,
}

struct Lines {
    font_px: f32,
    whole: HashMap<Font, HashMap<String, Laid>>,
    /// Those that were too long, by what they had to fit into.
    cut: HashMap<(Font, Cut, u32), HashMap<String, Laid>>,
    /// How far the letters stand below the top of the line in the font that was
    /// asked for. A Japanese one that takes its place has them somewhere else,
    /// and next to each other that shows.
    baselines: HashMap<Font, f32>,
}

struct Laid {
    buffer: Buffer,
    width: f32,
    baseline: f32,
}

impl Texts {
    fn lay_out(&mut self, text: &str, font: Font, cut: Option<(Cut, f32)>) -> Laid {
        let metrics = Metrics::new(font.px(self.lines.font_px), self.lines.line_h(font));
        let mut buffer = Buffer::new(&mut self.system, metrics);
        buffer.set_wrap(Wrap::None);
        if let Some((cut, width)) = cut {
            let one = EllipsizeHeightLimit::Lines(1);
            buffer.set_ellipsize(match cut {
                Cut::End => Ellipsize::End(one),
                Cut::Start => Ellipsize::Start(one),
            });
            buffer.set_size(Some(width), None);
        } else {
            buffer.set_size(None, None);
        }
        let weight = if font.bold { Weight::BOLD } else { Weight::NORMAL };
        let attrs = Attrs::new().family(Family::Name(&self.family)).weight(weight);
        buffer.set_text(text, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.system, false);
        let run = buffer.layout_runs().next();
        let (width, baseline) = run.map_or((0.0, 0.0), |run| (run.line_w, run.line_y));
        Laid { buffer, width, baseline }
    }

    fn whole(&mut self, text: &str, font: Font) -> &Laid {
        if !self.lines.whole.get(&font).is_some_and(|lines| lines.contains_key(text)) {
            let laid = self.lay_out(text, font, None);
            self.lines.whole.entry(font).or_default().insert(text.to_string(), laid);
        }
        &self.lines.whole[&font][text]
    }

    /// Lays out what is not yet.
    fn prepare(&mut self, label: &Label) {
        let cut = Lines::cut_of(label, self.whole(&label.text, label.font));
        if let Some(key) = cut
            && !self.lines.cut.get(&key).is_some_and(|lines| lines.contains_key(&label.text))
        {
            let laid = self.lay_out(&label.text, label.font, Some((key.1, key.2 as f32)));
            self.lines.cut.entry(key).or_default().insert(label.text.clone(), laid);
        }
        self.baseline(label.font);
    }

    fn baseline(&mut self, font: Font) -> f32 {
        if let Some(baseline) = self.lines.baselines.get(&font) {
            return *baseline;
        }
        let baseline = self.lay_out("M", font, None).baseline;
        self.lines.baselines.insert(font, baseline);
        baseline
    }
}

impl Lines {
    /// The most that are kept.
    const KEPT: usize = 1024;

    fn new() -> Self {
        let (whole, cut, baselines) = Default::default();
        Self { font_px: 0.0, whole, cut, baselines }
    }

    fn line_h(&self, font: Font) -> f32 {
        (font.px(self.font_px) * 1.35).round()
    }

    /// Whether the label has to be cut, and to how much.
    fn cut_of(label: &Label, whole: &Laid) -> Option<(Font, Cut, u32)> {
        // A little more than it needs is due to rounding.
        (whole.width > label.width + 1.0)
            .then_some((label.font, label.cut, label.width.max(1.0) as u32))
    }

    fn area(&self, label: &Label, screen: TextBounds) -> Option<TextArea<'_>> {
        let whole = self.whole.get(&label.font)?.get(&label.text)?;
        let laid = match Self::cut_of(label, whole) {
            Some(key) => self.cut.get(&key)?.get(&label.text)?,
            None => whole,
        };
        let bounds = label.clip.map_or(screen, |clip| TextBounds {
            left: screen.left.max(clip.x as i32),
            top: screen.top.max(clip.y as i32),
            right: screen.right.min((clip.x + clip.w) as i32),
            bottom: screen.bottom.min((clip.y + clip.h) as i32),
        });
        let shift = self.baselines.get(&label.font)? - laid.baseline;
        let top = (label.middle - self.line_h(label.font) / 2.0 + shift).round();
        Some(TextArea { buffer: &laid.buffer, left: label.x.round(), top, bounds, color: label.color })
    }

    fn forget(&mut self) {
        self.whole.clear();
        self.cut.clear();
        self.baselines.clear();
    }

    fn trim(&mut self) {
        let kept = self.whole.values().map(HashMap::len).chain(self.cut.values().map(HashMap::len));
        if kept.sum::<usize>() > Self::KEPT {
            self.forget();
        }
    }
}

impl Measure for Texts {
    fn width(&mut self, text: &str, font: Font) -> f32 {
        if text.is_empty() { 0.0 } else { self.whole(text, font).width }
    }
}

/// cosmic-text picks the Han-unification fallback font by exact locale match
/// ("ja" => Hiragino Sans, "zh-TW" => PingFang TC, ...), but macOS reports
/// region-qualified locales like "ja-JP", which miss the match and fall through
/// to Simplified Chinese (PingFang SC) — kanji then render with Chinese glyph
/// variants while kana use Hiragino Sans. Strip the region for non-Chinese
/// locales; Chinese ones are kept intact because "zh-HK"/"zh-TW" are matched
/// with their region.
fn normalize_font_locale(locale: &str) -> String {
    if locale.starts_with("zh") {
        locale.to_string()
    } else {
        locale
            .split(['-', '_'])
            .next()
            .unwrap_or(locale)
            .to_string()
    }
}

/// Build a `FontSystem` with system fonts loaded and the locale normalized so
/// CJK fallback picks the right Han-unification font (see
/// [`normalize_font_locale`]).
fn new_font_system() -> FontSystem {
    let (locale, db) = FontSystem::new().into_locale_and_db();
    FontSystem::new_with_locale_and_db(normalize_font_locale(&locale), db)
}

/// Measure the advance of "M" in the configured monospace font: the cell width.
fn measure_cell_w(font_system: &mut FontSystem, family: &str, font_px: f32, cell_h: f32) -> f32 {
    let mut probe = Buffer::new(font_system, Metrics::new(font_px, cell_h));
    probe.set_size(None, None);
    probe.set_text(
        "M",
        &Attrs::new().family(Family::Name(family)),
        Shaping::Advanced,
        None,
    );
    probe.shape_until_scroll(font_system, false);
    probe
        .layout_runs()
        .next()
        .and_then(|run| run.glyphs.last().map(|g| g.x + g.w))
        .unwrap_or(font_px * 0.6)
        .round()
}

impl Gpu {
    async fn new(
        window: Arc<Window>,
        display: OwnedDisplayHandle,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display),
        ));
        let surface = instance.create_surface(window)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        diag::log(format!("GPU: {} ({:?})", info.name, info.backend));
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await?;
        let lost_reason = Arc::new(Mutex::new(None));
        let reason_slot = lost_reason.clone();
        device.set_device_lost_callback(move |reason, message| {
            if let Ok(mut slot) = reason_slot.lock() {
                *slot = Some(format!("{reason:?}: {message}"));
            }
        });

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let mut config = surface
            .get_default_config(&adapter, width.max(1), height.max(1))
            .ok_or("surface is not supported by adapter")?;
        config.format = format;
        config.present_mode = wgpu::PresentMode::Fifo;
        surface.configure(&device, &config);

        // Pipeline for the shapes.
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shapes"),
            source: wgpu::ShaderSource::Wgsl(SHAPE_WGSL.into()),
        });
        let globals_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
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
        let globals_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let shape_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shapes"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(SHAPE_LAYOUT)],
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
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let text = TextRenderer::new(&device, format, &bgl);
        let shape_capacity = 4096 * SHAPE_LAYOUT.array_stride;
        let shape_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shapes"),
            size: shape_capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            instance,
            surface,
            config,
            device,
            queue,
            lost_reason,
            shape_pipeline,
            globals_buf,
            globals_bind,
            shape_buf,
            shape_capacity,
            text,
            drawn: None,
        })
    }
}

impl Gfx {
    pub async fn new(
        window: Arc<Window>,
        event_loop: &winit::event_loop::ActiveEventLoop,
        font_family: &str,
        font_pt: f32,
    ) -> Result<Self> {
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let display = event_loop.owned_display_handle();
        let gpu = Gpu::new(window.clone(), display.clone(), size.width, size.height).await?;

        let debug_lose_after = std::env::var("YAGURA_DEBUG_LOSE_GPU")
            .ok()
            .and_then(|s| s.parse().ok())
            .map(Duration::from_secs);
        let texts = Texts {
            system: new_font_system(),
            family: String::new(),
            lines: Lines::new(),
        };
        let mut gfx = Self {
            gpu: Some(gpu),
            window,
            display,
            width: size.width.max(1),
            height: size.height.max(1),
            built_at: Instant::now(),
            rebuild_at: None,
            failed_frames: 0,
            last_error: None,
            debug_lose_after,
            debug_lose_at: debug_lose_after.map(|after| Instant::now() + after),
            texts,
            swash_cache: SwashCache::new(),
            cell_buffers: HashMap::new(),
            turning: Turning { step: 0, since: Instant::now(), on: true },
            cell_w: 0.0,
            cell_h: 0.0,
            scale,
        };
        gfx.set_font(font_family, font_pt, scale);
        Ok(gfx)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
        if let Some(gpu) = &mut self.gpu {
            gpu.config.width = self.width;
            gpu.config.height = self.height;
            gpu.surface.configure(&gpu.device, &gpu.config);
        }
    }

    /// The size of the window. Asking the window itself waits for an answer of the
    /// X server.
    pub fn size(&self) -> (f32, f32) {
        (self.width as f32, self.height as f32)
    }

    /// When a postponed GPU rebuild is due; the event loop should wake up and
    /// request a redraw then.
    pub fn rebuild_due(&self) -> Option<Instant> {
        self.rebuild_at
    }

    /// When the next step of what turns is due. None if nothing on the screen
    /// does.
    pub fn turn_due(&self) -> Option<Instant> {
        let turns = self.gpu.as_ref()?.drawn.as_ref()?.turns;
        self.turning.due().filter(|_| turns)
    }

    /// Whether what turns does so.
    pub fn set_turning(&mut self, on: bool) {
        self.turning.on = on;
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn metrics(&self) -> Lengths {
        let cell = (self.cell_w, self.cell_h);
        let font_px = self.texts.lines.font_px;
        Lengths { font_px, cell, scale: self.scale, air: Air::of(self.size(), font_px) }
    }

    /// The language the OS is in, as a locale without its region ("ja").
    pub fn os_locale(&self) -> &str {
        self.texts.system.locale()
    }

    /// Apply a font change: recompute cell metrics and drop shaped caches.
    pub fn set_font(&mut self, family: &str, font_pt: f32, scale: f32) {
        let texts = &mut self.texts;
        #[cfg(any(windows, target_os = "macos"))]
        let family = family.to_string();
        #[cfg(not(any(windows, target_os = "macos")))]
        let family = {
            let other = monospace::instead_of(family, &mut texts.system);
            let family = other.unwrap_or_else(|| family.to_string());
            if family != texts.family {
                diag::log(format!("font: {}", monospace::describe(&family, &mut texts.system)));
            }
            family
        };
        texts.family = family;
        let font_px = (font_pt * scale).round();
        texts.lines.font_px = font_px;
        texts.lines.forget();
        self.scale = scale;
        self.cell_h = (font_px * 1.35).round();
        self.cell_w = measure_cell_w(&mut texts.system, &texts.family, font_px, self.cell_h);
        self.cell_buffers.clear();
    }

    fn ensure_cell_buffer(&mut self, ch: char, bold: bool, italic: bool) {
        let key = CellKey { ch, bold, italic };
        if self.cell_buffers.contains_key(&key) {
            return;
        }
        let texts = &mut self.texts;
        let mut buf = Buffer::new(&mut texts.system, Metrics::new(texts.lines.font_px, self.cell_h));
        buf.set_size(None, None);
        let mut attrs = Attrs::new().family(Family::Name(&texts.family));
        if bold {
            attrs = attrs.weight(Weight::BOLD);
        }
        if italic {
            attrs = attrs.style(Style::Italic);
        }
        let mut utf8 = [0u8; 4];
        buf.set_text(ch.encode_utf8(&mut utf8), &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut texts.system, false);
        let baseline = buf.layout_runs().next().map(|run| run.line_y);
        let shift = baseline.map_or(0.0, |baseline| texts.baseline(Font::NORMAL) - baseline);
        self.cell_buffers.insert(key, (buf, shift.round()));
    }

    /// Draw one frame. Returns true if it was presented, false if it was
    /// skipped (surface unavailable, GPU being rebuilt, or an error, which is
    /// logged here).
    pub fn render(&mut self, background: Rgb, panes: &[PaneView], picture: &Picture) -> bool {
        let drawn = self.draw(background, panes, picture);
        self.report(drawn)
    }

    /// Draw the last frame again, with what turns one step further. Returns
    /// false if there is none to draw, or as above.
    pub fn render_again(&mut self) -> bool {
        // Counts as done even if there is nothing to draw into, or it would be
        // due again at once.
        self.turning.at(Instant::now());
        let drawn = self.acquire_frame().map(|frame| match frame {
            Some(frame) => self.paint(frame),
            None => false,
        });
        self.report(drawn)
    }

    fn report(&mut self, drawn: Result<bool>) -> bool {
        match drawn {
            Ok(presented) => {
                if presented && self.failed_frames > 0 {
                    diag::log(format!(
                        "rendering again after {} failed frames",
                        self.failed_frames
                    ));
                    self.failed_frames = 0;
                    self.last_error = None;
                }
                presented
            }
            Err(err) => {
                self.failed_frames += 1;
                let message = chain(&*err);
                if self.last_error.as_deref() != Some(message.as_str()) {
                    diag::log(format!("render error: {message}"));
                    self.last_error = Some(message);
                }
                false
            }
        }
    }

    /// Build a GPU if there is none (after a device loss). Returns false while
    /// waiting to retry a failed build.
    fn ensure_gpu(&mut self) -> Result<bool> {
        if self.gpu.is_some() {
            return Ok(true);
        }
        if self.rebuild_at.is_some_and(|at| Instant::now() < at) {
            return Ok(false);
        }
        // The old Gpu is already dropped: a window holds one swap chain at a
        // time, so it had to go before a new surface can be made.
        let built = block_on(Gpu::new(
            self.window.clone(),
            self.display.clone(),
            self.width,
            self.height,
        ));
        match built {
            Ok(gpu) => {
                diag::log("GPU rebuilt");
                self.gpu = Some(gpu);
                self.built_at = Instant::now();
                self.rebuild_at = None;
                self.debug_lose_at = self.debug_lose_after.map(|after| Instant::now() + after);
                Ok(true)
            }
            Err(err) => {
                // The adapter may still be resetting; try again shortly.
                self.rebuild_at = Some(Instant::now() + Duration::from_secs(1));
                Err(format!("rebuilding the GPU: {}", chain(&*err)).into())
            }
        }
    }

    /// Acquire the frame to draw into, before anything else touches the GPU:
    /// on a lost device, wgpu hands out invalid buffers and textures, and this
    /// is where the loss shows up. Returns None when there
    /// is nothing to draw into this time.
    fn acquire_frame(&mut self) -> Result<Option<wgpu::SurfaceTexture>> {
        if !self.ensure_gpu()? {
            return Ok(None);
        }
        let gpu = self.gpu.as_mut().expect("ensure_gpu returned true");
        if let Some(at) = self.debug_lose_at
            && Instant::now() >= at
        {
            diag::log("debug: destroying the GPU device (YAGURA_DEBUG_LOSE_GPU)");
            gpu.device.destroy();
            self.debug_lose_at = None;
        }
        match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => Ok(Some(frame)),
            wgpu::CurrentSurfaceTexture::Timeout => {
                self.window.request_redraw();
                Ok(None)
            }
            // Occluded: the window is not visible. Do NOT re-request a redraw
            // here (that busy-spins); the next Wakeup or Occluded(false) event
            // triggers the redraw instead.
            wgpu::CurrentSurfaceTexture::Occluded => Ok(None),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                self.window.request_redraw();
                Ok(None)
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                gpu.surface = gpu.instance.create_surface(self.window.clone())?;
                gpu.surface.configure(&gpu.device, &gpu.config);
                self.window.request_redraw();
                Ok(None)
            }
            // A validation failure that reaches us (instead of wgpu's default
            // handler, which panics) means the device is lost: wgpu drops
            // device-lost errors silently and reports them as this status.
            // Nothing on the old device will ever work again, so rebuild.
            wgpu::CurrentSurfaceTexture::Validation => {
                let reason = gpu
                    .lost_reason
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take())
                    .unwrap_or_else(|| "no reason given".to_string());
                diag::log(format!("GPU device lost ({reason}); rebuilding"));
                self.gpu = None;
                // A device that dies right after being built would otherwise
                // be rebuilt on every frame; give the adapter a moment.
                if self.built_at.elapsed() < Duration::from_secs(2) {
                    self.rebuild_at = Some(Instant::now() + Duration::from_secs(1));
                }
                self.window.request_redraw();
                Ok(None)
            }
        }
    }

    fn draw(&mut self, background: Rgb, panes: &[PaneView], picture: &Picture) -> Result<bool> {
        let Some(frame) = self.acquire_frame()? else {
            return Ok(false);
        };
        let mut shapes: Vec<Shape> = Vec::new();
        let mut layers = Vec::new();
        let baseline = self.texts.baseline(Font::NORMAL);
        for (i, layer) in picture.layers.iter().enumerate() {
            let start = shapes.len() as u32;
            shapes.extend_from_slice(&layer.shapes);
            if i == 0 {
                panes.iter().for_each(|pane| self.fill_cells(pane, baseline, &mut shapes));
            }
            layers.push(start..shapes.len() as u32);
        }

        self.texts.lines.trim();
        for label in picture.layers.iter().flat_map(|layer| &layer.labels) {
            self.texts.prepare(label);
        }
        // One cached shaped buffer per unique (char, bold, italic).
        for cell in panes.iter().flat_map(|pane| &pane.cells) {
            if cell.ch != ' ' {
                self.ensure_cell_buffer(cell.ch, cell.bold, cell.italic);
            }
        }
        let screen = TextBounds {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        };
        let lines = &self.texts.lines;
        let labels = |layer: &Layer| -> Vec<TextArea> {
            layer.labels.iter().filter_map(|label| lines.area(label, screen)).collect()
        };
        let mut areas: Vec<Vec<TextArea>> = picture.layers.iter().map(labels).collect();
        let cell = (self.cell_w, self.cell_h);
        for pane in panes {
            write_cells(pane, &self.cell_buffers, cell, &mut areas[0]);
        }

        let gpu = self.gpu.as_mut().expect("acquire_frame returned a frame");
        gpu.drawn = None;
        let shape_bytes: &[u8] = bytemuck::cast_slice(&shapes);
        if shape_bytes.len() as u64 > gpu.shape_capacity {
            gpu.shape_capacity = (shape_bytes.len() as u64).next_power_of_two();
            gpu.shape_buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("shapes"),
                size: gpu.shape_capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !shapes.is_empty() {
            gpu.queue.write_buffer(&gpu.shape_buf, 0, shape_bytes);
        }
        gpu.text.prepare(
            &gpu.device,
            &gpu.queue,
            &mut self.texts.system,
            &mut self.swash_cache,
            &areas.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )?;
        gpu.drawn = Some(Drawn { background, layers, turns: picture.turns });
        Ok(self.paint(frame))
    }

    /// The backgrounds of the characters, the cursor, and the lines under a link.
    /// `baseline` is how far the letters stand below the top of a row.
    fn fill_cells(&self, pane: &PaneView, baseline: f32, shapes: &mut Vec<Shape>) {
        let (px, py) = pane.origin;
        let mut part = |col: usize, row: usize, count: usize, color: Rgb, top: f32, h: f32| {
            let [r, g, b] = color.map(to_linear);
            shapes.push([
                px + col as f32 * self.cell_w,
                py + row as f32 * self.cell_h + top,
                count as f32 * self.cell_w,
                h,
                r, g, b, 1.0,
                0.0, 0.0, 0.0, 0.0,
            ]);
        };
        let mut fill = |col: usize, row: usize, count: usize, color: Rgb| {
            part(col, row, count, color, 0.0, self.cell_h);
        };
        // One shape for all that are next to each other and have the same.
        let mut run: Option<(usize, usize, usize, Rgb)> = None;
        for cell in &pane.cells {
            let Some(bg) = cell.bg else { continue };
            match &mut run {
                Some((col, row, count, color))
                    if (*row, *col + *count, *color) == (cell.row, cell.col, bg) =>
                {
                    *count += 1;
                }
                _ => {
                    if let Some((col, row, count, color)) = run.replace((cell.col, cell.row, 1, bg)) {
                        fill(col, row, count, color);
                    }
                }
            }
        }
        if let Some((col, row, count, color)) = run {
            fill(col, row, count, color);
        }
        if let Some(((col, row), color)) = pane.cursor {
            fill(col, row, 1, color);
        }
        let line = self.metrics().thin();
        let gap = (self.texts.lines.font_px * 0.12).round().max(1.0);
        let top = (baseline.round() + gap).min(self.cell_h - line);
        for under in &pane.underlines {
            part(under.col, under.row, under.count, under.color, top, line);
        }
    }

    /// Draws what is in the buffers and presents it.
    fn paint(&mut self, frame: wgpu::SurfaceTexture) -> bool {
        let turn = self.turning.at(Instant::now()) as f32 / TURN_STEPS as f32;
        let globals = [self.width as f32, self.height as f32, turn, 0.0];
        let gpu = self.gpu.as_mut().expect("acquire_frame returned a frame");
        let Some(drawn) = &gpu.drawn else { return false };
        gpu.queue.write_buffer(&gpu.globals_buf, 0, bytemuck::cast_slice(&globals));
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let [r, g, b] = drawn.background.map(|c| to_linear(c) as f64);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &gpu.globals_bind, &[]);
            for (i, shapes) in drawn.layers.iter().enumerate() {
                if !shapes.is_empty() {
                    pass.set_pipeline(&gpu.shape_pipeline);
                    pass.set_vertex_buffer(0, gpu.shape_buf.slice(..));
                    pass.draw(0..6, shapes.clone());
                }
                gpu.text.render(&mut pass, i);
            }
        }
        gpu.queue.submit(Some(encoder.finish()));
        // With Wayland, the next request to draw then waits until this frame was shown.
        // Without this, `present` waits for that, and a window that nobody can see hangs.
        self.window.pre_present_notify();
        gpu.queue.present(frame);
        true
    }
}

fn write_cells<'a>(
    pane: &PaneView,
    buffers: &'a HashMap<CellKey, (Buffer, f32)>,
    (cell_w, cell_h): (f32, f32),
    areas: &mut Vec<TextArea<'a>>,
) {
    let (px, py) = pane.origin;
    let bounds = TextBounds {
        left: px as i32,
        top: py as i32,
        right: (px + pane.size.0) as i32,
        bottom: (py + pane.size.1) as i32,
    };
    areas.reserve(pane.cells.len());
    for cell in pane.cells.iter().filter(|cell| cell.ch != ' ') {
        let key = CellKey { ch: cell.ch, bold: cell.bold, italic: cell.italic };
        let (buffer, shift) = &buffers[&key];
        areas.push(TextArea {
            buffer,
            left: px + cell.col as f32 * cell_w,
            top: py + cell.row as f32 * cell_h + shift,
            bounds,
            color: cell.fg,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{TURN_STEP, TURN_STEPS, Turning, normalize_font_locale};

    #[test]
    fn what_turns_shares_the_frames_of_others() {
        let start = std::time::Instant::now();
        let new = || Turning { step: 0, since: start, on: true };
        // With nothing else to draw, every step has its frame.
        let mut turning = new();
        for step in 1..10 {
            assert_eq!(turning.at(turning.due().unwrap()), step % TURN_STEPS);
        }
        // A program that writes, or a clock with another beat, has its own frames.
        for pause in [TURN_STEP / 8, TURN_STEP / 2, TURN_STEP - TURN_STEP / 100] {
            let mut turning = new();
            for i in 1..50 {
                assert!(turning.due().unwrap() > start + pause * i);
                turning.at(start + pause * i);
            }
        }
        let mut turning = Turning { on: false, ..new() };
        assert_eq!((turning.at(start + TURN_STEP * 9), turning.due()), (0, None));
    }

    #[test]
    fn block_on_waits_for_the_wake_up() {
        assert_eq!(super::block_on(async { 1 }), 1);
        // Pending until another thread has set the value and woken it.
        let shared = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut spawned = false;
        let future = std::future::poll_fn(|cx| {
            if let Some(value) = *shared.lock().unwrap() {
                return std::task::Poll::Ready(value);
            }
            if !std::mem::replace(&mut spawned, true) {
                let (shared, waker) = (shared.clone(), cx.waker().clone());
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    *shared.lock().unwrap() = Some(2);
                    waker.wake();
                });
            }
            std::task::Poll::Pending
        });
        assert_eq!(super::block_on(future), 2);
    }

    #[test]
    fn strips_region_for_non_chinese_locales() {
        assert_eq!(normalize_font_locale("ja-JP"), "ja");
        assert_eq!(normalize_font_locale("ja_JP"), "ja");
        assert_eq!(normalize_font_locale("ko-KR"), "ko");
        assert_eq!(normalize_font_locale("en-US"), "en");
        assert_eq!(normalize_font_locale("ja"), "ja");
    }

    #[test]
    fn keeps_chinese_locales_intact() {
        assert_eq!(normalize_font_locale("zh-HK"), "zh-HK");
        assert_eq!(normalize_font_locale("zh-TW"), "zh-TW");
        assert_eq!(normalize_font_locale("zh-CN"), "zh-CN");
    }
}
