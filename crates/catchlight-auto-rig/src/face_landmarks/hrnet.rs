//! HRNetV2-W18 with a 1x1 heatmap head, laid out as mmpose's top-down
//! anime-face checkpoint names its tensors, with batch norms folded in.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use serde::Deserialize;

use crate::error::{Result, RigError};

pub const INPUT: usize = 256;
pub const HEAT: usize = 64;
pub const CHANNELS: usize = 28;
const WIDTHS: [usize; 4] = [18, 36, 72, 144];
const EPS: f64 = 1e-5;

/// Outputs summed together, a band; packed weights interleave this many.
const MR: usize = 6;
/// Pixels, or Winograd tiles, computed together.
const NR: usize = 16;
type Lanes = [f32; NR];
/// The most lanes of a panel, for it to stay in the L1 cache as weights stream past.
const DEPTH: usize = 256;
/// Panels packed together. Planes lie far apart, so a visit to one should take
/// more than a panel's pixels.
const PANELS: usize = 8;
/// Side of a Winograd tile's output; its input is two wider.
const TILE: usize = 4;
const POINTS: usize = (TILE + 2) * (TILE + 2);
/// Side of a square of `NR` tiles.
const SQUARE: usize = 16;
/// Multiplications worth a task of their own, some 100 µs.
const TASK: usize = 1 << 22;

/// A channel-major feature map, `data[(c * h + y) * w + x]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Map {
    pub c: usize,
    pub h: usize,
    pub w: usize,
    pub data: Vec<f32>,
}

impl Map {
    pub fn plane(&self, c: usize) -> &[f32] {
        let n = self.h * self.w;
        &self.data[c * n..(c + 1) * n]
    }

    /// Takes a new shape; what it then holds is arbitrary.
    fn reshape(&mut self, c: usize, h: usize, w: usize) {
        let n = c * h * w;
        (self.c, self.h, self.w) = (c, h, w);
        if self.data.capacity() < n {
            self.data = vec![0.0; n];
        } else {
            self.data.resize(n, 0.0);
        }
    }

    fn clamp(&mut self) {
        for v in &mut self.data {
            *v = v.max(0.0);
        }
    }
}

/// Adds `x`, resized to the size of `y`, to `y`: bilinear, `align_corners=False`,
/// as `torch.nn.functional.interpolate`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn add_resized(x: &Map, y: &mut Map) {
    let taps = |from: usize, to: usize| -> Vec<(usize, usize, f32)> {
        let scale = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let at = ((i as f32 + 0.5) * scale - 0.5).max(0.0);
                let lo = (at as usize).min(from - 1);
                (lo, (lo + 1).min(from - 1), at - lo as f32)
            })
            .collect()
    };
    let (ys, xs) = (taps(x.h, y.h), taps(x.w, y.w));
    let mut across = vec![0.0; x.h * y.w];
    for (c, plane) in y.data.chunks_exact_mut(y.h * y.w).enumerate() {
        let rows = x.plane(c).chunks_exact(x.w);
        for (row, across) in rows.zip(across.chunks_exact_mut(y.w)) {
            for (v, &(x0, x1, t)) in across.iter_mut().zip(&xs) {
                *v = row[x0] + (row[x1] - row[x0]) * t;
            }
        }
        for (line, &(y0, y1, t)) in plane.chunks_exact_mut(y.w).zip(&ys) {
            let (top, bottom) = (&across[y0 * y.w..], &across[y1 * y.w..]);
            for ((v, top), bottom) in line.iter_mut().zip(top).zip(bottom) {
                *v += top + (bottom - top) * t;
            }
        }
    }
}

/// Runs `f` on every item, each worth a task of its own.
fn each<T: Send>(items: &mut [T], f: impl Fn(usize, &mut T) + Send + Sync) {
    #[cfg(not(target_arch = "wasm32"))]
    if items.len() > 1 {
        use rayon::prelude::*;
        let items = items.par_iter_mut().enumerate();
        items.for_each(|(i, item)| f(i, item));
        return;
    }
    for (i, item) in items.iter_mut().enumerate() {
        f(i, item);
    }
}

struct Tensors<'a> {
    data: &'a [u8],
    header: HashMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Entry {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: [usize; 2],
}

fn invalid(message: impl Into<String>) -> RigError {
    RigError::Source(format!("HRNetV2 weights: {}", message.into()))
}

