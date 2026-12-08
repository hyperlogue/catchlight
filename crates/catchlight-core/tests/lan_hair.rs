#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]
//! Lan's hair responses under head motion. Requires the Lan Git LFS object.

use catchlight_core::{Model, NodeId, ParamId, Puppet, Vec2, Vec3};

const DT: f32 = 1.0 / 60.0;

const FRONT_LONG: [&str; 2] = ["Front-Hair-Strand-2", "Front-Hair-Strand-5"];
const FRINGE: [&str; 2] = ["Front-Hair-Strand-3", "Front-Hair-Strand-4"];

/// A line along each painted strand in model space, root first.
const GUIDES: [(&str, &[[f32; 2]]); 14] = [
    (
        "Back-Hair-Strand-5",
        &[
            [22.5, 951.5],
            [22.5, 800.5],
            [22.5, 649.5],
            [22.5, 498.5],
            [33.5, 349.5],
        ],
    ),
    (
        "Back-Hair-Strand-1",
        &[
            [-151.5, 677.5],
            [-171.5, 576.5],
            [-172.5, 473.5],
            [-154.5, 379.5],
        ],
    ),
    (
        "Back-Hair-Strand-4",
        &[
            [-27.5, 951.5],
            [-27.5, 801.5],
            [-27.5, 650.5],
            [-27.5, 500.5],
            [-3.5, 357.5],
        ],
    ),
    (
        "Front-Hair-Strand-2",
        &[
            [-79.5, 951.5],
            [-96.5, 780.5],
            [-96.5, 606.5],
            [-110.5, 433.5],
        ],
    ),
    (
        "Front-Hair-Strand-4",
        &[[22.5, 951.5], [22.5, 875.5], [44.5, 813.5]],
    ),
    (
        "Back-Hair-Strand-3",
        &[
            [-78.5, 951.5],
            [-78.5, 803.5],
            [-78.5, 656.5],
            [-78.5, 508.5],
            [-60.5, 365.5],
        ],
    ),
    (
        "Front-Hair-Strand-1",
        &[
            [-113.5, 863.5],
            [-113.5, 743.5],
            [-129.5, 570.5],
            [-120.5, 425.5],
        ],
    ),
    (
        "Back-Hair-Strand-7",
        &[
            [98.5, 940.5],
            [122.5, 799.5],
            [122.5, 653.5],
            [122.5, 507.5],
            [109.5, 363.5],
        ],
    ),
    (
        "Front-Hair-Strand-6",
        &[
            [108.5, 893.5],
            [108.5, 740.5],
            [121.5, 579.5],
            [116.5, 423.5],
        ],
    ),
    (
        "Back-Hair-Strand-8",
        &[
            [145.5, 691.5],
            [166.5, 585.5],
            [167.5, 476.5],
            [150.5, 376.5],
        ],
    ),
    (
        "Back-Hair-Strand-6",
        &[
            [72.5, 951.5],
            [72.5, 802.5],
            [72.5, 654.5],
            [72.5, 505.5],
            [86.5, 359.5],
        ],
    ),
    (
        "Front-Hair-Strand-3",
        &[[-24.5, 951.5], [-24.5, 877.5], [-36.5, 815.5]],
    ),
    (
        "Back-Hair-Strand-2",
        &[
            [-103.5, 929.5],
            [-128.5, 791.5],
            [-128.5, 650.5],
            [-128.5, 508.5],
            [-110.5, 371.5],
        ],
    ),
    (
        "Front-Hair-Strand-5",
        &[[80.5, 951.5], [91.5, 778.5], [91.5, 603.5], [105.5, 432.5]],
    ),
];

/// Where the art renders a point given in the part's authored space. `None`
/// when the point lies off the part's mesh.
fn rendered(model: &Model, puppet: &Puppet, part: &NodeId, rest: Vec2) -> Option<Vec2> {
    let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, puppet).unwrap();
    rendered_in(&geometry, part, rest)
}

