use catchlight_auto_rig::grid::Grid;
use catchlight_auto_rig::layers::Place;
use catchlight_auto_rig::ops::math::{convolve_valid, interp, median};
use catchlight_auto_rig::rig::layers::{Layer, SOLID, Stack, cut_layer};
use catchlight_auto_rig::{garmentshadow, tags};
use std::collections::BTreeMap;

fn cut(layer: &Layer) -> Vec<Layer> {
    let Some(divider) = divide(layer) else {
        return vec![layer.clone()];
    };
    let (h, w) = layer.alpha.shape();
    let tag = &layer.tag;
    let start = if tag == "legwear" { divider.start } else { 0 };
    // The hip is drawn under the legs and keeps paint past the cut, so a
    // small or minified render samples cloth under the legs' soft top edge
    // rather than a row neither part covers.
    let under = if start == 0 { 0 } else { (h / 64).max(8) };
    let piece = |name: &str, belongs: &dyn Fn(usize, bool) -> bool| {
        let keep = Grid::from_fn(h, w, |y, x| {
            belongs(y, x as f64 >= divider.columns[y]) && layer.alpha[(y, x)] > 0.0
        });
        cut_layer(layer, &keep, name)
    };
    [
        piece(tag, &|y, _| y < start + under),
        piece(&format!("{tag}-r"), &|y, left| y >= start && !left),
        piece(&format!("{tag}-l"), &|y, left| y >= start && left),
    ]
    .into_iter()
    .flatten()
    .collect()
}

struct Divider {
    start: usize,
    columns: Vec<f64>,
}

fn divide(layer: &Layer) -> Option<Divider> {
    let solid = layer.alpha.map(|&alpha| alpha >= SOLID as f32);
    let window = solid.bounds()?;
    let column = |share: f64| (window.x0 as f64 + share * (window.w() - 1) as f64) as usize;
    let (low, high) = (column(0.36), column(0.64));
    if low >= high {
        return None;
    }
    let gap: Vec<bool> = (0..solid.h())
        .map(|y| {
            let row = solid.row(y);
            row[low..high].contains(&false)
                && row[..low].contains(&true)
                && row[high..].contains(&true)
        })
        .collect();
    let height = window.h() as f64;
    let span = (0.06 * height).round_ties_even().max(3.0) as usize;
    let lower = &gap[window.y0 + (0.3 * height) as usize..window.y1];
    let open = lower.iter().filter(|&&gap| gap).count();
    if gap.len() < span || (open as f64) < 0.6 * lower.len() as f64 {
        return None;
    }
    let held: Vec<f64> = gap.iter().map(|&gap| f64::from(u8::from(gap))).collect();
    let start = convolve_valid(&held, &vec![1.0; span])
        .iter()
        .position(|&count| count >= 0.94 * span as f64)?;
    let rows: Vec<usize> = (0..gap.len()).filter(|&y| gap[y]).collect();
    let middles: Vec<f64> = rows
        .iter()
        .map(|&y| {
            let empty = (low..high).filter(|&x| !solid[(y, x)]);
            median(&empty.map(|x| x as f64).collect::<Vec<_>>())
        })
        .collect();
    let rows: Vec<f64> = rows.into_iter().map(|y| y as f64).collect();
    let columns = (0..gap.len()).map(|y| interp(y as f64, &rows, &middles));
    Some(Divider {
        start,
        columns: columns.collect(),
    })
}

#[must_use]
pub fn separate(stack: &Stack) -> Stack {
    let named = |name: &str| stack.layers.iter().any(|layer| layer.name == name);
    let whole = |tag: &str| {
        ["-r", "-l"]
            .iter()
            .all(|side| !named(&format!("{tag}{side}")))
    };
    let cuts: BTreeMap<&str, Vec<Layer>> = stack
        .layers
        .iter()
        .filter(|layer| matches!(&*layer.tag, "legwear" | "footwear") && whole(&layer.tag))
        .map(|layer| (&*layer.name, cut(layer)))
        .collect();
    let mut parts = Vec::with_capacity(stack.layers.len());
    for layer in &stack.layers {
        let blocker = tags::garment_shadow(&layer.tag);
        let pieces = blocker.and_then(|blocker| {
            let pieces = cuts.get(blocker)?;
            pieces.iter().any(|p| p.name != blocker).then_some(pieces)
        });
        if let Some(pieces) = pieces {
            parts.extend(shadows(stack, layer, pieces));
        } else if let Some(pieces) = cuts.get(&*layer.name) {
            parts.extend(pieces.iter().cloned());
        } else {
            parts.push(layer.clone());
        }
    }
    for layer in &mut parts {
        let names = |mask: &String| match cuts.get(&**mask) {
            Some(pieces) => pieces.iter().map(|piece| piece.name.clone()).collect(),
            None => vec![mask.clone()],
        };
        layer.masks = layer.masks.iter().flat_map(names).collect();
    }
    Stack::new(stack.world, parts)
}

