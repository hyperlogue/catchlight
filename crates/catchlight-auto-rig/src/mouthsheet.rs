use std::ops::Range;

use glam::{DVec2, dvec2};

use crate::error::{Result, RigError};
use crate::grid::{Gray, Grid, Mask, Rgb, Rgb8, Rgba8, Window};
use crate::opening::{Below, Opening, Row};
use crate::ops::color::{cv_lab, delta_e, luma};
use crate::ops::filter::{Edge, gaussian_1d};
use crate::ops::label::{label, largest, runs};
use crate::ops::math::{
    argmax, interp, linspace, median, median_rgb, percentile_f32, range, round_to, smoothstep,
    smoothstep_f32,
};
use crate::ops::mesh::fill_convex;
use crate::ops::resample::{self, gaussian};
use crate::ops::{cv, morph, sample};
use crate::paint::column_span;
use crate::rig::expr::arch;
use crate::rig::expression_art::teeth_art;
use crate::rig::expression_guides::{
    ClosedFrom, Contour, MouthArtwork, MouthGuide, MouthName, MouthShape, bow, lip_depth,
};

pub const SIZE: (usize, usize) = (1536, 1024);
pub const PROMPT: &str = "\
    Use the supplied portrait only as the identity and drawing-style reference for this \
    character. Draw ONE mouth sprite atlas: exactly THREE COLUMNS by THREE ROWS, nine mouths, \
    and no other facial feature. No labels, text, numbers, borders, grid lines, noses, eyes, \
    chins, necks, heads or faces.\n\
    Read the grid left to right, then top to bottom:\n\
    Row 1: relaxed CLOSED NEUTRAL; CLOSED HAPPY with gently raised corners; CLOSED SAD with \
    gently lowered corners.\n\
    Row 2: HALF OPEN NEUTRAL; HALF OPEN HAPPY; HALF OPEN SAD. All three have the SAME moderate \
    opening, clearly less than the fully open mouth. Happy and sad bend the corners modestly. \
    These are speaking mouths, not laughing or crying.\n\
    Row 3: WIDE shallow \"ee\" vowel; ROUND small circular \"oh\" vowel with a visible dark \
    cavity; FULLY OPEN neutral \"ah\" vowel with a tall cavity and no happy or sad styling.\n\
    All nine are the same character's mouth seen exactly from the front, level, drawn the way \
    this artist draws this character's mouth: the same line weight and line colour, the same lip \
    colour and shading, the same skin colour. Keep ONE common scale and the same position inside \
    every cell: do not enlarge small mouths to fill their cells. In the closed row the lips \
    touch along a single line: no cavity, no teeth. In the open rows the inside of the mouth is \
    clearly darker than the skin, with the upper teeth and the tongue shown only as this art \
    style would show them. The wide mouth is distinctly shallow, the round mouth distinctly \
    narrow and round, the fully open mouth distinctly tall.\n\
    Each mouth sits in the middle of a soft-edged oval patch of the character's plain skin \
    colour, about twice as wide as the mouth, with nothing else on it: no nose shadow, no chin \
    line, no blush marks. Between the patches the background is solid opaque pure white. Equal \
    cells, small even gutters, every cell used once, no empty cell, no repeated pose, no extra \
    mouth, no decoration.";

const NAMES: [&str; 9] = [
    "closed",
    "closed_happy",
    "closed_sad",
    "half",
    "half_happy",
    "half_sad",
    "wide",
    "round",
    "open",
];
const LAST: usize = 32;

#[derive(Debug, Clone)]
pub struct Reading {
    pub mouth: MouthGuide,
    pub doubts: Vec<String>,
}

struct Mouth {
    lo: f64,
    hi: f64,
    top: Contour,
    bottom: Contour,
    keep: Mask,
    teeth: f64,
    seen: Option<f64>,
}

impl Mouth {
    const fn ends(&self) -> [DVec2; 2] {
        [dvec2(self.lo, self.top[0]), dvec2(self.hi, self.top[LAST])]
    }
}

struct Raw {
    width: f64,
    upper: Contour,
    lower: Contour,
    teeth: [f64; 2],
    bows: [f64; 2],
    below: Below,
}

fn unreadable(message: &str) -> RigError {
    RigError::Expression(message.to_owned())
}

