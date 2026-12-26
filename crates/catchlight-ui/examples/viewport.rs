//! A viewport between side panels, filled by a thread that renders plain
//! animated wgpu content, with a handle drawn above it that follows a drag
//! and the library's overlays opening over it: a menu, a popover, a dialog,
//! a toast, a tooltip and a drag preview. Scrolling over the viewport
//! resizes the handle.
//! Every few seconds the renderer logs its present intervals.
//!
//! The renderer can also hold its picture still and present only when the
//! viewport asks for it (View > Present on demand, or ctrl-p), as an app
//! that draws on demand does.
//!
//! ```text
//! cargo run -p catchlight-ui --example viewport [menu|popover|dialog|toast|still]
//! ```
//!
//! The argument opens that overlay at the start, or starts still.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use catchlight_ui::gpui::{
    AppContext as _, Context, FocusHandle, InteractiveElement as _, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    Render, ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    point, px, rgb,
};
use catchlight_ui::viewport::{Acquired, Viewport, ViewportError, ViewportTarget};
use catchlight_ui::{
    Button, ButtonVariant, DropdownItem, DropdownMenu, Icon, IconButton, Label, Menu, MenuBar,
    MenuItem, Modal, Popover, TOKENS, Toast, column, row,
};

catchlight_ui::actions!(
    viewport_example,
    [ToggleViewport, OpenDialog, TogglePresenting]
);

/// How often the renderer draws, and how often it reports.
const RATE: u32 = 60;
const REPORT_EVERY: Duration = Duration::from_secs(3);

struct Example {
    viewport: Result<Viewport, SharedString>,
    /// The handle's top-left corner, from the viewport's.
    handle: Point<Pixels>,
    handle_size: f32,
    /// Where the pointer was when the handle last moved under a drag.
    dragged_from: Option<Point<Pixels>>,
    popover: bool,
    dialog: bool,
    toast: bool,
    last: SharedString,
    /// Whether the renderer presents only when the viewport asks it to.
    still: Arc<AtomicBool>,
    /// Holds the focus when nothing else does, so the menu's actions reach
    /// the example.
    focus: FocusHandle,
}

impl Example {
    fn new(opened: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let still = Arc::new(AtomicBool::new(opened == "still"));
        Self {
            focus,
            viewport: open(&still, window, cx),
            still,
            handle: point(px(160.0), px(40.0)),
            handle_size: 64.0,
            dragged_from: None,
            popover: opened == "popover",
            dialog: opened == "dialog",
            toast: opened == "toast",
            last: "nothing yet".into(),
        }
    }
}

/// A viewport in `window` with a renderer drawing into it. The renderer
/// stops once the viewport closes.
fn open(
    still: &Arc<AtomicBool>,
    window: &mut Window,
    cx: &mut Context<Example>,
) -> Result<Viewport, SharedString> {
    let viewport = Viewport::new(window, cx).map_err(|error| {
        eprintln!("viewport: {error}");
        SharedString::from(error.to_string())
    })?;
    let target = viewport.target();
    let still = Arc::clone(still);
    std::thread::spawn(move || {
        if let Err(error) = render(&target, &still) {
            eprintln!("viewport: renderer stopped: {error}");
        }
        eprintln!("viewport: renderer let go of the viewport");
    });
    Ok(viewport)
}