impl<'a> Tensors<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self> {
        let (length, rest) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| invalid("not a safetensors file"))?;
        let length = usize::try_from(u64::from_le_bytes(*length))
            .ok()
            .filter(|&n| n <= rest.len())
            .ok_or_else(|| invalid("header runs past the end of the file"))?;
        let header = serde_json::from_slice(&rest[..length])?;
        Ok(Self {
            data: &rest[length..],
            header,
        })
    }

    fn get(&self, name: &str, shape: &[usize]) -> Result<Vec<f32>> {
        let entry = self
            .header
            .get(name)
            .ok_or_else(|| invalid(format!("{name} is missing")))?;
        let entry = Entry::deserialize(entry)?;
        if entry.dtype != "F32" {
            return Err(invalid(format!("{name} is {}, not F32", entry.dtype)));
        }
        if entry.shape != shape {
            return Err(invalid(format!(
                "{name} has shape {:?}, not {shape:?}",
                entry.shape
            )));
        }
        let [start, end] = entry.data_offsets;
        let bytes = self
            .data
            .get(start..end)
            .filter(|b| b.len() == 4 * shape.iter().product::<usize>())
            .ok_or_else(|| invalid(format!("{name}'s data does not fit its shape")))?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&b| f32::from_le_bytes(b))
            .collect())
    }

    fn conv(
        &self,
        conv: &str,
        bn: &str,
        out: usize,
        inp: usize,
        (k, stride): (usize, usize),
    ) -> Result<Conv> {
        let (weights, bias) = self.folded(conv, false, Some(bn), &[out, inp, k, k])?;
        Ok(Conv::new(&weights, &bias, out, inp, (k, stride)))
    }

    /// Weights and biases, with the batch norm's in them.
    fn folded(
        &self,
        conv: &str,
        biased: bool,
        bn: Option<&str>,
        shape: &[usize; 4],
    ) -> Result<(Vec<f32>, Vec<f32>)> {
        let mut weights = self.get(&format!("{conv}.weight"), shape)?;
        let out = shape[0];
        let mut bias = if biased {
            self.get(&format!("{conv}.bias"), &[out])?
        } else {
            vec![0.0; out]
        };
        if let Some(bn) = bn {
            let part = |p: &str| self.get(&format!("{bn}.{p}"), &[out]);
            let (gamma, beta) = (part("weight")?, part("bias")?);
            let (mean, var) = (part("running_mean")?, part("running_var")?);
            let row = weights.len() / out;
            for o in 0..out {
                let scale = f64::from(gamma[o]) / (f64::from(var[o]) + EPS).sqrt();
                for w in &mut weights[o * row..(o + 1) * row] {
                    *w = (f64::from(*w) * scale) as f32;
                }
                bias[o] =
                    (f64::from(beta[o]) + (f64::from(bias[o]) - f64::from(mean[o])) * scale) as f32;
            }
        }
        Ok((weights, bias))
    }
}

/// A square convolution with padding `k / 2`.
#[derive(Debug, Clone)]
pub struct Conv {
    out: usize,
    inp: usize,
    k: usize,
    stride: usize,
    /// Runs as Winograd's F(4x4, 3x3), as in Lavin and Gray's "Fast Algorithms for
    /// Convolutional Neural Networks".
    winograd: bool,
    /// `[band][channel * k * k + tap][MR]`, or for Winograd `[point][band][channel][MR]`;
    /// zero past the last output.
    packed: Vec<[f32; MR]>,
    bias: Vec<f32>,
}

impl Conv {
    pub fn new(
        weights: &[f32],
        bias: &[f32],
        out: usize,
        inp: usize,
        (k, stride): (usize, usize),
    ) -> Self {
        // The network's wider ones run on 8 x 8 maps, only four tiles: most lanes would
        // idle, and Winograd's weights are four times the size.
        let winograd = (k, stride) == (3, 1) && out * inp <= 100 * 100;
        let bands = out.div_ceil(MR);
        let depth = inp * k * k;
        let lanes = |band: usize, d: usize| -> [f32; MR] {
            std::array::from_fn(|r| *weights.get((band * MR + r) * depth + d).unwrap_or(&0.0))
        };
        let mut packed;
        if winograd {
            packed = vec![[0.0; MR]; POINTS * bands * inp];
            for i in 0..bands * inp {
                let (band, c) = (i / inp, i % inp);
                let kernels = std::array::from_fn(|tap| lanes(band, c * 9 + tap));
                for (point, lanes) in transformed(kernels).iter().enumerate() {
                    packed[point * bands * inp + i] = *lanes;
                }
            }
        } else {
            packed = (0..bands * depth)
                .map(|i| lanes(i / depth, i % depth))
                .collect();
        }
        Self {
            out,
            inp,
            k,
            stride,
            winograd,
            packed,
            bias: bias.to_vec(),
        }
    }

    /// Leaves the convolution of `x` in `y`, clamped at zero if asked.
    pub fn run(&self, x: &Map, y: &mut Map, relu: bool) {
        let (h, w) = (x.h.div_ceil(self.stride), x.w.div_ceil(self.stride));
        y.reshape(self.out, h, w);
        self.apply(x, y, Finish { add: false, relu });
    }

    /// Adds the convolution of `x` to `y`, then clamps at zero if asked.
    pub fn add(&self, x: &Map, y: &mut Map, relu: bool) {
        self.apply(x, y, Finish { add: true, relu });
    }