pub fn read(sheet: &Rgb8) -> Result<Reading> {
    let (height, width) = sheet.shape();
    let mut raw = Vec::with_capacity(NAMES.len());
    let mut seen = Vec::new();
    let mut art = <[(Rgba8, [DVec2; 2]); 3]>::default();
    let mut rows: [[Option<Row>; 2]; 3] = Default::default();
    let mut line_width = 0.0;
    for (i, name) in MouthName::ALL.into_iter().enumerate() {
        let (row, column) = (i / 3, i % 3);
        let cell = Cell::new(&sheet.crop(Window {
            y0: row * height / 3,
            y1: (row + 1) * height / 3,
            x0: column * width / 3,
            x1: (column + 1) * width / 3,
        }))?;
        let mouth = if name.is_closed() {
            cell.seam()?
        } else {
            cell.aperture()?
        };
        let [left, right] = mouth.ends();
        let base = linspace(left.y, right.y, LAST + 1);
        let mut teeth = [mouth.teeth, 0.0];
        let upper = std::array::from_fn(|k| mouth.top[k] - base[k]);
        let lower = std::array::from_fn(|k| mouth.bottom[k] - base[k]);
        let mut bows = [bow(&upper), bow(&lower)];
        let pictures = [MouthName::Closed, MouthName::Open, MouthName::Wide];
        if let Some(at) = pictures.iter().position(|&picture| picture == name) {
            let (image, origin) = cell.lift(&mouth);
            let corners = mouth.ends().map(|end| end - origin);
            if !name.is_closed()
                && let Some(opening) = Opening::read(&image)
            {
                rows[at] = opening.teeth;
                for (i, row) in rows[at].iter().enumerate() {
                    let Some(row) = row else { continue };
                    (teeth[i], bows[i]) = (row.share, row.bow(corners));
                }
            }
            art[at] = (image, corners);
        }
        raw.push(Raw {
            width: mouth.hi - mouth.lo,
            upper,
            lower,
            teeth,
            bows,
            below: cell.below(&mouth),
        });
        seen.extend(mouth.seen.map(|share| (name, share)));
        if name == MouthName::Open {
            line_width = cell.line_width(&mouth);
        }
    }
    let span = raw[MouthName::Closed as usize].width;
    let shape = |name: MouthName| {
        let raw = &raw[name as usize];
        MouthShape {
            width: raw.width / span,
            upper: raw.upper.map(|y| round_to(y / span, 6)),
            lower: raw.lower.map(|y| round_to(y / span, 6)),
            teeth: raw.teeth.map(|share| round_to(share, 6)),
            bows: raw.bows.map(|bow| round_to(bow / span, 6)),
            lip: round_to(lip_depth(&raw.below.lip) / span, 6),
            shadow: raw.below.shadow,
        }
    };
    let [
        (closed_image, closed_corners),
        (open_image, open_corners),
        (wide_image, wide_corners),
    ] = art;
    let mut mouth = MouthGuide {
        shapes: MouthName::ALL.map(shape),
        art: MouthArtwork {
            open_image,
            open_teeth: rows[1].each_ref().map(|row| {
                let row = row.as_ref()?;
                Some(row.paint.clone())
            }),
            closed_image,
            closed_from: ClosedFrom::Sheet,
            lip: Some(raw[MouthName::Closed as usize].below.lip.map(|y| y / span)),
            teeth: [None, None],
            open_corners,
            closed_corners,
            reference_width: span,
            line_width,
        },
    };
    let [_, open_rows, wide_rows] = &rows;
    let open = (
        MouthName::Open,
        &mouth.art.open_image,
        open_corners,
        open_rows,
    );
    let wide = (MouthName::Wide, &wide_image, wide_corners, wide_rows);
    mouth.art.teeth = teeth_art(&mouth, [wide, open].into_iter());
    mouth.compare_lips();
    mouth.check()?;
    let doubts = doubts(&mouth, &seen);
    Ok(Reading { mouth, doubts })
}

fn doubts(mouth: &MouthGuide, seen: &[(MouthName, f64)]) -> Vec<String> {
    use MouthName::{ClosedHappy, ClosedSad, Half, HalfHappy, HalfSad, Open, Round, Wide};
    let gap = |name: MouthName| {
        let shape = &mouth[name];
        let gaps = shape.lower.iter().zip(&shape.upper).map(|(b, a)| b - a);
        gaps.fold(f64::NEG_INFINITY, f64::max)
    };
    let wide = |name: MouthName| mouth[name].width;
    let mut out = Vec::new();
    for (names, fine) in [
        (&[ClosedHappy, ClosedSad][..], 0.75..=1.45),
        (&[Half, HalfHappy, HalfSad, Open], 0.45..=1.5),
    ] {
        for &name in names {
            if !fine.contains(&wide(name)) {
                out.push(format!(
                    "{} is {:.2} of the closed mouth's width",
                    NAMES[name as usize],
                    wide(name)
                ));
            }
        }
    }
    if !(wide(Round) < wide(Half) && wide(Half) < wide(Wide)) {
        out.push("round, half and wide are not in order of width".to_owned());
    }
    if gap(Open) <= 1.3 * gap(Half) {
        out.push("open is not taller than half".to_owned());
    }
    if gap(Wide) >= gap(Open) {
        out.push("wide is not shallower than open".to_owned());
    }
    let halves = [Half, HalfHappy, HalfSad].map(gap);
    let most = halves.iter().copied().fold(f64::MIN, f64::max);
    let least = halves.iter().copied().fold(f64::MAX, f64::min);
    if most > 1.6 * least {
        out.push("the three half-open mouths differ in opening".to_owned());
    }
    for &(name, share) in seen {
        if share < 0.9 {
            out.push(format!(
                "{}: upper edge seen over {:.0}% of its width",
                NAMES[name as usize],
                share * 100.0
            ));
        }
    }
    out
}

