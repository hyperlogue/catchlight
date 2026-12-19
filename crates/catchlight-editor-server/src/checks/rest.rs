//! The rest pose against the drawing it was made from, as the benchmark
//! scores it: both on white, a pixel differs when a channel is off by more
//! than [`OFF`], and counts only when no drawing pixel within one pixel of
//! it is that close either.

use std::collections::HashMap;

use catchlight_core::Vec2;
use catchlight_editor_protocol::{
    Camera, CheckLevel, CheckProblemKind, RestCheck, RestReference, RestRegion, SessionId,
};
use catchlight_player::{Coverage, Raster};
use image::{Rgba, RgbaImage};

use super::seams::Reference;
use super::{Finding, Subject, bad, owner_at};
use crate::{Editor, EditorError};

/// Of 255, in any channel.
const OFF: i16 = 32;
/// Paint lighter than this far from white, in every channel, is the
/// drawing's canvas.
const CANVAS: i16 = 8;
/// The most parts listed; each must hold this share of the character's
/// differing pixels, in percent.
const MOST_PARTS: usize = 8;
const LEAST_SHARE: f32 = 0.1;
/// Pixels across the longer side the parts are found at.
const OWNERS: f32 = 1024.0;
/// Pixels across the longer side of each picture of a sheet.
const SHEET_SIDE: u32 = 768;

/// An image laid over the world, to hold the rest pose against.
#[derive(Clone)]
pub struct Drawing {
    image: RgbaImage,
    /// `[x, y, width, height]` of its bottom-left corner and size.
    rect: [f32; 4],
    against: RestReference,
}

impl Drawing {
    pub fn decode(
        bytes: &[u8],
        rect: Option<[f32; 4]>,
        against: RestReference,
    ) -> Result<Self, EditorError> {
        let image = image::load_from_memory(bytes)
            .map_err(|e| EditorError::Image(e.to_string()))?
            .into_rgba8();
        let (w, h) = (image.width() as f32, image.height() as f32);
        let rect = rect.unwrap_or([-w / 2.0, -h / 2.0, w, h]);
        if !(rect.iter().all(|v| v.is_finite()) && rect[2] > 0.0 && rect[3] > 0.0) {
            return Err(bad("a rect is a finite corner and a size above zero"));
        }
        if ((rect[2] / rect[3]) / (w / h) - 1.0).abs() > 0.01 {
            return Err(bad("the rect is not the image's shape"));
        }
        Ok(Self {
            image,
            rect,
            against,
        })
    }

    pub const fn image(&self) -> &RgbaImage {
        &self.image
    }

    pub fn raster(&self) -> Raster {
        Raster {
            corner: Vec2::new(self.rect[0], self.rect[1] + self.rect[3]),
            scale: self.image.width() as f32 / self.rect[2],
            width: self.image.width() as usize,
            height: self.image.height() as usize,
        }
    }

    /// Where it has paint that is not its canvas, and how far from white.
    pub fn reference(&self) -> Reference {
        let contrast = self
            .image
            .pixels()
            .map(|p| {
                let rgb = on_white(*p);
                if p[3] >= 128 && painted(rgb) {
                    rgb.iter()
                        .map(|&c| (255 - c).max(1) as u8)
                        .max()
                        .unwrap_or(1)
                } else {
                    0
                }
            })
            .collect();
        Reference::of_pixels(self.raster(), contrast)
    }

    /// The world box of its paint that is not its canvas; `None` when it
    /// has none.
    pub fn painted_bounds(&self) -> Option<catchlight_core::geometry::Bounds2> {
        let mut found: Option<[u32; 4]> = None;
        for (x, y, p) in self.image.enumerate_pixels() {
            if p[3] >= 128 && painted(on_white(*p)) {
                let b = found.get_or_insert([x, y, x, y]);
                *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            }
        }
        let [x0, y0, x1, y1] = found?;
        let raster = self.raster();
        let at = |x: u32, y: u32| {
            Vec2::new(
                raster.corner.x + x as f32 / raster.scale,
                raster.corner.y - y as f32 / raster.scale,
            )
        };
        let (a, b) = (at(x0, y1 + 1), at(x1 + 1, y0));
        Some(catchlight_core::geometry::Bounds2 { min: a, max: b })
    }

