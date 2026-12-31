//! The standard clips every first round brings, written once on the
//! standard controls. A move the model cannot play is left out, and the
//! time it would take with it.

use catchlight_editor_protocol::{Camera, CameraKey, ClipLane, ClipMark, StandardClip};
use catchlight_extension_expressions::VISEMES;
use catchlight_extension_humanoid::Blink;

use super::score::{Score, Target, frames, time};
use super::{Cast, Made, RATE, Shot};

/// A spoken line, "Hello, nice to meet you", as visemes, each with its
/// length in seconds; a blank is a pause.
pub const HELLO: [(&str, f32); 15] = [
    ("hh", 0.08),
    ("eh", 0.10),
    ("ll", 0.08),
    ("ow", 0.20),
    ("", 0.25),
    ("dd", 0.07),
    ("ay", 0.16),
    ("ss", 0.10),
    ("dd", 0.06),
    ("uw", 0.10),
    ("pp", 0.08),
    ("iy", 0.12),
    ("dd", 0.06),
    ("iy", 0.07),
    ("uw", 0.22),
];

/// "Thanks for coming today", as [`HELLO`] is.
pub const THANKS: [(&str, f32); 15] = [
    ("th", 0.07),
    ("ae", 0.14),
    ("kk", 0.06),
    ("ss", 0.10),
    ("ff", 0.07),
    ("er", 0.12),
    ("kk", 0.06),
    ("aa", 0.12),
    ("pp", 0.06),
    ("iy", 0.08),
    ("kk", 0.06),
    ("dd", 0.06),
    ("ae", 0.10),
    ("dd", 0.06),
    ("ay", 0.24),
];

/// Seconds a viseme leans in before its sound and out after it.
const COARTICULATION: f32 = 0.06;

/// The motion clip's quick steps, each out to either side and back.
const STEPS: [&str; 3] = ["head_yaw", "body_move_x", "body_roll"];
const STEP: f32 = 0.8;
const HOP: (&str, f32) = ("body_move_y", 1.0);
const NOD: (&str, f32) = ("head_pitch", -0.6);

/// Every pose the motion clip reaches, which its camera must hold.
pub fn motion_poses() -> Vec<Vec<(&'static str, f32)>> {
    STEPS
        .into_iter()
        .flat_map(|control| [(control, STEP), (control, -STEP)])
        .chain([HOP, NOD])
        .map(|pose| vec![pose])
        .collect()
}

const LIFTS: [&str; 2] = ["shoulder_left_lift", "shoulder_right_lift"];
const SHOULDERS: [&str; 2] = ["shoulder_left_swing", "shoulder_right_swing"];
const ELBOWS: [&str; 2] = ["elbow_left_bend", "elbow_right_bend"];
/// The arms posed together: the shoulders at one value and the elbows at
/// another.
const ARMS: [(&str, f32, f32); 3] = [
    ("arms raised", -1.0, -1.0),
    ("arms crossed", 1.0, 1.0),
    ("hands together", 0.0, 1.0),
];
const LEGS: [&[&str]; 4] = [
    &["leg_left_swing"],
    &["leg_right_swing"],
    &["knee_left_bend", "knee_right_bend"],
    &["ankle_left_bend", "ankle_right_bend"],
];

fn arms(shoulder: f32, elbow: f32) -> impl Iterator<Item = (&'static str, f32)> {
    SHOULDERS
        .into_iter()
        .map(move |c| (c, shoulder))
        .chain(ELBOWS.into_iter().map(move |c| (c, elbow)))
}

/// The poses of the body clip that reach farthest from the body, which its
/// camera must hold.
pub fn body_poses() -> Vec<Vec<(&'static str, f32)>> {
    let limbs = LIFTS
        .into_iter()
        .chain(SHOULDERS)
        .chain(ELBOWS)
        .chain(LEGS.into_iter().flatten().copied())
        .flat_map(|control| [vec![(control, 1.0)], vec![(control, -1.0)]]);
    let together = ARMS
        .into_iter()
        .map(|(_, shoulder, elbow)| arms(shoulder, elbow).collect());
    limbs.chain(together).collect()
}

fn c(name: &str) -> Target {
    Target::control(name)
}

