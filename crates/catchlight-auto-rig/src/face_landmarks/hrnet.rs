//! HRNetV2-W18 with a 1x1 heatmap head, laid out as mmpose's top-down
//! anime-face checkpoint names its tensors, with batch norms folded in.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::Deserialize;

use crate::error::{Result, RigError};
use crate::ops::par;

pub const INPUT: usize = 256;
pub const HEAT: usize = 64;
pub const CHANNELS: usize = 28;
const WIDTHS: [usize; 4] = [18, 36, 72, 144];
const EPS: f64 = 1e-5;

/// Rows of output computed together; packed weights interleave this many.
const MR: usize = 6;
const NR: usize = 16;
const BLOCKS_PER_TASK: usize = 4;
const COLUMNS_PER_TASK: usize = 128;
const DEPTH_BLOCK: usize = 256;

/// A channel-major feature map, `data[(c * h + y) * w + x]`.
#[derive(Debug, Clone, PartialEq)]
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

    fn sum(mut self, other: &Self) -> Self {
        for (a, b) in self.data.iter_mut().zip(&other.data) {
            *a += b;
        }
        self
    }

    fn relu(mut self) -> Self {
        for v in &mut self.data {
            *v = v.max(0.0);
        }
        self
    }

    /// Bilinear, `align_corners=False`, as `torch.nn.functional.interpolate`.
    pub fn resized(&self, h: usize, w: usize) -> Self {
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
        let (ys, xs) = (taps(self.h, h), taps(self.w, w));
        let mut data = Vec::with_capacity(self.c * h * w);
        for c in 0..self.c {
            let plane = self.plane(c);
            for &(y0, y1, ty) in &ys {
                let (r0, r1) = (&plane[y0 * self.w..], &plane[y1 * self.w..]);
                data.extend(xs.iter().map(|&(x0, x1, tx)| {
                    let top = r0[x0] + (r0[x1] - r0[x0]) * tx;
                    let bottom = r1[x0] + (r1[x1] - r1[x0]) * tx;
                    top + (bottom - top) * ty
                }));
            }
        }
        Self {
            c: self.c,
            h,
            w,
            data,
        }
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

    fn conv(&self, conv: &str, bn: &str, out: usize, inp: usize, k: usize) -> Result<Conv> {
        self.folded(conv, false, Some(bn), out, inp, k)
    }

    fn folded(
        &self,
        conv: &str,
        biased: bool,
        bn: Option<&str>,
        out: usize,
        inp: usize,
        k: usize,
    ) -> Result<Conv> {
        let mut weights = self.get(&format!("{conv}.weight"), &[out, inp, k, k])?;
        let mut bias = if biased {
            self.get(&format!("{conv}.bias"), &[out])?
        } else {
            vec![0.0; out]
        };
        if let Some(bn) = bn {
            let part = |p: &str| self.get(&format!("{bn}.{p}"), &[out]);
            let (gamma, beta) = (part("weight")?, part("bias")?);
            let (mean, var) = (part("running_mean")?, part("running_var")?);
            let row = inp * k * k;
            for o in 0..out {
                let scale = f64::from(gamma[o]) / (f64::from(var[o]) + EPS).sqrt();
                for w in &mut weights[o * row..(o + 1) * row] {
                    *w = (f64::from(*w) * scale) as f32;
                }
                bias[o] =
                    (f64::from(beta[o]) + (f64::from(bias[o]) - f64::from(mean[o])) * scale) as f32;
            }
        }
        Ok(Conv::new(&weights, &bias, out, inp, k))
    }
}

/// A square convolution with padding `k / 2`, weights packed for [`gemm`].
#[derive(Debug, Clone)]
pub struct Conv {
    out: usize,
    inp: usize,
    k: usize,
    stride: usize,
    /// `[out / MR][inp * k * k][MR]`, rows past `out` zero.
    packed: Vec<f32>,
    bias: Vec<f32>,
}

