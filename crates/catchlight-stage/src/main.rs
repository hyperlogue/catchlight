use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use catchlight_stage::camera::{Camera, CameraChoice, cameras};
use catchlight_stage::phone::{Phone, PhoneApp};
use catchlight_stage::show::{PreviewFrame, Report, Show};
use catchlight_stage::tracking::{Status, Tracking};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    PathPromptOptions, Render, RenderImage, SharedString, Styled, StyledImage, Task, Window,
    WindowOptions, div, img, px,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

/// The frame handed to streaming software, in pixels.
const FRAME: (u32, u32) = (1920, 1080);
/// The sidebar's width, in logical pixels.
const SIDEBAR: f32 = 280.0;

struct StageWindow {
    show: Show,
    model: Option<PathBuf>,
    problem: Option<SharedString>,
    /// The newest preview frame, then the two the window last painted: gpui
    /// keeps a texture per image until told to drop it, and must not be told
    /// while a frame it painted is still on screen.
    latest: Option<Arc<RenderImage>>,
    shown: Option<Arc<RenderImage>>,
    previous: Option<Arc<RenderImage>>,
    room: (u32, u32),
    cameras: Vec<CameraChoice>,
    /// Where the phone is, for tracking from an app on it.
    phone_ip: Entity<InputState>,
    tracking: Option<Tracking>,
    /// What tracking follows, as the performer chose it.
    tracked: SharedString,
    /// Why tracking could not start.
    refused: Option<SharedString>,
    /// Whether the puppet moves as the performer's reflection.
    mirrored: bool,
    _reports: Task<()>,
}

impl StageWindow {
    fn new(model: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let show = Show::start(FRAME.0, FRAME.1);
        if let Some(path) = model {
            show.open(path);
        }
        let reports = show.reports();
        // The process exits as soon as quit handlers return, which would
        // otherwise cut the show's thread off while it releases the GPU.
        cx.on_app_quit(|this, _| {
            this.show.stop();
            async {}
        })
        .detach();
        let listening = cx.spawn_in(window, async move |this, cx| {
            while let Ok(report) = reports.recv().await {
                let heard = this.update(cx, |this, cx| {
                    this.hear(report);
                    cx.notify();
                });
                if heard.is_err() {
                    break;
                }
            }
        });
        Self {
            show,
            model: None,
            problem: None,
            latest: None,
            shown: None,
            previous: None,
            room: (0, 0),
            cameras: cameras(),
            phone_ip: cx.new(|cx| InputState::new(window, cx).placeholder("Phone's IP address")),
            tracking: None,
            tracked: SharedString::default(),
            refused: None,
            mirrored: true,
            _reports: listening,
        }
    }

    fn hear(&mut self, report: Report) {
        match report {
            Report::Opened(path) => {
                self.model = Some(path);
                self.problem = None;
            }
            Report::Failed(problem) => self.problem = Some(problem.into()),
            // Read from the show when drawn.
            Report::Obs => {}
            Report::Frame(PreviewFrame {
                width,
                height,
                bgra,
            }) => {
                if let Some(pixels) = RgbaImage::from_raw(width, height, bgra) {
                    let frames: SmallVec<[Frame; 1]> = SmallVec::from_elem(Frame::new(pixels), 1);
                    self.latest = Some(Arc::new(RenderImage::new(frames)));
                }
            }
        }
    }

    fn choose_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open model".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                this.update(cx, |this, _| this.show.open(path)).ok();
            }
        })
        .detach();
    }
}

impl StageWindow {
    fn track(&mut self, choice: CameraChoice) {
        // The camera in use is released before it is opened again.
        self.tracking = None;
        self.refused = None;
        self.tracked = "the camera".into();
        self.tracking = Some(Tracking::start(
            move || Camera::open(&choice),
            self.show.inputs(),
            self.mirrored,
        ));
    }

    fn track_phone(&mut self, app: PhoneApp, cx: &Context<Self>) {
        let typed = self.phone_ip.read(cx).value();
        let Ok(ip) = typed.trim().parse::<IpAddr>() else {
            self.refused = Some(format!("{:?} is not an IP address", typed.trim()).into());
            return;
        };
        // The port in use is released before it is bound again.
        self.tracking = None;
        self.refused = None;
        self.tracked = format!("{} at {ip}", app.name()).into();
        self.tracking = Some(Tracking::follow(
            move || Phone::open(app, ip),
            self.show.inputs(),
            self.mirrored,
        ));
    }