fn outline(mask: &Mask) -> Option<Vec<DVec2>> {
    const UP: usize = 4;
    let soft = gaussian(&mask.to_gray(), 0.8);
    let soft = resample::resize_cubic(&soft, (UP * mask.h(), UP * mask.w()));
    let found = cv::find_contours_external(&soft.map(|&v| v > 0.5));
    let areas: Vec<f64> = found.iter().map(|c| cv::contour_area(c)).collect();
    let contour = found.get(argmax(&areas))?;
    let at = |v: i32| (f64::from(v) + 0.5) / UP as f64 - 0.5;
    Some(contour.iter().map(|&(x, y)| dvec2(at(x), at(y))).collect())
}

fn crossings(polygon: &[DVec2], x: f64) -> (f64, f64) {
    let next = polygon.iter().cycle().skip(1);
    let crossings = polygon
        .iter()
        .zip(next)
        .filter(|(a, b)| a.x != b.x && (a.x.min(b.x)..=a.x.max(b.x)).contains(&x))
        .map(|(a, b)| a.y + (b.y - a.y) * (x - a.x) / (b.x - a.x));
    range(crossings)
}

fn bridged(at: &[f64], depth: &[f64], missed: &[bool]) -> Vec<f64> {
    let mut bridged = depth.to_vec();
    for run in runs(missed) {
        let start = run.start.saturating_sub(1);
        let near = start..(run.end + 1).min(at.len());
        let hull = envelope(&at[near.clone()], &depth[near]);
        bridged[run.clone()].copy_from_slice(&hull[run.start - start..run.end - start]);
    }
    bridged
}

pub fn envelope(x: &[f64], y: &[f64]) -> Vec<f64> {
    let mut hull: Vec<usize> = Vec::new();
    for i in 0..x.len() {
        while let [.., a, b] = hull[..] {
            if (x[b] - x[a]) * (y[i] - y[a]) - (y[b] - y[a]) * (x[i] - x[a]) < 0.0 {
                break;
            }
            hull.pop();
        }
        hull.push(i);
    }
    let [xs, ys] = [x, y].map(|values| hull.iter().map(|&i| values[i]).collect::<Vec<f64>>());
    x.iter().map(|&x| interp(x, &xs, &ys)).collect()
}

fn stroke_centres(dark: &Gray, stroke: &Mask) -> Vec<Option<f64>> {
    let mut sums = vec![(0.0_f32, 0.0_f64); dark.w()];
    for (y, x, &dark) in dark.cells() {
        if stroke[(y, x)] {
            sums[x].0 += dark;
            sums[x].1 += f64::from(dark) * y as f64;
        }
    }
    sums.iter()
        .map(|&(mass, moment)| (mass > 0.0).then(|| moment / f64::from(mass)))
        .collect()
}

fn around(window: Window, (h, w): (usize, usize)) -> Window {
    Window {
        y0: window.y0.saturating_sub(2),
        y1: (window.y1 + 2).min(h),
        x0: window.x0.saturating_sub(2),
        x1: (window.x1 + 2).min(w),
    }
}

struct Cell {
    rgb: Rgb,
    lab: Rgb,
    core: Mask,
    skin: [f32; 3],
    skin_rgb: [f32; 3],
    dark: Gray,
    away: Gray,
    level: f64,
    ink: Mask,
}

impl Cell {
    fn new(rgb: &Rgb8) -> Result<Self> {
        let rgb = rgb.to_rgb();
        let (height, width) = rgb.shape();
        let lab = cv_lab(&rgb.map(|p| p.map(|v| v / 255.0)));
        let painted = lab.map(|p| {
            let [l, a, b] = p.map(f64::from);
            ((l - 100.0).powi(2) + a * a + b * b).sqrt() > 3.5
        });
        let patch = morph::fill_holes(&largest(&painted));
        let rim = (width as f64 * 0.05).round_ties_even().max(2.0) as usize;
        let core = morph::erode(&patch, &morph::cross(), rim);
        let area = core.count();
        if area == 0 || (area as f64) < 0.05 * (height * width) as f64 {
            return Err(unreadable("a cell of the mouth sheet has no skin patch"));
        }
        let mut skin = core.clone();
        for _ in 0..3 {
            let centre = median_rgb(&lab.select(&skin));
            skin = core.zip(&lab, |&core, &lab| core && delta_e(lab, centre) < 6.0);
        }
        let skin_lab = median_rgb(&lab.select(&skin));
        let within = |value: &dyn Fn([f32; 3]) -> f32| {
            core.zip(&lab, |&core, &lab| if core { value(lab) } else { 0.0 })
        };
        let dark = within(&|lab| skin_lab[0] - lab[0]);
        let darkest = percentile_f32(&dark.select(&core), 99.7);
        let level = (0.45 * f64::from(darkest)).max(10.0);
        Ok(Self {
            away: within(&|lab| delta_e(lab, skin_lab)),
            ink: dark.map(|&v| v > level as f32),
            skin: skin_lab,
            skin_rgb: median_rgb(&rgb.select(&skin)),
            rgb,
            lab,
            core,
            dark,
            level,
        })
    }

