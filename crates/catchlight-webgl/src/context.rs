//! A canvas's WebGL2 context and what is set on it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::{HtmlCanvasElement, WebGl2RenderingContext as Gl, WebGlVertexArrayObject};
use wgpu::custom::BoxDeviceLostCallback;

use super::glsl::SLOTS;
use super::resources::{Attribute, Blend, Buffer, Framebuffer, Sampler, Texture};
use super::shader::{Entry, Program};

const MAX_TEXTURE_MAX_ANISOTROPY: u32 = 0x84FF;

pub struct Context {
    pub gl: Gl,
    pub canvas: HtmlCanvasElement,
    pub state: RefCell<State>,
    /// 1 where anisotropy cannot be set.
    pub max_anisotropy: f32,
    ids: Cell<u32>,
    /// By their entry points: pipelines that differ only in how they blend
    /// share a program.
    programs: RefCell<Vec<([*const Entry; 2], Rc<Program>)>>,
    present: Program,
    /// Where meshes keep their attributes and indices. What has no vertices is
    /// drawn without it: Firefox refuses a draw while an attribute it does not
    /// even read lacks its buffer, as one does once that is deleted.
    meshes: Option<WebGlVertexArrayObject>,
    /// Called once, when the context is found lost.
    when_lost: RefCell<Option<BoxDeviceLostCallback>>,
}

