#![expect(
    clippy::unwrap_used,
    reason = "the fake phone and its helpers abort a test that goes wrong"
)]

//! Tracking from an app on a phone, played by a fake phone on the loopback.

use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use catchlight_stage::phone::{Phone, PhoneApp};
use catchlight_stage::show::SharedInputs;
use catchlight_stage::tracking::{Status, Tracking};

const IFACIALMOCAP: &[u8] = b"eyeBlink_L&100|eyeBlink_R&0|jawOpen&60|mouthClose&0|\
    =head#0.0,-12.0,0.0,0.01,-0.02,-0.4|rightEye#0,0,0|leftEye#0,0,0|";
const VTUBE_STUDIO: &[u8] = br#"{"Timestamp":1764320000123,"Hotkey":-1,"FaceFound":true,
    "Rotation":{"x":-12.0,"y":0.0,"z":0.0},"Position":{"x":0.0,"y":0.0,"z":0.0},
    "EyeLeft":{"x":0.0,"y":0.0,"z":0.0},"EyeRight":{"x":0.0,"y":0.0,"z":0.0},
    "BlendShapes":[{"k":"EyeBlinkLeft","v":1.0},{"k":"EyeBlinkRight","v":0.0},
    {"k":"JawOpen","v":0.6},{"k":"MouthClose","v":0.0}]}"#;

/// A phone on the loopback that, once asked, streams `frame` to where it was
/// asked to until `streaming` is cleared.
struct FakePhone {
    address: SocketAddr,
    streaming: Arc<AtomicBool>,
    thread: Option<JoinHandle<Vec<u8>>>,
}

impl FakePhone {
    fn start(app: PhoneApp, frame: &'static [u8]) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let address = socket.local_addr().unwrap();
        let streaming = Arc::new(AtomicBool::new(true));
        let still = Arc::clone(&streaming);
        let thread = std::thread::spawn(move || {
            let mut request = vec![0; 2048];
            let (size, from) = socket.recv_from(&mut request).unwrap();
            request.truncate(size);
            let to = match app {
                PhoneApp::IFacialMocap => from,
                PhoneApp::VtubeStudio => {
                    let asked: serde_json::Value = serde_json::from_slice(&request).unwrap();
                    assert_eq!(asked["messageType"], "iOSTrackingDataRequest");
                    let port = asked["ports"][0].as_u64().unwrap();
                    SocketAddr::new(from.ip(), u16::try_from(port).unwrap())
                }
            };
            while still.load(Ordering::Relaxed) {
                socket.send_to(frame, to).ok();
                std::thread::sleep(Duration::from_millis(16));
            }
            request
        });
        Self {
            address,
            streaming,
            thread: Some(thread),
        }
    }

    /// Goes silent, returning the request it was sent.
    fn silence(&mut self) -> Vec<u8> {
        self.streaming.store(false, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for FakePhone {
    fn drop(&mut self) {
        self.streaming.store(false, Ordering::Relaxed);
    }
}

fn wait_until(wanted: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !wanted() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn control(inputs: &SharedInputs, name: &str) -> Option<f32> {
    inputs.lock().unwrap().controls.get(name)
}

/// Tracks from a fake phone running `app`: the puppet takes the phone's
/// face, fades to rest when the phone falls silent, and is cleared when
/// tracking stops. Returns the request the phone was sent.
fn track_from(app: PhoneApp, frame: &'static [u8]) -> Vec<u8> {
    let mut phone = FakePhone::start(app, frame);
    let inputs = SharedInputs::default();
    let address = phone.address;
    let tracking = Tracking::follow(
        move || Phone::between(app, address, "127.0.0.1:0".parse().unwrap()),
        SharedInputs::clone(&inputs),
        false,
    );

    assert!(wait_until(|| tracking.status() == Status::Tracking));
    assert_eq!(control(&inputs, "eye_left_open"), Some(-1.0));
    assert_eq!(control(&inputs, "eye_right_open"), Some(0.0));
    // The head is smoothed toward its turn to the performer's left.
    assert!(wait_until(
        || control(&inputs, "head_yaw").is_some_and(|yaw| yaw > 0.3)
    ));

    tracking.set_mirrored(true);
    assert!(wait_until(
        || control(&inputs, "eye_right_open") == Some(-1.0)
    ));

    let request = phone.silence();
    assert!(wait_until(|| tracking.status() == Status::NoFace));
    assert!(wait_until(|| inputs.lock().unwrap().controls.is_empty()));

    drop(tracking);
    request
}

#[test]
fn ifacialmocap_on_a_phone_poses_the_show() {
    let request = track_from(PhoneApp::IFacialMocap, IFACIALMOCAP);
    assert!(request.starts_with(b"iFacialMocap_"));
}

#[test]
fn vtube_studio_on_a_phone_poses_the_show() {
    track_from(PhoneApp::VtubeStudio, VTUBE_STUDIO);
}

#[test]
fn stopping_clears_what_the_phone_posed() {
    let phone = FakePhone::start(PhoneApp::VtubeStudio, VTUBE_STUDIO);
    let inputs = SharedInputs::default();
    let address = phone.address;
    let tracking = Tracking::follow(
        move || {
            Phone::between(
                PhoneApp::VtubeStudio,
                address,
                "127.0.0.1:0".parse().unwrap(),
            )
        },
        SharedInputs::clone(&inputs),
        false,
    );
    assert!(wait_until(|| tracking.status() == Status::Tracking));
    drop(tracking);
    assert!(wait_until(|| inputs.lock().unwrap().controls.is_empty()));
}

#[test]
fn a_port_in_use_fails_with_its_reason() {
    let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
    let local = taken.local_addr().unwrap();
    let tracking = Tracking::follow(
        move || Phone::between(PhoneApp::IFacialMocap, local, local),
        SharedInputs::default(),
        false,
    );
    assert!(wait_until(|| matches!(
        tracking.status(),
        Status::Failed(_)
    )));
}