    fn seam(&self) -> Result<Mouth> {
        let nothing = || unreadable("a closed mouth on the sheet has no dark line");
        let reach = (self.ink.w() as f64 * 0.03).round_ties_even().max(3.0) as usize;
        let floor = (0.35 * self.level).max(5.0) as f32;
        let faint = self.dark.map(|&v| v > floor);
        let labels = label(&morph::close(&faint, &morph::rect(3, reach), 1), false);
        let strong = labels.touched(&self.ink);
        let windows = labels.windows();
        let widths: Vec<usize> = strong.iter().map(|&l| windows[l - 1].w()).collect();
        let widest = *strong.get(argmax(&widths)).ok_or_else(nothing)?;
        let stroke = labels
            .mask(widest)
            .zip(&self.dark, |&on, &dark| on && dark > 0.0);
        let Window { x0: lo, x1, .. } = stroke.bounds().ok_or_else(nothing)?;
        let hi = x1 - 1;
        if hi == lo {
            return Err(nothing());
        }
        let (at, centres): (Vec<f64>, Vec<f64>) = stroke_centres(&self.dark, &stroke)[lo..=hi]
            .iter()
            .enumerate()
            .filter_map(|(x, y)| Some((x as f64, (*y)?)))
            .unzip();
        let columns: Vec<f64> = (0..=hi - lo).map(|x| x as f64).collect();
        let y: Vec<f64> = columns.iter().map(|&x| interp(x, &at, &centres)).collect();
        let span = (hi - lo) as f64;
        let y = gaussian_1d(&y, (span * 0.02).max(1.0), Edge::Nearest);
        let curve = std::array::from_fn(|i| interp(i as f64 / LAST as f64 * span, &columns, &y));
        Ok(Mouth {
            lo: lo as f64,
            hi: hi as f64,
            top: curve,
            bottom: curve,
            keep: stroke,
            teeth: 0.0,
            seen: None,
        })
    }

    fn drawn(&self) -> Option<Mask> {
        let cross = morph::cross();
        let pieces = label(&morph::close(&self.ink, &cross, 2), false);
        let sizes = pieces.areas();
        let windows = pieces.windows();
        let main = argmax(&sizes);
        let around = windows.get(main)?;
        let pad_x = 0.35 * around.w() as f64;
        let pad_y = 0.35 * around.h() as f64;
        let mut centres = vec![DVec2::ZERO; pieces.count];
        for (y, x, &piece) in pieces.map.cells() {
            if piece > 0 {
                centres[piece as usize - 1] += dvec2(x as f64, y as f64);
            }
        }
        Some(pieces.mask_where(|piece| {
            let size = sizes[piece - 1] as f64;
            let centre = centres[piece - 1] / size;
            let near = |at: f64, start: usize, end: usize, pad: f64| {
                start as f64 - pad <= at && at <= (end - 1) as f64 + pad
            };
            size >= 0.02 * sizes[main] as f64
                && near(centre.x, around.x0, around.x1, pad_x)
                && near(centre.y, around.y0, around.y1, pad_y)
        }))
    }

    fn white(&self) -> Mask {
        let [light, a, b] = self.skin;
        let tint = (a * a + b * b).sqrt();
        let pale = (0.55 * tint).max(tint.min(7.0));
        self.core.like(|at| {
            let [l, a, b] = self.lab[at];
            self.core[at] && self.away[at] > 2.0 && l > light - 2.0 && (a * a + b * b).sqrt() < pale
        })
    }

    fn teeth(&self, ink: &Mask, white: &Mask) -> Mask {
        let cross = morph::cross();
        let labels = label(white, false);
        let windows = labels.windows();
        let areas = labels.areas();
        let mut rows = vec![0.0; labels.count];
        for (y, _, &piece) in labels.map.cells() {
            if piece > 0 {
                rows[piece as usize - 1] += y as f64;
            }
        }
        let (mut total, mut count) = (0.0, 0.0);
        for (y, _) in ink.points() {
            total += y as f64;
            count += 1.0;
        }
        let centre = total / count;
        let mut found = Vec::new();
        for piece in labels.touched(&morph::dilate(ink, &cross, 3)) {
            let size = areas[piece - 1];
            if rows[piece - 1] / size as f64 >= centre {
                continue;
            }
            let window = around(windows[piece - 1], ink.shape());
            let island = labels.map.crop(window).map(|&l| l as usize == piece);
            let ring = morph::dilate(&island, &cross, 2).and_not(&island);
            let skin = self.away.crop(window).map(|&away| away < 4.0);
            let share = ring.and(&skin).count() as f64 / ring.count().max(1) as f64;
            found.push((piece, size, share));
        }
        let most = found.iter().map(|f| f.1).max().unwrap_or(0) as f64;
        found.retain(|&(_, size, skin)| skin < 0.3 || size as f64 >= 0.25 * most);
        let found: Vec<usize> = found.iter().map(|f| f.0).collect();
        labels.mask_where(|piece| found.binary_search(&piece).is_ok())
    }