    /// Adds the convolution of `x`, resized to the size of `y`, to `y`.
    fn add_resized(&self, x: &Map, y: &mut Map) {
        let mut small = Map::default();
        self.run(x, &mut small, false);
        add_resized(&small, y);
    }

    fn apply(&self, x: &Map, y: &mut Map, finish: Finish) {
        let (h, w) = (x.h.div_ceil(self.stride), x.w.div_ceil(self.stride));
        debug_assert_eq!((x.c, y.c, y.h, y.w), (self.inp, self.out, h, w));
        // A task takes whole rows of every plane, or for Winograd of squares.
        let (side, columns) = if self.winograd {
            (SQUARE, h.div_ceil(SQUARE) * w.div_ceil(SQUARE) * NR)
        } else {
            (1, h * w)
        };
        let tasks = (columns * self.packed.len() * MR / TASK).max(1);
        let rows = h.div_ceil(side).div_ceil(tasks) * side;
        let mut parts: Vec<Vec<&mut [f32]>> = Vec::new();
        parts.resize_with(h.div_ceil(rows), || Vec::with_capacity(self.out));
        for plane in y.data.chunks_exact_mut(h * w) {
            for (part, rows) in parts.iter_mut().zip(plane.chunks_mut(rows * w)) {
                part.push(rows);
            }
        }
        each(&mut parts, |i, part| {
            if self.winograd {
                winograd(self, x, i * rows, part, finish);
            } else if w < NR {
                direct::<{ NR / 2 }>(self, x, i * rows, part, finish);
            } else {
                direct::<NR>(self, x, i * rows, part, finish);
            }
        });
    }
}

/// `G g Gᵀ` of `MR` kernels: their values at the points 0, ±1, ±2 and infinity
/// of both axes.
fn transformed(g: [[f32; MR]; 9]) -> [[f32; MR]; POINTS] {
    const G: [[f64; 3]; 6] = [
        [1.0 / 4.0, 0.0, 0.0],
        [-1.0 / 6.0, -1.0 / 6.0, -1.0 / 6.0],
        [-1.0 / 6.0, 1.0 / 6.0, -1.0 / 6.0],
        [1.0 / 24.0, 1.0 / 12.0, 1.0 / 6.0],
        [1.0 / 24.0, -1.0 / 12.0, 1.0 / 6.0],
        [0.0, 0.0, 1.0],
    ];
    let dot = |a: &[f64; 3], b: [&[f64; MR]; 3]| -> [f64; MR] {
        std::array::from_fn(|r| a[0] * b[0][r] + a[1] * b[1][r] + a[2] * b[2][r])
    };
    let g = g.map(|g| g.map(f64::from));
    let down: [[[f64; MR]; 3]; 6] =
        std::array::from_fn(|i| std::array::from_fn(|x| dot(&G[i], [&g[x], &g[3 + x], &g[6 + x]])));
    std::array::from_fn(|p| dot(&G[p % 6], down[p / 6].each_ref()).map(|v| v as f32))
}

/// Computes the rows from `first` on into `planes`, those rows of each output.
fn winograd(conv: &Conv, x: &Map, first: usize, planes: &mut [&mut [f32]], finish: Finish) {
    let bands = conv.out.div_ceil(MR);
    // One more than needed: panels a power of two apart would share cache sets.
    let pitch = x.c + 1;
    let mut points = vec![[0.0; NR]; POINTS * pitch];
    let mut sums = vec![[[0.0; NR]; MR]; POINTS * bands];
    for top in (0..planes[0].len() / x.w).step_by(SQUARE) {
        for left in (0..x.w).step_by(SQUARE) {
            to_points(x, first + top, left, pitch, &mut points);
            for ((weights, panel), sums) in conv
                .packed
                .chunks_exact(bands * x.c)
                .zip(points.chunks_exact(pitch))
                .zip(sums.chunks_exact_mut(bands))
            {
                multiply(weights, x.c, &panel[..x.c], true, sums);
            }
            from_points(&sums, &conv.bias, finish, x.w, top, left, planes);
        }
    }
}