fn rendered_in(
    geometry: &catchlight_core::geometry::EvaluatedGeometry,
    part: &NodeId,
    rest: Vec2,
) -> Option<Vec2> {
    let mesh = geometry.mesh(part).ok()?;
    for (_, [a, b, c]) in mesh.triangles() {
        let [a, b, c] = [a, b, c].map(|i| mesh.vertex(i as usize).unwrap());
        let [pa, pb, pc] = [a, b, c].map(|v| v.rest);
        let area = (pb - pa).perp_dot(pc - pa);
        if area.abs() < 1e-9 {
            continue;
        }
        let u = (rest - pa).perp_dot(pc - pa) / area;
        let v = (pb - pa).perp_dot(rest - pa) / area;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
            return Some((a.world * (1.0 - u - v) + b.world * u + c.world * v).truncate());
        }
    }
    None
}

fn hair_part(strand: &str) -> NodeId {
    NodeId::new(if strand.starts_with("Front") {
        "front-hair"
    } else {
        "back-hair"
    })
    .unwrap()
}

fn guide(strand: &str) -> Vec<Vec2> {
    let (_, line) = GUIDES
        .iter()
        .find(|(name, _)| *name == strand)
        .unwrap_or_else(|| panic!("no guide for {strand}"));
    line.iter().copied().map(Vec2::from_array).collect()
}

fn along(line: &[Vec2], f: f32) -> Vec2 {
    let total: f32 = line.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut left = total * f;
    for w in line.windows(2) {
        let span = w[0].distance(w[1]);
        if left <= span {
            return w[0].lerp(w[1], left / span);
        }
        left -= span;
    }
    *line.last().unwrap()
}

#[derive(Clone)]
struct Sample {
    strand: &'static str,
    part: NodeId,
    rest: Vec2,
}

/// A guide drifts off the painted strand near its tip, so the sample sits at
/// the strand's cross-section centre nearest the guide.
fn sample(model: &Model, strand: &'static str, f: f32) -> Sample {
    let part = hair_part(strand);
    let mut puppet = Puppet::new(model);
    puppet.set_motion_responses_enabled(false);
    puppet.tick(model, DT);
    let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, &puppet).unwrap();
    let mesh = geometry.mesh(&part).unwrap();
    let triangles: Vec<[Vec2; 3]> = mesh
        .triangles()
        .map(|(_, t)| t.map(|i| mesh.vertex(i as usize).unwrap().rest))
        .collect();
    let inside = |p: Vec2| {
        triangles.iter().any(|[a, b, c]| {
            let area = (*b - *a).perp_dot(*c - *a);
            let u = (p - *a).perp_dot(*c - *a) / area;
            let v = (*b - *a).perp_dot(p - *a) / area;
            area.abs() > 1e-9 && u >= 0.0 && v >= 0.0 && u + v <= 1.0
        })
    };
    let on_guide = along(&guide(strand), f);
    let step = |k: i32| on_guide + Vec2::new(k as f32, 0.0);
    let hit = (0..40)
        .flat_map(|k| [k, -k])
        .find(|&k| inside(step(k)))
        .unwrap_or_else(|| panic!("{strand} at {on_guide:?} lies off its art"));
    let left = (hit - 60..=hit)
        .rev()
        .take_while(|&k| inside(step(k)))
        .last()
        .unwrap();
    let right = (hit..=hit + 60)
        .take_while(|&k| inside(step(k)))
        .last()
        .unwrap();
    Sample {
        strand,
        part,
        rest: step(left).lerp(step(right), 0.5),
    }
}

fn at(model: &Model, puppet: &Puppet, s: &Sample) -> Vec2 {
    points(model, puppet, std::slice::from_ref(s))[0]
}

fn points(model: &Model, puppet: &Puppet, samples: &[Sample]) -> Vec<Vec2> {
    let geometry = catchlight_core::geometry::EvaluatedGeometry::new(model, puppet).unwrap();
    samples
        .iter()
        .map(|s| {
            rendered_in(&geometry, &s.part, s.rest)
                .unwrap_or_else(|| panic!("{} at {:?} lies off its art", s.strand, s.rest))
        })
        .collect()
}

