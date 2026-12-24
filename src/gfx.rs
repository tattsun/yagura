//! GPU rendering: rectangles and other plain shapes via a small wgpu pipeline,
//! text via `text`.

use std::collections::HashMap;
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

use crate::color::Palette;
use crate::diag;
use crate::error::{Result, chain};
use crate::text::{TextArea, TextBounds, TextRenderer};

const SHAPE_WGSL: &str = r#"
struct Globals {
    screen: vec2<f32>,
    _pad: vec2<f32>,
};
@group(0) @binding(0) var<uniform> globals: Globals;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    // In pixels, from the middle of the shape.
    @location(1) at: vec2<f32>,
    @location(2) @interpolate(flat) half: vec2<f32>,
    @location(3) @interpolate(flat) form: vec2<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) vi: u32,
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) form: vec2<f32>,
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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let radius = in.form.x;
    let kind = in.form.y;
    // Most of them by far: the background of characters.
    if kind == 0.0 && radius == 0.0 {
        return in.color;
    }
    var outside: f32;
    if kind == 1.0 {
        // A check mark, drawn with a pen in a square of 13 by 13.
        let unit = in.half.x / 6.5;
        let p = in.at / unit;
        let low = vec2(-1.5, 3.5);
        let pen = min(from_line(p, vec2(-4.5, 0.5), low), from_line(p, low, vec2(4.5, -3.5)));
        outside = (pen - 1.0) * unit;
    } else {
        outside = from_box(in.at, in.half, radius);
    }
    // A pixel that the edge goes through is covered in part.
    return vec4(in.color.rgb, in.color.a * clamp(0.5 - outside, 0.0, 1.0));
}
"#;

/// One shape to draw: x, y, width and height in pixels, the colour with its
/// opacity, the radius of the corners, and what it is (see the shader).
type Shape = [f32; 10];

const SHAPE_LAYOUT: wgpu::VertexBufferLayout = wgpu::VertexBufferLayout {
    array_stride: size_of::<Shape>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2],
};

fn shape(x: f32, y: f32, w: f32, h: f32, color: [u8; 3], radius: f32, kind: f32) -> Shape {
    let [r, g, b] = color.map(srgb_to_linear);
    [x, y, w, h, r, g, b, 1.0, radius, kind]
}

