//! Face tracking sent from a phone: the datagrams of iFacialMocap and of
//! `VTube Studio`'s iPhone app, which both carry `ARKit`'s blend shapes and the
//! head's turn. Sockets are the caller's; these only read and write bytes.

use catchlight_extension_humanoid::{ARKIT_BLEND_SHAPES, ControlValues};
use serde::Deserialize;

use crate::controls::{HeadTurn, performer_controls};

/// The port iFacialMocap listens on, and sends to on the receiver.
pub const IFACIALMOCAP_PORT: u16 = 49983;
/// Asks iFacialMocap to stream to the sender, with `&` between each blend
/// shape and its value. Apps older than 1.1.8 ignore the version and use `-`.
pub const IFACIALMOCAP_REQUEST: &[u8] =
    b"iFacialMocap_sahuasouryya9218sauhuiayeta91555dy3719|sendDataVersion=v2";
/// The port `VTube Studio`'s iPhone app takes requests on.
pub const VTUBE_STUDIO_PORT: u16 = 21412;

/// A datagram that is not a phone's face tracking.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a malformed tracking datagram: {0}")]
pub struct Malformed(String);

fn malformed(why: impl Into<String>) -> Malformed {
    Malformed(why.into())
}

/// One frame of a phone's face tracking. Left and right are the face's own.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneFace {
    /// Coefficients 0..1 in the order of [`ARKIT_BLEND_SHAPES`]; 0 for a
    /// shape the datagram lacks.
    pub blend_shapes: [f32; ARKIT_BLEND_SHAPES.len()],
    pub head: Option<HeadTurn>,
}

impl PhoneFace {
    const fn new() -> Self {
        Self {
            blend_shapes: [0.0; ARKIT_BLEND_SHAPES.len()],
            head: None,
        }
    }

    /// The coefficient of the blend shape with this `ARKit` name; 0 for any
    /// other name.
    #[must_use]
    pub fn blend_shape(&self, name: &str) -> f32 {
        ARKIT_BLEND_SHAPES
            .iter()
            .position(|&shape| shape == name)
            .map_or(0.0, |i| self.blend_shapes[i])
    }

    /// The controls this face holds, by [`performer_controls`].
    #[must_use]
    pub fn controls(&self, mirrored: bool) -> ControlValues {
        performer_controls(|name| self.blend_shape(name), self.head, mirrored)
    }

    const fn set(&mut self, shape: usize, value: f32) {
        self.blend_shapes[shape] = value.clamp(0.0, 1.0);
    }
}

/// The index in [`ARKIT_BLEND_SHAPES`] of the shape a sender calls `name`,
/// which may be `ARKit`'s own name, capitalised (`EyeBlinkLeft`), or sided by
/// `_L` and `_R` (`eyeBlink_L`).
fn shape(name: &str) -> Option<usize> {
    let (stem, side) = if let Some(stem) = name.strip_suffix("_L") {
        (stem, "Left")
    } else if let Some(stem) = name.strip_suffix("_R") {
        (stem, "Right")
    } else {
        (name, "")
    };
    let mut chars = stem.chars();
    let first = chars.next()?.to_ascii_lowercase();
    ARKIT_BLEND_SHAPES.iter().position(|shape| {
        let mut shape_chars = shape.chars();
        shape_chars.next() == Some(first)
            && shape_chars.as_str().strip_suffix(side) == Some(chars.as_str())
    })
}

/// The head turn iFacialMocap sends as Euler angles x, y, z in degrees.
///
/// The axes and signs are not documented. These follow a receiver whose
/// author checked them against a phone: turning left lowers y, looking up
/// lowers x, and tilting toward the left shoulder lowers z.
fn ifacialmocap_head(x: f32, y: f32, z: f32) -> HeadTurn {
    HeadTurn {
        yaw: -y.to_radians(),
        pitch: -x.to_radians(),
        roll: -z.to_radians(),
    }
}

/// The head turn `VTube Studio`'s iPhone app sends as `Rotation` x, y, z in
/// degrees: its face angles, x a turn and y a nod.
///
/// The axes and signs are not documented. Yaw and pitch follow a receiver
/// whose author checked them against a phone: turning left lowers x and
/// looking up lowers y. Roll follows the developer's sample receiver, which
/// draws a tilt toward the left shoulder as positive z.
fn vtube_studio_head(x: f32, y: f32, z: f32) -> HeadTurn {
    HeadTurn {
        yaw: -x.to_radians(),
        pitch: -y.to_radians(),
        roll: z.to_radians(),
    }
}

fn numbers<const N: usize>(text: &str) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    let mut parts = text.split(',');
    for slot in &mut out {
        *slot = parts
            .next()?
            .trim()
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite())?;
    }
    parts.next().is_none().then_some(out)
}