fn fringe(model: &Model) -> Vec<Sample> {
    FRINGE
        .iter()
        .flat_map(|strand| (0..=10).map(move |k| sample(model, strand, k as f32 / 10.0 * 0.95)))
        .collect()
}

fn root_on_art(
    model: &Model,
    puppet: &Puppet,
    part: &NodeId,
    slot: &catchlight_core::SlotId,
) -> Vec2 {
    let v = model.slot(part, slot).unwrap().vertex().unwrap();
    catchlight_core::geometry::EvaluatedGeometry::new(model, puppet)
        .unwrap()
        .mesh(part)
        .unwrap()
        .vertex(v as usize)
        .unwrap()
        .world
        .truncate()
}

fn worst_root_gap(model: &Model, live: &Puppet, posed: &Puppet) -> (f32, String) {
    let mut worst = (0.0, String::new());
    let mut count = 0;
    for id in model
        .node_ids()
        .filter(|id| id.as_str().starts_with("motion/"))
    {
        let inputs = live.response_inputs(id).unwrap();
        let catchlight_core::ResponseSource::PartSlot { part, slot, .. } = &inputs[0].source else {
            continue;
        };
        let sample = Vec2::from_array(inputs[0].position.unwrap());
        let gap = sample.distance(root_on_art(model, posed, part, slot));
        if gap > worst.0 {
            worst = (gap, id.to_string());
        }
        count += 1;
    }
    assert!(count >= 10, "only {count} rooted responses");
    worst
}

#[test]
fn front_strands_keep_their_length_while_the_head_rolls() {
    let model = lan();
    let roll = ParamId::new("head_roll").unwrap();
    let strands = FRONT_LONG
        .map(|strand| [0.02, 0.2, 0.4, 0.6, 0.8, 0.95].map(|f| sample(&model, strand, f)));
    let length = |puppet: &Puppet, points: &[Sample]| -> f32 {
        let centres: Vec<_> = points.iter().map(|s| at(&model, puppet, s)).collect();
        centres.windows(2).map(|w| w[0].distance(w[1])).sum()
    };
    let mut rest = Puppet::new(&model);
    rest.set_motion_responses_enabled(false);
    rest.tick(&model, DT);
    // The roll deform stretches this build's strands by under 4% at full reach.
    for responses_enabled in [false, true] {
        for angle in [-30.0, -15.0, 15.0, 30.0] {
            let mut puppet = Puppet::new(&model);
            puppet.set_motion_responses_enabled(responses_enabled);
            puppet.set_param_value(&roll, angle);
            if responses_enabled {
                puppet.reset_motion_responses(&model);
            }
            puppet.tick(&model, DT);
            for points in &strands {
                let drawn = length(&rest, points);
                let posed = length(&puppet, points);
                assert!(
                    (posed / drawn - 1.0).abs() < 0.045,
                    "{} at roll {angle} (motion responses enabled: {responses_enabled}): length {posed}, drawn {drawn}",
                    points[0].strand
                );
            }
        }
    }
}

#[test]
fn front_strands_settle_promptly_after_a_head_roll() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    puppet.reset_motion_responses(&model);
    let roll = ParamId::new("head_roll").unwrap();
    let samples = [
        sample(&model, FRONT_LONG[0], 0.6),
        sample(&model, FRONT_LONG[0], 0.95),
        sample(&model, FRONT_LONG[1], 0.6),
        sample(&model, FRONT_LONG[1], 0.95),
    ];
    // Roll 12 units over a quarter second, then hold. The tip should settle
    // within half a pixel in about a second.
    let mut held = Vec::new();
    for frame in 0..150 {
        let t = (frame as f32 / 15.0).min(1.0);
        puppet.set_param_value(&roll, 12.0 * t * t * (3.0 - 2.0 * t));
        puppet.tick(&model, DT);
        if frame >= 14 {
            held.push(points(&model, &puppet, &samples));
        }
    }
    let last = held.last().unwrap().clone();
    for (i, s) in samples.iter().enumerate() {
        let settled = held
            .iter()
            .rposition(|h| h[i].distance(last[i]) > 0.5)
            .map_or(0, |k| k + 1);
        assert!(
            settled as f32 * DT < 1.25,
            "{} at rest {:?}: still moving {}s after the head stopped",
            s.strand,
            s.rest,
            settled as f32 * DT
        );
    }
}