    fn aperture(&self) -> Result<Mouth> {
        let nothing = || unreadable("an open mouth on the sheet has no dark outline or cavity");
        let ink = self.drawn().ok_or_else(nothing)?;
        let white = self.white();
        let teeth = self.teeth(&ink, &white);
        let closed = morph::close(&ink.or(&teeth), &morph::cross(), 2);
        let mut mask = largest(&morph::fill_holes(&closed));
        let unseen = self.unveil(&mut mask, &teeth);
        let outline = outline(&mask).ok_or_else(nothing)?;
        let (lo, hi) = range(outline.iter().map(|p| p.x));
        if hi <= lo {
            return Err(nothing());
        }
        let span = hi - lo;
        let [left, right] = [lo, hi].map(|end| {
            let near = outline.iter().filter(|p| (p.x - end).abs() < 0.75);
            let (sum, count) = near.fold((0.0, 0.0), |(sum, count), p| (sum + p.y, count + 1.0));
            sum / count
        });
        let line = |u: f64| left + (right - left) * u;
        let at: Vec<f64> = linspace(0.0, 1.0, 257)
            .into_iter()
            .filter(|&u| u > 0.04 && u < 0.96)
            .collect();
        let edges: Vec<(f64, f64)> = at
            .iter()
            .map(|&u| crossings(&outline, lo + u * span))
            .collect();
        let sigma = at.len() as f64 * 0.03;
        let smooth = |depth: &[f64]| gaussian_1d(depth, sigma, Edge::Nearest);
        let depths = |depth: &dyn Fn(f64, (f64, f64)) -> f64| -> Vec<f64> {
            at.iter()
                .zip(&edges)
                .map(|(&u, &edge)| depth(line(u), edge) / arch(u))
                .collect()
        };
        let deep = 2 + (0.06 * span).round_ties_even().max(4.0) as i64;
        let missed = |missed: &dyn Fn(usize, (f64, f64)) -> bool| -> Vec<bool> {
            let column = |u: f64| (lo + u * span).round_ties_even().max(0.0) as usize;
            let columns = at.iter().map(|&u| column(u).min(self.away.w() - 1));
            columns
                .zip(&edges)
                .map(|(x, &edge)| missed(x, edge))
                .collect()
        };
        let veiled = missed(&|x, _| unseen[x]);
        let unread = veiled.iter().filter(|&&veiled| veiled).count() as f64 / at.len() as f64;
        let bare = missed(&|x, (_, bottom)| self.bare(x, bottom, deep));
        let rise = depths(&|line, (top, _)| line - top);
        let rise = smooth(&bridged(&at, &rise, &veiled));
        let drop = depths(&|line, (_, bottom)| bottom - line);
        let drop = smooth(&bridged(&at, &drop, &bare));
        let edge = |sign: f64, depth: &[f64]| -> Contour {
            std::array::from_fn(|i| {
                let u = i as f64 / LAST as f64;
                match i {
                    0 => left,
                    LAST => right,
                    _ => line(u) + sign * interp(u, &at, depth) * arch(u),
                }
            })
        };
        let top = edge(-1.0, &rise);
        let mut bottom = edge(1.0, &drop);
        for (bottom, top) in bottom.iter_mut().zip(&top) {
            *bottom = bottom.max(*top);
        }
        let corner = |edge: &[f64], i: usize| dvec2(lo + i as f64 / LAST as f64 * span, edge[i]);
        let mut keep = mask.clone();
        for (i, j) in (0..LAST).map(|i| (i, i + 1)) {
            let [a, b] = [i, j].map(|i| corner(&top, i));
            let [c, d] = [j, i].map(|i| corner(&bottom, i));
            fill_convex(&mut keep, &[a, b, c, d]);
        }
        let columns = lo.ceil() as usize..hi as usize + 1;
        let shown = mask.any_column();
        let hits = columns.clone().filter(|&x| shown[x]).count();
        let pale = teeth.or(&white.and(&mask));
        Ok(Mouth {
            seen: Some(hits as f64 / columns.len() as f64 - unread),
            teeth: teeth_share(&keep, &pale, lo, span),
            lo,
            hi,
            top,
            bottom,
            keep,
        })
    }

    fn row(&self, y: i64) -> usize {
        y.clamp(0, self.away.h() as i64 - 1) as usize
    }

    fn bare(&self, x: usize, bottom: f64, deep: i64) -> bool {
        let bottom = bottom.round_ties_even() as i64;
        let skin = (2..deep).filter(|below| self.away[(self.row(bottom + below), x)] < 10.0);
        2 * skin.count() as i64 <= deep - 2
    }