/// Reads one iFacialMocap datagram: `name&value` or `name-value` fields
/// split by `|`, values 0..100, then `=head#` with three angles and three
/// position coordinates, and each eye's angles. Fields that name no blend
/// shape are skipped.
pub fn read_ifacialmocap(datagram: &[u8]) -> Result<PhoneFace, Malformed> {
    let text = std::str::from_utf8(datagram).map_err(|_| malformed("not text"))?;
    let mut face = PhoneFace::new();
    let mut shapes = 0;
    for field in text.split('|').map(str::trim).filter(|f| !f.is_empty()) {
        if let Some((name, values)) = field.split_once('#') {
            if name.trim_start_matches('=') == "head" {
                let [x, y, z, ..] = numbers::<6>(values)
                    .ok_or_else(|| malformed(format!("head field {field:?}")))?;
                face.head = Some(ifacialmocap_head(x, y, z));
            }
            continue;
        }
        let Some((name, value)) = field.split_once('&').or_else(|| field.split_once('-')) else {
            continue;
        };
        let Some(i) = shape(name) else {
            continue;
        };
        let value: f32 = value
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite())
            .ok_or_else(|| malformed(format!("value in {field:?}")))?;
        face.set(i, value / 100.0);
        shapes += 1;
    }
    if shapes == 0 && face.head.is_none() {
        return Err(malformed("no blend shape or head"));
    }
    Ok(face)
}

/// Asks `VTube Studio`'s iPhone app to stream to `port` on the sender for
/// `seconds`, 0.5 to 10; a receiver repeats it before they run out.
#[must_use]
pub fn vtube_studio_request(port: u16, seconds: f32) -> Vec<u8> {
    let seconds = seconds.clamp(0.5, 10.0);
    format!(
        r#"{{"messageType":"iOSTrackingDataRequest","time":{seconds},"sentBy":"Catchlight Stage","ports":[{port}]}}"#
    )
    .into_bytes()
}