#[test]
fn back_hair_falls_beside_the_neck_under_a_rolled_head() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    puppet.set_param_value(&ParamId::new("head_roll").unwrap(), -30.0);
    puppet.reset_motion_responses(&model);
    puppet.tick(&model, DT);
    let geometry = catchlight_core::geometry::EvaluatedGeometry::new(&model, &puppet).unwrap();
    // Mesh boundaries include a small transparent margin around the silhouette.
    for (y, expected_x) in BACK_HAIR_EDGE {
        let mut left = f32::INFINITY;
        let mesh = geometry.mesh(&NodeId::new("back-hair").unwrap()).unwrap();
        for (_, [a, b, c]) in mesh.triangles() {
            for (a, b) in [(a, b), (b, c), (c, a)] {
                let a = mesh.vertex(a as usize).unwrap().world;
                let b = mesh.vertex(b as usize).unwrap().world;
                if (a.y - b.y).abs() < 1e-6 {
                    continue;
                }
                let t = (y - a.y) / (b.y - a.y);
                if (0.0..=1.0).contains(&t) {
                    left = left.min(a.x + (b.x - a.x) * t);
                }
            }
        }
        assert!(
            (left - expected_x).abs() < 5.0,
            "back hair at y={y}: edge {left}, reference {expected_x}"
        );
    }
}

const BACK_HAIR_EDGE: [(f32, f32); 3] = [(775.0, -121.44), (725.0, -139.94), (675.0, -160.64)];

#[test]
fn front_strands_do_not_ring_after_a_tiny_head_roll() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    puppet.reset_motion_responses(&model);
    let mut carried = Puppet::new(&model);
    carried.set_motion_responses_enabled(false);
    let roll = ParamId::new("head_roll").unwrap();
    let samples = FRONT_LONG.map(|strand| sample(&model, strand, 0.95));
    let mut swing = Vec::new();
    // After a half-unit roll, under a third of the swing may remain 0.75 s after
    // the head stops.
    for frame in 0..=75 {
        let t = (frame as f32 / 15.0).min(1.0);
        let value = 0.5 * t * t * (3.0 - 2.0 * t);
        puppet.set_param_value(&roll, value);
        carried.set_param_value(&roll, value);
        puppet.tick(&model, DT);
        carried.tick(&model, DT);
        let (live, still) = (
            points(&model, &puppet, &samples),
            points(&model, &carried, &samples),
        );
        swing.push(
            live.iter()
                .zip(&still)
                .map(|(a, b)| a.distance(*b))
                .collect::<Vec<_>>(),
        );
    }
    for (i, s) in samples.iter().enumerate() {
        let peak = swing.iter().map(|w| w[i]).fold(0.0_f32, f32::max);
        let left = swing[60..].iter().map(|w| w[i]).fold(0.0_f32, f32::max);
        assert!(
            peak > 0.1,
            "{}: the response swung the tip only {peak}px",
            s.strand
        );
        assert!(
            left < peak * 0.3,
            "{}: still swinging {left}px of a {peak}px swing after the head stopped",
            s.strand
        );
    }
}

fn lan() -> Model {
    Model::from_clm_bytes(
        &std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../assets/characters/lan.clm"
        ))
        .expect("fetch the Lan Git LFS object"),
    )
    .unwrap()
}

