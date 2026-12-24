use crate::grid::{Grid, Mask, Rgb, Rgba8};
use crate::layers::{Blend, Layers, Part};
use crate::ops::color::srgb_to_lab;
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::math::{gradient, interp, linspace, median, median_rgb, smoothstep};
use crate::ops::sample::{at_rgb, distance_scaled};

fn skin_tone(part: &Part, xs: [f64; 2], ys: [f64; 2]) -> Option<[f32; 3]> {
    let [px, py, pw, ph] = part.place;
    let (h, w) = part.image.shape();
    let [x0, x1] = xs.map(|x| ((x - px) / pw * w as f64).round_ties_even());
    let [y0, y1] = ys.map(|y| ((y - py) / ph * h as f64).round_ties_even());
    if x0 < 0.0 || y0 < 0.0 || x1 > w as f64 || y1 > h as f64 {
        return None;
    }
    let mut opaque = Vec::new();
    for y in y0 as usize..(y1.max(y0 + 1.0) as usize).min(h) {
        for x in x0 as usize..(x1.max(x0 + 1.0) as usize).min(w) {
            let [r, g, b, alpha] = part.image[(y, x)];
            if alpha > 250 {
                opaque.push([r, g, b].map(f32::from));
            }
        }
    }
    (!opaque.is_empty()).then(|| srgb_to_lab(median_rgb(&opaque)))
}

pub fn neck_join_contour(layers: &mut Layers) {
    let (Some(neck_index), Some(chest_index)) =
        (layers.position("neck"), layers.position("topwear"))
    else {
        return;
    };
    let (neck, chest) = (&layers.parts[neck_index], &layers.parts[chest_index]);
    let plain =
        |part: &Part| part.masks.is_empty() && part.blend == Blend::Normal && part.opacity == 1.0;
    if neck_index >= chest_index || !plain(neck) || !plain(chest) {
        return;
    }
    let [nx, ny, nw, nh] = neck.place;
    let [_, cy, cw, ch] = chest.place;
    if nw.min(nh).min(cw).min(ch) <= 0.0 || cy <= ny + 0.25 * nh || cy >= ny + 0.85 * nh {
        return;
    }
    let xs = [nx + 0.3 * nw, nx + 0.7 * nw];
    let ys = [cy + 0.08 * nh, cy + 0.12 * nh];
    let (Some(a), Some(b)) = (skin_tone(neck, xs, ys), skin_tone(chest, xs, ys)) else {
        return;
    };
    if (a[1] - b[1]).hypot(a[2] - b[2]) >= 9.0 || (a[0] - b[0]).abs() >= 22.0 {
        return;
    }
    let drawing = layers.sample_source(chest);
    let cleaned = clean_join(neck, chest);
    if let Some((neck, chest)) = cleaned {
        layers.parts[neck_index].image = neck;
        layers.parts[chest_index].image = chest;
    }
    let (neck, chest) = (&layers.parts[neck_index], &layers.parts[chest_index]);
    if let Some(image) = bridge_join_ink(neck, chest, drawing.as_ref()) {
        layers.parts[chest_index].image = image;
    }
}

fn premultiplied(image: &Rgba8) -> Grid<[f64; 4]> {
    image.map(|pixel| {
        let [r, g, b, a] = pixel.map(|v| f64::from(v) / 255.0);
        [r * a, g * a, b * a, a]
    })
}

fn divided([r, g, b, a]: [f64; 4]) -> [f64; 4] {
    let by = a.max(1e-8);
    [r / by, g / by, b / by, a]
}

fn outermost(line: &[bool], leftward: bool) -> usize {
    if leftward {
        line.iter().position(|&set| set).unwrap_or(0)
    } else {
        let last = line.iter().rposition(|&set| set);
        last.unwrap_or(line.len() - 1)
    }
}

type Profile = Vec<[f64; 3]>;

fn mean([r, g, b]: [f64; 3]) -> f64 {
    (r + g + b) / 3.0
}

fn median_profile(profiles: &[Profile]) -> Profile {
    (0..profiles[0].len())
        .map(|k| {
            [0, 1, 2].map(|c| median(&profiles.iter().map(|row| row[k][c]).collect::<Vec<_>>()))
        })
        .collect()
}

/// The rows around the upper edge of a chest, with the neck beneath it, in the
/// chest's texels.
struct Join {
    /// Rows above that edge, and how many from the end on are clear of it.
    before: usize,
    clear: usize,
    /// The size of a texel across and down.
    step: f64,
    ystep: f64,
    channels: [Vec<Vec<f64>>; 3],
    core: Mask,
    inside: Grid<f64>,
    /// Where outlines are read, inward from the edge.
    distances: Vec<f64>,
}

/// One side of a [`Join`], which `direction` leads inward from.
struct Side {
    direction: f64,
    edge: Vec<f64>,
    normal: Vec<f64>,
}