    pub fn camera(&self) -> Camera {
        let [x, y, w, h] = self.rect;
        Camera {
            center: [x + w / 2.0, y + h / 2.0],
            height: h,
        }
    }
}

fn on_white(p: Rgba<u8>) -> [i16; 3] {
    let a = i32::from(p[3]);
    std::array::from_fn(|c| ((i32::from(p[c]) * a + 255 * (255 - a) + 127) / 255) as i16)
}

fn painted(rgb: [i16; 3]) -> bool {
    rgb.iter().any(|&c| 255 - c > CANVAS)
}

fn off(a: [i16; 3], b: [i16; 3]) -> bool {
    a.iter().zip(&b).any(|(x, y)| (x - y).abs() > OFF)
}

/// Each pixel's verdict.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Outside,
    Same,
    /// Differs, but a drawing pixel beside it is close.
    Shifted,
    Differs,
}

/// Each pixel's verdict, and the counts the check reports.
pub struct Compared {
    pub verdicts: Vec<Verdict>,
    /// Pixels either picture draws.
    pub character: u64,
    /// Of those, the ones off by more than [`OFF`].
    pub unshifted: u64,
    /// Of those, the ones with no close pixel of `drawing` beside them.
    pub shifted: u64,
}

/// `rest` against `drawing`, two pictures of one size, pixel by pixel.
pub fn compare(drawing: &RgbaImage, rest: &RgbaImage) -> Compared {
    let (w, h) = drawing.dimensions();
    let pixel = |image: &RgbaImage, x: u32, y: u32| on_white(*image.get_pixel(x, y));
    let mut verdicts = vec![Verdict::Outside; (w * h) as usize];
    let (mut character, mut unshifted, mut shifted) = (0u64, 0u64, 0u64);
    for y in 0..h {
        for x in 0..w {
            let d = *drawing.get_pixel(x, y);
            let r = *rest.get_pixel(x, y);
            let drawn = d[3] > 0 && painted(on_white(d));
            if !(drawn || r[3] > 0) {
                continue;
            }
            character += 1;
            let (dc, rc) = (on_white(d), on_white(r));
            let verdict = if off(dc, rc) {
                let near = (y.saturating_sub(1)..(y + 2).min(h)).any(|v| {
                    (x.saturating_sub(1)..(x + 2).min(w)).any(|u| !off(rc, pixel(drawing, u, v)))
                });
                if near {
                    Verdict::Shifted
                } else {
                    Verdict::Differs
                }
            } else {
                Verdict::Same
            };
            unshifted += u64::from(verdict != Verdict::Same);
            shifted += u64::from(verdict == Verdict::Differs);
            verdicts[(y * w + x) as usize] = verdict;
        }
    }
    Compared {
        verdicts,
        character,
        unshifted,
        shifted,
    }
}

/// `image` laid over opaque white.
pub fn whitened(image: &RgbaImage) -> RgbaImage {
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b] = on_white(*image.get_pixel(x, y));
        Rgba([r as u8, g as u8, b as u8, 255])
    })
}

/// Where `drawing` differs, as the sheet paints it: the drawing faded to
/// grey, red where a pixel differs and orange where one beside it is close.
pub fn marked(drawing: &RgbaImage, verdicts: &[Verdict]) -> RgbaImage {
    let w = drawing.width();
    RgbaImage::from_fn(w, drawing.height(), |x, y| {
        let [r, g, b] = on_white(*drawing.get_pixel(x, y));
        let grey = ((i32::from(r) * 3 + i32::from(g) * 6 + i32::from(b)) / 10) as f32;
        let faded = (grey * 0.35 + 166.0) as u8;
        match verdicts[(y * w + x) as usize] {
            Verdict::Differs => Rgba([220, 0, 0, 255]),
            Verdict::Shifted => Rgba([255, 170, 0, 255]),
            _ => Rgba([faded, faded, faded, 255]),
        }
    })
}