fn shadows(stack: &Stack, shadow: &Layer, pieces: &[Layer]) -> Vec<Layer> {
    let face = stack.get("face").map(|face| face.place);
    let length = garmentshadow::throw_distance(face, stack.world.y);
    let clips: Vec<(Grid<u8>, Place)> = stack
        .layers
        .iter()
        .filter(|host| pieces[0].masks.contains(&host.name))
        .map(|host| {
            let stencil = host.alpha.map(|&a| (255.0 * a).round_ties_even() as u8);
            (stencil, host.place)
        })
        .collect();
    let cast = |piece: &Layer| {
        let name = format!("{}-cast-shadow", piece.name);
        let alpha = piece.image.alpha();
        let (image, place) = garmentshadow::texture(&alpha, piece.place, length, &clips);
        Layer {
            opacity: shadow.opacity,
            blend: shadow.blend,
            masks: shadow.masks.clone(),
            ..Layer::new(name, place, image)
        }
    };
    pieces.iter().map(cast).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use catchlight_auto_rig::grid::Rgba8;
    use catchlight_auto_rig::layers::Blend;
    use glam::dvec2;

    fn legwear(waist: usize) -> Layer {
        let image = Rgba8::from_fn(100, 60, |y, x| {
            let on = y < waist || !(25 + y / 20..35 + y / 20).contains(&x);
            [30, 30, 60, if on { 255 } else { 0 }]
        });
        Layer::new("legwear", [100.0, 200.0, 60.0, 100.0], image)
    }

    fn names(stack: &Stack) -> Vec<&str> {
        stack.layers.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn a_pair_of_legs_is_cut_where_they_part() {
        let mut shadow = legwear(0);
        shadow.name = "legwear-cast-shadow".to_owned();
        shadow.tag.clone_from(&shadow.name);
        shadow.blend = Blend::Multiply;
        shadow.masks = vec!["footwear".to_owned(), "legwear".to_owned()];
        let stack = Stack::new(dvec2(300.0, 400.0), vec![shadow, legwear(20)]);
        let cut = separate(&stack);
        assert_eq!(
            names(&cut),
            [
                "legwear-cast-shadow",
                "legwear-r-cast-shadow",
                "legwear-l-cast-shadow",
                "legwear",
                "legwear-r",
                "legwear-l"
            ]
        );
        assert_eq!(
            cut.layers[1].masks,
            ["footwear", "legwear", "legwear-r", "legwear-l"]
        );
        assert_eq!(cut.layers[1].blend, Blend::Multiply);
        assert_eq!(cut.layers[3].place, [100.0, 200.0, 60.0, 28.0]);
        let hip = &cut.layers[3];
        assert_eq!(
            hip.image[(27, 10)][3],
            255,
            "the hip runs on under the legs"
        );
        assert_eq!(cut.layers[4].place, [100.0, 220.0, 29.0, 80.0]);
        assert_eq!(cut.layers[5].place[0] + cut.layers[5].place[2], 160.0);
        assert!(cut.layers[4].place[1] < cut.layers[1].place[1] + 3.0);
        assert!(cut.layers.iter().enumerate().all(|(i, l)| l.rank == i));
    }

    #[test]
    fn a_skirt_and_drawn_sides_stay_whole() {
        let world = dvec2(300.0, 400.0);
        assert_eq!(
            names(&separate(&Stack::new(world, vec![legwear(90)]))),
            ["legwear"]
        );
        let mut side = legwear(0);
        side.name = "legwear-r".to_owned();
        side.tag.clone_from(&side.name);
        let drawn = Stack::new(world, vec![legwear(20), side]);
        assert_eq!(names(&separate(&drawn)), ["legwear", "legwear-r"]);
    }
}