impl Join {
    fn read(neck: &Part, chest: &Part) -> Option<Self> {
        let [nx, ny, nw, nh] = neck.place;
        let [_, _, cw, ch] = chest.place;
        let (h, w) = chest.image.shape();
        let (step, ystep) = (cw / w as f64, ch / h as f64);
        let before = (0.025 * nh / ystep).ceil().max(2.0) as usize;
        let after = ((0.08 * nh / ystep).ceil().max(4.0) as usize).min(h);
        let rows = before + after;
        let (neck_h, neck_w) = (neck.image.h() as f64, neck.image.w() as f64);
        let backing = premultiplied(&neck.image);
        let front = premultiplied(&chest.image.crop_rows(0..after));
        let mixed = Grid::from_fn(rows, w, |row, x| {
            let y = row as f64 - before as f64;
            let wy = chest.place[1] + (y + 0.5) * ystep;
            let sx = (chest.texel_x(x) - nx) / nw * neck_w - 0.5;
            let sy = (wy - ny) / nh * neck_h - 0.5;
            let under = at_rgb(&backing, sy, sx, Edge::Constant);
            let over = if row < before {
                [0.0; 4]
            } else {
                front[(row - before, x)]
            };
            divided(std::array::from_fn(|c| {
                over[c] + under[c] * (1.0 - over[3])
            }))
        });
        let core = mixed.map(|pixel| pixel[3] >= 0.5);
        if core.any_row().contains(&false) {
            return None;
        }
        Some(Self {
            before,
            clear: (after / 5).max(2),
            step,
            ystep,
            channels: [0, 1, 2].map(|c| {
                (0..rows)
                    .map(|row| mixed.row(row).iter().map(|pixel| pixel[c]).collect())
                    .collect()
            }),
            inside: distance_scaled(&core, (ystep, step)),
            core,
            distances: linspace(-0.01 * nw, 0.035 * nw, 64),
        })
    }

    fn side(&self, direction: f64) -> Side {
        let edge: Vec<f64> = (0..self.core.h())
            .map(|row| outermost(self.core.row(row), direction > 0.0) as f64)
            .collect();
        let edge = gaussian_1d(&edge, 0.6, Edge::Reflect);
        let slope = gradient(
            &edge.iter().map(|x| x * self.step).collect::<Vec<_>>(),
            self.ystep,
        );
        Side {
            direction,
            edge,
            normal: slope.iter().map(|s| (1.0 + s * s).sqrt()).collect(),
        }
    }

    /// The colours across the outline of a side, above the join and below it, if
    /// a line is drawn along both.
    fn lines(&self, side: &Side) -> Option<[Profile; 2]> {
        let (rows, w) = self.core.shape();
        let columns: Vec<f64> = (0..w).map(|x| x as f64).collect();
        let profiles: Vec<Profile> = (0..rows)
            .map(|row| {
                let at = |d: &f64| {
                    let x = side.edge[row] + side.direction * d * side.normal[row] / self.step;
                    [0, 1, 2].map(|c: usize| interp(x, &columns, &self.channels[c][row]))
                };
                self.distances.iter().map(at).collect()
            })
            .collect();
        let inked = |profile: &Profile| {
            let skin = mean(profile[profile.len() - 1]);
            let darkest = profile
                .iter()
                .zip(&self.distances)
                .filter(|(_, d)| **d >= 0.0)
                .map(|(&colour, _)| mean(colour))
                .fold(f64::INFINITY, f64::min);
            skin >= 0.2 && darkest <= 0.65 * skin
        };
        let above = median_profile(&profiles[..(self.before / 2).max(2)]);
        let below = median_profile(&profiles[rows - self.clear..]);
        (inked(&above) && inked(&below)).then_some([above, below])
    }

    /// Carries the line of a side on across the chest's upper edge.
    fn carry(
        &self,
        side: &Side,
        [above, below]: &[Profile; 2],
        drawing: Option<&Rgb>,
        chest: &mut Rgba8,
    ) {
        let (rows, w) = self.core.shape();
        let last = self.distances.len() - 1;
        let (outer, inner) = (self.distances[0], self.distances[last]);
        for i in self.before..rows - self.clear {
            let row = i - self.before;
            let t = i as f64 / (rows - 1) as f64;
            let reference: [Vec<f64>; 3] = [0, 1, 2].map(|c: usize| {
                let pairs = above.iter().zip(below);
                pairs.map(|(a, b)| a[c] * (1.0 - t) + b[c] * t).collect()
            });
            let skin = [0, 1, 2].map(|c: usize| reference[c][last]);
            for x in 0..w {
                let away = (x as f64 - side.edge[i]) * side.direction * self.step / side.normal[i];
                let pixel = &mut chest[(row, x)];
                if away < outer
                    || away >= inner
                    || self.inside[(i, x)] > inner + self.step
                    || pixel[3] == 0
                {
                    continue;
                }
                let target = [0, 1, 2].map(|c: usize| interp(away, &self.distances, &reference[c]));
                let weight = ((0.8 - mean(target) / mean(skin)) / 0.3).clamp(0.0, 1.0);
                if weight <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    let mut limit = skin[c] + (target[c] - skin[c]) * weight;
                    if let Some(drawing) = drawing {
                        limit = limit.max(f64::from(drawing[(row, x)][c] / 255.0));
                    }
                    let value = (f64::from(pixel[c]) / 255.0).min(limit);
                    pixel[c] = (value * 255.0).round_ties_even() as u8;
                }
            }
        }
    }
}