impl Render for Example {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centre = match &self.viewport {
            Ok(viewport) => viewport
                .element()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    let Some(from) = this.dragged_from else {
                        return;
                    };
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.handle += event.position - from;
                        this.dragged_from = Some(event.position);
                    } else {
                        this.dragged_from = None;
                    }
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, _| this.dragged_from = None),
                )
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    let scrolled = f32::from(event.delta.pixel_delta(px(16.0)).y);
                    this.handle_size = (this.handle_size + scrolled * 0.25).clamp(16.0, 160.0);
                    cx.notify();
                }))
                .child(
                    div()
                        .id("handle")
                        .absolute()
                        .left(self.handle.x)
                        .top(self.handle.y)
                        .size(px(self.handle_size))
                        .rounded(px(8.0))
                        .border_4()
                        .border_color(rgb(0x0000_ffff))
                        .bg(rgb(0x00ff_8000))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, _| {
                                this.dragged_from = Some(event.position);
                            }),
                        ),
                )
                .into_any_element(),
            Err(why) => div()
                .flex_1()
                .p_4()
                .child(Label::new(format!("No viewport: {why}")))
                .into_any_element(),
        };

        let menu = DropdownMenu::new("menu", "Add")
            .item(
                DropdownItem::new("A menu over the viewport")
                    .icon(Icon::Plus)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.last = "menu item".into();
                        cx.notify();
                    })),
            )
            .separator()
            .item(
                DropdownItem::new("Undo")
                    .icon(Icon::Undo)
                    .shortcut("secondary-z"),
            );
        let popover = Popover::new("popover", self.popover)
            .trigger(
                Button::new("open-popover", "Open popover").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.popover = !this.popover;
                        cx.notify();
                    },
                )),
            )
            .on_dismiss(cx.listener(|this, _, _, cx| {
                this.popover = false;
                cx.notify();
            }))
            .child(
                column()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .child(Label::new("A popover over the viewport"))
                    .child(Label::hint(
                        "It is deferred, so it draws above the viewport and the handle.",
                    )),
            );
        let left = column()
            .w(px(220.0))
            .flex_none()
            .h_full()
            .p(px(16.0))
            .gap(px(12.0))
            .border_r_1()
            .border_color(TOKENS.border)
            .child(
                MenuBar::new("menu-bar", "Viewport example").menu(
                    Menu::new("View")
                        .item(MenuItem::new("Open dialog", OpenDialog))
                        .item(MenuItem::new("Toggle the viewport", ToggleViewport))
                        .item(MenuItem::new(
                            if self.still.load(Ordering::Relaxed) {
                                "Present continuously"
                            } else {
                                "Present on demand"
                            },
                            TogglePresenting,
                        )),
                ),
            )
            .child(Label::heading("Left panel"))
            .child(row().gap(px(8.0)).child(menu).child(IconButton::new(
                "tip",
                Icon::Fit,
                "A tooltip over the viewport",
            )))
            .child(popover)
            .child(
                Button::new("open-dialog", "Open dialog").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.dialog = true;
                        cx.notify();
                    },
                )),
            )
            .child(
                div()
                    .id("drag-chip")
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(TOKENS.border)
                    .child(Label::new("Drag me over the viewport"))
                    .on_drag(Chip, |chip, _, _, cx| cx.new(|_| chip.clone())),
            )
            .child(
                Button::new("show-toast", "Show an error").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.toast = true;
                        cx.notify();
                    },
                )),
            )
            .child(
                Button::new(
                    "toggle-viewport",
                    if self.viewport.is_ok() {
                        "Remove the viewport"
                    } else {
                        "Add a viewport"
                    },
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.viewport = match this.viewport {
                        Ok(_) => Err("Removed".into()),
                        Err(_) => open(&this.still, window, cx),
                    };
                    cx.notify();
                })),
            );
        let right = column()
            .w(px(180.0))
            .flex_none()
            .h_full()
            .p(px(16.0))
            .gap(px(12.0))
            .border_l_1()
            .border_color(TOKENS.border)
            .child(Label::heading("Right panel"))
            .child(Label::new(format!(
                "Handle at {:.0}, {:.0}",
                f32::from(self.handle.x),
                f32::from(self.handle.y)
            )))
            .child(Label::new(format!("Handle size {:.0}", self.handle_size)))
            .child(Label::hint(format!("Last: {}", self.last)));

        let mut root = row()
            .id("example")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &TogglePresenting, _, cx| {
                this.still.fetch_xor(true, Ordering::Relaxed);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenDialog, _, cx| {
                this.dialog = true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleViewport, window, cx| {
                this.viewport = match this.viewport {
                    Ok(_) => Err("Removed".into()),
                    Err(_) => open(&this.still, window, cx),
                };
                cx.notify();
            }))
            .size_full()
            .bg(TOKENS.bg)
            .child(left)
            .child(centre)
            .child(right);
        if self.dialog {
            root = root.child(
                Modal::new("dialog", "A dialog over the viewport")
                    .on_close(cx.listener(|this, _, _, cx| {
                        this.dialog = false;
                        cx.notify();
                    }))
                    .child(Label::new("The backdrop dims the viewport too."))
                    .footer(
                        Button::new("close-dialog", "Close")
                            .variant(ButtonVariant::Primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog = false;
                                cx.notify();
                            })),
                    ),
            );
        }
        if self.toast {
            root = root.child(
                Toast::error("toast", "An error over the viewport").on_dismiss(cx.listener(
                    |this, _, _, cx| {
                        this.toast = false;
                        cx.notify();
                    },
                )),
            );
        }
        root
    }
}