/// The input transform of a square's tiles, to `points[point * pitch + channel]`:
/// down on adjacent pixels, then across on tiles.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn to_points(x: &Map, top: usize, left: usize, pitch: usize, points: &mut [Lanes]) {
    // The square and a pixel around it, zero outside the map; wider for whole vectors.
    let mut window = [[0.0; 24]; SQUARE + 2];
    let mut lines = [[[0.0; 24]; 6]; TILE];
    for c in 0..x.c {
        let plane = x.plane(c);
        for (i, line) in window.iter_mut().enumerate() {
            let y = (top + i).wrapping_sub(1);
            if y >= x.h {
                continue;
            }
            let pixels = &plane[y * x.w..(y + 1) * x.w];
            if left > 0 {
                line[0] = pixels[left - 1];
            }
            let pixels = &pixels[left..];
            if let Some(whole) = pixels.first_chunk::<SQUARE>() {
                line[1..=SQUARE].copy_from_slice(whole);
                if let Some(&after) = pixels.get(SQUARE) {
                    line[SQUARE + 1] = after;
                }
            } else {
                line[1..=pixels.len()].copy_from_slice(pixels);
            }
        }
        for (r, lines) in lines.iter_mut().enumerate() {
            forward(std::array::from_fn(|i| &window[r * TILE + i]), lines);
        }
        for i in 0..6 {
            let mut d = [[0.0; NR]; 6];
            for r in 0..TILE {
                for t in 0..TILE {
                    for j in 0..6 {
                        d[j][r * TILE + t] = lines[r][i][t * TILE + j];
                    }
                }
            }
            let mut v = [[0.0; NR]; 6];
            forward(d.each_ref(), &mut v);
            for (j, v) in v.iter().enumerate() {
                points[(i * 6 + j) * pitch + c] = *v;
            }
        }
    }
}

/// One axis of the input transform, `Bᵀ d`.
#[inline(always)]
fn forward<const N: usize>(d: [&[f32; N]; 6], v: &mut [[f32; N]; 6]) {
    for x in 0..N {
        let (even1, odd1) = (d[4][x] - 4.0 * d[2][x], d[3][x] - 4.0 * d[1][x]);
        let (even2, odd2) = (d[4][x] - d[2][x], 2.0 * (d[3][x] - d[1][x]));
        v[0][x] = 4.0 * d[0][x] - 5.0 * d[2][x] + d[4][x];
        v[1][x] = even1 + odd1;
        v[2][x] = even1 - odd1;
        v[3][x] = even2 + odd2;
        v[4][x] = even2 - odd2;
        v[5][x] = 4.0 * d[1][x] - 5.0 * d[3][x] + d[5][x];
    }
}

/// The output transform of a square's tiles, from `sums[point * bands + band]` to
/// `planes`, `w` wide.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn from_points(
    sums: &[[Lanes; MR]],
    bias: &[f32],
    finish: Finish,
    w: usize,
    top: usize,
    left: usize,
    planes: &mut [&mut [f32]],
) {
    let bands = planes.len().div_ceil(MR);
    let mut down = [[[0.0; NR]; TILE]; 6];
    let mut tiles = [[[0.0; NR]; TILE]; TILE];
    let mut lines = [[0.0; NR]; SQUARE];
    for (o, (plane, &bias)) in planes.iter_mut().zip(bias).enumerate() {
        for (i, down) in down.iter_mut().enumerate() {
            let point = |j: usize| &sums[(i * 6 + j) * bands + o / MR][o % MR];
            inverse(std::array::from_fn(point), down);
        }
        for (x, tiles) in tiles.iter_mut().enumerate() {
            inverse(std::array::from_fn(|i| &down[i][x]), tiles);
        }
        for r in 0..TILE {
            for t in 0..TILE {
                for x in 0..TILE {
                    for y in 0..TILE {
                        lines[r * TILE + y][t * TILE + x] = tiles[x][y][r * TILE + t];
                    }
                }
            }
        }
        for (line, row) in lines.iter().zip(plane.chunks_exact_mut(w).skip(top)) {
            finish.apply(line, bias, &mut row[left..]);
        }
    }
}

/// One axis of the output transform, `Aᵀ m`.
#[inline(always)]
fn inverse(m: [&Lanes; 6], y: &mut [Lanes; TILE]) {
    for x in 0..NR {
        let (even1, odd1) = (m[1][x] + m[2][x], m[1][x] - m[2][x]);
        let (even2, odd2) = (m[3][x] + m[4][x], m[3][x] - m[4][x]);
        y[0][x] = m[0][x] + even1 + even2;
        y[1][x] = odd1 + 2.0 * odd2;
        y[2][x] = even1 + 4.0 * even2;
        y[3][x] = odd1 + 8.0 * odd2 + m[5][x];
    }
}

/// As [`winograd`], but summing over all taps, for runs of `N` pixels.
fn direct<const N: usize>(
    conv: &Conv,
    x: &Map,
    first: usize,
    planes: &mut [&mut [f32]],
    finish: Finish,
) {
    let w = x.w.div_ceil(conv.stride);
    let taps = conv.k * conv.k;
    let depth = x.c * taps;
    let channels = x.c.div_ceil(depth.div_ceil(DEPTH));
    let bands = conv.out.div_ceil(MR);
    let runs: Vec<(usize, usize)> = (0..planes[0].len() / w)
        .flat_map(|y| (0..w).step_by(N).map(move |left| (y, left)))
        .collect();
    let mut packed = vec![[0.0; NR]; PANELS * channels * taps];
    let mut sums = vec![[[0.0; NR]; MR]; PANELS * bands];
    for runs in runs.chunks(PANELS * NR / N) {
        for c0 in (0..x.c).step_by(channels) {
            let some = c0..(c0 + channels).min(x.c);
            let panel = some.len() * taps;
            pack::<N>(conv, x, some, first, runs, &mut packed);
            let panels = packed.chunks_exact(panel).take(runs.len().div_ceil(NR / N));
            for (panel, sums) in panels.zip(sums.chunks_exact_mut(bands)) {
                multiply(&conv.packed[c0 * taps..], depth, panel, c0 == 0, sums);
            }
        }
        scatter::<N>(&sums, &conv.bias, finish, w, runs, planes);
    }
}