/// The chest with the neck's outlines drawn on across its upper edge.
pub fn bridge_join_ink(neck: &Part, chest: &Part, drawing: Option<&Rgb>) -> Option<Rgba8> {
    let join = Join::read(neck, chest)?;
    let mut image = chest.image.clone();
    for side in [1.0, -1.0].map(|direction| join.side(direction)) {
        if let Some(lines) = join.lines(&side) {
            join.carry(&side, &lines, drawing, &mut image);
        }
    }
    Some(image)
}

pub fn clean_join(neck: &Part, chest: &Part) -> Option<(Rgba8, Rgba8)> {
    let [nx, _, nw, nh] = neck.place;
    let [cx, cy, cw, ch] = chest.place;
    let (h, w) = chest.image.shape();
    let (neck_h, neck_w) = neck.image.shape();
    let rows = ((0.08 * nh * h as f64 / ch).ceil() as usize).min(h);
    let texel = cw / w as f64;
    let solid_neck = neck.image.map(|pixel| pixel[3] >= 128);
    let top = chest.image.crop_rows(0..rows);
    let solid = top.map(|pixel| pixel[3] >= 128);
    let neck_y: Vec<f64> = (0..neck_h).map(|y| neck.texel_y(y)).collect();
    let neck_rows: Vec<f64> = solid_neck
        .any_row()
        .into_iter()
        .map(|set| f64::from(u8::from(set)))
        .collect();
    let mut shift = Grid::new(rows, w, 0.0_f64);
    let mut ceiling = Grid::new(rows, w, 1.0_f64);
    let mut touched = false;
    for direction in [1.0, -1.0] {
        let backing: Vec<f64> = (0..neck_h)
            .map(|y| {
                let edge = outermost(solid_neck.row(y), direction > 0.0);
                nx + (edge as f64 + 0.5) * nw / neck_w as f64
            })
            .collect();
        let edge = |y: usize| cx + (outermost(solid.row(y), direction > 0.0) as f64 + 0.5) * texel;
        let bound = |y: usize| interp(chest.texel_y(y), &neck_y, &backing);
        let outside = |y: usize| (bound(y) - edge(y)) * direction;
        let nearby: Vec<usize> = (0..rows)
            .filter(|&y| {
                interp(chest.texel_y(y), &neck_y, &neck_rows) > 0.99
                    && solid.row(y).contains(&true)
                    && outside(y).abs() < 0.15 * nw
            })
            .collect();
        let Some(&first) = nearby.first() else {
            continue;
        };
        if outside(first) <= 0.5 * texel {
            for y in 0..=first {
                for x in 0..w {
                    let alpha = top[(y, x)][3];
                    if (1..128).contains(&alpha)
                        && (chest.texel_x(x) - bound(y)) * direction < -texel
                    {
                        ceiling[(y, x)] = 0.0;
                        touched = true;
                    }
                }
            }
            continue;
        }
        for y in nearby {
            let gap = outside(y);
            let t = (chest.texel_y(y) - cy) / (0.08 * nh);
            let moved = if gap > 0.0 {
                touched = true;
                gap * direction * (1.0 - smoothstep(t))
            } else {
                0.0
            };
            let target = edge(y) + moved;
            for x in 0..w {
                let away = (chest.texel_x(x) - target) * direction;
                shift[(y, x)] += moved * smoothstep(1.0 - away / (0.20 * nw));
                ceiling[(y, x)] *= (0.5 + away / texel).clamp(0.0, 1.0);
            }
        }
    }
    if !touched {
        return None;
    }

    let source = premultiplied(&top);
    let mut revised = chest.image.clone();
    for y in 0..rows {
        for x in 0..w {
            let (shift, ceiling) = (shift[(y, x)], ceiling[(y, x)]);
            if shift.abs() <= 1e-8 && ceiling >= 1.0 {
                continue;
            }
            let from = x as f64 - shift / texel;
            let mut pixel = divided(at_rgb(&source, y as f64, from, Edge::Constant));
            pixel[3] = pixel[3].min(ceiling);
            revised[(y, x)] = pixel.map(|v| (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8);
        }
    }

    let step = (nh / neck_h as f64, nw / neck_w as f64);
    let outside = distance_scaled(&solid_neck.not(), step);
    let radius = (0.003 * nw).max(step.0).max(step.1);
    let mut clean_neck = neck.image.clone();
    clean_neck.zip_apply(&outside, |pixel, &away| {
        let limit = (1.5 - away / radius).clamp(0.0, 1.0);
        let alpha = f64::from(pixel[3]) / 255.0;
        pixel[3] = (alpha.min(limit) * 255.0).round_ties_even() as u8;
    });
    Some((clean_neck, revised))
}