fn all(names: &[&str], value: f32) -> Vec<(Target, f32)> {
    names.iter().map(|n| (c(n), value)).collect()
}

/// `controls` together to -1, held, across to +1, held, and back; false
/// when the model moves none of them either way.
fn both_ends(score: &mut Score, controls: &[&str], go: f32, hold: f32) -> bool {
    let low = score.pose(None, &all(controls, -1.0), go, hold);
    let high = score.pose(
        None,
        &all(controls, 1.0),
        if low { go * 1.6 } else { go },
        hold,
    );
    if low || high {
        score.go(&all(controls, 0.0), go);
        score.hold(0.15);
    }
    low || high
}

/// Says `line` from `start` seconds, each viseme peaking mid-sound and
/// leaning into its neighbours; the seconds it ends at.
pub fn say(score: &mut Score, start: f32, line: &[(&str, f32)]) -> f32 {
    let mut sounds = Vec::with_capacity(line.len());
    let mut at = start;
    for &(viseme, length) in line {
        sounds.push((viseme, at, at + length));
        at += length;
    }
    let centre = |i: usize| {
        let (_, a, b): (&str, f32, f32) = sounds[i];
        (a + b) * 0.5
    };
    for (i, &(viseme, a, b)) in sounds.iter().enumerate() {
        if viseme.is_empty() {
            continue;
        }
        let spoken = |j: usize| !sounds[j].0.is_empty();
        let before = match i.checked_sub(1) {
            Some(j) if spoken(j) => centre(j),
            _ => a - COARTICULATION,
        };
        let after = match i + 1 {
            j if j < sounds.len() && spoken(j) => centre(j),
            _ => b + COARTICULATION,
        };
        let target = Target::Viseme(viseme.to_owned());
        score.key(
            &target,
            &[
                (frames(before.max(0.0)), 0.0),
                (frames(centre(i)), 1.0),
                (frames(after), 0.0),
            ],
        );
    }
    at
}