impl Conv {
    pub fn new(weights: &[f32], bias: &[f32], out: usize, inp: usize, k: usize) -> Self {
        let depth = inp * k * k;
        let blocks = out.div_ceil(MR);
        let mut packed = vec![0.0; blocks * depth * MR];
        for o in 0..out {
            let (q, r) = (o / MR, o % MR);
            for (d, &w) in weights[o * depth..(o + 1) * depth].iter().enumerate() {
                packed[(q * depth + d) * MR + r] = w;
            }
        }
        let mut padded = bias.to_vec();
        padded.resize(blocks * MR, 0.0);
        Self {
            out,
            inp,
            k,
            stride: 1,
            packed,
            bias: padded,
        }
    }

    #[must_use]
    pub const fn strided(mut self) -> Self {
        self.stride = 2;
        self
    }

    pub fn run(&self, x: &Map, add: Option<&Map>, relu: bool) -> Map {
        debug_assert_eq!(x.c, self.inp);
        let pad = self.k / 2;
        let h = (x.h + 2 * pad - self.k) / self.stride + 1;
        let w = (x.w + 2 * pad - self.k) / self.stride + 1;
        let depth = self.inp * self.k * self.k;
        let (source, starts, row): (Cow<'_, [f32]>, Vec<usize>, usize) = match (self.k, self.stride)
        {
            (1, 1) => (
                Cow::Borrowed(&x.data[..]),
                (0..depth).map(|d| d * h * w).collect(),
                w,
            ),
            // Each tap's column is a run of the zero-padded input when the
            // output keeps the padded width; the two extra columns are dropped.
            (3, 1) => {
                let row = w + 2;
                let plane = (h + 2) * row;
                let starts = (0..depth)
                    .map(|d| d / 9 * plane + d % 9 / 3 * row + d % 3)
                    .collect();
                (Cow::Owned(padded(x)), starts, row)
            }
            _ => (
                Cow::Owned(im2col(x, self.k, self.stride, h, w)),
                (0..depth).map(|d| d * h * w).collect(),
                w,
            ),
        };
        let out = Out {
            m: self.out,
            h,
            w,
            row,
        };
        let data = gemm(
            &self.packed,
            &self.bias,
            &source,
            &starts,
            out,
            add.map(|a| &a.data[..]),
            relu,
        );
        Map {
            c: self.out,
            h,
            w,
            data,
        }
    }
}

/// Each plane framed by one zero pixel, then two zeros so the last tap's run
/// stays inside.
fn padded(x: &Map) -> Vec<f32> {
    let row = x.w + 2;
    let mut out = vec![0.0; x.c * (x.h + 2) * row + 2];
    for (c, plane) in out.chunks_exact_mut((x.h + 2) * row).enumerate() {
        let source = x.plane(c);
        for (y, line) in plane.chunks_exact_mut(row).skip(1).take(x.h).enumerate() {
            line[1..=x.w].copy_from_slice(&source[y * x.w..(y + 1) * x.w]);
        }
    }
    out
}

/// Rows `(c * k + ky) * k + kx`, columns `y * w + x`, as the weights lay out.
fn im2col(x: &Map, k: usize, stride: usize, h: usize, w: usize) -> Vec<f32> {
    let pad = k / 2;
    let mut out = vec![0.0; x.c * k * k * h * w];
    for (c, part) in out.chunks_exact_mut(k * k * h * w).enumerate() {
        let plane = x.plane(c);
        for (tap, rows) in part.chunks_exact_mut(h * w).enumerate() {
            let (ky, kx) = (tap / k, tap % k);
            for (oy, row) in rows.chunks_exact_mut(w).enumerate() {
                let Some(iy) = (oy * stride + ky).checked_sub(pad).filter(|&y| y < x.h) else {
                    continue;
                };
                let source = &plane[iy * x.w..(iy + 1) * x.w];
                for (ox, value) in row.iter_mut().enumerate() {
                    if let Some(&v) = (ox * stride + kx)
                        .checked_sub(pad)
                        .and_then(|ix| source.get(ix))
                    {
                        *value = v;
                    }
                }
            }
        }
    }
    out
}

/// The product's shape: `m` maps of `h x w`, computed `row` columns wide.
#[derive(Debug, Clone, Copy)]
struct Out {
    m: usize,
    h: usize,
    w: usize,
    row: usize,
}

impl Out {
    /// Runs of computed columns `[c0, c0 + len)` that land in the map:
    /// `(offset in the run, index in a plane, length)`.
    fn kept(self, c0: usize, len: usize) -> Vec<(usize, usize, usize)> {
        let mut runs = Vec::new();
        let mut col = c0;
        while col < c0 + len {
            let (y, x) = (col / self.row, col % self.row);
            let end = ((y + 1) * self.row).min(c0 + len);
            if x < self.w {
                let stop = (y * self.row + self.w).min(end);
                runs.push((col - c0, y * self.w + x, stop - col));
            }
            col = end;
        }
        runs
    }
}

/// `out[o][p] = bias[o] + Σ_d a[o][d] · b[starts[d] + p] (+ add[o][p])`, then
/// clamped at zero if asked; `a` packed as [`Conv::packed`].
fn gemm(
    a: &[f32],
    bias: &[f32],
    b: &[f32],
    starts: &[usize],
    out: Out,
    add: Option<&[f32]>,
    relu: bool,
) -> Vec<f32> {
    let (depth, n, plane) = (starts.len(), out.h * out.row, out.h * out.w);
    let columns: Vec<_> = (0..n)
        .step_by(COLUMNS_PER_TASK)
        .map(|start| {
            let w = COLUMNS_PER_TASK.min(n - start);
            (start, w, out.kept(start, w))
        })
        .collect();
    let mut data = vec![0.0; out.m * plane];
    // Each worker owns whole output planes. Reuse the same accumulator for
    // successive column blocks and scatter only the unpadded runs.
    let compute = |(block, channels): (usize, &mut [f32])| {
        let mut rows = [0.0; MR * COLUMNS_PER_TASK];
        for &(c0, w, ref kept) in &columns {
            for (offset, chunk) in channels.chunks_mut(MR * plane).enumerate() {
                let q = block * BLOCKS_PER_TASK + offset;
                let rows = &mut rows[..MR * w];
                for (r, row) in rows.chunks_exact_mut(w).enumerate() {
                    row.fill(bias[q * MR + r]);
                }
                let packed = &a[q * depth * MR..(q + 1) * depth * MR];
                for d0 in (0..depth).step_by(DEPTH_BLOCK) {
                    let d1 = (d0 + DEPTH_BLOCK).min(depth);
                    kernel(&packed[d0 * MR..d1 * MR], b, &starts[d0..d1], c0, w, rows);
                }
                for (r, dest) in chunk.chunks_exact_mut(plane).enumerate() {
                    let o = q * MR + r;
                    for &(j, at, len) in kept {
                        let run = &mut dest[at..at + len];
                        run.copy_from_slice(&rows[r * w + j..r * w + j + len]);
                        if let Some(add) = add {
                            for (v, a) in run.iter_mut().zip(&add[o * plane + at..]) {
                                *v += a;
                            }
                        }
                        if relu {
                            for v in run {
                                *v = v.max(0.0);
                            }
                        }
                    }
                }
            }
        }
    };
    let size = MR * BLOCKS_PER_TASK * plane;
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        data.par_chunks_mut(size).enumerate().for_each(compute);
    }
    #[cfg(target_arch = "wasm32")]
    data.chunks_mut(size).enumerate().for_each(compute);
    data
}