fn rect(x: f32, y: f32, w: f32, h: f32, color: [u8; 3]) -> Shape {
    shape(x, y, w, h, color, 0.0, 0.0)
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BadgeState {
    Idle,
    Working,
    NeedsInput,
    Done,
}

pub struct TabLabel {
    pub title: String,
    pub active: bool,
    pub state: BadgeState,
}

/// One row of the sidebar: a project group header, a tab entry, or the
/// new-tab button pinned under the list.
pub enum BarRow {
    Header(String),
    Tab(TabLabel),
    NewTab(String),
}

/// The mark of a state, in the middle of a character cell at `left` and `top`.
/// It is a shape and not a character, because fonts disagree on the size of `●`
/// and `✓`, and many lack them.
fn mark(state: BadgeState, palette: &Palette, left: f32, top: f32, cell: (f32, f32)) -> Option<Shape> {
    let (color, size, kind) = match state {
        BadgeState::Idle => return None,
        BadgeState::Working => (palette.ansi[4], 0.5, 0.0),
        BadgeState::NeedsInput => (palette.ansi[3], 0.5, 0.0),
        BadgeState::Done => (palette.ansi[2], 0.7, 1.0),
    };
    let size = (cell.1 * size).round();
    let x = (left + (cell.0 - size) / 2.0).round();
    let y = (top + (cell.1 - size) / 2.0).round();
    Some(shape(x, y, size, size, color, size / 2.0, kind))
}

/// The fuzzy tab switcher popup: a query line plus the matching tabs
/// (`active` marks the highlighted row).
pub struct SwitcherView {
    pub query: String,
    pub rows: Vec<TabLabel>,
}

pub struct ConfirmView {
    pub message: String,
    /// The buttons, left and right.
    pub cancel: &'static str,
    pub close: &'static str,
}

/// What is wrong with the settings file: a strip below the panes, which give up
/// the room for it, so it does not cover what a program shows. While the search
/// bar is open, the strip is above it and the two cover as much as the bar alone.
pub struct NoticeView {
    pub lines: Vec<String>,
    /// The file is not in use because of it.
    pub severe: bool,
}

/// One pane's renderable content, positioned in window pixels.
pub struct PaneView {
    /// Top-left pixel of this pane's content area.
    pub origin: (f32, f32),
    /// Pixel size of the pane (text is clipped to it).
    pub size: (f32, f32),
    pub cells: Vec<CellDraw>,
    /// Cursor position in pane cells (col, row); None when hidden or the
    /// pane is not focused.
    pub cursor: Option<(usize, usize)>,
    /// The focused pane of the tab (gets the cursor, border, preedit).
    pub active: bool,
    /// Pane-level agent state, badged at the pane's top-right corner.
    pub state: BadgeState,
    /// The key that selects it, large, while the user is asked for one.
    pub number: Option<char>,
}

pub struct Snapshot {
    /// Visible panes of the active tab.
    pub panes: Vec<PaneView>,
    /// Divider bars between panes, as pixel rects (x, y, w, h).
    pub dividers: Vec<[f32; 4]>,
    pub preedit: Option<String>,
    pub tabs: Vec<TabLabel>,
    pub palette: Palette,
    /// Text for the bar at the bottom: what is searched for, or the new name
    /// of a tab.
    pub search: Option<String>,
    /// When Some, the tab list renders as a grouped sidebar instead of the
    /// top tab bar, and `tabs` is ignored.
    pub sidebar: Option<Vec<BarRow>>,
    /// Keybinding hint lines pinned to the bottom of the sidebar.
    pub cheatsheet: Option<Vec<&'static str>>,
    pub notice: Option<NoticeView>,
    /// When Some, the tab switcher popup is drawn over the content.
    /// Label of the new-tab button at the end of the top tab bar. Unused in
    /// sidebar mode, where the button is a `BarRow` instead.
    pub new_tab: Option<String>,
    pub switcher: Option<SwitcherView>,
    /// Modal close confirmation shared by all supported platforms.
    pub confirm: Option<ConfirmView>,
}

/// How much larger than the terminal's text the numbers of the panes are.
const LARGE: f32 = 3.0;

/// Inner padding of popup panels (physical px).
pub const OVERLAY_PAD: f32 = 6.0;

#[derive(PartialEq, Eq, Hash)]
struct CellKey {
    ch: char,
    bold: bool,
    italic: bool,
}

fn srgb_to_linear(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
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

    font_system: FontSystem,
    swash_cache: SwashCache,
    cell_buffers: HashMap<CellKey, Buffer>,
    title_buffers: HashMap<String, Buffer>,
    /// The key hints as laid out for `hints_for`: their lines, the width and
    /// the most height they may take. Each with its top edge, from 0.
    hints: Vec<(Buffer, f32)>,
    hints_for: (Vec<&'static str>, f32, f32),
    /// As of the last frame, for clicks: where the rows of the sidebar end,
    /// and the height of the question in the close dialog.
    sidebar_bottom: f32,
    confirm_text_h: f32,

    pub cell_w: f32,
    pub cell_h: f32,
    /// Height of the tab bar; terminal content starts below it.
    pub bar_h: f32,
    /// Sidebar width in physical px (user-resizable by dragging its edge).
    sidebar_px: f32,
    font_px: f32,
    font_family: String,
    /// Window scale factor the metrics above were computed for.
    scale: f32,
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

        // Font setup: measure the cell box from the monospace font.
        let mut font_system = new_font_system();
        let font_px = (font_pt * scale).round();
        let cell_h = (font_px * 1.35).round();
        let cell_w = measure_cell_w(&mut font_system, font_family, font_px, cell_h);

        let debug_lose_after = std::env::var("YAGURA_DEBUG_LOSE_GPU")
            .ok()
            .and_then(|s| s.parse().ok())
            .map(Duration::from_secs);
        Ok(Self {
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
            font_system,
            swash_cache: SwashCache::new(),
            cell_buffers: HashMap::new(),
            title_buffers: HashMap::new(),
            hints: Vec::new(),
            hints_for: Default::default(),
            sidebar_bottom: 0.0,
            confirm_text_h: 0.0,
            cell_w,
            cell_h,
            bar_h: (cell_h * 1.5).round(),
            sidebar_px: (cell_w * 26.0).round(),
            font_px,
            font_family: font_family.to_string(),
            scale,
        })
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

    /// When a postponed GPU rebuild is due; the event loop should wake up and
    /// request a redraw then.
    pub fn rebuild_due(&self) -> Option<Instant> {
        self.rebuild_at
    }

    /// Width of one tab in the tab bar for the given tab count.
    pub fn tab_width(&self, tabs: usize, screen_w: f32) -> f32 {
        (screen_w / tabs.max(1) as f32).min(self.cell_w * 22.0)
    }

    /// Width of the new-tab button at the end of the top tab bar.
    pub fn new_tab_w(&self) -> f32 {
        (self.cell_w * 5.0).round()
    }

    /// Left edge of the new-tab button, or None when the tabs already fill
    /// the strip and there is no room for it.
    pub fn new_tab_x(&self, tabs: usize, screen_w: f32) -> Option<f32> {
        let x = tabs as f32 * self.tab_width(tabs, screen_w);
        (x + self.new_tab_w() <= screen_w).then_some(x)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The language the OS is in, as a locale without its region ("ja").
    pub fn os_locale(&self) -> &str {
        self.font_system.locale()
    }

    pub fn sidebar_w(&self) -> f32 {
        self.sidebar_px
    }

    pub fn set_sidebar_w(&mut self, w: f32) {
        self.sidebar_px = w.clamp(self.cell_w * 10.0, self.cell_w * 60.0).round();
    }

    /// The width the sidebar has when nobody has set one.
    pub fn automatic_sidebar_w(&self) -> f32 {
        (self.cell_w * 26.0).round()
    }

    /// Height of a notice of so many lines; 0 when there is nothing to tell, or
    /// no room to tell it and still use the terminal.
    pub fn notice_h(&self, lines: usize) -> f32 {
        let h = lines as f32 * self.cheat_line_h() + OVERLAY_PAD * 2.0;
        if lines > 0 && self.height as f32 >= h + self.bar_h + self.cell_h * 8.0 { h } else { 0.0 }
    }

    /// Width of the button at the right end of the notice that closes it.
    fn notice_close_w(&self) -> f32 {
        (self.cell_w * 4.0).round()
    }

    /// Whether a click closes the notice, which moves up while `searching`.
    pub fn notice_close_at(
        &self,
        lines: usize,
        sidebar: bool,
        searching: bool,
        x: f64,
        y: f64,
    ) -> bool {
        let h = self.notice_h(lines);
        let top = self.search_top(searching) - h;
        let left = (self.width as f32 - self.notice_close_w()).max(self.content_origin(sidebar).0);
        h > 0.0
            && x >= left as f64
            && y >= top as f64
            && y < (top + OVERLAY_PAD * 2.0 + self.cheat_line_h()) as f64
    }

    /// Where the search bar begins, or the window ends when there is none. It
    /// covers the panes, but what has its place at the bottom moves up.
    fn search_top(&self, searching: bool) -> f32 {
        self.height as f32 - if searching { self.bar_h } else { 0.0 }
    }

    /// Height of one sidebar row.
    pub fn row_h(&self) -> f32 {
        (self.cell_h * 1.4).round()
    }

    /// Height of one cheatsheet line at the sidebar bottom.
    fn cheat_line_h(&self) -> f32 {
        (self.cell_h * 1.2).round()
    }

    /// Where the rows of the sidebar end and the cheatsheet begins.
    pub fn sidebar_bottom(&self) -> f32 {
        self.sidebar_bottom
    }

    /// How many rows fit into that popup.
    pub fn switcher_room(&self) -> usize {
        let room = self.height as f32 - self.cell_h * 2.0 - OVERLAY_PAD * 2.0;
        ((room / self.row_h()) as usize).saturating_sub(1).max(1)
    }

    /// Panel rect (x, y, w, h) of the tab switcher popup for `rows` result
    /// rows. The panel holds a query line plus the rows, with OVERLAY_PAD of
    /// inner padding.
    pub fn switcher_rect(&self, rows: usize) -> (f32, f32, f32, f32) {
        let screen_w = self.width as f32;
        let w = (screen_w * 0.55)
            .clamp(self.cell_w * 24.0, self.cell_w * 64.0)
            .min(screen_w - self.cell_w * 2.0)
            .round();
        let h = self.row_h() * (rows as f32 + 1.0) + OVERLAY_PAD * 2.0;
        let x = ((screen_w - w) / 2.0).round();
        let y = self.cell_h.round();
        (x, y, w, h)
    }

    pub fn confirm_rect(&self) -> (f32, f32, f32, f32) {
        let screen_w = self.width as f32;
        let screen_h = self.height as f32;
        let w = (screen_w * 0.65)
            .clamp(self.cell_w * 32.0, self.cell_w * 72.0)
            .min(screen_w - self.cell_w * 2.0)
            .round();
        let h = self.confirm_text_h + self.row_h() + OVERLAY_PAD * 2.0;
        let x = ((screen_w - w) / 2.0).round();
        let y = ((screen_h - h) / 2.0).round();
        (x, y, w, h)
    }

    /// A click in the dialog's bottom row chooses cancel (left) or close (right).
    pub fn confirm_action_at(&self, x: f64, y: f64) -> Option<bool> {
        let (px, py, pw, ph) = self.confirm_rect();
        let actions_top = py + OVERLAY_PAD + self.confirm_text_h;
        (x >= px as f64 && x < (px + pw) as f64 && y >= actions_top as f64 && y < (py + ph) as f64)
            .then_some(x >= (px + pw / 2.0) as f64)
    }

    /// Top-left pixel of the terminal content area.
    pub fn content_origin(&self, sidebar: bool) -> (f32, f32) {
        if sidebar {
            (self.sidebar_w(), 0.0)
        } else {
            (0.0, self.bar_h)
        }
    }

    /// Apply a font change: recompute cell metrics and drop shaped caches.
    /// The sidebar width is kept as-is (it may have been user-resized), which
    /// leaves it to the caller to follow the font.
    pub fn set_font(&mut self, family: &str, font_pt: f32, scale: f32) {
        self.font_family = family.to_string();
        self.scale = scale;
        self.font_px = (font_pt * scale).round();
        self.cell_h = (self.font_px * 1.35).round();
        self.cell_w = measure_cell_w(&mut self.font_system, family, self.font_px, self.cell_h);
        self.bar_h = (self.cell_h * 1.5).round();
        self.cell_buffers.clear();
        self.title_buffers.clear();
        self.hints_for = Default::default();
    }

    fn ensure_cell_buffer(&mut self, ch: char, bold: bool, italic: bool) {
        let key = CellKey { ch, bold, italic };
        if self.cell_buffers.contains_key(&key) {
            return;
        }
        let family = self.font_family.clone();
        let mut buf = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_px, self.cell_h),
        );
        buf.set_size(None, None);
        let mut attrs = Attrs::new().family(Family::Name(&family));
        if bold {
            attrs = attrs.weight(Weight::BOLD);
        }
        if italic {
            attrs = attrs.style(Style::Italic);
        }
        let mut utf8 = [0u8; 4];
        buf.set_text(ch.encode_utf8(&mut utf8), &attrs, Shaping::Advanced, None);
        buf.shape_until_scroll(&mut self.font_system, false);
        self.cell_buffers.insert(key, buf);
    }

    fn make_line_buffer(&mut self, text: &str) -> Buffer {
        self.make_buffer(text, None)
    }

    /// Wraps the text if it is wider than `width`.
    fn make_buffer(&mut self, text: &str, width: Option<f32>) -> Buffer {
        let mut buf = Buffer::new(
            &mut self.font_system,
            Metrics::new(self.font_px, self.cell_h),
        );
        self.fill_buffer(&mut buf, text, width);
        buf
    }

    fn make_large_buffer(&mut self, c: char) -> Buffer {
        let metrics = Metrics::new(self.font_px * LARGE, self.cell_h * LARGE);
        let mut buf = Buffer::new(&mut self.font_system, metrics);
        self.fill_buffer(&mut buf, c.encode_utf8(&mut [0; 4]), None);
        buf
    }

    fn fill_buffer(&mut self, buf: &mut Buffer, text: &str, width: Option<f32>) {
        let family = self.font_family.clone();
        buf.set_size(width, None);
        buf.set_text(
            text,
            &Attrs::new().family(Family::Name(&family)),
            Shaping::Advanced,
            None,
        );
        buf.shape_until_scroll(&mut self.font_system, false);
    }

    /// Lays the key hints out for a sidebar with room for text `width` wide,
    /// and returns their height. Hints that share a line but do not fit on it
    /// get one each, and one that is still too long is wrapped. The tabs are
    /// more important: hints that would go past `max_h` are left out.
    fn lay_out_hints(&mut self, lines: &[&'static str], width: f32, max_h: f32) -> f32 {
        let line_h = self.cheat_line_h();
        let height = |buf: &Buffer, cell_h: f32| {
            line_h + buf.layout_runs().count().saturating_sub(1) as f32 * cell_h
        };
        let wanted = (lines.to_vec(), width, max_h);
        if self.hints_for != wanted {
            self.hints_for = wanted;
            self.hints.clear();
            let mut top = 0.0;
            'lines: for line in lines {
                let whole = self.make_buffer(line, Some(width));
                let buffers = if whole.layout_runs().count() > 1 {
                    let hints = line.split("  ").map(str::trim);
                    hints.map(|hint| self.make_buffer(hint, Some(width))).collect()
                } else {
                    vec![whole]
                };
                for buf in buffers {
                    let h = height(&buf, self.cell_h);
                    if top + h > max_h {
                        break 'lines;
                    }
                    self.hints.push((buf, top));
                    top += h;
                }
            }
        }
        self.hints.last().map_or(0.0, |(buf, top)| top + height(buf, self.cell_h))
    }

    /// Draw one frame. Returns true if it was presented, false if it was
    /// skipped (surface unavailable, GPU being rebuilt, or an error, which is
    /// logged here).
    pub fn render(&mut self, snap: &Snapshot) -> bool {
        match self.draw(snap) {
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

    fn draw(&mut self, snap: &Snapshot) -> Result<bool> {
        let Some(frame) = self.acquire_frame()? else {
            return Ok(false);
        };
        let screen_w = self.width as f32;
        let screen_h = self.height as f32;

        // Background rects: cell backgrounds, then cursor, then preedit backdrop.
        let mut shapes: Vec<Shape> = Vec::new();
        let push_rect = |shapes: &mut Vec<Shape>, x, y, w, h, c| shapes.push(rect(x, y, w, h, c));
        // Space reserved at the sidebar bottom for the keybinding cheatsheet.
        let title_pad = (self.cell_w * 0.8).round();
        let sidebar_bottom = match (&snap.sidebar, &snap.cheatsheet) {
            (Some(_), Some(lines)) if !lines.is_empty() => {
                let width = self.sidebar_w() - title_pad * 1.1;
                let h = self.lay_out_hints(lines, width, screen_h / 2.0);
                self.search_top(snap.search.is_some()) - (h + OVERLAY_PAD * 2.0)
            }
            _ => screen_h,
        };
        self.sidebar_bottom = sidebar_bottom;

        // Tab list backdrop: grouped sidebar, or the top tab bar where the
        // active tab gets the content background color so it reads as
        // connected to the terminal below it.
        let tab_w = self.tab_width(snap.tabs.len(), screen_w);
        if let Some(rows) = &snap.sidebar {
            let sw = self.sidebar_w();
            let row_h = self.row_h();
            push_rect(
                &mut shapes,
                0.0,
                0.0,
                sw,
                screen_h,
                snap.palette.tab_bar_bg,
            );
            for (i, row) in rows.iter().enumerate() {
                if let BarRow::Tab(label) = row {
                    if label.active {
                        push_rect(
                            &mut shapes,
                            0.0,
                            i as f32 * row_h,
                            sw,
                            row_h,
                            snap.palette.bg,
                        );
                    }
                }
            }
            if sidebar_bottom < screen_h {
                push_rect(
                    &mut shapes,
                    0.0,
                    sidebar_bottom,
                    sw,
                    screen_h - sidebar_bottom,
                    snap.palette.tab_bar_bg,
                );
                push_rect(
                    &mut shapes,
                    0.0,
                    sidebar_bottom,
                    sw,
                    1.0,
                    snap.palette.ansi[8],
                );
            }
        } else {
            push_rect(
                &mut shapes,
                0.0,
                0.0,
                screen_w,
                self.bar_h,
                snap.palette.tab_bar_bg,
            );
            for (i, tab) in snap.tabs.iter().enumerate() {
                if tab.active {
                    push_rect(
                        &mut shapes,
                        i as f32 * tab_w,
                        0.0,
                        tab_w,
                        self.bar_h,
                        snap.palette.bg,
                    );
                }
            }
        }

        // Text buffers for the new-tab button, in whichever bar holds it.
        if let Some(label) = &snap.new_tab {
            if !self.title_buffers.contains_key(label) {
                let buf = self.make_line_buffer(label);
                self.title_buffers.insert(label.clone(), buf);
            }
        }

        for pane in &snap.panes {
            let (px, py) = pane.origin;
            for cell in &pane.cells {
                if let Some(bg) = cell.bg {
                    push_rect(
                        &mut shapes,
                        px + cell.col as f32 * self.cell_w,
                        py + cell.row as f32 * self.cell_h,
                        self.cell_w,
                        self.cell_h,
                        bg,
                    );
                }
            }
            if let Some((col, row)) = pane.cursor {
                push_rect(
                    &mut shapes,
                    px + col as f32 * self.cell_w,
                    py + row as f32 * self.cell_h,
                    self.cell_w,
                    self.cell_h,
                    snap.palette.cursor,
                );
            }
        }
        for d in &snap.dividers {
            push_rect(&mut shapes, d[0], d[1], d[2], d[3], snap.palette.ansi[8]);
        }
        // Focused-pane border, only worth drawing in a split view.
        if snap.panes.len() > 1 {
            if let Some(p) = snap.panes.iter().find(|p| p.active) {
                let (px, py) = p.origin;
                let (pw, ph) = p.size;
                let c = snap.palette.cursor;
                push_rect(&mut shapes, px, py, pw, 1.0, c);
                push_rect(&mut shapes, px, py + ph - 1.0, pw, 1.0, c);
                push_rect(&mut shapes, px, py, 1.0, ph, c);
                push_rect(&mut shapes, px + pw - 1.0, py, 1.0, ph, c);
            }
        }

        // Preedit: anchored at the focused pane's cursor; shape it first so
        // we know how wide its backdrop must be.
        let preedit_anchor = snap
            .panes
            .iter()
            .find(|p| p.active)
            .and_then(|p| p.cursor.map(|c| (p.origin, c)));
        let preedit_buf = snap
            .preedit
            .as_deref()
            .map(|text| self.make_line_buffer(text));
        if let (Some(buf), Some(((px, py), (col, row)))) = (preedit_buf.as_ref(), preedit_anchor) {
            let width = buf
                .layout_runs()
                .next()
                .and_then(|run| run.glyphs.last().map(|g| g.x + g.w))
                .unwrap_or(0.0);
            push_rect(
                &mut shapes,
                px + col as f32 * self.cell_w,
                py + row as f32 * self.cell_h,
                width.max(self.cell_w),
                self.cell_h,
                snap.palette.preedit_bg,
            );
        }

        // The notice sits on the bottom edge next to the sidebar, in the look of
        // the cheatsheet there.
        let notice_h = self.notice_h(snap.notice.as_ref().map_or(0, |notice| notice.lines.len()));
        let notice_left = self.content_origin(snap.sidebar.is_some()).0;
        let notice_top = self.search_top(snap.search.is_some()) - notice_h;
        let notice_text_left = notice_left + (self.cell_w * 2.5).round();
        let notice_close_left = screen_w - self.notice_close_w();
        let mut notice_bufs = Vec::new();
        if let Some(notice) = snap.notice.as_ref().filter(|_| notice_h > 0.0) {
            let w = (screen_w - notice_left).max(0.0);
            push_rect(&mut shapes, notice_left, notice_top, w, notice_h, snap.palette.tab_bar_bg);
            push_rect(&mut shapes, notice_left, notice_top, w, 1.0, snap.palette.ansi[8]);
            for line in &notice.lines {
                let mut buf = self.make_line_buffer(line);
                buf.set_wrap(Wrap::None);
                buf.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
                buf.set_size(Some(notice_close_left - notice_text_left), None);
                buf.shape_until_scroll(&mut self.font_system, false);
                notice_bufs.push(buf);
            }
            self.ensure_cell_buffer('!', true, false);
            self.ensure_cell_buffer('×', false, false);
        }

        // Overlay rects draw after the terminal text so popups cover it.
        let mut overlay: Vec<Shape> = Vec::new();
        // Pane state badges at each pane's top-right corner — only in a split
        // view (the tab badge covers the single-pane case) and only while no
        // popup could sit on top of them.
        let pane_badges = snap.panes.len() > 1 && snap.switcher.is_none() && snap.confirm.is_none();
        if pane_badges {
            for p in &snap.panes {
                if p.state != BadgeState::Idle {
                    let w = (self.cell_w * 2.2).round();
                    push_rect(
                        &mut overlay,
                        p.origin.0 + p.size.0 - w,
                        p.origin.1,
                        w,
                        self.cell_h,
                        snap.palette.tab_bar_bg,
                    );
                }
            }
        }
        // The numbers of the panes, each on a plate in the middle of its pane.
        let mut numbers: Vec<(Buffer, f32, f32, [u8; 3])> = Vec::new();
        for p in &snap.panes {
            let Some(number) = p.number else { continue };
            let (w, h) = (self.cell_w * (LARGE + 2.0), self.cell_h * LARGE);
            let x = (p.origin.0 + (p.size.0 - w) / 2.0).round();
            let y = (p.origin.1 + (p.size.1 - h) / 2.0).round();
            push_rect(&mut overlay, x, y, w, h, snap.palette.tab_bar_bg);
            // tmux: red for the one that has the focus, blue for the others.
            let color = snap.palette.ansi[if p.active { 1 } else { 4 }];
            numbers.push((self.make_large_buffer(number), x + self.cell_w, y, color));
        }
        let search_buf = snap
            .search
            .as_deref()
            .map(|text| self.make_line_buffer(text));
        if search_buf.is_some() {
            push_rect(
                &mut overlay,
                0.0,
                screen_h - self.bar_h,
                screen_w,
                self.bar_h,
                snap.palette.tab_bar_bg,
            );
        }
        let switcher_buf = snap
            .switcher
            .as_ref()
            .map(|sw| self.make_line_buffer(&sw.query));
        if let Some(sw) = &snap.switcher {
            let (px, py, pw, ph) = self.switcher_rect(sw.rows.len());
            let row_h = self.row_h();
            push_rect(
                &mut overlay,
                px - 1.0,
                py - 1.0,
                pw + 2.0,
                ph + 2.0,
                snap.palette.ansi[8],
            );
            push_rect(&mut overlay, px, py, pw, ph, snap.palette.tab_bar_bg);
            for (k, row) in sw.rows.iter().enumerate() {
                if row.active {
                    push_rect(
                        &mut overlay,
                        px,
                        py + OVERLAY_PAD + row_h * (k as f32 + 1.0),
                        pw,
                        row_h,
                        snap.palette.selection_bg,
                    );
                }
            }
        }
        let confirm_buffers = snap.confirm.as_ref().map(|confirm| {
            let row_h = self.row_h();
            let width = self.confirm_rect().2 - title_pad * 1.5;
            let message = self.make_buffer(&confirm.message, Some(width));
            let more = message.layout_runs().count().saturating_sub(1) as f32;
            // The buttons stay on screen, however long the message is.
            let room = screen_h - row_h - OVERLAY_PAD * 2.0;
            self.confirm_text_h = (row_h + more * self.cell_h).min(room).max(row_h);
            (
                message,
                self.make_line_buffer(confirm.cancel),
                self.make_line_buffer(confirm.close),
            )
        });
        if snap.confirm.is_some() {
            let (px, py, pw, ph) = self.confirm_rect();
            let row_h = self.row_h();
            push_rect(
                &mut overlay,
                px - 1.0,
                py - 1.0,
                pw + 2.0,
                ph + 2.0,
                snap.palette.ansi[8],
            );
            push_rect(&mut overlay, px, py, pw, ph, snap.palette.tab_bar_bg);
            push_rect(
                &mut overlay,
                px + pw / 2.0,
                py + OVERLAY_PAD + self.confirm_text_h,
                pw / 2.0,
                row_h,
                snap.palette.selection_bg,
            );
        }

        // Text: one cached shaped buffer per unique (char, bold, italic).
        for pane in &snap.panes {
            for cell in &pane.cells {
                if cell.ch != ' ' {
                    self.ensure_cell_buffer(cell.ch, cell.bold, cell.italic);
                }
            }
        }
        if self.title_buffers.len() > 256 {
            self.title_buffers.clear();
        }
        for tab in &snap.tabs {
            if !self.title_buffers.contains_key(&tab.title) {
                let buf = self.make_line_buffer(&tab.title);
                self.title_buffers.insert(tab.title.clone(), buf);
            }
        }
        if let Some(rows) = &snap.sidebar {
            let texts: Vec<String> = rows
                .iter()
                .map(|row| match row {
                    BarRow::Header(text) | BarRow::NewTab(text) => text.clone(),
                    BarRow::Tab(label) => label.title.clone(),
                })
                .collect();
            for text in texts {
                if !self.title_buffers.contains_key(&text) {
                    let buf = self.make_line_buffer(&text);
                    self.title_buffers.insert(text, buf);
                }
            }
        }
        if let Some(sw) = &snap.switcher {
            let texts: Vec<String> = sw.rows.iter().map(|r| r.title.clone()).collect();
            for text in texts {
                if !self.title_buffers.contains_key(&text) {
                    let buf = self.make_line_buffer(&text);
                    self.title_buffers.insert(text, buf);
                }
            }
        }

        let bounds = TextBounds {
            left: 0,
            top: 0,
            right: self.width as i32,
            bottom: self.height as i32,
        };
        let cell_count: usize = snap.panes.iter().map(|p| p.cells.len()).sum();
        let mut areas: Vec<TextArea> = Vec::with_capacity(cell_count + snap.tabs.len() + 8);
        let title_top = ((self.bar_h - self.cell_h) / 2.0).round();
        let cell = (self.cell_w, self.cell_h);
        if let Some(rows) = &snap.sidebar {
            let sw = self.sidebar_w();
            let row_h = self.row_h();
            for (i, row) in rows.iter().enumerate() {
                let y = i as f32 * row_h;
                // Rows never overlap the cheatsheet pinned at the bottom.
                if y + row_h > sidebar_bottom {
                    break;
                }
                let text_top = (y + (row_h - self.cell_h) / 2.0).round();
                let row_bounds = TextBounds {
                    left: 0,
                    top: y as i32,
                    right: (sw - title_pad * 0.5) as i32,
                    bottom: (y + row_h) as i32,
                };
                match row {
                    BarRow::Header(text) | BarRow::NewTab(text) => {
                        let buf = self.title_buffers.get(text).unwrap();
                        let (fg, right) = match row {
                            // Just fits the narrowest sidebar, up to its edge.
                            BarRow::NewTab(_) => (snap.palette.fg, sw as i32),
                            _ => (snap.palette.tab_inactive_fg, row_bounds.right),
                        };
                        areas.push(TextArea {
                            buffer: buf,
                            left: title_pad * 0.6,
                            top: text_top,
                            bounds: TextBounds { right, ..row_bounds },
                            color: fg,
                        });
                    }
                    BarRow::Tab(label) => {
                        let mut text_left = title_pad + self.cell_w * 0.8;
                        shapes.extend(mark(label.state, &snap.palette, text_left, text_top, cell));
                        text_left += self.cell_w * 1.6;
                        let buf = self.title_buffers.get(&label.title).unwrap();
                        let fg = if label.active {
                            snap.palette.fg
                        } else {
                            snap.palette.tab_inactive_fg
                        };
                        areas.push(TextArea {
                            buffer: buf,
                            left: text_left,
                            top: text_top,
                            bounds: row_bounds,
                            color: fg,
                        });
                    }
                }
            }
        } else {
            for (i, tab) in snap.tabs.iter().enumerate() {
                let x = i as f32 * tab_w;
                let tab_bounds = TextBounds {
                    left: x as i32,
                    top: 0,
                    right: (x + tab_w - title_pad) as i32,
                    bottom: self.bar_h as i32,
                };
                let mut text_left = x + title_pad;
                if let Some(mark) = mark(tab.state, &snap.palette, text_left, title_top, cell) {
                    // Many tabs leave no room for it.
                    if text_left + self.cell_w <= tab_bounds.right as f32 {
                        shapes.push(mark);
                    }
                    text_left += self.cell_w * 1.6;
                }
                let buf = self.title_buffers.get(&tab.title).unwrap();
                let fg = if tab.active {
                    snap.palette.fg
                } else {
                    snap.palette.tab_inactive_fg
                };
                areas.push(TextArea {
                    buffer: buf,
                    left: text_left,
                    top: title_top,
                    bounds: tab_bounds,
                    color: fg,
                });
            }
            // The new-tab button sits right after the last tab, when the
            // strip has not already filled the window.
            if let Some((label, x)) = snap
                .new_tab
                .as_ref()
                .zip(self.new_tab_x(snap.tabs.len(), screen_w))
            {
                let fg = snap.palette.tab_inactive_fg;
                areas.push(TextArea {
                    buffer: self.title_buffers.get(label).unwrap(),
                    left: x + (self.cell_w * 0.8).round(),
                    top: title_top,
                    bounds: TextBounds {
                        left: x as i32,
                        top: 0,
                        right: (x + self.new_tab_w()) as i32,
                        bottom: self.bar_h as i32,
                    },
                    color: fg,
                });
            }
        }
        for pane in &snap.panes {
            let (px, py) = pane.origin;
            let pane_bounds = TextBounds {
                left: px as i32,
                top: py as i32,
                right: (px + pane.size.0) as i32,
                // The notice is over the last rows while it makes way for the
                // search bar.
                bottom: (py + pane.size.1).min(notice_top) as i32,
            };
            for cell in &pane.cells {
                if cell.ch == ' ' {
                    continue;
                }
                let key = CellKey {
                    ch: cell.ch,
                    bold: cell.bold,
                    italic: cell.italic,
                };
                let buf = self.cell_buffers.get(&key).unwrap();
                areas.push(TextArea {
                    buffer: buf,
                    left: px + cell.col as f32 * self.cell_w,
                    top: py + cell.row as f32 * self.cell_h,
                    bounds: pane_bounds,
                    color: cell.fg,
                });
            }
        }
        if let (Some(buf), Some(((px, py), (col, row)))) = (preedit_buf.as_ref(), preedit_anchor) {
            areas.push(TextArea {
                buffer: buf,
                left: px + col as f32 * self.cell_w,
                top: py + row as f32 * self.cell_h,
                bounds,
                color: snap.palette.fg,
            });
        }
        if let (Some(_), Some(_)) = (&snap.sidebar, &snap.cheatsheet) {
            let sw = self.sidebar_w();
            let fg = snap.palette.tab_inactive_fg;
            for (buf, top) in &self.hints {
                let top = sidebar_bottom + OVERLAY_PAD + top;
                areas.push(TextArea {
                    buffer: buf,
                    left: title_pad * 0.6,
                    top: (top + (self.cheat_line_h() - self.cell_h) / 2.0).round(),
                    bounds: TextBounds {
                        left: 0,
                        top: sidebar_bottom as i32,
                        right: (sw - title_pad * 0.5) as i32,
                        bottom: screen_h as i32,
                    },
                    color: fg,
                });
            }
        }
        if let Some(notice) = snap.notice.as_ref().filter(|_| notice_h > 0.0) {
            let first_top = notice_top + OVERLAY_PAD + (self.cheat_line_h() - self.cell_h) / 2.0;
            let line_top = |k: usize| (first_top + k as f32 * self.cheat_line_h()).round();
            let color = snap.palette.ansi[if notice.severe { 1 } else { 3 }];
            for (ch, bold, left, color) in [
                ('!', true, notice_left + self.cell_w, color),
                ('×', false, notice_close_left + (self.cell_w * 1.5).round(), snap.palette.fg),
            ] {
                if let Some(buffer) = self.cell_buffers.get(&CellKey { ch, bold, italic: false }) {
                    areas.push(TextArea { buffer, left, top: line_top(0), bounds, color });
                }
            }
            for (k, buffer) in notice_bufs.iter().enumerate() {
                areas.push(TextArea {
                    buffer,
                    left: notice_text_left,
                    top: line_top(k),
                    bounds: TextBounds { right: notice_close_left as i32, ..bounds },
                    color: snap.palette.fg,
                });
            }
        }
        let mut overlay_areas: Vec<TextArea> = Vec::new();
        if pane_badges {
            for p in &snap.panes {
                let left = p.origin.0 + p.size.0 - (self.cell_w * 1.6).round();
                overlay.extend(mark(p.state, &snap.palette, left, p.origin.1, cell));
            }
        }
        for (buffer, left, top, color) in &numbers {
            overlay_areas.push(TextArea { buffer, left: *left, top: *top, bounds, color: *color });
        }
        if let Some(buf) = search_buf.as_ref() {
            overlay_areas.push(TextArea {
                buffer: buf,
                left: title_pad,
                top: screen_h - self.bar_h + title_top,
                bounds,
                color: snap.palette.fg,
            });
        }
        if let Some(sw) = &snap.switcher {
            let (px, py, pw, _ph) = self.switcher_rect(sw.rows.len());
            let row_h = self.row_h();
            let text_pad = (self.cell_w * 0.8).round();
            let panel_bounds = |top: f32| TextBounds {
                left: px as i32,
                top: top as i32,
                right: (px + pw - text_pad * 0.5) as i32,
                bottom: (top + row_h) as i32,
            };
            let query_top = (py + OVERLAY_PAD + (row_h - self.cell_h) / 2.0).round();
            overlay_areas.push(TextArea {
                buffer: switcher_buf.as_ref().unwrap(),
                left: px + text_pad,
                top: query_top,
                bounds: panel_bounds(py + OVERLAY_PAD),
                color: snap.palette.fg,
            });
            for (k, row) in sw.rows.iter().enumerate() {
                let y = py + OVERLAY_PAD + row_h * (k as f32 + 1.0);
                let text_top = (y + (row_h - self.cell_h) / 2.0).round();
                let mut text_left = px + text_pad + self.cell_w * 0.4;
                overlay.extend(mark(row.state, &snap.palette, text_left, text_top, cell));
                text_left += self.cell_w * 1.6;
                let buf = self.title_buffers.get(&row.title).unwrap();
                let fg = if row.active {
                    snap.palette.fg
                } else {
                    snap.palette.tab_inactive_fg
                };
                overlay_areas.push(TextArea {
                    buffer: buf,
                    left: text_left,
                    top: text_top,
                    bounds: panel_bounds(y),
                    color: fg,
                });
            }
        }
        if let Some((message, cancel, close)) = confirm_buffers.as_ref() {
            let (px, py, pw, _) = self.confirm_rect();
            let text_h = self.confirm_text_h;
            let (row_h, half) = (self.row_h(), pw / 2.0);
            for (buffer, x, y, w, h) in [
                (message, px, py + OVERLAY_PAD, pw, text_h),
                (cancel, px, py + OVERLAY_PAD + text_h, half, row_h),
                (close, px + half, py + OVERLAY_PAD + text_h, half, row_h),
            ] {
                overlay_areas.push(TextArea {
                    buffer,
                    left: x + title_pad,
                    top: (y + (row_h - self.cell_h) / 2.0).round(),
                    bounds: TextBounds {
                        left: x as i32,
                        top: y as i32,
                        right: (x + w - title_pad * 0.5) as i32,
                        bottom: (y + h) as i32,
                    },
                    color: snap.palette.fg,
                });
            }
        }

        let base_shapes = shapes.len() as u32;
        shapes.extend_from_slice(&overlay);
        let all_shapes = shapes.len() as u32;

        let gpu = self.gpu.as_mut().expect("acquire_frame returned a frame");
        gpu.queue.write_buffer(
            &gpu.globals_buf,
            0,
            bytemuck::cast_slice(&[screen_w, screen_h, 0.0, 0.0]),
        );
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
            &mut self.font_system,
            &mut self.swash_cache,
            &[&areas, &overlay_areas],
        )?;

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let clear = wgpu::Color {
                r: srgb_to_linear(snap.palette.bg[0]) as f64,
                g: srgb_to_linear(snap.palette.bg[1]) as f64,
                b: srgb_to_linear(snap.palette.bg[2]) as f64,
                a: 1.0,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &gpu.globals_bind, &[]);
            if base_shapes > 0 {
                pass.set_pipeline(&gpu.shape_pipeline);
                pass.set_vertex_buffer(0, gpu.shape_buf.slice(..));
                pass.draw(0..6, 0..base_shapes);
            }
            gpu.text.render(&mut pass, 0);
            if all_shapes > base_shapes {
                pass.set_pipeline(&gpu.shape_pipeline);
                pass.set_vertex_buffer(0, gpu.shape_buf.slice(..));
                pass.draw(0..6, base_shapes..all_shapes);
            }
            gpu.text.render(&mut pass, 1);
        }
        gpu.queue.submit(Some(encoder.finish()));
        gpu.queue.present(frame);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_font_locale;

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
