//! Translates the renderer's WGSL to the GLSL that WebGL2 takes, so the
//! player ships no shader compiler.
//!
//! wgpu's own GL backend translates with the same crate and options, at run
//! time.

use std::fmt::Write as _;

use anyhow::{Context as _, Result, ensure};
use naga::back::glsl;
use naga::proc::BoundsCheckPolicy::Unchecked;
use naga::{Handle, Module, ShaderStage, valid};

/// The renderer's own list of its shaders, which depends on nothing: linking
/// the renderer would have this crate build wgpu.
#[path = "../../../catchlight-wgpu/src/shaders.rs"]
mod wgsl;

const OUT: &str = "crates/catchlight-webgl/src/glsl.rs";

fn sources() -> [wgsl::Source; 6] {
    let blit = include_str!("../../../catchlight-player-wasm/src/blit.wgsl");
    [
        wgsl::part(true),
        wgsl::part(false),
        wgsl::mip_downsample(),
        wgsl::gaussian(),
        wgsl::disk(),
        ("blit.wgsl", blit.to_owned()),
    ]
}

/// Bindings a group may use, and groups a pipeline may: a binding's texture
/// unit or uniform buffer index is its place in this grid.
const GRID: u32 = 4;

fn place(module: &Module, variable: Handle<naga::GlobalVariable>) -> Result<(u32, u32)> {
    let binding = module.global_variables[variable]
        .binding
        .context("a resource without a binding")?;
    ensure!(
        binding.group < GRID && binding.binding < GRID,
        "{binding:?} is outside the {GRID} by {GRID} grid of bindings"
    );
    Ok((binding.group, binding.group * GRID + binding.binding))
}

/// One entry point's GLSL, its texture uniforms and its uniform blocks, each
/// with its slot.
struct Entry {
    name: String,
    code: String,
    textures: Vec<(String, u32)>,
    blocks: Vec<(String, u32)>,
}

fn translate(code: &str) -> Result<Vec<Entry>> {
    let module = naga::front::wgsl::parse_str(code)
        .map_err(|error| anyhow::anyhow!("{}", error.emit_to_string(code)))?;
    let info = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
        .validate(&module)?;
    let options = glsl::Options {
        version: glsl::Version::Embedded {
            version: 300,
            is_webgl: true,
        },
        writer_flags: glsl::WriterFlags::ADJUST_COORDINATE_SPACE,
        ..Default::default()
    };
    let policies = naga::proc::BoundsCheckPolicies {
        index: Unchecked,
        buffer: Unchecked,
        image_load: Unchecked,
        binding_array: Unchecked,
    };
    module
        .entry_points
        .iter()
        .map(|entry| {
            let mut code = String::new();
            let pipeline = glsl::PipelineOptions {
                shader_stage: entry.stage,
                entry_point: entry.name.clone(),
                multiview: None,
            };
            let written =
                glsl::Writer::new(&mut code, &module, &info, &options, &pipeline, policies)?
                    .write()?;
            let mut textures = Vec::new();
            for (name, mapping) in written.texture_mapping {
                let (group, slot) = place(&module, mapping.texture)?;
                if let Some(sampler) = mapping.sampler {
                    ensure!(
                        place(&module, sampler)?.0 == group,
                        "{name} is sampled through another group's sampler"
                    );
                }
                textures.push((name, slot));
            }
            let mut blocks = Vec::new();
            for (variable, name) in written.uniforms {
                blocks.push((name, place(&module, variable)?.1));
            }
            textures.sort();
            blocks.sort();
            ensure!(
                matches!(entry.stage, ShaderStage::Vertex | ShaderStage::Fragment),
                "WebGL2 has no {:?} stage",
                entry.stage
            );
            Ok(Entry {
                name: entry.name.clone(),
                code,
                textures,
                blocks,
            })
        })
        .collect()
}

fn generate() -> Result<String> {
    // Entry points of one module share all but their `main`.
    let mut pieces: Vec<String> = Vec::new();
    let mut modules = String::new();
    for (label, code) in sources() {
        let entries = translate(&code).with_context(|| format!("translating {label}"))?;
        writeln!(modules, "    (\n        {label:?},\n        &[")?;
        for entry in entries {
            let code: Vec<usize> = entry
                .code
                .split("\n\n")
                .map(|piece| piece.lines().map(str::trim).collect::<Vec<_>>().join("\n"))
                .filter(|piece| !piece.is_empty())
                .map(|piece| {
                    let found = pieces.iter().position(|held| *held == piece);
                    found.unwrap_or_else(|| {
                        pieces.push(piece);
                        pieces.len() - 1
                    })
                })
                .collect();
            let Entry {
                name,
                textures,
                blocks,
                ..
            } = entry;
            writeln!(modules, "            Entry {{")?;
            writeln!(modules, "                name: {name:?},")?;
            writeln!(modules, "                code: &{code:?},")?;
            writeln!(modules, "                textures: &{textures:?},")?;
            writeln!(modules, "                blocks: &{blocks:?},")?;
            writeln!(modules, "            }},")?;
        }
        writeln!(modules, "        ],\n    ),")?;
    }
    let mut out = String::from(
        "//! Generated by `cargo xtask generate shaders` from the WGSL of\n\
         //! `catchlight-wgpu` and `catchlight-player-wasm`. Do not edit.\n\n\
         use super::shader::Entry;\n\n",
    );
    writeln!(out, "pub const SLOTS: usize = {};\n", GRID * GRID)?;
    writeln!(out, "pub const GRID: u32 = {GRID};\n")?;
    writeln!(
        out,
        "/// By the label of their WGSL.\n#[rustfmt::skip]\n\
         pub static MODULES: [(&str, &[Entry]); {}] = [\n{modules}];\n",
        sources().len()
    )?;
    writeln!(
        out,
        "/// What the code of every entry point is put together from.\n#[rustfmt::skip]\n\
         pub static PIECES: [&str; {}] = [",
        pieces.len()
    )?;
    for piece in pieces {
        writeln!(out, "r\"{piece}\n\",")?;
    }
    out.push_str("];\n");
    Ok(out)
}

pub fn write() -> Result<()> {
    let out = crate::workspace_root()?.join(OUT);
    std::fs::write(&out, generate()?).with_context(|| format!("writing {OUT}"))?;
    eprintln!("wrote {OUT}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_players_glsl_matches_the_renderers_wgsl() {
        let root = crate::workspace_root().expect("a workspace root");
        let committed = std::fs::read_to_string(root.join(OUT)).expect("the generated file");
        assert!(
            committed == generate().expect("the shaders translate"),
            "{OUT} is out of date. Run `cargo xtask generate shaders` and commit"
        );
    }
}