    // Teeth do not end a mouth. Where the mask's upper edge lands on them
    // under a lip line too pale to count as ink, the line is followed out to
    // where the mask meets it again and the mask is filled up to it. Columns
    // of such a stretch that show no line are returned.
    fn unveil(&self, mask: &mut Mask, teeth: &Mask) -> Vec<bool> {
        let reach = mask.bounds().map_or(0, |found| 4 + found.w() / 8) as i64;
        // A hair of ink over a gap is a line to find, not the mask's edge.
        let firsts: Vec<Option<i64>> = (0..mask.w())
            .map(|x| {
                let column: Vec<bool> = (0..mask.h()).map(|y| mask[(y, x)]).collect();
                let body = runs(&column).into_iter().max_by_key(Range::len)?;
                Some(body.start as i64)
            })
            .collect();
        let on_teeth =
            |x: usize, first: i64| (0..2).any(|below| teeth[(self.row(first + below), x)]);
        let mut veiled: Vec<bool> = (0..mask.w())
            .map(|x| firsts[x].is_some_and(|first| on_teeth(x, first)))
            .collect();
        let mut lines: Vec<Option<i64>> = (0..mask.w())
            .map(|x| self.ridge(x, firsts[x].filter(|_| veiled[x])?, reach))
            .collect();
        let seeds: Vec<(usize, i64)> = (0..mask.w()).filter_map(|x| Some((x, lines[x]?))).collect();
        for ((seed, line), step) in seeds.into_iter().flat_map(|seed| [(seed, -1), (seed, 1)]) {
            let (mut from, mut at, mut last) = (seed, seed, line);
            while let Some(next) = at
                .checked_add_signed(step)
                .filter(|&next| lines.get(next) == Some(&None))
            {
                let slack = reach.min(next.abs_diff(from) as i64 + 1);
                let Some(first) = firsts[next] else {
                    break;
                };
                let line = self.ridge(next, first, (first - last).max(0) + reach);
                match line.filter(|line| (line - last).abs() <= slack) {
                    Some(line) => (lines[next], last, from) = (Some(line), line, next),
                    None if !veiled[next] && first <= last + slack => break,
                    None => {}
                }
                veiled[next] = true;
                at = next;
            }
        }
        for run in runs(&veiled) {
            let lined = lines[run.clone()].iter().any(Option::is_some);
            for x in run {
                veiled[x] = lined && lines[x].is_none();
                for y in lines[x]
                    .zip(firsts[x])
                    .map_or(0..0, |(line, first)| line..first)
                {
                    mask[(y as usize, x)] = true;
                }
            }
        }
        veiled
    }

    // The upper row of the nearest line above the mask's edge: a ridge of
    // darkness that is paler on both sides.
    fn ridge(&self, x: usize, edge: i64, reach: i64) -> Option<i64> {
        let faint = 0.5 * self.level as f32;
        let step = 0.5 * faint;
        let mut low = f32::INFINITY;
        let mut peak = None;
        for y in (edge - reach..=edge + 1).rev().take_while(|&y| y >= 0) {
            let dark = self.dark[(self.row(y), x)];
            match peak {
                None => {
                    low = low.min(dark);
                    peak = (y < edge && dark > faint && dark - low >= step).then_some(dark);
                }
                Some(top) if dark > top => peak = Some(dark),
                Some(top) if top - dark >= step => return Some(y + 1),
                Some(_) => {}
            }
        }
        None
    }

    /// What is painted on the skin below a mouth.
    fn below(&self, mouth: &Mouth) -> Below {
        let span = mouth.hi - mouth.lo;
        let ends = column_span(&mouth.keep).into_iter().enumerate();
        let ends = ends.filter_map(|(x, span)| Some((x as f64, span?.1 as f64 + 0.5)));
        let (xs, edge): (Vec<f64>, Vec<f64>) = ends.unzip();
        let lowest = edge.iter().copied().fold(f64::MIN, f64::max) + 0.35 * span;
        let painted = self
            .away
            .like(|at| self.away[at] > 4.0 && (at.0 as f64) < lowest);
        Below::read(&self.rgb.map(|&rgb| luma(rgb)), &painted, &xs, &edge)
    }

    fn line_width(&self, mouth: &Mouth) -> f64 {
        let span = mouth.hi - mouth.lo;
        let (h, w) = self.dark.shape();
        let reach = (0.04 * span).ceil().max(2.0) as usize;
        let xs: Vec<f64> = (0..=LAST)
            .map(|i| mouth.lo + i as f64 / LAST as f64 * span)
            .collect();
        let columns = (mouth.lo + 0.35 * span) as usize..=(mouth.lo + 0.65 * span) as usize;
        let widths: Vec<f64> = columns
            .filter_map(|x| {
                let y = interp(x as f64, &xs, &mouth.top).max(0.0);
                let first = y as usize;
                if x >= w || first >= h {
                    return None;
                }
                let run: Vec<f32> = (first..(first + reach + 1).min(h))
                    .map(|y| self.dark[(y, x)])
                    .collect();
                let half = 0.5 * run[argmax(&run)];
                let start = run.iter().position(|&v| v >= half).unwrap_or(0);
                let end = run[start..].iter().position(|&v| v < half);
                let end = end.map_or(run.len(), |end| start + end);
                Some((end as f64 - (y - first as f64)).max(0.0))
            })
            .collect();
        if widths.is_empty() {
            return 0.0;
        }
        round_to(median(&widths), 3)
    }

    fn lift(&self, mouth: &Mouth) -> (Rgba8, DVec2) {
        let (h, w) = mouth.keep.shape();
        let half = (mouth.hi - mouth.lo) * 0.45 * 0.5;
        let outside = sample::distance(&mouth.keep.not());
        let alpha = Grid::from_fn(h, w, |y, x| {
            if !self.core[(y, x)] {
                return 0.0;
            }
            let ink = smoothstep_f32((self.away[(y, x)] - 3.5) / 9.0);
            let ink = if mouth.keep[(y, x)] { 1.0 } else { ink };
            f64::from(ink) * (1.0 - smoothstep((outside[(y, x)] - half) / half))
        });
        let Some(found) = alpha.map(|&a| a > 0.02).bounds() else {
            return (Rgba8::new(1, 1, [0; 4]), DVec2::ZERO);
        };
        let window = around(found, (h, w));
        let image = window.each(|at| unmixed(self.rgb[at], self.skin_rgb, alpha[at], 1e-3));
        (image, dvec2(window.x0 as f64, window.y0 as f64))
    }
}