/// Copies what every tap of `channels` reads for `runs`, each up to `N` pixels of a
/// row, to `packed[panel][channel * k * k + tap]`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn pack<const N: usize>(
    conv: &Conv,
    x: &Map,
    channels: Range<usize>,
    first: usize,
    runs: &[(usize, usize)],
    packed: &mut [Lanes],
) {
    let (k, stride, pad) = (conv.k, conv.stride, conv.k / 2);
    let depth = channels.len() * k * k;
    let (top, bottom) = (runs[0].0, runs[runs.len() - 1].0);
    let (height, width) = ((bottom - top) * stride + k, x.w + 2 * pad);
    // The rows read in a frame of zeros, and room for a run to read past the last.
    let mut rows = vec![0.0; height * width + N * stride];
    for (channel, c) in channels.enumerate() {
        let plane = x.plane(c);
        for (i, row) in rows.chunks_exact_mut(width).take(height).enumerate() {
            let y = ((first + top) * stride + i).wrapping_sub(pad);
            if y < x.h {
                row[pad..pad + x.w].copy_from_slice(&plane[y * x.w..(y + 1) * x.w]);
            }
        }
        for tap in 0..k * k {
            let rows = &rows[tap / k * width + tap % k..];
            let panels = packed[channel * k * k + tap..].iter_mut().step_by(depth);
            for (lanes, runs) in panels.zip(runs.chunks(NR / N)) {
                let lanes = lanes.as_chunks_mut::<N>().0;
                for (lanes, &(y, left)) in lanes.iter_mut().zip(runs) {
                    let row = &rows[((y - top) * width + left) * stride..];
                    if stride == 1 {
                        lanes.copy_from_slice(&row[..N]);
                    } else {
                        let row = &row[..2 * N - 1];
                        *lanes = std::array::from_fn(|i| row[2 * i]);
                    }
                }
            }
        }
    }
}

/// Takes `sums[panel * bands + band]` to `runs` of `N` pixels in `planes`, `w` wide.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn scatter<const N: usize>(
    sums: &[[Lanes; MR]],
    bias: &[f32],
    finish: Finish,
    w: usize,
    runs: &[(usize, usize)],
    planes: &mut [&mut [f32]],
) {
    let bands = planes.len().div_ceil(MR);
    for (o, (plane, &bias)) in planes.iter_mut().zip(bias).enumerate() {
        for (sums, runs) in sums.chunks_exact(bands).zip(runs.chunks(NR / N)) {
            let sums = sums[o / MR][o % MR].as_chunks::<N>().0;
            for (sums, &(y, left)) in sums.iter().zip(runs) {
                let row = &mut plane[y * w..(y + 1) * w];
                finish.apply(sums, bias, &mut row[left..]);
            }
        }
    }
}

/// A panel times every band's weights, which lie `depth` apart:
/// `sums[band][r][x] = Σ_d weights[band][d][r] · panel[d][x]`, added to what is
/// there unless `fresh`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn multiply(
    weights: &[[f32; MR]],
    depth: usize,
    panel: &[Lanes],
    fresh: bool,
    sums: &mut [[Lanes; MR]],
) {
    for (weights, sums) in weights.chunks(depth).zip(sums) {
        let mut acc = if fresh { [[0.0; NR]; MR] } else { *sums };
        for (weights, lanes) in weights.iter().zip(panel) {
            for (acc, &weight) in acc.iter_mut().zip(weights) {
                for (v, &x) in acc.iter_mut().zip(lanes) {
                    *v += weight * x;
                }
            }
        }
        *sums = acc;
    }
}

/// How sums become outputs: added to what is there, clamped at zero.
#[derive(Clone, Copy)]
struct Finish {
    add: bool,
    relu: bool,
}

impl Finish {
    /// Finishes a row's next `N` pixels, or as many as are left.
    #[inline(always)]
    fn apply<const N: usize>(self, sums: &[f32; N], bias: f32, row: &mut [f32]) {
        if let Some(row) = row.first_chunk_mut::<N>() {
            // Computed aside, or the compiler fears `row` overlaps `sums` and goes scalar.
            let mut y = if self.add { *row } else { [0.0; N] };
            for (y, s) in y.iter_mut().zip(sums) {
                *y += s + bias;
            }
            if self.relu {
                y = y.map(|y| y.max(0.0));
            }
            *row = y;
        } else {
            for (y, s) in row.iter_mut().zip(sums) {
                *y = if self.add { *y } else { 0.0 } + (s + bias);
                if self.relu {
                    *y = y.max(0.0);
                }
            }
        }
    }
}

