use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};

use super::ImageEditor;
use super::service::{self, failed};
use crate::error::{Result, RigError};
use crate::grid::{Rgb8, Window};
use crate::ops::pil;

const SERVICE: &str = "https://generativelanguage.googleapis.com/v1beta";
/// Every Google API key starts with it.
const KEY_KINDS: [&str; 1] = ["AIza"];
const RATIOS: [(usize, usize); 10] = [
    (1, 1),
    (2, 3),
    (3, 2),
    (3, 4),
    (4, 3),
    (4, 5),
    (5, 4),
    (9, 16),
    (16, 9),
    (21, 9),
];
const IMAGE_SIZES: [(usize, &str); 2] = [(1_200_000, "1K"), (4_600_000, "2K")];

pub struct GeminiEditor {
    model: String,
    url: String,
    key: String,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    #[serde(default)]
    candidates: Vec<Candidate>,
    prompt_feedback: Option<Feedback>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    content: Option<Content>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(alias = "inline_data")]
    inline_data: Option<Inline>,
    #[serde(default)]
    thought: bool,
}

#[derive(Deserialize)]
struct Inline {
    data: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Feedback {
    block_reason: Option<String>,
}

/// What the service is asked to draw: it takes a ratio and a size class, not
/// pixels, so the wanted size is grown to the ratio and cut back out after.
#[derive(Debug, PartialEq, Eq)]
struct Frame {
    ratio: (usize, usize),
    canvas: (usize, usize),
    image_size: &'static str,
}

fn frame((w, h): (usize, usize)) -> Frame {
    let (w, h) = (w.max(1), h.max(1));
    let aspect = |(w, h): (usize, usize)| (w as f64 / h as f64).ln();
    let off = |ratio| (aspect(ratio) - aspect((w, h))).abs();
    let ratio =
        RATIOS.into_iter().fold(
            RATIOS[0],
            |best, ratio| if off(ratio) < off(best) { ratio } else { best },
        );
    let (rw, rh) = ratio;
    let canvas = if w * rh >= h * rw {
        (w, (w * rh).div_ceil(rw))
    } else {
        ((h * rw).div_ceil(rh), h)
    };
    let pixels = canvas.0 * canvas.1;
    let mut sizes = IMAGE_SIZES.into_iter();
    let image_size = sizes
        .find(|&(most, _)| pixels <= most)
        .map_or("4K", |(_, size)| size);
    Frame {
        ratio,
        canvas,
        image_size,
    }
}

impl fmt::Debug for GeminiEditor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiEditor")
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl GeminiEditor {
    /// `GEMINI_API_KEY` wins over `saved_key`.
    pub fn new(model: impl Into<String>, saved_key: Option<String>) -> Result<Self> {
        let var = |name: &str| std::env::var(name).ok();
        Self::from_vars(model.into(), saved_key, var)
    }

    fn from_vars(
        model: String,
        saved_key: Option<String>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self> {
        let key = service::key(&var, "GEMINI_API_KEY", saved_key).ok_or_else(|| {
            RigError::Expression("save a Gemini API key or set GEMINI_API_KEY first".to_owned())
        })?;
        let service = service::key(&var, "GOOGLE_GEMINI_BASE_URL", None);
        let service = service.unwrap_or_else(|| SERVICE.to_owned());
        Ok(Self {
            url: format!(
                "{}/models/{model}:generateContent",
                service.trim_end_matches('/')
            ),
            model,
            key,
            agent: service::agent(),
        })
    }

    fn refused(&self, status: u16, reply: &[u8]) -> RigError {
        let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
        let error = &reply["error"];
        let invalid = error["details"].as_array().is_some_and(|details| {
            let mut reasons = details.iter().map(|detail| &detail["reason"]);
            reasons.any(|reason| reason == "API_KEY_INVALID")
        });
        if invalid || matches!(status, 401 | 403) {
            return failed("Gemini did not accept the API key");
        }
        let message = error["message"].as_str().unwrap_or("no reason given");
        let message = service::told(message, &self.key, &KEY_KINDS);
        failed(format_args!("{message} (status {status})"))
    }

    fn picture(&self, reply: Reply) -> Result<String> {
        let blocked = reply
            .prompt_feedback
            .and_then(|feedback| feedback.block_reason);
        let candidate = reply.candidates.into_iter().next();
        let finished = candidate.as_ref().and_then(|c| c.finish_reason.clone());
        let content = candidate.and_then(|candidate| candidate.content);
        let parts = content.into_iter().flat_map(|content| content.parts);
        let mut pictures = parts.filter(|part| !part.thought);
        let picture = pictures.find_map(|part| part.inline_data?.data.filter(|d| !d.is_empty()));
        if let Some(picture) = picture {
            return Ok(picture);
        }
        Err(match blocked.or(finished) {
            Some(reason) => RigError::Expression(format!(
                "the image edit returned no picture: {}",
                service::told(&reason, &self.key, &KEY_KINDS)
            )),
            None => service::no_picture(),
        })
    }
}

impl ImageEditor for GeminiEditor {
    fn edit(
        &self,
        reference: &Rgb8,
        prompt: &str,
        (width, height): (usize, usize),
    ) -> Result<Rgb8> {
        let frame = frame((width, height));
        let (canvas_w, canvas_h) = frame.canvas;
        let (top, left) = ((canvas_h - height) / 2, (canvas_w - width) / 2);
        let sent = if reference.shape() == (height, width) {
            let mut page = Rgb8::new(canvas_h, canvas_w, [255; 3]);
            page.paste(top, left, reference);
            pil::encode_rgb_png(&page)?
        } else {
            pil::encode_rgb_png(reference)?
        };
        let (rw, rh) = frame.ratio;
        let body = json!({
            "contents": [{"parts": [
                {"text": prompt},
                {"inlineData": {"mimeType": "image/png", "data": STANDARD.encode(sent)}},
            ]}],
            "generationConfig": {
                "responseModalities": ["IMAGE"],
                "imageConfig": {"aspectRatio": format!("{rw}:{rh}"), "imageSize": frame.image_size},
            },
        });
        let request = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json")
            .header("x-goog-api-key", &self.key)
            .header("Content-Type", "application/json");
        let (status, reply) = service::send(
            request,
            body.to_string().as_bytes(),
            "GOOGLE_GEMINI_BASE_URL",
        )?;
        if !(200..300).contains(&status) {
            return Err(self.refused(status, &reply));
        }
        let reply: Reply =
            serde_json::from_slice(&reply).map_err(|_| failed("the reply is not an image edit"))?;
        let picture = pil::on_white(&service::picture(&self.picture(reply)?)?);
        let picture = pil::resize(&picture, (canvas_h, canvas_w), pil::Filter::Lanczos);
        Ok(picture.crop(Window {
            y0: top,
            y1: top + height,
            x0: left,
            x1: left + width,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Grid, Rgba8};
    use crate::image_edit::service::tests::{find, serve};

    const KEY: &str = "AIzaZq7Xw9Kv3Jm5";

    fn editor(base: &str) -> GeminiEditor {
        let vars = |name: &str| match name {
            "GEMINI_API_KEY" => Some(format!("{KEY}\n")),
            "GOOGLE_GEMINI_BASE_URL" => Some(base.to_owned()),
            _ => None,
        };
        GeminiEditor::from_vars("a-model".to_owned(), None, vars).unwrap()
    }

    fn png(image: &Rgba8) -> String {
        STANDARD.encode(pil::encode_png(image).unwrap())
    }

    fn parts(parts: &str) -> String {
        format!(r#"{{"candidates":[{{"content":{{"parts":[{parts}]}}}}]}}"#)
    }

    fn picture(image: &Rgba8) -> String {
        format!(
            r#"{{"inlineData":{{"mimeType":"image/png","data":"{}"}}}}"#,
            png(image)
        )
    }

    fn sent(seen: &[u8]) -> (String, Value) {
        let head = find(seen, b"\r\n\r\n").unwrap();
        let headers = String::from_utf8_lossy(&seen[..head]).to_lowercase();
        (headers, serde_json::from_slice(&seen[head + 4..]).unwrap())
    }

    fn error(status: &'static str, reply: &str) -> String {
        let (address, server) = serve(status, reply.to_owned());
        let reference = Rgb8::new(2, 3, [9; 3]);
        let edited = editor(&address).edit(&reference, "draw", (16, 32));
        server.join().unwrap();
        let error = edited.unwrap_err();
        assert!(!format!("{error} {error:?}").contains(KEY));
        error.to_string()
    }

    #[test]
    fn a_frame_has_a_ratio_and_size_the_service_takes() {
        for (size, ratio, canvas, image_size) in [
            ((1536, 1024), (3, 2), (1536, 1024), "2K"),
            ((1088, 912), (5, 4), (1140, 912), "1K"),
            ((2048, 2048), (1, 1), (2048, 2048), "2K"),
            ((900, 2000), (9, 16), (1125, 2000), "2K"),
            ((3840, 2160), (16, 9), (3840, 2160), "4K"),
        ] {
            let wanted = Frame {
                ratio,
                canvas,
                image_size,
            };
            assert_eq!(frame(size), wanted, "{size:?}");
        }
    }

    #[test]
    fn a_registered_edit_is_sent_on_a_padded_page_and_cut_back_out() {
        let reference = Grid::from_fn(10, 4, |y, x| [y as u8, x as u8, 7]);
        let answer = Rgba8::from_fn(10, 6, |_, x| [x as u8 * 10, 0, 100, 255]);
        for end in ["", "/"] {
            let (address, server) = serve("200 OK", parts(&picture(&answer)));
            let editor = editor(&(address + end));
            let edited = editor.edit(&reference, "draw \"it\"", (4, 10)).unwrap();
            assert_eq!(edited.shape(), (10, 4));
            assert_eq!(
                edited.row(3),
                [[10, 0, 100], [20, 0, 100], [30, 0, 100], [40, 0, 100]]
            );

            let (headers, body) = sent(&server.join().unwrap());
            assert!(headers.starts_with("post /v1/models/a-model:generatecontent http/1.1\r\n"));
            for header in [
                &format!("x-goog-api-key: {}", KEY.to_lowercase()),
                "content-type: application/json",
            ] {
                assert!(headers.lines().any(|line| line == header), "{header}");
            }
            let mut page = Rgb8::new(10, 6, [255; 3]);
            page.paste(0, 1, &reference);
            let wanted = json!({
                "contents": [{"parts": [
                    {"text": "draw \"it\""},
                    {"inlineData": {
                        "mimeType": "image/png",
                        "data": STANDARD.encode(pil::encode_rgb_png(&page).unwrap()),
                    }},
                ]}],
                "generationConfig": {
                    "responseModalities": ["IMAGE"],
                    "imageConfig": {"aspectRatio": "9:16", "imageSize": "1K"},
                },
            });
            assert_eq!(body, wanted);
        }
    }

    #[test]
    fn the_picture_may_follow_text_and_thoughts() {
        let reference = Rgb8::new(2, 3, [9; 3]);
        let thought = Rgba8::new(1, 1, [0, 255, 0, 255]);
        let thought = picture(&thought).replacen('{', r#"{"thought":true,"#, 1);
        let answer = picture(&Rgba8::new(1, 1, [200, 0, 100, 255]));
        let reply = parts(&format!(r#"{{"text":"Here it is"}},{thought},{answer}"#));
        let (address, server) = serve("200 OK", reply);
        let edited = editor(&address).edit(&reference, "draw", (16, 32)).unwrap();
        assert_eq!(edited.shape(), (32, 16));
        assert!(edited.data().iter().all(|&pixel| pixel == [200, 0, 100]));

        let (_, body) = sent(&server.join().unwrap());
        let data = &body["contents"][0]["parts"][1]["inlineData"]["data"];
        let reference = STANDARD.encode(pil::encode_rgb_png(&reference).unwrap());
        assert_eq!(data, &Value::from(reference));
        let config = &body["generationConfig"]["imageConfig"];
        assert_eq!(config, &json!({"aspectRatio": "9:16", "imageSize": "1K"}));
    }

    #[test]
    fn errors_never_show_the_key() {
        let reason = |text: &str| format!(r#"{{"error":{{"message":"{text}"}}}}"#);
        let invalid = r#"{"error":{"code":400,"message":"API key not valid. Please pass a valid API key.","status":"INVALID_ARGUMENT","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"API_KEY_INVALID"}]}}"#;
        for (status, reply, wanted) in [
            ("400 Bad", invalid.to_owned(), "did not accept the API key"),
            ("401 No", reason("bad key"), "did not accept the API key"),
            ("403 No", reason("denied"), "did not accept the API key"),
            ("400 Bad", reason("no drawing"), "no drawing (status 400)"),
            ("429 No", reason(KEY), "quotes the API key (status 429)"),
            (
                "500 Oops",
                "<html>".to_owned(),
                "no reason given (status 500)",
            ),
            ("200 OK", "{".to_owned(), "the reply is not an image edit"),
            (
                "200 OK",
                r#"{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"}}"#.to_owned(),
                "returned no picture: PROHIBITED_CONTENT",
            ),
            (
                "200 OK",
                r#"{"candidates":[{"finishReason":"IMAGE_SAFETY"}]}"#.to_owned(),
                "returned no picture: IMAGE_SAFETY",
            ),
            ("200 OK", "{}".to_owned(), "returned no picture"),
            ("200 OK", parts(r#"{"text":"no"}"#), "returned no picture"),
            (
                "200 OK",
                parts(r#"{"inlineData":{"data":"dGV4dA=="}}"#),
                "not a readable PNG or JPEG",
            ),
            (
                "200 OK",
                parts(r#"{"inlineData":{"data":"!!!"}}"#),
                "not base64",
            ),
        ] {
            let error = error(status, &reply);
            assert!(error.contains(wanted), "{status} {reply}: {error}");
        }
        let editor = editor("http://bad host");
        assert_eq!(
            format!("{editor:?}"),
            r#"GeminiEditor { model: "a-model", .. }"#
        );
        let error = editor.edit(&Rgb8::new(2, 3, [9; 3]), "draw", (16, 32));
        let error = error.unwrap_err().to_string();
        assert!(error.contains("GOOGLE_GEMINI_BASE_URL"), "{error}");
    }

    #[test]
    fn the_environment_wins_over_a_saved_key_and_one_is_needed() {
        let blank = || Some(" ".to_owned());
        let text = |key: &str| Some(key.to_owned());
        let key = |saved: Option<String>, env: Option<String>| {
            let var = |name: &str| env.clone().filter(|_| name == "GEMINI_API_KEY");
            GeminiEditor::from_vars("a-model".to_owned(), saved, var).map(|editor| editor.key)
        };
        assert_eq!(key(text("saved\n"), None).unwrap(), "saved");
        assert_eq!(key(text("saved"), blank()).unwrap(), "saved");
        assert_eq!(key(text("saved"), text("env")).unwrap(), "env");
        for (saved, env) in [(None, None), (blank(), blank())] {
            let error = key(saved, env).unwrap_err().to_string();
            assert_eq!(error, "save a Gemini API key or set GEMINI_API_KEY first");
        }
    }
}