/// The standard clip `which`, made for `cast`; `Err` says why the model
/// calls for none.
pub fn standard(cast: &Cast, which: StandardClip) -> Result<Made, String> {
    let made = |title: &str, note: &str, shot: Shot, score: Score, tail: f32| {
        let (lanes, length, marks) = score.finish(tail);
        Made {
            name: which.name().to_owned(),
            title: title.to_owned(),
            timestep: 1.0 / RATE,
            length,
            lanes,
            camera: cast.camera(shot),
            cell: cast.cell(shot),
            note: Some(note.to_owned()),
            marks,
        }
    };
    let mut s = Score::new(cast);
    match which {
        StandardClip::Rest => Ok(rest(cast)),
        StandardClip::Head => {
            s.hold(0.4);
            let mut any = false;
            for control in ["head_yaw", "head_pitch", "head_roll"] {
                any |= both_ends(&mut s, &[control], 0.5, 0.6);
            }
            for value in [1.0, -1.0] {
                any |= s.pose(
                    Some("corner"),
                    &[(c("head_yaw"), value), (c("head_pitch"), value)],
                    0.6,
                    0.5,
                );
            }
            if !any {
                return Err("the model maps no head control".into());
            }
            s.rest(0.5);
            Ok(made(
                "Head sweep",
                "Turn, nod and tilt to each extreme, then two corners. Watch the neck, the ears \
                 and the far side of the face.",
                Shot::Neck,
                s,
                0.5,
            ))
        }
        StandardClip::Eyes => {
            if eyes(&mut s) {
                Ok(made(
                    "Eyes and brows",
                    "Looking around, blinks, a half blink, winks, wide, squinting, smiling and \
                     sad eyes, then the brows. Watch the lids, the whites and the lashes.",
                    Shot::Face,
                    s,
                    0.4,
                ))
            } else {
                Err("the model maps no eye or brow control".into())
            }
        }
        StandardClip::Visemes => {
            if cast.visemes.is_empty() {
                return Err("the model has no visemes".into());
            }
            s.hold(0.3);
            s.mark("a sentence: hello, nice to meet you");
            let end = say(&mut s, 0.3, &HELLO);
            s.hold(end + 0.5 - s.seconds());
            let standard = VISEMES.iter().copied().filter(|v| cast.has_viseme(v));
            let own = cast
                .visemes
                .iter()
                .map(String::as_str)
                .filter(|v| !VISEMES.contains(v));
            for viseme in standard.chain(own).collect::<Vec<_>>() {
                let target = Target::Viseme(viseme.to_owned());
                s.pose(None, &[(target.clone(), 1.0)], 0.1, 0.35);
                s.go(&[(target, 0.0)], 0.1);
                s.hold(0.05);
            }
            Ok(made(
                "Visemes",
                "A sentence spoken, then each viseme held. Watch the mouth's shape, the teeth \
                 and the face around it.",
                Shot::Face,
                s,
                0.3,
            ))
        }
        StandardClip::Expressions => {
            if cast.expressions.is_empty() {
                return Err("the model has no expressions".into());
            }
            s.hold(0.3);
            for name in &cast.expressions {
                let target = Target::Expression(name.clone());
                s.pose(None, &[(target.clone(), 1.0)], 0.35, 1.0);
                s.go(&[(target, 0.0)], 0.35);
                s.hold(0.25);
            }
            Ok(made(
                "Expressions",
                "Each expression in turn. It should read at a glance and stay on model.",
                Shot::Head,
                s,
                0.3,
            ))
        }
        StandardClip::Body => {
            if body(&mut s) {
                Ok(made(
                    "Body and arms",
                    "Torso, a shrug, arms and legs to each extreme, then arms raised, crossed \
                     and hands together. Watch the shoulders, elbows, sleeves and hands.",
                    Shot::Body,
                    s,
                    0.4,
                ))
            } else {
                Err("the model maps no body, arm or leg control".into())
            }
        }
        StandardClip::Motion => {
            if !cast.responses {
                return Err("the model has no motion responses".into());
            }
            if motion(&mut s) {
                Ok(made(
                    "Hair and clothes in motion",
                    "Quick steps, each left to settle. The hair and clothes should lag, swing \
                     and come to rest without jitter.",
                    Shot::Motion,
                    s,
                    1.0,
                ))
            } else {
                Err("the model maps no head or body control to move it with".into())
            }
        }
        StandardClip::Idle => match &cast.idle {
            Some(clip) => Ok(own_idle(cast, clip)),
            None if idle(&mut s, 10.0) => Ok(made(
                "Idle",
                "Breathing, blinking and glancing at rest. It should look alive without \
                 drifting.",
                Shot::WaistUp,
                s,
                0.0,
            )),
            None => Err("the model has no idle animation and maps no control to idle with".into()),
        },
    }
}

/// The rest pose held, the full body and then the face.
fn rest(cast: &Cast) -> Made {
    let half = frames(1.5);
    let camera = cast.frames.map_or_default(|frames| {
        let (body, face) = (frames.camera(Shot::FullBody), frames.camera(Shot::Face));
        let key = |frame: u32, at: Camera| CameraKey {
            frame,
            center: at.center,
            height: at.height,
        };
        vec![key(0, body), key(half - 1, body), key(half, face)]
    });
    Made {
        name: StandardClip::Rest.name().to_owned(),
        title: "Rest hold".to_owned(),
        timestep: 1.0 / RATE,
        length: 2 * half,
        lanes: Vec::new(),
        camera,
        cell: super::SQUARE,
        note: Some(
            "The rig at its defaults, the full body and then the face. It should look like the \
             drawing."
                .to_owned(),
        ),
        marks: vec![
            ClipMark {
                time: time(half / 2),
                label: "full body at rest".into(),
            },
            ClipMark {
                time: time(half + half / 2),
                label: "face at rest".into(),
            },
        ],
    }
}

