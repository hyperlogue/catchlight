use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use super::service::{self, NO_PICTURE, NOT_AN_EDIT};
use super::{ImageEditor, Reading, Reply};
use crate::error::{Result, RigError, ServiceFailure};
use crate::grid::Rgb8;
use crate::ops::pil;

const SERVICE: &str = "https://api.openai.com/v1";
/// Found in ordinary words such as "project".
const KEY_KINDS: [&str; 4] = ["sk-proj-", "sk-svcacct-", "sk-admin-", "sk-"];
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
struct Answer {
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
        let key = service::key(&var, "OPENAI_API_KEY", saved_key).ok_or_else(|| {
            RigError::Expression("save an OpenAI API key or set OPENAI_API_KEY first".to_owned())
        })?;
        let var = |name: &str| service::key(&var, name, None);
        let service = var("OPENAI_BASE_URL").unwrap_or_else(|| SERVICE.to_owned());
        let account = ACCOUNT.into_iter();
        Ok(Self {
            model,
            url: format!("{}/images/edits", service.trim_end_matches('/')),
            key,
            account: account
                .filter_map(|(header, name)| Some((header, var(name)?)))
                .collect(),
            agent: service::agent(),
        })
    }

    fn refused(&self, status: u16, reply: &[u8]) -> RigError {
        if status == 401 {
            return service::refused(ServiceFailure::Key, "OpenAI did not accept the API key");
        }
        let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
        let error = &reply["error"];
        let failure = if error["code"] == "insufficient_quota" {
            ServiceFailure::Credit
        } else {
            service::failure_of(status)
        };
        let message = error["message"].as_str().unwrap_or("no reason given");
        let message = service::told(message, &self.key, &KEY_KINDS);
        service::refused(failure, format_args!("{message} (status {status})"))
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
    fn ask(
        &self,
        reference: &Rgb8,
        prompt: &str,
        (width, height): (usize, usize),
    ) -> Result<Reply> {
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
        let (status, reply) = service::send(request, &body, "OPENAI_BASE_URL", service::MAX_REPLY)?;
        if !(200..300).contains(&status) {
            return Err(self.refused(status, &reply));
        }
        let Ok(answer) = serde_json::from_slice::<Answer>(&reply) else {
            return Ok(Reply::unread(reply, NOT_AN_EDIT, Reading::AsDrawn));
        };
        let picture = answer
            .data
            .and_then(|data| data.into_iter().next()?.b64_json)
            .filter(|picture| !picture.is_empty());
        Ok(match picture {
            Some(picture) => Reply {
                images: vec![service::image(picture)],
                reading: Reading::AsDrawn,
                unread: None,
            },
            None => Reply::unread(reply, NO_PICTURE, Reading::AsDrawn),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Grid, Rgba8};
    use crate::image_edit::service::tests::{find, serve};
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    const KEY: &str = "test-Zq7Xw9Kv3Jm5";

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

    fn refusal(status: &'static str, reply: &str) -> RigError {
        let (address, server) = serve(status, reply.to_owned());
        let edited = editor(&address)
            .ask(&reference(), "draw", (16, 32))
            .and_then(|reply| reply.picture());
        server.join().unwrap();
        let error = edited.unwrap_err();
        assert!(!format!("{error} {error:?}").contains(KEY));
        error
    }

    fn error(status: &'static str, reply: &str) -> String {
        refusal(status, reply).to_string()
    }

    #[test]
    fn an_edit_sends_the_form_and_lays_the_picture_on_white() {
        let answer = Rgba8::from_fn(1, 2, |_, x| [200, 0, 100, if x == 0 { 255 } else { 0 }]);
        for end in ["", "/"] {
            let reply = pictured(&pil::encode_png(&answer).unwrap());
            let (address, server) = serve("200 OK", reply);
            let editor = editor(&(address + end));
            let edited = editor
                .ask(&reference(), "draw \"it\"", (16, 32))
                .and_then(|reply| reply.picture())
                .unwrap();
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
    fn a_refusal_says_whether_the_key_the_credit_or_the_service_failed() {
        let quota = r#"{"error":{"message":"You exceeded your current quota.","code":"insufficient_quota"}}"#;
        let reason = |text: &str| format!(r#"{{"error":{{"message":"{text}"}}}}"#);
        for (status, reply, wanted) in [
            ("401 No", reason("bad"), ServiceFailure::Key),
            ("429 Quota", quota.to_owned(), ServiceFailure::Credit),
            ("402 Pay", reason("pay"), ServiceFailure::Credit),
            ("429 Slow", reason("slow"), ServiceFailure::Busy),
            ("502 Gateway", String::new(), ServiceFailure::Busy),
            ("403 No", reason("not here"), ServiceFailure::Other),
        ] {
            let error = refusal(status, &reply);
            let RigError::Service { failure, .. } = error else {
                panic!("{status}: {error:?}");
            };
            assert_eq!(failure, wanted, "{status}");
        }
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
                // Kept as its text, which no image decoder reads.
                "not a readable PNG or JPEG",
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
        let error = editor
            .ask(&reference(), "draw", (16, 32))
            .and_then(|reply| reply.picture())
            .unwrap_err();
        assert!(error.to_string().contains("is not usable"), "{error}");
    }

    #[test]
    fn the_kind_of_a_key_hides_no_reason() {
        for kind in KEY_KINDS {
            let key = format!("{kind}{KEY}");
            let editor = GptEditor::from_vars("m".to_owned(), Some(key), |_| None).unwrap();
            for reason in ["Project proj_abc has no access", "sk-admin-, sk-svcacct-"] {
                assert!(
                    !service::quoted_in(&editor.key, &KEY_KINDS, reason),
                    "{kind}: {reason}"
                );
            }
            assert!(service::quoted_in(
                &editor.key,
                &KEY_KINDS,
                &format!("{kind}***3Jm5")
            ));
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
        let error = editor
            .ask(&reference(), "draw", (16, 32))
            .and_then(|reply| reply.picture())
            .unwrap_err();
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

    #[test]
    fn a_reply_accepted_without_an_image_is_handed_back_whole() {
        for (body, why) in [
            ("{".to_owned(), "the reply is not an image edit"),
            (
                r#"{"data":[]}"#.to_owned(),
                "the image edit returned no picture",
            ),
        ] {
            let (address, server) = serve("200 OK", body.clone());
            let reply =
                ImageEditor::ask(&editor(&address), &reference(), "draw", (16, 32)).unwrap();
            server.join().unwrap();
            let unread = reply.unread.clone().unwrap();
            assert_eq!((unread.body, unread.why.as_str()), (body.into_bytes(), why));
            assert!(reply.images.is_empty());
            assert!(reply.picture().unwrap_err().to_string().contains(why));
        }
    }
}