#[test]
fn simulation_roots_stay_on_the_art_through_every_mesh_group() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    let mut posed = Puppet::new(&model);
    posed.set_motion_responses_enabled(false);
    let roll = ParamId::new("head_roll").unwrap();
    for angle in [-30.0, 30.0] {
        puppet.set_param_value(&roll, angle);
        puppet.reset_motion_responses(&model);
        puppet.tick(&model, DT);
        posed.set_param_value(&roll, angle);
        posed.tick(&model, DT);
        let (gap, part) = worst_root_gap(&model, &puppet, &posed);
        assert!(
            gap < 0.01,
            "{part} at roll {angle}: simulation root is {gap}px off its art"
        );
    }
    for (name, reach) in [
        ("head_roll", 30.0),
        ("head_yaw", 30.0),
        ("head_pitch", 30.0),
        ("body_roll", 10.0),
    ] {
        let param = ParamId::new(name).unwrap();
        posed.apply_pose(&Default::default());
        let mut puppet = Puppet::new(&model);
        puppet.reset_motion_responses(&model);
        for frame in 0..120 {
            let value = reach * (std::f32::consts::TAU * frame as f32 * DT).sin();
            puppet.set_param_value(&param, value);
            puppet.tick(&model, DT);
            posed.set_param_value(&param, value);
            posed.tick(&model, DT);
            let (gap, part) = worst_root_gap(&model, &puppet, &posed);
            assert!(
                gap < 0.01,
                "{part} on {name}, frame {frame}: simulation root is {gap}px off its art"
            );
        }
    }
}

#[test]
fn shaped_fringe_stays_close_to_its_drawing_across_head_poses() {
    let model = lan();
    let fringe = fringe(&model);
    let mut simulated = Puppet::new(&model);
    let mut drawn = Puppet::new(&model);
    drawn.set_motion_responses_enabled(false);
    for (name, value) in [
        ("head_roll", 0.0),
        ("head_roll", -30.0),
        ("head_roll", 30.0),
        ("head_yaw", -30.0),
        ("head_yaw", 30.0),
        ("head_pitch", -30.0),
        ("head_pitch", 30.0),
    ] {
        let param = ParamId::new(name).unwrap();
        simulated.set_param_value(&param, value);
        drawn.set_param_value(&param, value);
        simulated.reset_motion_responses(&model);
        simulated.tick(&model, DT);
        drawn.tick(&model, DT);
        assert_fringe_shape(
            &model,
            &fringe,
            &simulated,
            &drawn,
            &format!("{name}={value}"),
            0.5,
        );
        simulated.set_param_value(&param, 0.0);
        drawn.set_param_value(&param, 0.0);
    }
}

fn assert_fringe_shape(
    model: &Model,
    fringe: &[Sample],
    simulated: &Puppet,
    drawn: &Puppet,
    pose: &str,
    limit: f32,
) {
    let (actual, reference) = (
        points(model, simulated, fringe),
        points(model, drawn, fringe),
    );
    for ((s, a), b) in fringe.iter().zip(actual).zip(reference) {
        let off = a.distance(b);
        assert!(
            off < limit,
            "{} at {pose}: fringe moved {off}px away from its drawing",
            s.strand
        );
    }
}

#[test]
fn fringe_keeps_its_shape_while_the_head_rolls() {
    let model = lan();
    let fringe = fringe(&model);
    let mut simulated = Puppet::new(&model);
    let mut drawn = Puppet::new(&model);
    drawn.set_motion_responses_enabled(false);
    simulated.reset_motion_responses(&model);
    let roll = ParamId::new("head_roll").unwrap();
    for frame in 0..120 {
        let value = 30.0 * (std::f32::consts::TAU * frame as f32 * DT).sin();
        simulated.set_param_value(&roll, value);
        drawn.set_param_value(&roll, value);
        simulated.tick(&model, DT);
        drawn.tick(&model, DT);
        assert_fringe_shape(
            &model,
            &fringe,
            &simulated,
            &drawn,
            &format!("roll frame {frame}"),
            27.0,
        );
    }
}