/// What the rest check found, its problems, and the sheet's PNG if asked.
type RestChecked = (RestCheck, Vec<Finding>, Option<Vec<u8>>);

impl Editor {
    /// The rest pose of `subject` against `drawing`; with `sheet`, a PNG of
    /// the two and where they differ.
    pub(super) fn check_rest(
        &self,
        session: SessionId,
        subject: &Subject,
        drawing: &Drawing,
        sheet: bool,
    ) -> Result<RestChecked, EditorError> {
        let (w, h) = drawing.image.dimensions();
        let rest = self.rendered(
            session,
            &subject.model,
            &subject.rest_puppet(),
            [w, h],
            drawing.camera(),
            true,
        )?;
        let Compared {
            verdicts,
            character,
            unshifted,
            shifted,
        } = compare(&drawing.image, &rest);
        let percent = |n: u64| {
            if character == 0 {
                0.0
            } else {
                (n as f64 * 100.0 / character as f64) as f32
            }
        };
        let differs = percent(shifted);
        let findings = by_part(subject, drawing, &verdicts, character);
        let tuning = &subject.tuning;
        let regions: Vec<RestRegion> = crate::clip_library::features(&subject.model)
            .into_iter()
            .filter_map(|(name, bounds)| region(name, bounds, drawing.raster(), &verdicts, tuning))
            .collect();
        let whole = if differs <= tuning.rest_warn {
            CheckLevel::Pass
        } else if differs <= tuning.rest_fail {
            CheckLevel::Warn
        } else {
            CheckLevel::Fail
        };
        let check = RestCheck {
            level: super::worst(std::iter::once(whole).chain(regions.iter().map(|r| r.level))),
            against: drawing.against,
            differs,
            differs_unshifted: percent(unshifted),
            character_pixels: character,
            differing_pixels: shifted,
            scale: drawing.raster().scale,
            problems: findings.iter().map(|f| super::told(f, &[])).collect(),
            regions,
        };
        let picture = if sheet {
            Some(trio(drawing, &rest, &verdicts, &findings)?)
        } else {
            None
        };
        Ok((check, findings, picture))
    }
}

/// The rest check over the pixels whose centres lie in `bounds` alone;
/// `None` when the character draws none there.
fn region(
    name: &str,
    bounds: catchlight_core::geometry::Bounds2,
    raster: Raster,
    verdicts: &[Verdict],
    tuning: &super::Tuning,
) -> Option<RestRegion> {
    let (mut character, mut differing) = (0u64, 0u64);
    for (i, verdict) in verdicts.iter().enumerate() {
        if *verdict == Verdict::Outside {
            continue;
        }
        let at = super::centre_of(raster, i);
        if at.cmplt(bounds.min).any() || at.cmpgt(bounds.max).any() {
            continue;
        }
        character += 1;
        differing += u64::from(*verdict == Verdict::Differs);
    }
    if character == 0 {
        return None;
    }
    let differs = (differing as f64 * 100.0 / character as f64) as f32;
    Some(RestRegion {
        name: name.to_owned(),
        level: if differs <= tuning.face_warn {
            CheckLevel::Pass
        } else if differs <= tuning.face_fail {
            CheckLevel::Warn
        } else {
            CheckLevel::Fail
        },
        differs,
        character_pixels: character,
        differing_pixels: differing,
        min: bounds.min.into(),
        max: bounds.max.into(),
    })
}

