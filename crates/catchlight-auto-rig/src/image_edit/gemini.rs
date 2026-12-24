use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};

use super::service::{self, NO_PICTURE, NOT_AN_EDIT};
use super::{ImageEditor, LayerSplitter, Reading, Reply};
use crate::error::{Result, RigError, ServiceFailure};
use crate::grid::Rgb8;
use crate::ops::pil;

const SERVICE: &str = "https://generativelanguage.googleapis.com/v1beta";
/// The Interactions API's dated revision these requests are written for.
const REVISION: &str = "2026-05-20";
/// Every Google API key starts with it.
const KEY_KINDS: [&str; 1] = ["AIza"];
const RATIOS: [(usize, usize); 14] = [
    (1, 1),
    (1, 4),
    (1, 8),
    (2, 3),
    (3, 2),
    (3, 4),
    (4, 1),
    (4, 3),
    (4, 5),
    (5, 4),
    (8, 1),
    (9, 16),
    (16, 9),
    (21, 9),
];
const IMAGE_SIZES: [(usize, &str); 2] = [(1_200_000, "1K"), (4_600_000, "2K")];
/// A reply with ten layers carries, beside them, as much again in the
/// model's signed thoughts.
const LAYERS_REPLY: u64 = 1 << 30;

pub struct GeminiEditor {
    model: String,
    url: String,
    key: String,
    agent: ureq::Agent,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    steps: Vec<Step>,
    status: Option<String>,
}

#[derive(Deserialize)]
struct Step {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    content: Vec<Content>,
}

#[derive(Deserialize)]
struct Content {
    #[serde(rename = "type")]
    kind: String,
    data: Option<String>,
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
    Frame {
        ratio,
        canvas,
        image_size: image_size(canvas.0 * canvas.1),
    }
}

fn image_size(pixels: usize) -> &'static str {
    let mut sizes = IMAGE_SIZES.into_iter();
    sizes
        .find(|&(most, _)| pixels <= most)
        .map_or("4K", |(_, size)| size)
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
            url: format!("{}/interactions", service.trim_end_matches('/')),
            model,
            key,
            agent: service::agent(),
        })
    }

    fn refused(&self, status: u16, reply: &[u8]) -> RigError {
        let reply: Value = serde_json::from_slice(reply).unwrap_or_default();
        let reply = reply.get(0).unwrap_or(&reply);
        let error = &reply["error"];
        let invalid = error["details"].as_array().is_some_and(|details| {
            let mut reasons = details.iter().map(|detail| &detail["reason"]);
            reasons.any(|reason| reason == "API_KEY_INVALID")
        });
        if invalid || matches!(status, 401 | 403) {
            return service::refused(ServiceFailure::Key, "Gemini did not accept the API key");
        }
        let message = error["message"].as_str().unwrap_or("no reason given");
        let message = service::told(message, &self.key, &KEY_KINDS);
        let said = format_args!("{message} (status {status})");
        service::refused(service::failure_of(status), said)
    }

    /// The reply to `prompt` with `pictures`, read as `reading`.
    fn send(
        &self,
        pictures: &[Rgb8],
        prompt: &str,
        frame: &Frame,
        layers: bool,
        reading: Reading,
    ) -> Result<Reply> {
        let mut input = Vec::new();
        for picture in pictures {
            let data = STANDARD.encode(pil::encode_rgb_png(picture)?);
            input.push(json!({"type": "image", "mime_type": "image/png", "data": data}));
        }
        input.push(json!({"type": "text", "text": prompt}));
        let (rw, rh) = frame.ratio;
        let mut body = json!({
            "model": self.model,
            "input": input,
            "response_format": {
                "type": "image",
                "aspect_ratio": format!("{rw}:{rh}"),
                "mime_type": "image/png",
                "image_size": frame.image_size,
            },
        });
        if layers {
            body["generation_config"] = json!({"thinking_level": "high"});
        }
        let limit = if layers {
            LAYERS_REPLY
        } else {
            service::MAX_REPLY
        };
        let request = self
            .agent
            .post(&self.url)
            .header("Accept", "application/json")
            .header("x-goog-api-key", &self.key)
            .header("Api-Revision", REVISION)
            .header("Content-Type", "application/json");
        let (status, reply) = service::send(
            request,
            body.to_string().as_bytes(),
            "GOOGLE_GEMINI_BASE_URL",
            limit,
        )?;
        if !(200..300).contains(&status) {
            return Err(self.refused(status, &reply));
        }
        let Ok(answer) = serde_json::from_slice::<Answer>(&reply) else {
            return Ok(Reply::unread(reply, NOT_AN_EDIT, reading));
        };
        let drawn = answer
            .steps
            .into_iter()
            .filter(|s| s.kind == "model_output");
        let drawn = drawn.flat_map(|step| step.content);
        let drawn = drawn.filter(|content| content.kind == "image");
        let pictures: Vec<Vec<u8>> = drawn
            .filter_map(|content| content.data.filter(|data| !data.is_empty()))
            .map(service::image)
            .collect();
        if !pictures.is_empty() {
            return Ok(Reply {
                images: pictures,
                reading,
                unread: None,
            });
        }
        let why = match answer.status.filter(|status| status != "completed") {
            Some(status) => format!(
                "{NO_PICTURE}: {}",
                service::told(&status, &self.key, &KEY_KINDS)
            ),
            None => NO_PICTURE.to_owned(),
        };
        Ok(Reply::unread(reply, why, reading))
    }
}