#[test]
fn long_hair_hangs_down_under_a_rolled_head() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    let roll = ParamId::new("head_roll").unwrap();
    puppet.reset_motion_responses(&model);
    let long: Vec<_> = GUIDES
        .iter()
        .filter(|(_, line)| line.len() > 3)
        .map(|&(strand, _)| (sample(&model, strand, 0.65), sample(&model, strand, 0.92)))
        .collect();
    assert!(
        long.len() >= 10,
        "must exercise the long front and back strands"
    );
    let lower = |puppet: &Puppet, (high, low): &(Sample, Sample)| {
        (at(&model, puppet, low) - at(&model, puppet, high)).normalize()
    };
    let face = NodeId::new("face").unwrap();
    let face = |puppet: &Puppet| {
        let at = |y: f32| rendered(&model, puppet, &face, Vec2::new(0.0, y)).unwrap();
        (at(700.0) - at(900.0)).normalize()
    };
    let mut drawn = Puppet::new(&model);
    drawn.reset_motion_responses(&model);
    drawn.tick(&model, DT);
    for angle in [-30.0, 30.0] {
        puppet.set_param_value(&roll, angle);
        puppet.reset_motion_responses(&model);
        puppet.tick(&model, DT);
        let tilt = face(&puppet).angle_to(face(&drawn)).abs().to_degrees();
        assert!(tilt > 10.0, "roll {angle} tilts the face {tilt} degrees");
        for strand in &long {
            let turn = lower(&puppet, strand)
                .angle_to(lower(&drawn, strand))
                .abs()
                .to_degrees();
            assert!(
                turn < tilt * 0.5,
                "{} at {angle}: lower hair turned {turn} degrees, the face {tilt}",
                strand.0.strand
            );
        }
    }
}

#[test]
fn long_strands_swing_with_a_body_roll_and_return_to_the_drawing() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    puppet.reset_motion_responses(&model);
    let mut carried = Puppet::new(&model);
    carried.set_motion_responses_enabled(false);
    let roll = ParamId::new("body_roll").unwrap();
    let tips = [
        sample(&model, FRONT_LONG[0], 0.95),
        sample(&model, "Back-Hair-Strand-4", 0.95),
    ];
    let mut swing = [0.0f32; 2];
    let mut off = [0.0f32; 2];
    for frame in 1..=240 {
        let value = 10.0 * (frame as f32 / 6.0).min(1.0);
        puppet.set_param_value(&roll, value);
        carried.set_param_value(&roll, value);
        puppet.tick(&model, DT);
        carried.tick(&model, DT);
        let (live, still) = (
            points(&model, &puppet, &tips),
            points(&model, &carried, &tips),
        );
        for i in 0..tips.len() {
            off[i] = live[i].distance(still[i]);
            swing[i] = swing[i].max(off[i]);
        }
    }
    for (i, tip) in tips.iter().enumerate() {
        assert!(
            swing[i] > 2.0,
            "{}: a body roll swings the strand, peak {}px",
            tip.strand,
            swing[i]
        );
        assert!(
            off[i] < 0.05,
            "{}: {}px off the drawing after the body holds",
            tip.strand,
            off[i]
        );
    }
}

/// 30 and 60 fps land on the 240 fps trajectory at the same instants.
#[test]
fn hair_swings_alike_at_any_frame_rate() {
    let model = lan();
    let tips = [
        sample(&model, FRONT_LONG[0], 0.95),
        sample(&model, "Back-Hair-Strand-4", 0.95),
    ];
    let run = |fps: f32| -> Vec<Vec<(f32, Vec2)>> {
        let mut puppet = Puppet::new(&model);
        puppet.reset_motion_responses(&model);
        let mut out = vec![Vec::new(); tips.len()];
        for f in 1..=(2.0 * fps) as usize {
            let t = f as f32 / fps;
            puppet.set_param_value(&ParamId::new("head_roll").unwrap(), 40.0 * t.min(0.5));
            puppet.set_param_value(&ParamId::new("head_yaw").unwrap(), 15.0 * (3.0 * t).sin());
            puppet.tick(&model, 1.0 / fps);
            for (i, p) in points(&model, &puppet, &tips).into_iter().enumerate() {
                out[i].push((t, p));
            }
        }
        out
    };
    let reference = run(240.0);
    for fps in [30.0, 60.0] {
        for (tip, (trace, truth)) in tips.iter().zip(run(fps).iter().zip(&reference)) {
            for (t, at) in trace {
                let k = (t * 240.0).round() as usize - 1;
                let off = at.distance(truth[k].1);
                assert!(
                    off < 0.1,
                    "{} at {fps} fps, t={t:.3}: {off:.3} px off 240 fps",
                    tip.strand
                );
            }
        }
    }
}