fn eyes(s: &mut Score) -> bool {
    const BOTH_OPEN: [&str; 2] = ["eye_left_open", "eye_right_open"];
    s.hold(0.3);
    let mut any = false;
    for (axis, value) in [("x", -1.0), ("x", 1.0), ("y", 1.0), ("y", -1.0)] {
        let both = [
            c(&format!("eye_left_gaze_{axis}")),
            c(&format!("eye_right_gaze_{axis}")),
        ];
        if s.pose(
            Some("looking"),
            &both.clone().map(|t| (t, value)),
            0.25,
            0.5,
        ) {
            any = true;
            s.go(&both.map(|t| (t, 0.0)), 0.2);
        }
    }
    s.hold(0.2);
    for _ in 0..2 {
        if s.blink(s.seconds()) {
            any = true;
            s.mark_at(s.seconds() + 0.1, "blink");
            s.hold(0.6);
        }
    }
    any |= s.pose(Some("half blink"), &all(&BOTH_OPEN, -0.5), 0.15, 0.6);
    any |= s.pose(Some("closed"), &all(&BOTH_OPEN, -1.0), 0.1, 0.5);
    s.go(&all(&BOTH_OPEN, 0.0), 0.15);
    for eye in BOTH_OPEN {
        any |= s.pose(Some("wink"), &[(c(eye), -1.0)], 0.12, 0.5);
        s.go(&[(c(eye), 0.0)], 0.15);
    }
    any |= s.pose(Some("wide"), &all(&BOTH_OPEN, 1.0), 0.2, 0.6);
    s.go(&all(&BOTH_OPEN, 0.0), 0.2);
    let squint = ["eye_left_squint", "eye_right_squint"];
    any |= s.pose(Some("squint"), &all(&squint, 1.0), 0.2, 0.6);
    s.go(&all(&squint, 0.0), 0.2);
    let smile = ["eye_left_smile", "eye_right_smile"];
    for (mark, value) in [("smiling eyes", 1.0), ("sad eyes", -1.0)] {
        if s.pose(Some(mark), &all(&smile, value), 0.2, 0.4) {
            any = true;
            let shut = format!("{mark}, shut");
            s.pose(Some(&shut), &all(&BOTH_OPEN, -1.0), 0.12, 0.5);
            s.go(&all(&BOTH_OPEN, 0.0), 0.2);
            s.go(&all(&smile, 0.0), 0.2);
        }
    }
    for brows in [
        ["brow_left_height", "brow_right_height"],
        ["brow_left_inner_height", "brow_right_inner_height"],
    ] {
        any |= both_ends(s, &brows, 0.3, 0.5);
    }
    s.rest(0.2);
    any
}

fn body(s: &mut Score) -> bool {
    const GO: f32 = 0.4;
    const HOLD: f32 = 0.45;
    s.hold(0.3);
    let mut any = false;
    for torso in ["body_yaw", "body_pitch", "body_roll"] {
        any |= both_ends(s, &[torso], GO, HOLD);
    }
    any |= both_ends(s, &LIFTS, GO, HOLD);
    for (shoulder, elbow) in SHOULDERS.into_iter().zip(ELBOWS) {
        any |= both_ends(s, &[shoulder], GO, HOLD);
        any |= both_ends(s, &[elbow], GO, HOLD);
    }
    any |= both_ends(s, &["wrist_left_bend", "wrist_right_bend"], GO, HOLD);
    for (label, shoulder, elbow) in ARMS {
        let moves: Vec<_> = arms(shoulder, elbow).map(|(n, v)| (c(n), v)).collect();
        if s.pose(Some(label), &moves, 0.5, 0.6) {
            any = true;
            s.go(&all(&[SHOULDERS, ELBOWS].concat(), 0.0), 0.5);
            s.hold(0.15);
        }
    }
    for legs in LEGS {
        any |= both_ends(s, legs, GO, HOLD);
    }
    s.rest(0.3);
    any
}

/// A quick move to `value`, then time to settle, marked as the motion
/// lags and once it has settled.
fn step(s: &mut Score, control: &str, value: f32, quick: f32, settle: f32) -> bool {
    if !s.go(&[(c(control), value)], quick) {
        return false;
    }
    s.hold(0.1);
    s.mark(format!("{control} {value:+} lagging"));
    s.hold(settle - 0.1);
    s.mark(format!("{control} {value:+} settled"));
    true
}