#[derive(Deserialize)]
struct Xyz {
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Deserialize)]
struct Shape {
    k: String,
    v: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VtubeStudioFrame {
    face_found: bool,
    rotation: Xyz,
    blend_shapes: Vec<Shape>,
}

/// Reads one datagram of `VTube Studio`'s iPhone app: JSON with `FaceFound`,
/// a `Rotation` and `BlendShapes` as `{k, v}` pairs, values 0..1. `None`
/// when the phone sees no face.
pub fn read_vtube_studio(datagram: &[u8]) -> Result<Option<PhoneFace>, Malformed> {
    let frame: VtubeStudioFrame =
        serde_json::from_slice(datagram).map_err(|e| malformed(e.to_string()))?;
    if !frame.face_found {
        return Ok(None);
    }
    let mut face = PhoneFace::new();
    for Shape { k, v } in &frame.blend_shapes {
        if let Some(i) = shape(k)
            && v.is_finite()
        {
            face.set(i, *v);
        }
    }
    let Xyz { x, y, z } = frame.rotation;
    if [x, y, z].iter().all(|v| v.is_finite()) {
        face.head = Some(vtube_studio_head(x, y, z));
    }
    Ok(Some(face))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FULL_HEAD_TURN;

    /// A frame as iFacialMocap's developer page shows one, in the v2 form:
    /// the performer's left eye half closed, jaw a little open, head turned
    /// to their left and down.
    const IFACIALMOCAP: &str = "mouthSmile_R&20|eyeLookOut_L&0|mouthUpperUp_L&11|eyeWide_R&0|\
        mouthClose&8|mouthPucker&4|mouthRollLower&9|eyeBlink_R&7|eyeLookDown_L&1|\
        cheekSquint_R&11|eyeBlink_L&50|tongueOut&0|jawRight&0|eyeLookIn_R&9|cheekSquint_L&11|\
        mouthDimple_L&10|mouthPress_L&4|eyeSquint_L&11|mouthRight&0|mouthShrugLower&0|\
        eyeLookUp_R&0|eyeLookOut_R&0|mouthPress_R&5|cheekPuff&2|jawForward&1|\
        mouthLowerDown_L&9|mouthFrown_L&6|mouthShrugUpper&26|browOuterUp_L&4|browInnerUp&20|\
        mouthDimple_R&10|browDown_R&0|mouthUpperUp_R&10|mouthRollUpper&8|mouthFunnel&12|\
        mouthStretch_R&21|mouthFrown_R&13|eyeLookDown_R&17|jawOpen&38|jawLeft&0|browDown_L&0|\
        mouthSmile_L&20|noseSneer_R&18|mouthLowerDown_R&8|noseSneer_L&21|eyeWide_L&0|\
        mouthStretch_L&21|browOuterUp_R&4|eyeLookIn_L&4|eyeSquint_R&11|eyeLookUp_L&0|\
        mouthLeft&0|=head#15.0,-10.0,0.0,-0.030653415,-0.10287084,-0.6584072|\
        rightEye#6.0297494,2.4403017,0.25649446|leftEye#6.034903,-1.6660284,-0.17520553|";

    fn close(got: Option<f32>, wanted: f32) -> bool {
        got.is_some_and(|got| (got - wanted).abs() < 1e-4)
    }

    #[test]
    fn an_ifacialmocap_frame_reads_as_shapes_and_a_head_turn() {
        let face = read_ifacialmocap(IFACIALMOCAP.as_bytes()).unwrap();
        assert!((face.blend_shape("eyeBlinkLeft") - 0.5).abs() < 1e-6);
        assert!((face.blend_shape("jawOpen") - 0.38).abs() < 1e-6);
        assert!((face.blend_shape("mouthSmileRight") - 0.2).abs() < 1e-6);

        let controls = face.controls(false);
        assert!(close(controls.get("eye_left_open"), -0.5));
        assert!(close(controls.get("mouth_open"), 0.30));
        let ten_degrees = 10f32.to_radians() / FULL_HEAD_TURN;
        assert!(close(controls.get("head_yaw"), ten_degrees));
        assert!(close(controls.get("head_pitch"), -1.5 * ten_degrees));
        assert!(close(controls.get("head_roll"), 0.0));
    }

    #[test]
    fn the_older_ifacialmocap_form_reads_the_same() {
        let older = IFACIALMOCAP.replace('&', "-");
        assert_eq!(
            read_ifacialmocap(older.as_bytes()).unwrap(),
            read_ifacialmocap(IFACIALMOCAP.as_bytes()).unwrap()
        );
    }

    #[test]
    fn a_vtube_studio_frame_reads_as_shapes_and_a_head_turn() {
        let datagram = br#"{"Timestamp":1764320000123,"Hotkey":-1,"FaceFound":true,
            "Rotation":{"x":-10.0,"y":5.0,"z":3.0},"Position":{"x":0.4,"y":-1.2,"z":-2.0},
            "EyeLeft":{"x":2.0,"y":-1.0,"z":0.0},"EyeRight":{"x":2.0,"y":1.0,"z":0.0},
            "BlendShapes":[{"k":"EyeBlinkLeft","v":0.0},{"k":"EyeBlinkRight","v":0.9},
            {"k":"JawOpen","v":0.6},{"k":"MouthClose","v":0.1},
            {"k":"MouthSmileLeft","v":0.4},{"k":"MouthSmileRight","v":0.6}]}"#;
        let face = read_vtube_studio(datagram).unwrap().unwrap();
        let controls = face.controls(false);
        assert!(close(controls.get("eye_right_open"), -0.9));
        assert!(close(controls.get("eye_left_open"), 0.0));
        assert!(close(controls.get("mouth_open"), 0.5));
        assert!(close(controls.get("mouth_smile"), 0.5));
        let degree = 1f32.to_radians() / FULL_HEAD_TURN;
        assert!(close(controls.get("head_yaw"), 10.0 * degree));
        assert!(close(controls.get("head_pitch"), -5.0 * degree));
        assert!(close(controls.get("head_roll"), 3.0 * degree));

        let reflection = face.controls(true);
        assert!(close(reflection.get("eye_left_open"), -0.9));
        assert!(close(reflection.get("head_yaw"), -10.0 * degree));
    }

    #[test]
    fn a_vtube_studio_frame_without_a_face_holds_none() {
        let datagram = br#"{"Timestamp":1,"Hotkey":-1,"FaceFound":false,
            "Rotation":{"x":0.0,"y":0.0,"z":0.0},"Position":{"x":0.0,"y":0.0,"z":0.0},
            "EyeLeft":{"x":0.0,"y":0.0,"z":0.0},"EyeRight":{"x":0.0,"y":0.0,"z":0.0},
            "BlendShapes":[]}"#;
        assert_eq!(read_vtube_studio(datagram), Ok(None));
    }

    #[test]
    fn malformed_datagrams_are_refused() {
        for datagram in [
            &b""[..],
            b"\xff\xfe",
            b"hello",
            b"eyeBlink_L&lots|",
            b"eyeBlink_L&50|=head#1,2|",
            b"=head#1,2,3,4,5,six|",
            IFACIALMOCAP_REQUEST,
        ] {
            assert!(read_ifacialmocap(datagram).is_err(), "{datagram:?}");
        }
        for datagram in [
            &b""[..],
            b"{}",
            b"[1,2,3]",
            br#"{"FaceFound":true,"Rotation":{"x":1},"BlendShapes":[]}"#,
            br#"{"FaceFound":"yes","Rotation":{"x":0,"y":0,"z":0},"BlendShapes":[]}"#,
            IFACIALMOCAP.as_bytes(),
        ] {
            assert!(read_vtube_studio(datagram).is_err(), "{datagram:?}");
        }
    }
}