/// Accumulates `MR` rows of `w` columns:
/// `rows[r][x] += Σ_d a[d][r] · b[starts[d] + c0 + x]`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    multiversion::multiversion(targets("x86_64+avx2"))
)]
fn kernel(a: &[f32], b: &[f32], starts: &[usize], c0: usize, w: usize, rows: &mut [f32]) {
    let full = w - w % NR;
    for x in (0..full).step_by(NR) {
        let mut acc = [[0.0f32; NR]; MR];
        for (weights, &start) in a.as_chunks::<MR>().0.iter().zip(starts) {
            let Some(column) = b[start + c0 + x..].first_chunk::<NR>() else {
                break;
            };
            for (acc, &weight) in acc.iter_mut().zip(weights) {
                for (v, &c) in acc.iter_mut().zip(column) {
                    *v += weight * c;
                }
            }
        }
        for (r, acc) in acc.iter().enumerate() {
            for (v, a) in rows[r * w + x..r * w + x + NR].iter_mut().zip(acc) {
                *v += a;
            }
        }
    }
    for x in full..w {
        for (weights, &start) in a.as_chunks::<MR>().0.iter().zip(starts) {
            let c = b[start + c0 + x];
            for (r, &weight) in weights.iter().enumerate() {
                rows[r * w + x] += weight * c;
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
    fn run(&self, x: &Map) -> Map {
        let y = self.reduce.run(x, None, true);
        let y = self.middle.run(&y, None, true);
        let shortcut = self.shortcut.as_ref().map(|s| s.run(x, None, false));
        self.expand
            .run(&y, Some(shortcut.as_ref().unwrap_or(x)), true)
    }
}

#[derive(Debug)]
struct Basic(Conv, Conv);

impl Basic {
    fn run(&self, x: &Map) -> Map {
        let y = self.0.run(x, None, true);
        self.1.run(&y, Some(x), true)
    }
}

#[derive(Debug)]
enum Fuse {
    Same,
    Up(Conv),
    Down(Vec<Conv>),
}

impl Fuse {
    fn run(&self, x: &Map, (h, w): (usize, usize)) -> Option<Map> {
        match self {
            Self::Same => None,
            Self::Up(conv) => Some(conv.run(x, None, false).resized(h, w)),
            Self::Down(convs) => {
                let mut y = Cow::Borrowed(x);
                for (i, conv) in convs.iter().enumerate() {
                    y = Cow::Owned(conv.run(&y, None, i + 1 < convs.len()));
                }
                Some(y.into_owned())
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
                            t.conv(&format!("{at}.conv1"), &format!("{at}.bn1"), c, c, 3)?,
                            t.conv(&format!("{at}.conv2"), &format!("{at}.bn2"), c, c, 3)?,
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
                                1,
                            )?),
                            std::cmp::Ordering::Less => Fuse::Down(
                                (0..i - j)
                                    .map(|k| {
                                        let out =
                                            if k + 1 == i - j { WIDTHS[i] } else { WIDTHS[j] };
                                        Ok(t.conv(
                                            &format!("{at}.{k}.0"),
                                            &format!("{at}.{k}.1"),
                                            out,
                                            WIDTHS[j],
                                            3,
                                        )?
                                        .strided())
                                    })
                                    .collect::<Result<_>>()?,
                            ),
                        })
                    })
                    .collect::<Result<_>>()
            })
            .collect::<Result<_>>()?;
        Ok(Self { branches, fuse })
    }

    fn run(&self, x: &[Map]) -> Vec<Map> {
        let indices: Vec<usize> = (0..self.branches.len()).collect();
        let x = par::map(&indices, |&b| {
            let mut y = Cow::Borrowed(&x[b]);
            for block in &self.branches[b] {
                y = Cow::Owned(block.run(&y));
            }
            y.into_owned()
        });
        par::map(&indices, |&i| {
            let size = (x[i].h, x[i].w);
            self.fuse[i]
                .iter()
                .zip(&x)
                .filter_map(|(f, x)| f.run(x, size))
                .fold(x[i].clone(), |sum, y| sum.sum(&y))
                .relu()
        })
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
    head: [Conv; 2],
}