fn motion(s: &mut Score) -> bool {
    const QUICK: f32 = 0.12;
    const SETTLE: f32 = 1.3;
    s.hold(0.5);
    let mut any = false;
    for control in STEPS {
        for value in [STEP, -STEP, 0.0] {
            any |= step(s, control, value, QUICK, SETTLE);
        }
    }
    let (hop, up) = HOP;
    if s.go(&[(c(hop), up)], QUICK) {
        any = true;
        s.go(&[(c(hop), 0.0)], QUICK);
        s.go(&[(c(hop), up)], QUICK);
        s.go(&[(c(hop), 0.0)], QUICK);
        s.hold(0.1);
        s.mark("body_move_y hops lagging");
        s.hold(SETTLE);
        s.mark("body_move_y hops settled");
    }
    let (nod, down) = NOD;
    if s.go(&[(c(nod), down)], QUICK) {
        any = true;
        s.go(&[(c(nod), 0.0)], 0.15);
        s.hold(0.1);
        s.mark("head_pitch nod lagging");
        s.hold(SETTLE);
        s.mark("head_pitch nod settled");
    }
    s.rest(QUICK);
    any
}

/// Breathing, a slow sway, glances and blinks over `seconds` from the
/// cursor, starting and ending at rest so it loops; false when the model
/// plays none of it.
pub fn idle(s: &mut Score, seconds: f32) -> bool {
    let start = s.seconds();
    let mut any = life(s, start, start + seconds);
    for (at, x, y, hold) in [(0.3, 0.5, 0.0, 1.2), (0.64, -0.4, -0.2, 1.0)] {
        let from = start + seconds * at;
        if glance(s, from, from + hold, x, y) {
            any = true;
            s.mark_at(from + hold * 0.5, "glance");
        }
    }
    s.hold(seconds);
    any
}

/// Eyes, and the head a little after them, toward `x`, `y` of a full look from
/// `from` to `to` seconds.
pub fn glance(s: &mut Score, from: f32, to: f32, x: f32, y: f32) -> bool {
    let mut any = false;
    let gaze = [x, y].map(|share| share * s.look());
    for side in ["left", "right"] {
        any |= s.swell(&c(&format!("eye_{side}_gaze_x")), from, to, gaze[0], 0.12);
        if y != 0.0 {
            any |= s.swell(&c(&format!("eye_{side}_gaze_y")), from, to, gaze[1], 0.12);
        }
    }
    any |= s.swell(&c("head_yaw"), from + 0.08, to, x * 0.25, 0.3);
    any
}

/// What keeps a character alive from `from` to `to` seconds: breathing, a
/// slow sway of the body and head, and blinks.
pub fn life(s: &mut Score, from: f32, to: f32) -> bool {
    const BREATH: f32 = 3.4;
    /// From one blink's start to the next one's. Two follow each other
    /// closely, with the eyes open between them.
    const BLINK_GAPS: [f32; 5] = [3.2, Blink::SECONDS + 0.2, 2.9, 3.6, 2.6];
    let mut any = false;
    let mut at = from;
    while at + BREATH <= to + 0.01 {
        any |= s.swell(&c("body_move_y"), at, at + BREATH, 0.35, BREATH * 0.5);
        at += BREATH;
    }
    let length = to - from;
    if length > 2.0 {
        any |= s.swell(&c("body_roll"), from, to, 0.06, length * 0.45);
        any |= s.swell(
            &c("head_roll"),
            from + length * 0.15,
            to,
            0.08,
            length * 0.35,
        );
    }
    let mut blink = from + 1.4;
    for gap in BLINK_GAPS.into_iter().cycle() {
        if blink + Blink::SECONDS + 0.1 >= to {
            break;
        }
        any |= s.blink(blink);
        blink += gap;
    }
    any
}

/// The model's own idle animation as a clip.
fn own_idle(cast: &Cast, clip: &catchlight_extension_animations::Clip) -> Made {
    let lanes: Vec<ClipLane> = crate::official::reshape(&clip.lanes).unwrap_or_default();
    Made {
        name: StandardClip::Idle.name().to_owned(),
        title: "Idle".to_owned(),
        timestep: clip.timestep,
        length: clip.length,
        lanes,
        camera: cast.camera(Shot::WaistUp),
        cell: cast.cell(Shot::WaistUp),
        note: Some("The model's own idle animation, played once.".to_owned()),
        marks: Vec::new(),
    }
}