#[derive(Debug, thiserror::Error)]
enum RenderError {
    #[error(transparent)]
    Viewport(#[from] ViewportError),
    #[error(transparent)]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error(transparent)]
    Device(#[from] wgpu::RequestDeviceError),
}

const SHADER: &str = "
struct Params { size: vec2f, time: f32, _pad: f32 }
@group(0) @binding(0) var<uniform> params: Params;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let corner = vec2f(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4f(corner * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = position.xy;
    // A frame 6 px wide marks the surface's edges.
    let edge = min(min(p.x, p.y), min(params.size.x - p.x, params.size.y - p.y));
    if (edge < 6.0) {
        return vec4f(1.0, 0.0, 1.0, 1.0);
    }
    let uv = p / params.size;
    let stripes = step(0.5, fract((p.x + p.y) / 64.0 - params.time * 0.5));
    let base = vec3f(0.1 + 0.3 * uv.x, 0.2 + 0.4 * uv.y, 0.5 + 0.3 * sin(params.time));
    return vec4f(mix(base, base * 0.6, stripes), 1.0);
}
";

/// Draws into the viewport until it closes: continuously, or while `still`
/// only when the viewport asks for its picture again.
fn render(target: &ViewportTarget, still: &AtomicBool) -> Result<(), RenderError> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let mut surface = target.create_surface(&instance)?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(surface.surface()),
        ..Default::default()
    }))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    surface.prepare(&adapter, &device)?;
    let Some(format) = surface.format() else {
        return Err(ViewportError::Incompatible(adapter.get_info().name).into());
    };
    eprintln!(
        "viewport: presenting {format:?} with {:?} on {}",
        surface.present_mode(),
        adapter.get_info().name
    );

    let params = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("viewport example"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("viewport example"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("viewport example"),
        layout: &layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: params.as_entire_binding(),
        }],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("viewport example"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("viewport example"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("viewport example"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            targets: &[Some(format.into())],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });

    let period = Duration::from_secs(1) / RATE;
    let mut due = Instant::now();
    let mut intervals = Intervals::default();
    let mut time = 0.0;
    let mut presented = false;
    while !surface.is_closed() {
        let still = still.load(Ordering::Relaxed);
        if !still {
            time += period.as_secs_f32();
        }
        if (!still || !presented || surface.is_stale())
            && let Acquired::Frame(frame) = surface.acquire(&device)
        {
            presented = true;
            let (width, height) = surface.size();
            let bytes: Vec<u8> = [width as f32, height as f32, time, 0.0]
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect();
            queue.write_buffer(&params, 0, &bytes);
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("viewport example"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit(std::iter::once(encoder.finish()));
            queue.present(frame);
            intervals.presented(width, height);
        }
        due += period;
        match due.checked_duration_since(Instant::now()) {
            Some(wait) => std::thread::sleep(wait),
            None => due = Instant::now(),
        }
    }
    Ok(())
}

/// The time between presents, reported every [`REPORT_EVERY`].
#[derive(Default)]
struct Intervals {
    last: Option<Instant>,
    since: Option<Instant>,
    intervals: Vec<Duration>,
}

impl Intervals {
    fn presented(&mut self, width: u32, height: u32) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            self.intervals.push(now - last);
        }
        let since = *self.since.get_or_insert(now);
        if now - since < REPORT_EVERY || self.intervals.is_empty() {
            return;
        }
        self.intervals.sort_unstable();
        let at = |fraction: f64| {
            let index = ((self.intervals.len() - 1) as f64 * fraction).round() as usize;
            self.intervals[index].as_secs_f64() * 1000.0
        };
        eprintln!(
            "viewport: {width}x{height}, {} presents in {:.1} s: interval p50 {:.2} ms, \
             p95 {:.2} ms, max {:.2} ms",
            self.intervals.len() + 1,
            (now - since).as_secs_f64(),
            at(0.5),
            at(0.95),
            at(1.0),
        );
        self.intervals.clear();
        self.since = Some(now);
    }
}

/// Prints gpui's warnings and errors, which say why composition fails.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("{} {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

fn main() {
    log::set_logger(&Stderr).ok();
    log::set_max_level(log::LevelFilter::Warn);
    let opened = std::env::args().nth(1).unwrap_or_default();
    catchlight_ui::run(move |cx| {
        // gpui's bindings name the platform's modifier.
        let mac = cfg!(target_os = "macos");
        let secondary = |on_mac: &'static str, elsewhere: &'static str| {
            if mac { on_mac } else { elsewhere }
        };
        cx.bind_keys([
            KeyBinding::new(secondary("cmd-d", "ctrl-d"), OpenDialog, None),
            KeyBinding::new(secondary("cmd-t", "ctrl-t"), ToggleViewport, None),
            KeyBinding::new(secondary("cmd-p", "ctrl-p"), TogglePresenting, None),
        ]);
        catchlight_ui::open_window(
            "Catchlight viewport example",
            None,
            cx,
            move |window, cx| Example::new(&opened, window, cx),
            |window, cx| {
                if let Err(error) = window {
                    eprintln!("viewport: {error}");
                    cx.quit();
                }
            },
        );
    });
}

/// What the chip in the left panel drags, and gpui's preview of it.
#[derive(Clone)]
struct Chip;

impl Render for Chip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(6.0))
            .bg(TOKENS.surface_raised)
            .border_1()
            .border_color(TOKENS.border_strong)
            .child(Label::new("A drag preview"))
    }
}