impl Hrnet {
    pub fn load(bytes: &[u8]) -> Result<Self> {
        let t = Tensors::parse(bytes)?;
        let stem = [
            t.conv("backbone.conv1", "backbone.bn1", 64, 3, 3)?
                .strided(),
            t.conv("backbone.conv2", "backbone.bn2", 64, 64, 3)?
                .strided(),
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
                    reduce: conv(1, 64, inp, 1)?,
                    middle: conv(2, 64, 64, 3)?,
                    expand: conv(3, 256, 64, 1)?,
                    shortcut: (b == 0)
                        .then(|| {
                            t.conv(
                                &format!("{at}.downsample.0"),
                                &format!("{at}.downsample.1"),
                                256,
                                64,
                                1,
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
                3,
            )?,
            t.conv(
                "backbone.transition1.1.0.0",
                "backbone.transition1.1.0.1",
                36,
                256,
                3,
            )?
            .strided(),
            t.conv(
                "backbone.transition2.2.0.0",
                "backbone.transition2.2.0.1",
                72,
                36,
                3,
            )?
            .strided(),
            t.conv(
                "backbone.transition3.3.0.0",
                "backbone.transition3.3.0.1",
                144,
                72,
                3,
            )?
            .strided(),
        ];
        let stage = |s: usize, modules: usize| {
            (0..modules)
                .map(|m| Module::load(&t, &format!("backbone.stage{s}.{m}"), s))
                .collect::<Result<Vec<_>>>()
        };
        let wide: usize = WIDTHS.iter().sum();
        let head = [
            t.folded(
                "keypoint_head.final_layer.0",
                true,
                Some("keypoint_head.final_layer.1"),
                wide,
                wide,
                1,
            )?,
            t.folded("keypoint_head.final_layer.3", true, None, CHANNELS, wide, 1)?,
        ];
        Ok(Self {
            stem,
            layer1,
            transitions,
            stages: [stage(2, 1)?, stage(3, 4)?, stage(4, 3)?],
            head,
        })
    }

    pub fn run(&self, x: &Map) -> Map {
        let x = self.stem[0].run(x, None, true);
        let mut x = self.stem[1].run(&x, None, true);
        for block in &self.layer1 {
            x = block.run(&x);
        }
        let [keep, down1, down2, down3] = &self.transitions;
        let mut y = vec![keep.run(&x, None, true), down1.run(&x, None, true)];
        for (stage, down) in self.stages.iter().zip([None, Some(down2), Some(down3)]) {
            if let Some(down) = down
                && let Some(last) = y.last()
            {
                let next = down.run(last, None, true);
                y.push(next);
            }
            for module in stage {
                y = module.run(&y);
            }
        }
        let (h, w) = (y[0].h, y[0].w);
        let mut data = Vec::with_capacity(self.head[0].inp * h * w);
        for (i, branch) in y.iter().enumerate() {
            if i == 0 {
                data.extend_from_slice(&branch.data);
            } else {
                data.extend(branch.resized(h, w).data);
            }
        }
        let joined = Map {
            c: self.head[0].inp,
            h,
            w,
            data,
        };
        let hidden = self.head[0].run(&joined, None, true);
        self.head[1].run(&hidden, None, false)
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
        assert_eq!(x.resized(4, 4).data, expected);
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
        let conv = Conv::new(&weights, &[0.0, 0.5], 2, 1, 3).strided();
        let y = conv.run(&x, None, false);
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
        let (inp, out) = (3, 5);
        let x = Map {
            c: inp,
            h: 7,
            w: 11,
            data: (0..inp * 77).map(|v| (v % 13) as f32 - 6.0).collect(),
        };
        let bias: Vec<f32> = (0..out).map(|v| v as f32 - 2.0).collect();
        for (k, stride) in [(1, 1), (3, 1), (3, 2)] {
            let weights: Vec<f32> = (0..out * inp * k * k)
                .map(|v| ((v * 7) % 11) as f32 / 4.0 - 1.0)
                .collect();
            let mut conv = Conv::new(&weights, &bias, out, inp, k);
            if stride == 2 {
                conv = conv.strided();
            }
            let expected = naive(&x, &weights, &bias, out, k, stride);
            let residual = Map {
                data: (0..expected.data.len()).map(|v| (v % 3) as f32).collect(),
                ..expected
            };
            assert_eq!(conv.run(&x, None, false), expected, "k{k} s{stride}");
            let summed = expected.sum(&residual).relu();
            assert_eq!(
                conv.run(&x, Some(&residual), true),
                summed,
                "k{k} s{stride}"
            );
        }
    }
}