/// One triangle over the canvas.
const PRESENT_VERTEX: &str = "#version 300 es
void main() {
gl_Position = vec4(float(gl_VertexID & 1) * 4.0 - 1.0, float(gl_VertexID >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
";

/// The rows of a canvas run the other way, and it takes sRGB bytes as they
/// are, where reading the frame decodes them.
const PRESENT_FRAGMENT: &str = "#version 300 es
precision highp float;
uniform highp sampler2D frame;
out vec4 color;
void main() {
ivec2 at = ivec2(gl_FragCoord.xy);
at.y = textureSize(frame, 0).y - 1 - at.y;
vec4 texel = texelFetch(frame, at, 0);
vec3 low = 12.92 * texel.rgb;
vec3 high = 1.055 * pow(texel.rgb, vec3(1.0 / 2.4)) - 0.055;
color = vec4(mix(high, low, lessThanEqual(texel.rgb, vec3(0.0031308))), texel.a);
}
";

impl Context {
    pub fn new(canvas: HtmlCanvasElement) -> Result<Self, String> {
        let options = js_sys::Object::new();
        for unwanted in ["antialias", "depth"] {
            js_sys::Reflect::set(&options, &unwanted.into(), &JsValue::FALSE).ok();
        }
        let gl: Gl = canvas
            .get_context_with_context_options("webgl2", &options)
            .map_err(|error| format!("the canvas refused a context ({error:?})"))?
            .ok_or("the browser has none, or the canvas has a context of another kind")?
            .unchecked_into();
        let mut max_anisotropy = 1.0;
        if let Ok(Some(_)) = gl.get_extension("EXT_texture_filter_anisotropic") {
            max_anisotropy = number(&gl, MAX_TEXTURE_MAX_ANISOTROPY) as f32;
        }
        // Lets the browser link programs side by side.
        gl.get_extension("KHR_parallel_shader_compile").ok();
        gl.enable(Gl::SCISSOR_TEST);
        let ids = Cell::new(1);
        Ok(Self {
            present: Program::new(&gl, 1, PRESENT_VERTEX, PRESENT_FRAGMENT),
            meshes: gl.create_vertex_array(),
            gl,
            canvas,
            state: RefCell::default(),
            max_anisotropy,
            ids,
            programs: RefCell::default(),
            when_lost: RefCell::default(),
        })
    }

    pub fn when_lost(&self, callback: BoxDeviceLostCallback) {
        self.when_lost.replace(Some(callback));
    }

    pub fn is_lost(&self) -> bool {
        let lost = self.gl.is_context_lost();
        if lost && let Some(callback) = self.when_lost.take() {
            callback(
                wgpu::DeviceLostReason::Unknown,
                "the WebGL2 context was lost".to_owned(),
            );
        }
        lost
    }

    /// For an object of this context.
    pub fn id(&self) -> u32 {
        self.ids.set(self.ids.get() + 1);
        self.ids.get()
    }

    pub fn number(&self, parameter: u32) -> u32 {
        number(&self.gl, parameter) as u32
    }

    pub fn program(&self, vertex: &'static Entry, fragment: &'static Entry) -> Rc<Program> {
        let key = [vertex, fragment].map(std::ptr::from_ref);
        let mut programs = self.programs.borrow_mut();
        if let Some((_, program)) = programs.iter().find(|(held, _)| *held == key) {
            return program.clone();
        }
        let program = Rc::new(Program::of(&self.gl, self.id(), vertex, fragment));
        programs.push((key, program.clone()));
        program
    }

    /// Shows `frame`, which has the canvas's size, on the canvas.
    pub fn present(&self, frame: &Texture) {
        let gl = &self.gl;
        let mut state = self.state.borrow_mut();
        state.draw_into(gl, None, frame.size);
        state.blend(gl, None);
        state.writes(gl, 0xf);
        state.program(gl, &self.present);
        state.texture(gl, 0, frame, (0, 1));
        state.sampler(gl, 0, None);
        state.meshes(self, false);
        gl.draw_arrays(Gl::TRIANGLES, 0, 3);
    }
}

fn number(gl: &Gl, parameter: u32) -> f64 {
    let value = gl.get_parameter(parameter).ok();
    value.and_then(|value| value.as_f64()).unwrap_or(1.0)
}

/// What is set on a context, so that nothing is set twice. Objects go by
/// their ids: none is 0 or used again, so what a deleted one leaves behind
/// matches nothing.
#[derive(Default)]
pub struct State {
    /// Framebuffers, of which 0 is the canvas.
    drawn: u32,
    read: u32,
    viewport: [i32; 4],
    scissor: [i32; 4],
    clear: [f32; 4],
    blends: bool,
    /// Kept while nothing blends.
    blend: Option<Blend>,
    /// The channels not written.
    held: u8,
    program: u32,
    unit: usize,
    textures: [u32; SLOTS],
    samplers: [u32; SLOTS],
    uniforms: [(u32, i32, i32); SLOTS],
    /// Whether [`Context::meshes`] is bound, and what it holds.
    meshes: bool,
    indices: u32,
    vertices: [(u32, i32); 2],
    attributes: Rc<[Attribute]>,
}

impl State {
    /// Draws into a framebuffer from here on, all of it.
    pub fn draw_into(
        &mut self,
        gl: &Gl,
        framebuffer: Option<&Framebuffer>,
        (width, height): (u32, u32),
    ) {
        let id = framebuffer.map_or(0, |framebuffer| framebuffer.id);
        if self.drawn != id {
            self.drawn = id;
            let raw = framebuffer.and_then(|framebuffer| framebuffer.raw.as_ref());
            gl.bind_framebuffer(Gl::DRAW_FRAMEBUFFER, raw);
        }
        let all = [0, 0, width as i32, height as i32];
        self.viewport(gl, all);
        self.scissor(gl, all);
    }

    pub fn read_from(&mut self, gl: &Gl, framebuffer: &Framebuffer) {
        if self.read != framebuffer.id {
            self.read = framebuffer.id;
            gl.bind_framebuffer(Gl::READ_FRAMEBUFFER, framebuffer.raw.as_ref());
        }
    }

    pub fn viewport(&mut self, gl: &Gl, rect: [i32; 4]) {
        if self.viewport != rect {
            self.viewport = rect;
            let [x, y, width, height] = rect;
            gl.viewport(x, y, width, height);
        }
    }

    pub fn scissor(&mut self, gl: &Gl, rect: [i32; 4]) {
        if self.scissor != rect {
            self.scissor = rect;
            let [x, y, width, height] = rect;
            gl.scissor(x, y, width, height);
        }
    }

    pub fn clear(&mut self, gl: &Gl, color: wgpu::Color) {
        let color = [color.r, color.g, color.b, color.a].map(|channel| channel as f32);
        if self.clear != color {
            self.clear = color;
            let [r, g, b, a] = color;
            gl.clear_color(r, g, b, a);
        }
        self.writes(gl, 0xf);
        gl.clear(Gl::COLOR_BUFFER_BIT);
    }

    pub fn blend(&mut self, gl: &Gl, blend: Option<Blend>) {
        if self.blends != blend.is_some() {
            self.blends = blend.is_some();
            if self.blends {
                gl.enable(Gl::BLEND);
            } else {
                gl.disable(Gl::BLEND);
            }
        }
        if let Some(blend) = blend
            && self.blend != Some(blend)
        {
            let old = self.blend.replace(blend);
            let [color, alpha] = blend.equations;
            if old.is_none_or(|old| old.equations != blend.equations) {
                gl.blend_equation_separate(color, alpha);
            }
            let [source, behind, source_alpha, behind_alpha] = blend.factors;
            gl.blend_func_separate(source, behind, source_alpha, behind_alpha);
        }
    }

    /// `channels` has a bit for each of red, green, blue and alpha.
    pub fn writes(&mut self, gl: &Gl, channels: u8) {
        let held = !channels & 0xf;
        if self.held != held {
            self.held = held;
            let [r, g, b, a] = [1, 2, 4, 8].map(|channel| channels & channel != 0);
            gl.color_mask(r, g, b, a);
        }
    }

    pub fn program(&mut self, gl: &Gl, program: &Program) {
        if self.program != program.id {
            self.program = program.id;
            gl.use_program(program.raw.as_ref());
            program.prepare(gl);
        }
    }

    fn unit(&mut self, gl: &Gl, unit: usize) {
        if self.unit != unit {
            self.unit = unit;
            gl.active_texture(Gl::TEXTURE0 + unit as u32);
        }
    }

    /// Binds the mip levels from `first`, `levels` of them.
    pub fn texture(&mut self, gl: &Gl, unit: usize, texture: &Texture, levels: (u32, u32)) {
        let resizes = texture.levels.replace(levels) != levels;
        if self.textures[unit] != texture.id {
            self.textures[unit] = texture.id;
            self.unit(gl, unit);
            gl.bind_texture(Gl::TEXTURE_2D, texture.raw.as_ref());
        }
        if resizes {
            self.unit(gl, unit);
            let (first, count) = levels;
            let set = |name, value| gl.tex_parameteri(Gl::TEXTURE_2D, name, value);
            set(Gl::TEXTURE_BASE_LEVEL, first as i32);
            set(Gl::TEXTURE_MAX_LEVEL, (first + count) as i32 - 1);
        }
    }

    /// Binds a texture to change it, at whichever unit is active.
    pub fn edit(&mut self, gl: &Gl, texture: &Texture) {
        if self.textures[self.unit] != texture.id {
            self.textures[self.unit] = texture.id;
            gl.bind_texture(Gl::TEXTURE_2D, texture.raw.as_ref());
        }
    }

    pub fn sampler(&mut self, gl: &Gl, unit: usize, sampler: Option<&Sampler>) {
        let id = sampler.map_or(0, |sampler| sampler.id);
        if self.samplers[unit] != id {
            self.samplers[unit] = id;
            gl.bind_sampler(
                unit as u32,
                sampler.and_then(|sampler| sampler.raw.as_ref()),
            );
        }
    }

    pub fn uniforms(&mut self, gl: &Gl, index: usize, buffer: &Buffer, offset: i32, size: i32) {
        let bound = (buffer.id, offset, size);
        if self.uniforms[index] != bound {
            self.uniforms[index] = bound;
            gl.bind_buffer_range_with_i32_and_i32(
                Gl::UNIFORM_BUFFER,
                index as u32,
                buffer.raw.as_ref(),
                offset,
                size,
            );
        }
    }

    fn meshes(&mut self, context: &Context, meshes: bool) {
        if self.meshes != meshes {
            self.meshes = meshes;
            let array = context.meshes.as_ref().filter(|_| meshes);
            context.gl.bind_vertex_array(array);
        }
    }

    /// Binds a buffer where it can be changed.
    pub fn buffer(&mut self, context: &Context, buffer: &Buffer) {
        if buffer.target == Gl::ELEMENT_ARRAY_BUFFER {
            self.meshes(context, true);
            if std::mem::replace(&mut self.indices, buffer.id) == buffer.id {
                return;
            }
        }
        context.gl.bind_buffer(buffer.target, buffer.raw.as_ref());
    }

    /// Has the next draw read `attributes` from `buffers`.
    pub fn vertices(
        &mut self,
        context: &Context,
        attributes: &Rc<[Attribute]>,
        buffers: &[Option<(Rc<Buffer>, i32)>; 2],
    ) {
        self.meshes(context, !attributes.is_empty());
        if attributes.is_empty() {
            return;
        }
        let bound = buffers.each_ref().map(|slot| {
            let slot = slot.as_ref();
            slot.map_or((0, 0), |(buffer, offset)| (buffer.id, *offset))
        });
        if self.vertices == bound
            && (Rc::ptr_eq(&self.attributes, attributes) || self.attributes == *attributes)
        {
            return;
        }
        self.vertices = bound;
        self.attributes = attributes.clone();
        let gl = &context.gl;
        for at in attributes.iter() {
            let Some((buffer, base)) = &buffers[at.slot] else {
                continue;
            };
            self.buffer(context, buffer);
            let offset = base + at.offset;
            gl.enable_vertex_attrib_array(at.location);
            if at.integer {
                gl.vertex_attrib_i_pointer_with_i32(
                    at.location,
                    at.components,
                    Gl::UNSIGNED_INT,
                    at.stride,
                    offset,
                );
            } else {
                gl.vertex_attrib_pointer_with_i32(
                    at.location,
                    at.components,
                    Gl::FLOAT,
                    false,
                    at.stride,
                    offset,
                );
            }
        }
    }
}