/// The differing pixels grouped by the part in front at each, at rest.
fn by_part(
    subject: &Subject,
    drawing: &Drawing,
    verdicts: &[Verdict],
    character: u64,
) -> Vec<Finding> {
    let raster = drawing.raster();
    let scale = raster.scale * (OWNERS / raster.width.max(raster.height) as f32).min(1.0);
    let [x, y, w, h] = drawing.rect;
    let owners = Raster::over(Vec2::new(x, y), Vec2::new(x + w, y + h), scale);
    let coverage = Coverage::draw(
        &subject.model,
        &subject.rest_puppet(),
        &subject.paint,
        owners,
    );
    // (pixels, min, max) by slot, `u32::MAX` where no part draws.
    let mut groups: HashMap<u32, (u64, Vec2, Vec2)> = HashMap::new();
    for (i, verdict) in verdicts.iter().enumerate() {
        if *verdict != Verdict::Differs {
            continue;
        }
        let at = super::centre_of(raster, i);
        let slot = owner_at(&coverage, at).unwrap_or(u32::MAX);
        let group = groups.entry(slot).or_insert((0, at, at));
        group.0 += 1;
        group.1 = group.1.min(at);
        group.2 = group.2.max(at);
    }
    let mut groups: Vec<(u32, (u64, Vec2, Vec2))> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    let half = Vec2::splat(0.5 / raster.scale);
    groups
        .into_iter()
        .take(MOST_PARTS)
        .filter(|(_, (count, ..))| *count as f32 * 100.0 >= LEAST_SHARE * character as f32)
        .map(|(slot, (count, min, max))| {
            let share = count as f32 * 100.0 / character.max(1) as f32;
            let parts = if slot == u32::MAX {
                Vec::new()
            } else {
                subject.names(&[slot])
            };
            let line = match parts.first() {
                Some(part) => format!("\"{part}\" differs from the drawing over {share:.1} %"),
                None => format!("the drawing has paint no part draws over {share:.1} %"),
            };
            Finding {
                kind: CheckProblemKind::Differs,
                level: if share > subject.tuning.rest_fail {
                    CheckLevel::Fail
                } else {
                    CheckLevel::Warn
                },
                line,
                parts,
                min: min - half,
                max: max + half,
                size: count as f32,
                at: None,
                first: 0,
                last: 0,
            }
        })
        .collect()
}

/// The drawing, the rest pose and where they differ, side by side, each at
/// most [`SHEET_SIDE`] across; the parts that differ are boxed on the third.
fn trio(
    drawing: &Drawing,
    rest: &RgbaImage,
    verdicts: &[Verdict],
    findings: &[Finding],
) -> Result<Vec<u8>, EditorError> {
    let (w, h) = drawing.image.dimensions();
    let mut marked = marked(&drawing.image, verdicts);
    let raster = drawing.raster();
    for finding in findings {
        let to_pixel = |p: Vec2| {
            (
                ((p.x - raster.corner.x) * raster.scale) as i64,
                ((raster.corner.y - p.y) * raster.scale) as i64,
            )
        };
        let (x0, y1) = to_pixel(finding.min);
        let (x1, y0) = to_pixel(finding.max);
        let thick = i64::from((w.max(h) / 400).max(2));
        super::sheet::outline(
            &mut marked,
            (x0, y0, x1, y1),
            thick,
            Rgba([0, 90, 255, 255]),
        );
    }
    let shrink = (SHEET_SIDE as f32 / w.max(h) as f32).min(1.0);
    let (sw, sh) = (
        ((w as f32 * shrink).round() as u32).max(1),
        ((h as f32 * shrink).round() as u32).max(1),
    );
    let gap = super::sheet::GAP;
    let mut out = RgbaImage::from_pixel(sw * 3 + gap * 2, sh, super::sheet::GAP_COLOUR);
    for (i, picture) in [whitened(&drawing.image), whitened(rest), marked]
        .iter()
        .enumerate()
    {
        let small = image::imageops::resize(picture, sw, sh, image::imageops::FilterType::Triangle);
        image::imageops::replace(&mut out, &small, i64::from(i as u32 * (sw + gap)), 0);
    }
    super::sheet::png(&out)
}