#[derive(Debug)]
struct Bottleneck {
    reduce: Conv,
    middle: Conv,
    expand: Conv,
    shortcut: Option<Conv>,
}

impl Bottleneck {
    fn run(&self, x: &mut Map, [a, b]: &mut [Map; 2]) {
        self.reduce.run(x, a, true);
        self.middle.run(a, b, true);
        if let Some(shortcut) = &self.shortcut {
            shortcut.run(x, a, false);
            std::mem::swap(x, a);
        }
        self.expand.add(b, x, true);
    }
}

#[derive(Debug)]
struct Basic(Conv, Conv);

impl Basic {
    fn run(&self, x: &mut Map, spare: &mut Map) {
        self.0.run(x, spare, true);
        self.1.add(spare, x, true);
    }
}

#[derive(Debug)]
enum Fuse {
    Same,
    Up(Conv),
    Down(Vec<Conv>, Conv),
}

impl Fuse {
    fn add(&self, x: &Map, y: &mut Map) {
        match self {
            Self::Same => {}
            Self::Up(conv) => conv.add_resized(x, y),
            Self::Down(first, last) => {
                let mut x = Cow::Borrowed(x);
                for conv in first {
                    let mut next = Map::default();
                    conv.run(&x, &mut next, true);
                    x = Cow::Owned(next);
                }
                last.add(&x, y, false);
            }
        }
    }
}

#[derive(Debug)]
struct Module {
    branches: Vec<Vec<Basic>>,
    fuse: Vec<Vec<Fuse>>,
}

impl Module {
    fn load(t: &Tensors<'_>, name: &str, n: usize) -> Result<Self> {
        let branches = (0..n)
            .map(|b| {
                let c = WIDTHS[b];
                (0..4)
                    .map(|k| {
                        let at = format!("{name}.branches.{b}.{k}");
                        Ok(Basic(
                            t.conv(&format!("{at}.conv1"), &format!("{at}.bn1"), c, c, (3, 1))?,
                            t.conv(&format!("{at}.conv2"), &format!("{at}.bn2"), c, c, (3, 1))?,
                        ))
                    })
                    .collect::<Result<_>>()
            })
            .collect::<Result<_>>()?;
        let fuse = (0..n)
            .map(|i| {
                (0..n)
                    .map(|j| {
                        let at = format!("{name}.fuse_layers.{i}.{j}");
                        Ok(match j.cmp(&i) {
                            std::cmp::Ordering::Equal => Fuse::Same,
                            std::cmp::Ordering::Greater => Fuse::Up(t.conv(
                                &format!("{at}.0"),
                                &format!("{at}.1"),
                                WIDTHS[i],
                                WIDTHS[j],
                                (1, 1),
                            )?),
                            std::cmp::Ordering::Less => {
                                let conv = |k: usize, out: usize| {
                                    t.conv(
                                        &format!("{at}.{k}.0"),
                                        &format!("{at}.{k}.1"),
                                        out,
                                        WIDTHS[j],
                                        (3, 2),
                                    )
                                };
                                let last = i - j - 1;
                                Fuse::Down(
                                    (0..last)
                                        .map(|k| conv(k, WIDTHS[j]))
                                        .collect::<Result<_>>()?,
                                    conv(last, WIDTHS[i])?,
                                )
                            }
                        })
                    })
                    .collect::<Result<_>>()
            })
            .collect::<Result<_>>()?;
        Ok(Self { branches, fuse })
    }

    /// Runs every branch of `x` in place, using a map each of `spare`.
    fn run(&self, x: &mut [Map], spare: &mut [Map]) {
        let mut pairs: Vec<_> = x.iter_mut().zip(&mut *spare).collect();
        each(&mut pairs, |b, (x, spare)| {
            for block in &self.branches[b] {
                block.run(x, spare);
            }
        });
        each(spare, |i, y| {
            y.data.copy_from_slice(&x[i].data);
            for (fuse, x) in self.fuse[i].iter().zip(&*x) {
                fuse.add(x, y);
            }
            y.clamp();
        });
        x.swap_with_slice(spare);
    }
}

/// The landmark network: a normalised `3 x 256 x 256` picture in, `28 x 64 x 64`
/// heatmaps out.
#[derive(Debug)]
pub struct Hrnet {
    stem: [Conv; 2],
    layer1: Vec<Bottleneck>,
    transitions: [Conv; 4],
    stages: [Vec<Module>; 3],
    /// Each branch's part of the head's first convolution.
    join: [Conv; 4],
    head: Conv,
}