    fn tracking_status(&self) -> SharedString {
        if let Some(refused) = &self.refused {
            return refused.clone();
        }
        match self.tracking.as_ref().map(Tracking::status) {
            None | Some(Status::Stopped) => "Not tracking".into(),
            Some(Status::Starting) => format!("Waiting for {}…", self.tracked).into(),
            Some(Status::Tracking) => "Tracking".into(),
            Some(Status::NoFace) => "No face in view".into(),
            Some(Status::Failed(problem)) => format!("Tracking failed: {problem}").into(),
        }
    }
}

impl Render for StageWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        let viewport = window.viewport_size();
        let room = (
            ((f32::from(viewport.width) - SIDEBAR).max(1.0) * scale) as u32,
            (f32::from(viewport.height).max(1.0) * scale) as u32,
        );
        if room != self.room {
            self.room = room;
            self.show.set_preview_room(room.0, room.1);
        }

        if let Some(latest) = &self.latest
            && self.shown.as_ref().map(|shown| shown.id) != Some(latest.id)
        {
            if let Some(stale) = self.previous.take() {
                window.drop_image(stale).ok();
            }
            self.previous = self.shown.replace(Arc::clone(latest));
        }

        let preview = match &self.shown {
            Some(frame) => img(Arc::clone(frame))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Label::new("Open a model to perform it"))
                .into_any_element(),
        };
        let model = self
            .model
            .as_ref()
            .and_then(|path| path.file_name())
            .map_or_else(
                || SharedString::from("No model open"),
                |name| name.to_string_lossy().into_owned().into(),
            );

        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(preview),
            )
            .child(
                v_flex()
                    .id("sidebar")
                    .w(px(SIDEBAR))
                    .flex_none()
                    .h_full()
                    .p_4()
                    .gap_3()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(Label::new("Model"))
                    .child(Label::new(model))
                    .child(
                        Button::new("open-model")
                            .label("Open model…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.choose_model(window, cx);
                            })),
                    )
                    .children(self.problem.clone().map(Label::new))
                    .child(Label::new("Tracking"))
                    .children(self.cameras.iter().enumerate().map(|(i, choice)| {
                        let choice = choice.clone();
                        Button::new(("camera", i))
                            .label(choice.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.track(choice.clone());
                                cx.notify();
                            }))
                    }))
                    .children(
                        self.cameras
                            .is_empty()
                            .then(|| Label::new("No camera found")),
                    )
                    .child(
                        Button::new("find-cameras")
                            .label("Look for cameras")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cameras = cameras();
                                cx.notify();
                            })),
                    )
                    .child(Input::new(&self.phone_ip))
                    .child(h_flex().gap_2().children(
                        [PhoneApp::IFacialMocap, PhoneApp::VtubeStudio].map(|app| {
                            Button::new(app.name())
                                .label(app.name())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.track_phone(app, cx);
                                    cx.notify();
                                }))
                        }),
                    ))
                    .children(self.tracking.is_some().then(|| {
                        Button::new("stop-tracking")
                            .label("Stop tracking")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tracking = None;
                                cx.notify();
                            }))
                    }))
                    .child(
                        Switch::new("mirror")
                            .label("Mirror")
                            .checked(self.mirrored)
                            .on_click(cx.listener(|this, mirrored: &bool, _, cx| {
                                this.mirrored = *mirrored;
                                if let Some(tracking) = &this.tracking {
                                    tracking.set_mirrored(*mirrored);
                                }
                                cx.notify();
                            })),
                    )
                    .child(Label::new(self.tracking_status()))
                    .child(Label::new("OBS"))
                    .child(Label::new(SharedString::from(
                        self.show.obs_status().to_string(),
                    ))),
            )
    }
}

fn main() {
    let model = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let opened = gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                window.set_window_title("Catchlight Stage");
                cx.new(|cx| StageWindow::new(model, window, cx))
            });
            if let Err(error) = opened {
                eprintln!("catchlight-stage: {error}");
                cx.quit();
            }
        });
}