/// `picture` in the middle of a white page of `canvas`.
fn page(picture: &Rgb8, (canvas_w, canvas_h): (usize, usize)) -> Rgb8 {
    let (h, w) = picture.shape();
    let mut page = Rgb8::new(canvas_h, canvas_w, [255; 3]);
    page.paste((canvas_h - h) / 2, (canvas_w - w) / 2, picture);
    page
}

impl ImageEditor for GeminiEditor {
    fn ask(
        &self,
        reference: &Rgb8,
        prompt: &str,
        (width, height): (usize, usize),
    ) -> Result<Reply> {
        let frame = frame((width, height));
        let sent = if reference.shape() == (height, width) {
            page(reference, frame.canvas)
        } else {
            reference.clone()
        };
        let reading = Reading::OnPage {
            width,
            height,
            canvas: frame.canvas,
        };
        self.send(&[sent], prompt, &frame, false, reading)
    }
}

impl LayerSplitter for GeminiEditor {
    fn ask_layers(
        &self,
        pictures: &[&Rgb8],
        prompt: &str,
        (width, height): (usize, usize),
    ) -> Result<Reply> {
        // The size class is for what is sent: the page's margins must not
        // push ten layers into the next, far heavier class.
        let frame = Frame {
            image_size: image_size(width * height),
            ..frame((width, height))
        };
        let sent: Vec<Rgb8> = pictures
            .iter()
            .map(|picture| {
                let sized = pil::resize(picture, (height, width), pil::Filter::Lanczos);
                page(&sized, frame.canvas)
            })
            .collect();
        let reading = Reading::OnPage {
            width,
            height,
            canvas: frame.canvas,
        };
        self.send(&sent, prompt, &frame, true, reading)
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

    fn steps(steps: &str) -> String {
        format!(r#"{{"status":"completed","steps":[{steps}]}}"#)
    }

    fn output(content: &str) -> String {
        format!(r#"{{"type":"model_output","content":[{content}]}}"#)
    }

    fn picture(image: &Rgba8) -> String {
        format!(
            r#"{{"type":"image","mime_type":"image/png","data":"{}"}}"#,
            png(image)
        )
    }

    fn sent(seen: &[u8]) -> (String, Value) {
        let head = find(seen, b"\r\n\r\n").unwrap();
        let headers = String::from_utf8_lossy(&seen[..head]).to_lowercase();
        (headers, serde_json::from_slice(&seen[head + 4..]).unwrap())
    }

    fn refusal(status: &'static str, reply: &str) -> RigError {
        let (address, server) = serve(status, reply.to_owned());
        let reference = Rgb8::new(2, 3, [9; 3]);
        let edited = editor(&address)
            .ask(&reference, "draw", (16, 32))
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
    fn a_frame_has_a_ratio_and_size_the_service_takes() {
        for (size, ratio, canvas, image_size) in [
            ((1536, 1024), (3, 2), (1536, 1024), "2K"),
            ((1088, 912), (5, 4), (1140, 912), "1K"),
            ((2048, 2048), (1, 1), (2048, 2048), "2K"),
            ((900, 2000), (9, 16), (1125, 2000), "2K"),
            ((3840, 2160), (16, 9), (3840, 2160), "4K"),
            ((1024, 3880), (1, 4), (1024, 4096), "2K"),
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
            let (address, server) = serve("200 OK", steps(&output(&picture(&answer))));
            let editor = editor(&(address + end));
            let edited = editor
                .ask(&reference, "draw \"it\"", (4, 10))
                .and_then(|reply| reply.picture())
                .unwrap();
            assert_eq!(edited.shape(), (10, 4));
            assert_eq!(
                edited.row(3),
                [[10, 0, 100], [20, 0, 100], [30, 0, 100], [40, 0, 100]]
            );

            let (headers, body) = sent(&server.join().unwrap());
            assert!(headers.starts_with("post /v1/interactions http/1.1\r\n"));
            for header in [
                &format!("x-goog-api-key: {}", KEY.to_lowercase()),
                "api-revision: 2026-05-20",
                "content-type: application/json",
            ] {
                assert!(headers.lines().any(|line| line == header), "{header}");
            }
            let mut page = Rgb8::new(10, 6, [255; 3]);
            page.paste(0, 1, &reference);
            let wanted = json!({
                "model": "a-model",
                "input": [
                    {
                        "type": "image",
                        "mime_type": "image/png",
                        "data": STANDARD.encode(pil::encode_rgb_png(&page).unwrap()),
                    },
                    {"type": "text", "text": "draw \"it\""},
                ],
                "response_format": {
                    "type": "image",
                    "aspect_ratio": "9:16",
                    "mime_type": "image/png",
                    "image_size": "1K",
                },
            });
            assert_eq!(body, wanted);
        }
    }

    #[test]
    fn the_picture_may_follow_thoughts_and_text() {
        let reference = Rgb8::new(2, 3, [9; 3]);
        let answer = picture(&Rgba8::new(1, 1, [200, 0, 100, 255]));
        let reply = steps(&format!(
            r#"{{"type":"thought","signature":"abc"}},{},{}"#,
            output(r#"{"type":"text","text":"Here it is"}"#),
            output(&answer),
        ));
        let (address, server) = serve("200 OK", reply);
        let edited = editor(&address)
            .ask(&reference, "draw", (16, 32))
            .and_then(|reply| reply.picture())
            .unwrap();
        assert_eq!(edited.shape(), (32, 16));
        assert!(edited.data().iter().all(|&pixel| pixel == [200, 0, 100]));

        let (_, body) = sent(&server.join().unwrap());
        let reference = STANDARD.encode(pil::encode_rgb_png(&reference).unwrap());
        assert_eq!(body["input"][0]["data"], Value::from(reference));
        let format = &body["response_format"];
        assert_eq!(format["aspect_ratio"], "9:16");
        assert_eq!(format["image_size"], "1K");
    }

    #[test]
    fn layers_come_back_at_the_models_size_without_the_pages_margins() {
        let drawing = Grid::from_fn(20, 8, |y, x| [y as u8, x as u8, 7]);
        let reference = Rgb8::new(5, 2, [3; 3]);
        let layer = |shade: u8| picture(&Rgba8::from_fn(40, 24, |_, x| [x as u8, shade, 0, 200]));
        let reply = steps(&format!(
            r#"{{"type":"thought"}},{},{{"type":"thought"}},{}"#,
            output(&layer(1)),
            output(&layer(2)),
        ));
        let (address, server) = serve("200 OK", reply);
        let editor = editor(&address);
        let layers = editor
            .ask_layers(&[&drawing, &reference], "take it apart", (4, 10))
            .and_then(|reply| reply.layers())
            .unwrap();
        assert_eq!(layers.len(), 2);
        for (layer, shade) in layers.iter().zip([1, 2]) {
            assert_eq!(layer.shape(), (40, 16));
            assert_eq!(layer[(0, 0)], [4, shade, 0, 200]);
            assert_eq!(layer[(39, 15)], [19, shade, 0, 200]);
        }

        let (_, body) = sent(&server.join().unwrap());
        let page = |picture: &Rgb8| {
            let sized = pil::resize(picture, (10, 4), pil::Filter::Lanczos);
            let mut page = Rgb8::new(10, 6, [255; 3]);
            page.paste(0, 1, &sized);
            STANDARD.encode(pil::encode_rgb_png(&page).unwrap())
        };
        assert_eq!(body["input"][0]["data"], Value::from(page(&drawing)));
        assert_eq!(body["input"][1]["data"], Value::from(page(&reference)));
        assert_eq!(body["input"][2]["text"], "take it apart");
        assert_eq!(body["generation_config"]["thinking_level"], "high");
        assert_eq!(body["response_format"]["aspect_ratio"], "9:16");
    }

    #[test]
    fn a_pages_margins_do_not_raise_the_size_layers_are_drawn_at() {
        let (address, server) = serve("200 OK", steps(""));
        let drawing = Rgb8::new(4, 2, [9; 3]);
        // 9:16 is the nearest ratio, on a page of 5.8 million pixels.
        let asked = editor(&address)
            .ask_layers(&[&drawing], "split", (1250, 3200))
            .and_then(|reply| reply.layers());
        assert!(asked.is_err());
        let (_, body) = sent(&server.join().unwrap());
        assert_eq!(body["response_format"]["image_size"], "2K");
    }

    #[test]
    fn layers_of_different_sizes_are_refused() {
        let layer = |side: usize| picture(&Rgba8::new(side, side, [0; 4]));
        let reply = steps(&format!("{},{}", output(&layer(4)), output(&layer(8))));
        let (address, server) = serve("200 OK", reply);
        let drawing = Rgb8::new(4, 4, [9; 3]);
        let error = editor(&address)
            .ask_layers(&[&drawing], "split", (4, 4))
            .and_then(|reply| reply.layers());
        server.join().unwrap();
        assert!(error.unwrap_err().to_string().contains("not all one size"));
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
                "400 Bad",
                format!("[{invalid}]"),
                "did not accept the API key",
            ),
            (
                "200 OK",
                r#"{"status":"failed","steps":[]}"#.to_owned(),
                "returned no picture: failed",
            ),
            ("200 OK", "{}".to_owned(), "returned no picture"),
            (
                "200 OK",
                steps(&output(r#"{"type":"text","text":"no"}"#)),
                "returned no picture",
            ),
            (
                "200 OK",
                steps(&output(r#"{"type":"image","data":"dGV4dA=="}"#)),
                "not a readable PNG or JPEG",
            ),
            (
                "200 OK",
                steps(&output(r#"{"type":"image","data":"!!!"}"#)),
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
            r#"GeminiEditor { model: "a-model", .. }"#
        );
        let error = editor
            .ask(&Rgb8::new(2, 3, [9; 3]), "draw", (16, 32))
            .and_then(|reply| reply.picture());
        let error = error.unwrap_err().to_string();
        assert!(error.contains("GOOGLE_GEMINI_BASE_URL"), "{error}");
    }

    #[test]
    fn a_refusal_says_whether_the_key_the_credit_or_the_service_failed() {
        let reason = |text: &str| format!(r#"{{"error":{{"message":"{text}"}}}}"#);
        let depleted = "Your prepayment credits are depleted.";
        for (status, reply, wanted, said) in [
            (
                "401 No",
                reason("bad"),
                ServiceFailure::Key,
                "did not accept",
            ),
            (
                "403 No",
                reason("denied"),
                ServiceFailure::Key,
                "did not accept",
            ),
            (
                "402 Pay",
                reason(depleted),
                ServiceFailure::Credit,
                "Your prepayment credits are depleted. (status 402)",
            ),
            ("429 Slow", reason("slow"), ServiceFailure::Busy, "slow"),
            (
                "503 Busy",
                reason("overloaded"),
                ServiceFailure::Busy,
                "overloaded",
            ),
            (
                "400 Bad",
                reason("no drawing"),
                ServiceFailure::Other,
                "no drawing",
            ),
        ] {
            let error = refusal(status, &reply);
            let RigError::Service {
                failure,
                said: told,
            } = &error
            else {
                panic!("{status}: {error:?}");
            };
            assert_eq!(*failure, wanted, "{status}");
            assert!(told.contains(said), "{status}: {told}");
            assert_eq!(error.to_string(), format!("the image edit failed: {told}"));
        }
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

    #[test]
    fn a_reply_accepted_without_an_image_is_handed_back_whole() {
        for (body, why) in [
            ("{".to_owned(), "the reply is not an image edit"),
            (
                r#"{"status":"failed","steps":[]}"#.to_owned(),
                "the image edit returned no picture: failed",
            ),
        ] {
            let (address, server) = serve("200 OK", body.clone());
            let reply = ImageEditor::ask(
                &editor(&address),
                &Rgb8::new(2, 3, [9; 3]),
                "draw",
                (16, 32),
            )
            .unwrap();
            server.join().unwrap();
            let unread = reply.unread.clone().unwrap();
            assert_eq!((unread.body, unread.why.as_str()), (body.into_bytes(), why));
            assert!(reply.images.is_empty());
            assert!(reply.picture().unwrap_err().to_string().contains(why));
        }
    }
}