/// Hair sleeps under any root transform: responses read model-space slots.
#[test]
fn hair_sleeps_under_a_placed_root() {
    let model = lan();
    let root = catchlight_core::Mat4::from_translation(Vec3::new(120.0, -40.0, 0.0))
        * catchlight_core::Mat4::from_rotation_z(0.37)
        * catchlight_core::Mat4::from_scale(Vec3::new(0.73, 0.73, 1.0));
    for yaw in [0.0, 20.0] {
        let mut puppet = Puppet::new(&model);
        puppet.set_param_value(&ParamId::new("head_yaw").unwrap(), yaw);
        puppet.reset_motion_responses(&model);
        let mut awake = 0;
        for frame in 0..600 {
            let motion = puppet.tick_with_root(&model, root, DT);
            if frame >= 500 && motion.motion_responses {
                awake += 1;
            }
        }
        assert_eq!(awake, 0, "yaw {yaw}: hair still awake under a placed root");
    }
}

/// A held drag on the hair lets it settle.
#[test]
fn a_held_drag_on_the_hair_lets_it_settle() {
    let model = lan();
    let mut puppet = Puppet::new(&model);
    puppet.reset_motion_responses(&model);
    let hair = puppet
        .node_idx(&NodeId::new("front-hair").unwrap())
        .unwrap();
    let at = puppet.get(hair).unwrap().transform;
    assert!(puppet.set_scratch_transform(
        hair,
        catchlight_core::ScratchTransform {
            translation: Some(at.translation + Vec3::new(25.0, 0.0, 0.0)),
            rotation: Some(at.rotation + Vec3::new(0.0, 0.0, 0.2)),
            ..Default::default()
        },
    ));
    let mut awake = 0;
    for frame in 0..900 {
        let motion = puppet.tick(&model, DT);
        if frame >= 800 && motion.motion_responses {
            awake += 1;
        }
    }
    assert_eq!(awake, 0, "the hair never settled under a held drag");
}

#[test]
fn hair_lifts_as_the_head_drops_and_comes_back_to_the_drawing() {
    let model = lan();
    let pitch = ParamId::new("head_pitch").unwrap();
    let samples = [
        sample(&model, FRINGE[0], 0.9),
        sample(&model, FRONT_LONG[0], 0.95),
    ];
    let heights = |puppet: &Puppet| {
        let p = points(&model, puppet, &samples);
        [p[0].y, p[1].y]
    };
    let mut carried = Puppet::new(&model);
    carried.set_motion_responses_enabled(false);
    carried.tick(&model, DT);
    let rest = heights(&carried);
    carried.set_param_value(&pitch, 15.0);
    carried.tick(&model, DT);
    let down = if heights(&carried)[0] < rest[0] {
        15.0
    } else {
        -15.0
    };
    carried.set_param_value(&pitch, 0.0);
    let mut live = Puppet::new(&model);
    live.reset_motion_responses(&model);
    let mut lift = [0.0_f32; 2];
    let mut awake = true;
    for frame in 0..480 {
        let t = (frame as f32 / 12.0).min(1.0);
        let value = down * t * t * (3.0 - 2.0 * t);
        live.set_param_value(&pitch, value);
        carried.set_param_value(&pitch, value);
        awake = live.tick(&model, DT).motion_responses;
        carried.tick(&model, DT);
        let (hair, head) = (heights(&live), heights(&carried));
        for i in 0..2 {
            lift[i] = lift[i].max(hair[i] - head[i]);
        }
    }
    for (i, s) in samples.iter().enumerate() {
        assert!(
            lift[i] > 0.5,
            "{}: lifted {}px over the dropping head",
            s.strand,
            lift[i]
        );
        let settled = (heights(&live)[i] - heights(&carried)[i]).abs();
        assert!(
            settled < 0.05,
            "{}: rests {settled}px off its pose",
            s.strand
        );
    }
    assert!(!awake, "the hair is still moving 8 s after the nod");
}