fn unmixed(seen: [f32; 3], under: [f32; 3], alpha: f64, least: f64) -> [u8; 4] {
    let [r, g, b] = std::array::from_fn(|c| {
        let over = f64::from(seen[c]) - f64::from(under[c]) * (1.0 - alpha);
        (over / alpha.max(least)).clamp(0.0, 255.0)
    });
    [r, g, b, alpha * 255.0].map(|v| v.round_ties_even() as u8)
}

pub fn teeth_share(keep: &Mask, pale: &Mask, lo: f64, span: f64) -> f64 {
    let columns = (lo + 0.4 * span) as usize..=(lo + 0.6 * span) as usize;
    let rows = |mask: &Mask, x: usize| {
        let mut rows = (0..mask.h()).filter(|&y| mask[(y, x)]);
        let first = rows.next()?;
        Some((first, rows.next_back().unwrap_or(first)))
    };
    let share: Vec<f64> = columns
        .filter(|&x| x < keep.w())
        .filter_map(|x| {
            let (first, last) = rows(keep, x).filter(|(first, last)| first < last)?;
            let Some((_, pale)) = rows(pale, x) else {
                return Some(0.0);
            };
            Some((pale as f64 - first as f64 + 1.0) / (last - first + 1) as f64)
        })
        .collect();
    if share.is_empty() {
        return 0.0;
    }
    median(&share).clamp(0.0, 1.0)
}

#[cfg(test)]
pub mod tests {
    use std::ops::RangeInclusive;

    use super::*;

    const SKIN: [u8; 3] = [250, 226, 214];
    const INK: [u8; 3] = [70, 30, 30];
    const PALE: [u8; 3] = [185, 150, 145];
    const MOUTHS: [[f64; 3]; 9] = [
        [25.0, 0.0, 0.0],
        [27.0, 0.0, -4.0],
        [25.0, 0.0, 4.0],
        [21.0, 8.0, 0.0],
        [24.0, 8.0, 0.0],
        [22.0, 7.0, 0.0],
        [30.0, 7.0, 0.0],
        [13.0, 12.0, 0.0],
        [18.0, 20.0, 0.0],
    ];

    fn drawn(mouths: &[[f64; 3]; 9]) -> Rgb8 {
        Grid::from_fn(321, 480, |row, column| {
            let [width, height, bend] = mouths[row / 107 * 3 + column / 160];
            let x = (column % 160) as f64 - 80.0;
            let y = (row % 107) as f64 - 53.0;
            let oval = |y: f64, rx: f64, ry: f64| (x / rx).powi(2) + (y / ry).powi(2) < 1.0;
            let seam = y - bend * (x / width).powi(2);
            if !oval(y, 66.0, 42.0) {
                [255; 3]
            } else if height == 0.0 {
                let line = x.abs() <= width && seam.abs() < 1.5;
                if line { INK } else { SKIN }
            } else if !oval(y, width, height) {
                SKIN
            } else if y < -0.4 * height && oval(y, width - 3.0, height - 2.0) {
                [255; 3]
            } else if oval(y - 0.5 * height, 0.6 * width, 0.4 * height) {
                [214, 110, 110]
            } else {
                INK
            }
        })
    }

    pub fn atlas() -> Rgb8 {
        drawn(&MOUTHS)
    }

    pub fn ink(image: &Rgba8) -> [f64; 4] {
        image.data().iter().fold([0.0; 4], |sum, pixel| {
            let alpha = f64::from(pixel[3]);
            let [r, g, b] = [0, 1, 2].map(|c| f64::from(pixel[c]) * alpha / 255.0);
            let seen = [r, g, b, alpha];
            std::array::from_fn(|c| sum[c] + seen[c])
        })
    }

    pub fn assert_ink(image: &Rgba8, shape: (usize, usize), wanted: [f64; 4]) {
        let found = ink(image);
        let near = |c: usize| (found[c] - wanted[c]).abs() <= 1e-4 * wanted[c] + 4.0;
        let same = image.shape() == shape && (0..4).all(near);
        assert!(same, "{:?} {found:?} against {wanted:?}", image.shape());
    }

    pub fn assert_near(found: &[f64], wanted: &[f64], by: f64) {
        let same = found.len() == wanted.len()
            && found.iter().zip(wanted).all(|(a, b)| (a - b).abs() <= by);
        assert!(same, "{found:?} against {wanted:?}");
    }

