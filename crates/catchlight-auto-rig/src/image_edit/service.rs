use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ureq::typestate::WithBody;

use crate::error::{Result, RigError, ServiceFailure};

pub const MAX_REPLY: u64 = 1 << 27;
const MAX_MESSAGE: usize = 500;
const KEY_PART: usize = 4;
const CONNECT: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(600);

pub fn failed(message: impl fmt::Display) -> RigError {
    RigError::Expression(format!("the image edit failed: {message}"))
}

pub fn refused(failure: ServiceFailure, said: impl fmt::Display) -> RigError {
    RigError::Service {
        failure,
        said: said.to_string(),
    }
}

/// What an HTTP status says about a refusal, before the reply is read.
pub const fn failure_of(status: u16) -> ServiceFailure {
    match status {
        401 => ServiceFailure::Key,
        402 => ServiceFailure::Credit,
        408 | 429 | 500..=599 => ServiceFailure::Busy,
        _ => ServiceFailure::Other,
    }
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(CONNECT))
        .timeout_recv_response(Some(WAIT))
        .timeout_recv_body(Some(WAIT))
        .build()
        .into()
}

/// The key from `var`, else the saved one; blank values count as absent.
pub fn key(
    var: impl Fn(&str) -> Option<String>,
    name: &str,
    saved: Option<String>,
) -> Option<String> {
    let trimmed = |value: String| {
        let value = value.trim().to_owned();
        (!value.is_empty()).then_some(value)
    };
    var(name)
        .and_then(trimmed)
        .or_else(|| saved.and_then(trimmed))
}

/// `kinds` are the key's public prefixes, which are not secret.
pub fn quoted_in(key: &str, kinds: &[&str], message: &str) -> bool {
    let secret = kinds.iter().find_map(|kind| key.strip_prefix(kind));
    let key = secret.unwrap_or(key).as_bytes();
    let part = KEY_PART.min(key.len());
    let mut parts = message.as_bytes().windows(part);
    parts.any(|part| key.windows(part.len()).any(|of_key| of_key == part))
}

pub fn told(message: &str, key: &str, kinds: &[&str]) -> String {
    if quoted_in(key, kinds, message) {
        "the reason quotes the API key".to_owned()
    } else {
        message.chars().take(MAX_MESSAGE).collect()
    }
}

/// `base` names the variable that overrides the service address; `limit` is
/// the most bytes a reply may have.
pub fn send(
    request: ureq::RequestBuilder<WithBody>,
    body: &[u8],
    base: &str,
    limit: u64,
) -> Result<(u16, Vec<u8>)> {
    let unsent = |error: ureq::Error| match error {
        ureq::Error::BadUri(_) | ureq::Error::Http(_) => {
            failed(format_args!("{base} or the API key is not usable"))
        }
        ureq::Error::Timeout(_) | ureq::Error::BodyStalled => refused(ServiceFailure::Busy, error),
        ureq::Error::Io(ref io) if io.kind() == std::io::ErrorKind::TimedOut => {
            refused(ServiceFailure::Busy, error)
        }
        error => refused(ServiceFailure::Other, error),
    };
    let mut response = request.send(body).map_err(unsent)?;
    let status = response.status().as_u16();
    let reply = response.body_mut().with_config().limit(limit);
    let reply = reply.read_to_vec().map_err(|error| {
        if !(200..300).contains(&status) {
            return unsent(error);
        }
        let failure = match unsent(error) {
            RigError::Service { failure, .. } => failure,
            _ => ServiceFailure::Other,
        };
        refused(
            failure,
            "the reply could not be read in full, so nothing of it could be kept, though the \
             service may have charged for it",
        )
    })?;
    Ok((status, reply))
}

/// A reply's image as its bytes; one that is not base64 stays its text, so
/// the reply is kept as it came.
pub fn image(base64: String) -> Vec<u8> {
    STANDARD
        .decode(&base64)
        .unwrap_or_else(|_| base64.into_bytes())
}

/// Why a reply the service accepted holds no image.
pub const NO_PICTURE: &str = "the image edit returned no picture";
pub const NOT_AN_EDIT: &str = "the reply is not an image edit";

#[cfg(test)]
pub mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    pub fn serve(status: &'static str, reply: String) -> (String, JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let (mut seen, mut chunk) = (Vec::new(), [0; 4096]);
            loop {
                let read = stream.read(&mut chunk).unwrap();
                assert!(read > 0);
                seen.extend_from_slice(&chunk[..read]);
                let Some(head) = find(&seen, b"\r\n\r\n") else {
                    continue;
                };
                let text = String::from_utf8_lossy(&seen[..head]).to_lowercase();
                let (_, length) = text.split_once("content-length: ").unwrap();
                let length: usize = length.lines().next().unwrap().parse().unwrap();
                if seen.len() >= head + 4 + length {
                    break;
                }
            }
            let length = reply.len();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{reply}"
            )
            .unwrap();
            seen
        });
        (address, server)
    }

    pub fn find(data: &[u8], part: &[u8]) -> Option<usize> {
        data.windows(part.len()).position(|window| window == part)
    }
}
