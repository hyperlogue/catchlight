//! The face landmark network's weights: fetched once, then kept per user.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use catchlight_auto_rig::RigError;
use catchlight_auto_rig::face_landmarks::FaceLandmarker;
use sha2::{Digest as _, Sha256};

use crate::atomic;
use crate::state_dir::user_state_dir;

/// Names a local copy of the weights, which is then neither fetched nor kept.
pub const LOCAL_FACE_WEIGHTS: &str = "CATCHLIGHT_HRNETV2";

/// hysts' anime-face-detector `HRNetV2` checkpoint (MIT), at a fixed revision.
const SOURCE: &str = "https://huggingface.co/hysts/anime-face-detector-hrnetv2/resolve/\
                      9b3435248b26aeb82e2a8578fe9d86d5d57158af/model.safetensors";
const SHA256: [u8; 32] = [
    0xe7, 0x12, 0x71, 0x37, 0x64, 0x06, 0xa7, 0x43, 0xc0, 0x15, 0x28, 0xa0, 0x46, 0x06, 0x37, 0xfc,
    0xc0, 0x6e, 0x72, 0xae, 0xee, 0xa5, 0x83, 0xf8, 0x50, 0x07, 0xcc, 0x72, 0xdc, 0x8b, 0x7a, 0x4a,
];
const FILE: &str = "hrnetv2-anime-face.safetensors";
const MAX_REPLY: u64 = 1 << 27;
const CONNECT: Duration = Duration::from_secs(10);
const WAIT: Duration = Duration::from_secs(600);

fn named(path: &Path, error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{}: {error}", path.display()))
}

fn fetch(source: &str) -> io::Result<Vec<u8>> {
    let config = ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_recv_response(Some(WAIT))
        .timeout_recv_body(Some(WAIT));
    let agent: ureq::Agent = config.build().into();
    let failed = |error: ureq::Error| {
        io::Error::other(format!(
            "fetching the face landmark weights failed: {error}"
        ))
    };
    let mut response = agent.get(source).call().map_err(failed)?;
    let body = response.body_mut().with_config().limit(MAX_REPLY);
    body.read_to_vec().map_err(failed)
}

/// The weights: `local` if given, else the copy kept at `kept`, fetched from
/// `source` first when it is missing or is not the file `sha256` names.
fn weights(
    local: Option<&Path>,
    kept: Option<&Path>,
    source: &str,
    sha256: &[u8; 32],
    fetching: impl FnOnce(&str),
) -> io::Result<Vec<u8>> {
    if let Some(local) = local {
        return std::fs::read(local).map_err(|error| named(local, error));
    }
    let kept = kept.ok_or_else(|| {
        let reason = "no per-user directory to keep the face landmark weights in";
        io::Error::other(format!("{reason}; set {LOCAL_FACE_WEIGHTS} to a copy"))
    })?;
    let expected = |bytes: &[u8]| Sha256::digest(bytes)[..] == sha256[..];
    match std::fs::read(kept) {
        Ok(bytes) if expected(&bytes) => return Ok(bytes),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(named(kept, error)),
    }
    fetching(source);
    let bytes = fetch(source)?;
    if !expected(&bytes) {
        return Err(io::Error::other(
            "the fetched face landmark weights are not the expected file",
        ));
    }
    if let Some(dir) = kept.parent() {
        std::fs::create_dir_all(dir).map_err(|error| named(dir, error))?;
    }
    atomic::write(kept, &bytes).map_err(|error| named(kept, error))?;
    Ok(bytes)
}

fn kept_path() -> Option<PathBuf> {
    Some(
        user_state_dir(|name| std::env::var_os(name))?
            .join("models")
            .join(FILE),
    )
}

/// The face landmarker a head graph is read with. Its weights come from
/// [`LOCAL_FACE_WEIGHTS`] when that is set, else from this user's kept copy,
/// which is fetched first, after `fetching` is told from where, when there
/// is none.
pub fn face_landmarker(fetching: impl FnOnce(&str)) -> Result<FaceLandmarker, RigError> {
    let local = std::env::var_os(LOCAL_FACE_WEIGHTS)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let kept = kept_path();
    let bytes = weights(local.as_deref(), kept.as_deref(), SOURCE, &SHA256, fetching)?;
    FaceLandmarker::from_safetensors(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    fn serve(body: &'static [u8]) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!(
            "http://{}/model.safetensors",
            listener.local_addr().unwrap()
        );
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            while !seen.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                assert_eq!(stream.read(&mut byte).unwrap(), 1);
                seen.push(byte[0]);
            }
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        (address, server)
    }

    fn dir(name: &str) -> PathBuf {
        let name = format!("catchlight-face-weights-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn digest(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes)[..].try_into().unwrap()
    }

    #[test]
    fn weights_are_fetched_once_and_then_kept() {
        const BODY: &[u8] = b"not really weights";
        let dir = dir("kept");
        let kept = dir.join("models").join(FILE);
        let (address, server) = serve(BODY);
        let mut told = Vec::new();
        let tell = |source: &str| told.push(source.to_owned());
        let fetched = weights(None, Some(&kept), &address, &digest(BODY), tell).unwrap();
        server.join().unwrap();
        assert_eq!(
            (fetched.as_slice(), told.as_slice()),
            (BODY, &[address][..])
        );
        let unreachable = "http://127.0.0.1:9/model.safetensors";
        let never = |_: &str| panic!("the kept copy is fetched again");
        let again = weights(None, Some(&kept), unreachable, &digest(BODY), never).unwrap();
        assert_eq!(again, BODY);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_file_than_expected_is_refused_and_not_kept() {
        let dir = dir("refused");
        let kept = dir.join(FILE);
        let (address, server) = serve(b"something else");
        let error = weights(None, Some(&kept), &address, &digest(b"weights"), |_| {}).unwrap_err();
        server.join().unwrap();
        assert!(
            error.to_string().contains("not the expected file"),
            "{error}"
        );
        assert!(!kept.exists());
    }

    #[test]
    fn a_local_copy_is_read_without_fetching() {
        let dir = dir("local");
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("mine.safetensors");
        std::fs::write(&local, b"mine").unwrap();
        let never = |_: &str| panic!("a local copy is fetched");
        let read = weights(Some(&local), None, "http://127.0.0.1:9/", &[0; 32], never).unwrap();
        assert_eq!(read, b"mine");
        let missing = weights(None, None, "http://127.0.0.1:9/", &[0; 32], |_| {}).unwrap_err();
        assert!(
            missing.to_string().contains(LOCAL_FACE_WEIGHTS),
            "{missing}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
