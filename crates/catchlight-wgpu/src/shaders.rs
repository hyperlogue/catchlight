//! The WGSL of every pipeline. `cargo xtask generate shaders` compiles this
//! file too, to translate them for WebGL2 ahead of time, so it uses nothing
//! else of the crate.

/// Parts in one binding of the part table.
pub const PAGE: usize = 128;

/// The largest σ a disk is sampled at.
pub const MAX_SIGMA: usize = 6;
/// Radius 2σ gives at most (radius + 1)² tiles, each needing at most two taps.
pub const MAX_TAPS: usize = 2 * (2 * MAX_SIGMA + 1).pow(2);

/// A module's label, which its translation goes by, and its code.
pub type Source = (&'static str, String);

/// `border` emulates the transparent border a sampler has only on native
/// backends.
#[must_use]
pub fn part(border: bool) -> Source {
    let label = if border {
        "part.wgsl with a border"
    } else {
        "part.wgsl"
    };
    let part = include_str!("shaders/part.wgsl");
    let code = format!("const PAGE: u32 = {PAGE}u;\nconst BORDER: bool = {border};\n{part}");
    (label, code)
}

#[must_use]
pub fn mip_downsample() -> Source {
    let code = include_str!("shaders/mip_downsample.wgsl");
    ("mip_downsample.wgsl", code.to_owned())
}

#[must_use]
pub fn gaussian() -> Source {
    let code = include_str!("shaders/gaussian.wgsl");
    ("gaussian.wgsl", filter(code))
}

#[must_use]
pub fn disk() -> Source {
    let code = include_str!("shaders/disk.wgsl");
    let code = format!("const MAX_TAPS = {MAX_TAPS};\n{code}");
    ("disk.wgsl", filter(&code))
}

fn filter(code: &str) -> String {
    include_str!("shaders/filter.wgsl").to_owned() + code
}