impl Hrnet {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let t = Tensors::parse(bytes)?;
        let stem = [
            t.conv("backbone.conv1", "backbone.bn1", 64, 3, (3, 2))?,
            t.conv("backbone.conv2", "backbone.bn2", 64, 64, (3, 2))?,
        ];
        let layer1 = (0..4)
            .map(|b| {
                let at = format!("backbone.layer1.{b}");
                let inp = if b == 0 { 64 } else { 256 };
                let conv = |i: usize, out, inp, k| {
                    t.conv(
                        &format!("{at}.conv{i}"),
                        &format!("{at}.bn{i}"),
                        out,
                        inp,
                        k,
                    )
                };
                Ok(Bottleneck {
                    reduce: conv(1, 64, inp, (1, 1))?,
                    middle: conv(2, 64, 64, (3, 1))?,
                    expand: conv(3, 256, 64, (1, 1))?,
                    shortcut: (b == 0)
                        .then(|| {
                            t.conv(
                                &format!("{at}.downsample.0"),
                                &format!("{at}.downsample.1"),
                                256,
                                64,
                                (1, 1),
                            )
                        })
                        .transpose()?,
                })
            })
            .collect::<Result<_>>()?;
        let transitions = [
            t.conv(
                "backbone.transition1.0.0",
                "backbone.transition1.0.1",
                18,
                256,
                (3, 1),
            )?,
            t.conv(
                "backbone.transition1.1.0.0",
                "backbone.transition1.1.0.1",
                36,
                256,
                (3, 2),
            )?,
            t.conv(
                "backbone.transition2.2.0.0",
                "backbone.transition2.2.0.1",
                72,
                36,
                (3, 2),
            )?,
            t.conv(
                "backbone.transition3.3.0.0",
                "backbone.transition3.3.0.1",
                144,
                72,
                (3, 2),
            )?,
        ];
        let stage = |s: usize, modules: usize| {
            (0..modules)
                .map(|m| Module::load(&t, &format!("backbone.stage{s}.{m}"), s))
                .collect::<Result<Vec<_>>>()
        };
        let wide: usize = WIDTHS.iter().sum();
        let at = "keypoint_head.final_layer";
        let bn = format!("{at}.1");
        let (weights, mut bias) =
            t.folded(&format!("{at}.0"), true, Some(&bn), &[wide, wide, 1, 1])?;
        // The head upsamples the branches, then convolves them as one map. Either order
        // gives the same sums, so convolve first, on fewer pixels, and add the bias once.
        let mut from = 0;
        let join = WIDTHS.map(|width| {
            let rows = weights.chunks_exact(wide);
            let part: Vec<f32> = rows
                .flat_map(|row| &row[from..from + width])
                .copied()
                .collect();
            let conv = Conv::new(&part, &bias, wide, width, (1, 1));
            from += width;
            bias.fill(0.0);
            conv
        });
        let (weights, bias) = t.folded(&format!("{at}.3"), true, None, &[CHANNELS, wide, 1, 1])?;
        let head = Conv::new(&weights, &bias, CHANNELS, wide, (1, 1));
        Ok(Self {
            stem,
            layer1,
            transitions,
            stages: [stage(2, 1)?, stage(3, 4)?, stage(4, 3)?],
            join,
            head,
        })
    }

    pub fn run(&self, picture: &Map) -> Map {
        // The stem's map becomes `x` in the first block. Room in it for the head's map
        // spares the page faults of another.
        let wide = Map {
            data: vec![0.0; self.head.inp * HEAT * HEAT],
            ..Map::default()
        };
        let (mut x, mut spare) = (Map::default(), [wide, Map::default()]);
        self.stem[0].run(picture, &mut spare[0], true);
        self.stem[1].run(&spare[0], &mut x, true);
        for block in &self.layer1 {
            block.run(&mut x, &mut spare);
        }
        let [keep, down1, down2, down3] = &self.transitions;
        let mut y = vec![Map::default(); 2];
        keep.run(&x, &mut y[0], true);
        down1.run(&x, &mut y[1], true);
        let mut spare = Vec::new();
        for (stage, down) in self.stages.iter().zip([None, Some(down2), Some(down3)]) {
            if let Some(down) = down
                && let Some(last) = y.last()
            {
                let mut next = Map::default();
                down.run(last, &mut next, true);
                y.push(next);
            }
            spare.resize_with(y.len(), Map::default);
            for module in stage {
                module.run(&mut y, &mut spare);
            }
        }
        let [keep, up @ ..] = &self.join;
        keep.run(&y[0], &mut x, false);
        for (conv, y) in up.iter().zip(&y[1..]) {
            conv.add_resized(y, &mut x);
        }
        x.clamp();
        let mut heat = Map::default();
        self.head.run(&x, &mut heat, false);
        heat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsampling_matches_torch_with_unaligned_corners() {
        let x = Map {
            c: 1,
            h: 2,
            w: 2,
            data: vec![0.0, 1.0, 2.0, 3.0],
        };
        let down = [0.0, 0.5, 1.5, 2.0];
        let across = [0.0, 0.25, 0.75, 1.0];
        let expected: Vec<f32> = down
            .iter()
            .flat_map(|d| across.iter().map(move |a| d + a))
            .collect();
        let mut y = Map {
            c: 1,
            h: 4,
            w: 4,
            data: vec![0.0; 16],
        };
        add_resized(&x, &mut y);
        assert_eq!(y.data, expected);
    }

    #[test]
    fn a_strided_padded_convolution_sums_its_windows() {
        let x = Map {
            c: 1,
            h: 4,
            w: 4,
            data: (0..16).map(|v| v as f32).collect(),
        };
        let mut weights = vec![1.0; 9];
        weights.extend([0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        let conv = Conv::new(&weights, &[0.0, 0.5], 2, 1, (3, 2));
        let mut y = Map::default();
        conv.run(&x, &mut y, false);
        assert_eq!((y.c, y.h, y.w), (2, 2, 2));
        assert_eq!(y.data, [10.0, 24.0, 51.0, 90.0, 0.5, 2.5, 8.5, 10.5]);
    }

    fn naive(x: &Map, weights: &[f32], bias: &[f32], out: usize, k: usize, stride: usize) -> Map {
        let pad = k / 2;
        let (h, w) = (
            (x.h + 2 * pad - k) / stride + 1,
            (x.w + 2 * pad - k) / stride + 1,
        );
        let mut data = Vec::new();
        for o in 0..out {
            for y in 0..h {
                for xo in 0..w {
                    let mut sum = bias[o];
                    for c in 0..x.c {
                        for ky in 0..k {
                            for kx in 0..k {
                                let (iy, ix) = (y * stride + ky, xo * stride + kx);
                                if (pad..x.h + pad).contains(&iy) && (pad..x.w + pad).contains(&ix)
                                {
                                    sum += weights[((o * x.c + c) * k + ky) * k + kx]
                                        * x.plane(c)[(iy - pad) * x.w + ix - pad];
                                }
                            }
                        }
                    }
                    data.push(sum);
                }
            }
        }
        Map { c: out, h, w, data }
    }

    #[test]
    fn every_convolution_path_matches_a_direct_sum() {
        let (plain, winograd, strided) = ((1, 1), (3, 1), (3, 2));
        let mut cases = Vec::new();
        for shape in [plain, winograd, strided] {
            let sizes = [(1, 1), (3, 2), (7, 11), (8, 8), (16, 16), (18, 67)];
            cases.extend(sizes.map(|size| (5, 3, shape, size)));
        }
        // Deep enough to be summed in parts.
        cases.extend([(7, 300, plain, (3, 20)), (7, 40, strided, (7, 11))]);
        // Too wide for Winograd.
        cases.extend([(103, 101, winograd, (3, 5)), (103, 101, winograd, (2, 19))]);
        // Enough work for several tasks.
        cases.push((64, 40, plain, (64, 64)));
        cases.push((40, 40, winograd, (130, 3)));
        cases.push((66, 16, strided, (65, 67)));

        for (out, inp, (k, stride), (h, w)) in cases {
            let x = Map {
                c: inp,
                h,
                w,
                data: (0..inp * h * w).map(|v| (v % 13) as f32 - 6.0).collect(),
            };
            let bias: Vec<f32> = (0..out).map(|v| v as f32 - 2.0).collect();
            let weights: Vec<f32> = (0..out * inp * k * k)
                .map(|v| ((v * 7) % 11) as f32 / 4.0 - 1.0)
                .collect();
            let conv = Conv::new(&weights, &bias, out, inp, (k, stride));
            let sums = naive(&x, &weights, &bias, out, k, stride);
            let before = Map {
                data: (0..sums.data.len()).map(|v| (v % 3) as f32).collect(),
                ..sums
            };
            // These sums are exact in single precision, but for Winograd's thirds.
            let tolerance = if conv.winograd { 1e-3 } else { 0.0 };
            for (add, relu) in [(false, true), (true, false), (true, true)] {
                let mut y = before.clone();
                if add {
                    conv.add(&x, &mut y, relu);
                } else {
                    conv.run(&x, &mut y, relu);
                }
                assert_eq!((y.c, y.h, y.w), (out, sums.h, sums.w));
                for (i, y) in y.data.iter().enumerate() {
                    let sum = sums.data[i] + if add { before.data[i] } else { 0.0 };
                    let expected = if relu { sum.max(0.0) } else { sum };
                    assert!(
                        (y - expected).abs() <= tolerance,
                        "{out}x{inp} k{k} s{stride} on {h}x{w}, add {add}, relu {relu}: \
                         {y} at {i}, not {expected}"
                    );
                }
            }
        }
    }
}