    #[test]
    fn a_drawn_sheet_is_read() {
        let Reading { mouth, doubts } = read(&atlas()).unwrap();
        assert_eq!(doubts, Vec::<String>::new());
        let each = |value: fn(&MouthShape) -> f64| mouth.shapes.each_ref().map(value);
        let widths = [1.0, 1.08, 1.0, 0.815, 0.935, 0.855, 1.175, 0.495, 0.695];
        assert_near(&each(|shape| shape.width), &widths, 1e-12);
        let upper = [
            0.0, 0.078506, -0.078829, -0.147725, -0.147725, -0.127695, -0.127695, -0.227847,
            -0.388091,
        ];
        assert_near(&each(|shape| shape.upper[16]), &upper, 1e-9);
        let lower = [
            0.0, 0.039156, -0.039504, 0.114649, 0.114129, 0.102794, 0.099355, 0.177539, 0.289777,
        ];
        assert_near(&each(|shape| shape.lower[5]), &lower, 1e-9);
        let teeth = [
            0.0, 0.0, 0.0, 0.25, 0.266667, 0.307692, 0.318055, 0.304348, 0.28481,
        ];
        assert_near(&each(|shape| shape.teeth[0]), &teeth, 1e-6);

        let art = &mouth.art;
        assert_near(&[art.reference_width, art.line_width], &[50.0, 2.398], 1e-9);
        let corners = [art.open_corners, art.closed_corners].concat();
        let corners: Vec<f64> = corners.iter().flat_map(DVec2::to_array).collect();
        let wanted = [1.625, 21.0, 36.375, 21.0, 2.0, 3.0, 52.0, 3.0];
        assert_near(&corners, &wanted, 1e-9);
        let closed = [10710.0, 4590.0, 4590.0, 39015.0];
        assert_ink(&art.closed_image, (7, 55), closed);
        let open = [151_589.0, 96373.0, 96277.0, 286_875.0];
        assert_ink(&art.open_image, (43, 39), open);
    }

    // Repaints the upper lip line of a mouth in the atlas's bottom row, each
    // column in a colour and so many rows lower.
    fn relined(columns: RangeInclusive<usize>, line: impl Fn(usize) -> ([u8; 3], usize)) -> Rgb8 {
        let mut sheet = atlas();
        for column in columns {
            let rows = (214..267).skip_while(|&row| sheet[(row, column)] != INK);
            let inked: Vec<usize> = rows
                .take_while(|&row| sheet[(row, column)] == INK)
                .collect();
            let (colour, lower) = line(column);
            for &row in &inked {
                sheet[(row, column)] = SKIN;
            }
            for &row in &inked {
                sheet[(row + lower, column)] = colour;
            }
        }
        sheet
    }

    #[test]
    fn the_upper_edge_follows_a_pale_lip_line_and_stops_at_teeth_under_skin() {
        let wide = |line: [u8; 3]| {
            let sheet = relined(68..=92, |_| (line, 0));
            read(&sheet).unwrap().mouth[MouthName::Wide].upper
        };
        let drawn = wide(INK);
        assert_near(&wide(PALE), &drawn, 1e-9);
        assert!(wide(SKIN)[16] > drawn[16] + 0.03);
    }

    // An open mouth whose upper lip line dips in a bow. The teeth on one side
    // are shaded down to the cavity, whose edge is its darkest row, and the
    // line ends over them in a hair of ink.
    fn bowed(line: impl Fn(usize) -> [u8; 3]) -> Rgb8 {
        const SHADE: [u8; 3] = [225, 195, 188];
        let bow = |column: usize| 3.0 * (1.0 - (column.abs_diff(400) as f64 / 5.0).powi(2));
        let mut sheet = relined(390..=410, |column| {
            (line(column), bow(column).max(0.0).round() as usize)
        });
        for column in 406..=410 {
            for row in 240..259 {
                let paint = &mut sheet[(row, column)];
                if column > 408 {
                    *paint = [SKIN, INK, SHADE][(row + 1).clamp(252, 254) - 252];
                } else if *paint == [255; 3] {
                    *paint = SHADE;
                }
            }
            sheet[(259, column)] = [30, 5, 5];
        }
        sheet
    }

    #[test]
    fn a_pale_lip_line_is_followed_through_its_bow_and_over_shaded_teeth() {
        let open = |line: [u8; 3]| read(&bowed(|_| line)).unwrap().mouth[MouthName::Open].upper;
        let drawn = open(INK);
        assert!(drawn[16] > drawn[11] + 0.03);
        assert_near(&open(PALE), &drawn, 0.01);
    }

    #[test]
    fn a_lip_line_that_fades_out_over_the_teeth_is_doubted() {
        let fading = bowed(|column| if column < 403 { PALE } else { SKIN });
        let doubts = read(&fading).unwrap().doubts;
        assert_eq!(doubts, ["open: upper edge seen over 81% of its width"]);
    }

    #[test]
    fn a_mouth_that_is_no_taller_than_half_is_doubted() {
        let mut mouths = MOUTHS;
        mouths[8][1] = 7.0;
        let doubts = read(&drawn(&mouths)).unwrap().doubts;
        let taller = doubts.iter().any(|d| d == "open is not taller than half");
        assert!(taller, "{doubts:?}");
    }

    #[test]
    fn an_unreadable_sheet_is_refused() {
        let mut lineless = MOUTHS;
        lineless[0][0] = 0.0;
        for (page, wanted) in [
            (
                Rgb8::new(90, 90, [255; 3]),
                "a cell of the mouth sheet has no skin patch",
            ),
            (
                Rgb8::new(1, 1, [255; 3]),
                "a cell of the mouth sheet has no skin patch",
            ),
            (
                drawn(&lineless),
                "a closed mouth on the sheet has no dark line",
            ),
        ] {
            let error = read(&page).unwrap_err();
            assert!(matches!(error, RigError::Expression(_)));
            assert_eq!(error.to_string(), wanted);
        }
    }
}
