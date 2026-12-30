//! Programs, from shaders translated ahead of time.

use std::cell::Cell;
use std::future::ready;
use std::pin::Pin;

use wasm_bindgen::JsCast as _;
use web_sys::{WebGl2RenderingContext as Gl, WebGlProgram, WebGlShader};
use wgpu::custom::{ShaderCompilationInfoFuture, ShaderModuleInterface};

use super::{complain, glsl, opaque};

/// One entry point of a module.
pub struct Entry {
    pub name: &'static str,
    /// Which of [`glsl::PIECES`] make up its code.
    pub code: &'static [u8],
    /// Texture uniforms, each with its unit.
    pub textures: &'static [(&'static str, u32)],
    /// Uniform blocks, each with the index its buffer is bound at.
    pub blocks: &'static [(&'static str, u32)],
}

impl Entry {
    fn code(&self) -> String {
        let pieces = self.code.iter();
        pieces.map(|&piece| glsl::PIECES[piece as usize]).collect()
    }
}

pub struct Module(pub &'static [Entry]);

opaque!(Module);

impl Module {
    /// The translation of the module with this label.
    pub fn find(label: Option<&str>) -> Self {
        let label = label.unwrap_or_default();
        let found = glsl::MODULES.iter().find(|(name, _)| *name == label);
        Self(found.map_or_else(
            || {
                complain(&format!("no translation of the shader \"{label}\""));
                [].as_slice()
            },
            |(_, entries)| entries,
        ))
    }

    pub fn entry(&self, name: Option<&str>) -> Option<&'static Entry> {
        self.0
            .iter()
            .find(|entry| name.is_none_or(|name| entry.name == name))
    }
}

impl ShaderModuleInterface for Module {
    fn get_compilation_info(&self) -> Pin<Box<dyn ShaderCompilationInfoFuture>> {
        Box::pin(ready(wgpu::CompilationInfo {
            messages: Vec::new(),
        }))
    }
}

pub struct Program {
    pub raw: Option<WebGlProgram>,
    pub id: u32,
    textures: Vec<(&'static str, u32)>,
    blocks: Vec<(&'static str, u32)>,
    ready: Cell<bool>,
}

impl Program {
    pub fn of(gl: &Gl, id: u32, vertex: &Entry, fragment: &Entry) -> Self {
        Self {
            textures: [vertex.textures, fragment.textures].concat(),
            blocks: [vertex.blocks, fragment.blocks].concat(),
            ..Self::new(gl, id, &vertex.code(), &fragment.code())
        }
    }

    pub fn new(gl: &Gl, id: u32, vertex: &str, fragment: &str) -> Self {
        let raw = gl.create_program();
        if let Some(program) = &raw {
            for (stage, code) in [(Gl::VERTEX_SHADER, vertex), (Gl::FRAGMENT_SHADER, fragment)] {
                let Some(shader) = gl.create_shader(stage) else {
                    continue;
                };
                gl.shader_source(&shader, code);
                gl.compile_shader(&shader);
                gl.attach_shader(program, &shader);
                // Goes with the program.
                gl.delete_shader(Some(&shader));
            }
            gl.link_program(program);
        }
        Self {
            raw,
            id,
            textures: Vec::new(),
            blocks: Vec::new(),
            ready: Cell::new(false),
        }
    }

    /// Finishes the program in use. Asking about it waits until it is linked,
    /// so this is left to its first use: a browser links several at once.
    pub fn prepare(&self, gl: &Gl) {
        let Some(program) = self.raw.as_ref().filter(|_| !self.ready.replace(true)) else {
            return;
        };
        for &(name, unit) in &self.textures {
            gl.uniform1i(gl.get_uniform_location(program, name).as_ref(), unit as i32);
        }
        for &(name, index) in &self.blocks {
            gl.uniform_block_binding(program, gl.get_uniform_block_index(program, name), index);
        }
        if gl
            .get_program_parameter(program, Gl::LINK_STATUS)
            .is_falsy()
            && !gl.is_context_lost()
        {
            let mut log = gl.get_program_info_log(program).unwrap_or_default();
            for shader in gl.get_attached_shaders(program).into_iter().flatten() {
                let shader = shader.unchecked_ref::<WebGlShader>();
                log += &gl.get_shader_info_log(shader).unwrap_or_default();
            }
            complain(&format!("a program failed to link: {log}"));
            // Otherwise the program before it would draw in its place.
            gl.use_program(None);
        }
    }
}
