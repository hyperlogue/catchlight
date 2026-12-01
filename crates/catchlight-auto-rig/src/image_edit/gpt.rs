use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;

use super::ImageEditor;
use crate::error::{Result, RigError};
use crate::expressions::{decode, small_enough};
use crate::grid::Rgb8;
use crate::ops::pil;

const SERVICE: &str = "https://api.openai.com/v1";
const MAX_REPLY: u64 = 1 << 27;
const MAX_MESSAGE: usize = 500;
const KEY_PART: usize = 4;
/// Not secret, and found in ordinary words such as "project".
const KEY_KINDS: [&str; 4] = ["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-"];
const CONNECT: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(600);
const ACCOUNT: [(&str, &str); 2] = [
    ("OpenAI-Organization", "OPENAI_ORG_ID"),
    ("OpenAI-Project", "OPENAI_PROJECT_ID"),
];

pub struct GptEditor {
    model: String,
    url: String,
    key: String,
    account: Vec<(&'static str, String)>,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
struct Reply {
    data: Option<Vec<Picture>>,
}

#[derive(Deserialize)]
struct Picture {
    b64_json: Option<String>,
}

impl fmt::Debug for GptEditor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GptEditor")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

fn failed(message: impl fmt::Display) -> RigError {
    RigError::Expression(format!("the image edit failed: {message}"))
}

fn unsent(error: &ureq::Error) -> RigError {
    match error {
        ureq::Error::BadUri(_) | ureq::Error::Http(_) => {
            failed("OPENAI_BASE_URL or the API key is not usable")
        }
        error => failed(error),
    }
}

impl GptEditor {
    /// `OPENAI_API_KEY` wins over `saved_key`.
    pub fn new(model: impl Into<String>, saved_key: Option<String>) -> Result<Self> {
        let var = |name: &str| std::env::var(name).ok();
        Self::from_vars(model.into(), saved_key, var)
    }

    fn from_vars(
        model: String,
        saved_key: Option<String>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let trimmed = |value: String| {
            let value = value.trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let var = |name: &str| var(name).and_then(trimmed);
        let key = var("OPENAI_API_KEY").or_else(|| saved_key.and_then(trimmed));
        let key = key.ok_or_else(|| {
            RigError::Expression("save an OpenAI API key or set OPENAI_API_KEY first".to_owned())
        })?;
        let service = var("OPENAI_BASE_URL").unwrap_or_else(|| SERVICE.to_owned());
        let account = ACCOUNT.into_iter();
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(WAIT))
            .timeout_recv_body(Some(WAIT))
            .build();
        Ok(Self {
            model,
            url: format!("{}/images/edits", service.trim_end_matches('/')),
            key,
            account: account
                .filter_map(|(header, name)| Some((header, var(name)?)))
                .collect(),
            agent: config.into(),
        })
    }

    fn refused(&self, status: u16, reply: &[u8]) -> RigError {
        if status == 401 {
            return failed("OpenAI did not accept the API key");
        }
        let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
        let message = reply["error"]["message"]
            .as_str()
            .unwrap_or("no reason given");
        let message: String = if self.quoted_in(message) {
            "the reason quotes the API key".to_owned()
        } else {
            message.chars().take(MAX_MESSAGE).collect()
        };
        failed(format_args!("{message} (status {status})"))
    }

    fn quoted_in(&self, message: &str) -> bool {
        let mut kinds = KEY_KINDS.iter();
        let secret = kinds.find_map(|kind| self.key.strip_prefix(kind));
        let key = secret.unwrap_or(&self.key).as_bytes();
        let part = KEY_PART.min(key.len());
        let mut parts = message.as_bytes().windows(part);
        parts.any(|part| key.windows(part.len()).any(|of_key| of_key == part))
    }
}

fn form(fields: &[(&str, &str)], png: &[u8]) -> (String, Vec<u8>) {
    let mut boundary = "catchlight-auto-rig".to_owned();
    while png
        .windows(boundary.len())
        .any(|part| part == boundary.as_bytes())
        || fields.iter().any(|(_, value)| value.contains(&boundary))
    {
        boundary.push('0');
    }
    let mut body = Vec::with_capacity(png.len() + 4096);
    for (name, value) in fields {
        let part = format!(
            "--{boundary}\r\n\
             Content-Disposition: form-data; name=\"{name}\"\r\n\r\n\
             {value}\r\n"
        );
        body.extend_from_slice(part.as_bytes());
    }
    let image = format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"image[]\"; filename=\"reference.png\"\r\n\
         Content-Type: image/png\r\n\r\n"
    );
    body.extend_from_slice(image.as_bytes());
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

impl ImageEditor for GptEditor {
    fn edit(
        &self,
        reference: &Rgb8,
        prompt: &str,
        (width, height): (usize, usize),
    ) -> Result<Rgb8> {
        let size = format!("{width}x{height}");
        let fields = [
            ("prompt", prompt),
            ("model", &self.model),
            ("n", "1"),
            ("quality", "high"),
            ("size", &size),
        ];
        let (kind, body) = form(&fields, &pil::encode_rgb_png(reference)?);
        let mut request = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", kind);
        for (name, value) in &self.account {
            request = request.header(*name, value);
        }
        let mut response = request.send(&body[..]).map_err(|error| unsent(&error))?;
        let reply = response.body_mut().with_config().limit(MAX_REPLY);
        let reply = reply.read_to_vec().map_err(|error| unsent(&error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(self.refused(status.as_u16(), &reply));
        }
        let reply: Reply =
            serde_json::from_slice(&reply).map_err(|_| failed("the reply is not an image edit"))?;
        let picture = reply
            .data
            .and_then(|data| data.into_iter().next()?.b64_json)
            .filter(|picture| !picture.is_empty())
            .ok_or_else(|| RigError::Expression("the image edit returned no picture".to_owned()))?;
        let picture = STANDARD
            .decode(picture)
            .map_err(|_| failed("the picture is not base64"))?;
        let picture = decode(&picture, "image edit", small_enough, pil::decode_rgba)?;
        Ok(pil::on_white(&picture))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Grid, Rgba8};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::{self, JoinHandle};

    const KEY: &str = "test-Zq7Xw9Kv3Jm5";

    fn serve(status: &'static str, reply: String) -> (String, JoinHandle<Vec<u8>>) {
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

    fn find(data: &[u8], part: &[u8]) -> Option<usize> {
        data.windows(part.len()).position(|window| window == part)
    }

    fn editor(base: &str) -> GptEditor {
        let vars = |name: &str| match name {
            "OPENAI_API_KEY" => Some(format!("{KEY}\n")),
            "OPENAI_BASE_URL" => Some(base.to_owned()),
            "OPENAI_PROJECT_ID" => Some("a-project".to_owned()),
            "OPENAI_ORG_ID" => Some(String::new()),
            _ => None,
        };
        GptEditor::from_vars("a-model".to_owned(), None, vars).unwrap()
    }

    fn reference() -> Rgb8 {
        Grid::from_fn(2, 3, |y, x| [y as u8, x as u8, 7])
    }

    fn pictured(png: &[u8]) -> String {
        format!(r#"{{"data":[{{"b64_json":"{}"}}]}}"#, STANDARD.encode(png))
    }

    fn error(status: &'static str, reply: &str) -> String {
        let (address, server) = serve(status, reply.to_owned());
        let edited = editor(&address).edit(&reference(), "draw", (16, 32));
        server.join().unwrap();
        let error = edited.unwrap_err();
        assert!(!format!("{error} {error:?}").contains(KEY));
        error.to_string()
    }

    #[test]
    fn an_edit_sends_the_form_and_lays_the_picture_on_white() {
        let answer = Rgba8::from_fn(1, 2, |_, x| [200, 0, 100, if x == 0 { 255 } else { 0 }]);
        for end in ["", "/"] {
            let reply = pictured(&pil::encode_png(&answer).unwrap());
            let (address, server) = serve("200 OK", reply);
            let editor = editor(&(address + end));
            let edited = editor.edit(&reference(), "draw \"it\"", (16, 32)).unwrap();
            assert_eq!(edited.data(), [[200, 0, 100], [255; 3]]);

            let seen = server.join().unwrap();
            let head = find(&seen, b"\r\n\r\n").unwrap();
            let (headers, body) = (String::from_utf8_lossy(&seen[..head]), &seen[head + 4..]);
            let headers = headers.to_lowercase();
            assert!(headers.starts_with("post /v1/images/edits http/1.1\r\n"));
            for header in [
                &format!("authorization: bearer {}", KEY.to_lowercase()),
                "accept: application/json",
                "content-type: multipart/form-data; boundary=catchlight-auto-rig",
                "openai-project: a-project",
            ] {
                assert!(headers.lines().any(|line| line == header), "{header}");
            }
            assert!(!headers.contains("openai-organization"));

            let field = |name: &str, value: &str| {
                format!(
                    "--catchlight-auto-rig\r\nContent-Disposition: form-data; \
                     name=\"{name}\"\r\n\r\n{value}\r\n"
                )
            };
            let start = [
                field("prompt", "draw \"it\""),
                field("model", "a-model"),
                field("n", "1"),
                field("quality", "high"),
                field("size", "16x32"),
                "--catchlight-auto-rig\r\nContent-Disposition: form-data; name=\"image[]\"; \
                 filename=\"reference.png\"\r\nContent-Type: image/png\r\n\r\n"
                    .to_owned(),
            ]
            .concat();
            let png = body.strip_prefix(start.as_bytes()).unwrap();
            let png = png
                .strip_suffix(b"\r\n--catchlight-auto-rig--\r\n")
                .unwrap();
            assert_eq!(png, pil::encode_rgb_png(&reference()).unwrap());
        }
    }

    #[test]
    fn the_boundary_is_never_part_of_the_content() {
        let (kind, body) = form(
            &[("prompt", "catchlight-auto-rig0")],
            b"catchlight-auto-rig",
        );
        assert_eq!(kind, "multipart/form-data; boundary=catchlight-auto-rig00");
        assert!(body.ends_with(b"\r\n--catchlight-auto-rig00--\r\n"));
    }

    #[test]
    fn errors_never_show_the_key() {
        let reason = |text: &str| format!(r#"{{"error":{{"message":"{text}"}}}}"#);
        for (status, reply, wanted) in [
            ("401 No", reason("bad key"), "did not accept the API key"),
            ("400 Bad", reason("no drawing"), "no drawing (status 400)"),
            ("403 No", reason(KEY), "quotes the API key (status 403)"),
            (
                "429 No",
                reason("test***3Jm5"),
                "quotes the API key (status 429)",
            ),
            ("307 Moved", String::new(), "no reason given (status 307)"),
            (
                "500 Oops",
                "<html>".to_owned(),
                "no reason given (status 500)",
            ),
            ("200 OK", "{".to_owned(), "the reply is not an image edit"),
            ("200 OK", "{}".to_owned(), "returned no picture"),
            ("200 OK", r#"{"data":[]}"#.to_owned(), "returned no picture"),
            ("200 OK", pictured(b""), "returned no picture"),
            ("200 OK", pictured(b"text"), "not a readable PNG or JPEG"),
            (
                "200 OK",
                pictured(b"text").replace("dGV", "!!!"),
                "not base64",
            ),
        ] {
            let error = error(status, &reply);
            assert!(error.contains(wanted), "{status} {reply}: {error}");
        }
        let editor = editor("http://bad host");
        assert_eq!(
            format!("{editor:?}"),
            r#"GptEditor { model: "a-model", .. }"#
        );
        let error = editor.edit(&reference(), "draw", (16, 32)).unwrap_err();
        assert!(error.to_string().contains("is not usable"), "{error}");
    }

    #[test]
    fn the_kind_of_a_key_hides_no_reason() {
        for kind in KEY_KINDS {
            let key = format!("{kind}{KEY}");
            let editor = GptEditor::from_vars("m".to_owned(), Some(key), |_| None).unwrap();
            for reason in ["Project proj_abc has no access", "sk-admin-, sk-svcacct-"] {
                assert!(!editor.quoted_in(reason), "{kind}: {reason}");
            }
            assert!(editor.quoted_in(&format!("{kind}***3Jm5")));
        }
    }

    #[test]
    fn a_key_that_cannot_be_sent_is_not_shown() {
        let vars = |name: &str| match name {
            "OPENAI_API_KEY" => Some("test-Zq7X\nw9Kv3Jm5".to_owned()),
            "OPENAI_BASE_URL" => Some("http://127.0.0.1:9".to_owned()),
            _ => None,
        };
        let editor = GptEditor::from_vars("a-model".to_owned(), None, vars).unwrap();
        let error = editor.edit(&reference(), "draw", (16, 32)).unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(
            !shown.contains("Zq7X") && !shown.contains("w9Kv"),
            "{shown}"
        );
    }

    #[test]
    fn the_environment_wins_over_a_saved_key_and_one_is_needed() {
        let blank = || Some(" ".to_owned());
        let text = |key: &str| Some(key.to_owned());
        let key = |saved: Option<String>, env: Option<String>| {
            let var = |name: &str| env.clone().filter(|_| name == "OPENAI_API_KEY");
            GptEditor::from_vars("a-model".to_owned(), saved, var).map(|editor| editor.key)
        };
        assert_eq!(key(text("saved\n"), None).unwrap(), "saved");
        assert_eq!(key(text("saved"), blank()).unwrap(), "saved");
        assert_eq!(key(text("saved"), text("env")).unwrap(), "env");
        for (saved, env) in [(None, None), (blank(), blank())] {
            let error = key(saved, env).unwrap_err().to_string();
            assert_eq!(error, "save an OpenAI API key or set OPENAI_API_KEY first");
        }
    }
}
