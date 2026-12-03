use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use catchlight_stage::camera::{Camera, CameraChoice, cameras};
use catchlight_stage::phone::{Phone, PhoneApp};
use catchlight_stage::shot::{RESOLUTIONS, Resolution, Shot, Subject, Subjects};
use catchlight_stage::show::{PreviewFrame, Report, Show};
use catchlight_stage::tracking::{Status, Tracking};
use catchlight_ui::gpui_kit;
use catchlight_ui::viewport::Viewport;
use glam::Vec2;
use gpui_kit::base::Selectable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, PathPromptOptions, Pixels, Point,
    Render, RenderImage, Rgba, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledImage, Task, Window, WindowOptions, div, img, px,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

/// The sidebar's width, in logical pixels.
const SIDEBAR: f32 = 280.0;
/// How much closer one logical pixel of scrolling brings the camera, as a
/// power of e.
const SCROLL_ZOOM: f32 = 0.005;
/// How much closer a zoom button brings the camera.
const ZOOM_STEP: f32 = 1.25;
/// Set to `images` to preview through images even where a viewport works.
const PREVIEW_VAR: &str = "CATCHLIGHT_STAGE_PREVIEW";

struct StageWindow {
    show: Show,
    /// Where the show presents its frames; without one it sends them as
    /// images.
    viewport: Option<Viewport>,
    /// What the viewport shows around the frame, as last sent to the show.
    background: Option<[f32; 3]>,
    model: Option<PathBuf>,
    problem: Option<SharedString>,
    /// The newest preview frame, then the two the window last painted: gpui
    /// keeps a texture per image until told to drop it, and must not be told
    /// while a frame it painted is still on screen.
    latest: Option<Arc<RenderImage>>,
    shown: Option<Arc<RenderImage>>,
    previous: Option<Arc<RenderImage>>,
    room: (u32, u32),
    /// The size of the frames handed to streaming software.
    output: Resolution,
    shot: Shot,
    /// Where the open model's body lies; `None` until one opens.
    subjects: Option<Subjects>,
    /// The frame's height as the window shows it, in logical pixels.
    shown_height: f32,
    /// Where the pointer was when the preview last moved under a drag.
    dragged_from: Option<Point<Pixels>>,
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
        let output = RESOLUTIONS[0];
        let viewport = if std::env::var_os(PREVIEW_VAR).is_some_and(|value| value == "images") {
            None
        } else {
            Viewport::new(window, cx)
                .inspect_err(|error| eprintln!("catchlight-stage: previewing as images: {error}"))
                .ok()
        };
        let show = Show::start(
            output.width,
            output.height,
            viewport.as_ref().map(Viewport::target),
        );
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
            viewport,
            background: None,
            model: None,
            problem: None,
            latest: None,
            shown: None,
            previous: None,
            room: (0, 0),
            output,
            shot: Shot::default(),
            subjects: None,
            shown_height: 1.0,
            dragged_from: None,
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
            Report::Opened(path, subjects) => {
                self.model = Some(path);
                self.subjects = Some(subjects);
                if !self.frames(&self.shot.subject) {
                    self.set_shot(self.shot.of_subject(Subject::FullBody));
                }
                self.problem = None;
            }
            Report::Failed(problem) => self.problem = Some(problem.into()),
            Report::NoViewport(why) => {
                eprintln!("catchlight-stage: previewing as images: {why}");
                self.viewport = None;
            }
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
    fn set_shot(&mut self, shot: Shot) {
        self.shot = shot.clone();
        self.show.set_shot(shot);
    }

    fn set_output(&mut self, output: Resolution) {
        self.output = output;
        self.show.set_output(output.width, output.height);
    }

    /// Whether the open model shows where `subject` lies. Before a model
    /// opens, every standard subject is offered.
    fn frames(&self, subject: &Subject) -> bool {
        self.subjects
            .as_ref()
            .is_none_or(|subjects| subjects.get(subject).is_some())
    }

    /// The subjects to offer: the standard ones the model shows, then its
    /// author's own zones.
    fn offered(&self) -> Vec<Subject> {
        let custom = self.subjects.iter().flat_map(|s| s.custom.keys());
        Subject::STANDARD
            .into_iter()
            .filter(|subject| self.frames(subject))
            .chain(custom.cloned().map(Subject::Custom))
            .collect()
    }

    fn drag(&mut self, to: Point<Pixels>) {
        let Some(from) = self.dragged_from.replace(to) else {
            return;
        };
        let moved = Vec2::new(f32::from(to.x - from.x), f32::from(from.y - to.y));
        self.set_shot(self.shot.panned(moved / self.shown_height.max(1.0)));
    }
}

fn subject_name(subject: &Subject) -> SharedString {
    match subject {
        Subject::Head => "Head".into(),
        Subject::Bust => "Bust".into(),
        Subject::WaistUp => "Waist up".into(),
        Subject::FullBody => "Full body".into(),
        Subject::Custom(key) => key.clone().into(),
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

impl StageWindow {
    /// `area` set up to hold the preview: it fills the room beside the
    /// sidebar, and dragging moves the camera and scrolling zooms it.
    fn preview_area<E>(area: E, cx: &mut Context<Self>) -> E
    where
        E: InteractiveElement + Styled,
    {
        area.flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.dragged_from = Some(event.position);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag(event.position);
                    cx.notify();
                } else {
                    this.dragged_from = None;
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.dragged_from = None;
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let scrolled = f32::from(event.delta.pixel_delta(px(16.0)).y);
                this.set_shot(this.shot.zoomed((scrolled * SCROLL_ZOOM).exp()));
                cx.notify();
            }))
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
        self.shown_height = (f32::from(viewport.height)).min(
            (f32::from(viewport.width) - SIDEBAR) * self.output.height as f32
                / self.output.width as f32,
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

        let background = Rgba::from(cx.theme().background);
        let background = [background.r, background.g, background.b];
        if self.background != Some(background) {
            self.background = Some(background);
            self.show.set_preview_background(background);
        }
        let waiting = || {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(Label::new("Open a model to perform it"))
        };
        let preview = match (&self.viewport, &self.shown) {
            (Some(viewport), _) => Self::preview_area(viewport.element(), cx)
                .children(self.model.is_none().then(waiting))
                .into_any_element(),
            (None, Some(frame)) => Self::preview_area(div(), cx)
                .child(
                    img(Arc::clone(frame))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            (None, None) => Self::preview_area(div(), cx)
                .child(waiting())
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
            .child(preview)
            .child(
                v_flex()
                    .id("sidebar")
                    .w(px(SIDEBAR))
                    .flex_none()
                    .h_full()
                    .overflow_y_scroll()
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
                    .child(Label::new("Output"))
                    .children(RESOLUTIONS.iter().enumerate().map(|(i, &output)| {
                        Button::new(("output", i))
                            .label(output.name)
                            .selected(output == self.output)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_output(output);
                                cx.notify();
                            }))
                    }))
                    .child(Label::new("Camera"))
                    .child(h_flex().gap_2().flex_wrap().children(
                        self.offered().into_iter().enumerate().map(|(i, subject)| {
                            Button::new(("subject", i))
                                .label(subject_name(&subject))
                                .selected(self.shot.subject == subject)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_shot(this.shot.of_subject(subject.clone()));
                                    cx.notify();
                                }))
                        }),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Button::new("zoom-out").label("−").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.set_shot(this.shot.zoomed(ZOOM_STEP.recip()));
                                    cx.notify();
                                },
                            )))
                            .child(Button::new("zoom-in").label("+").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.set_shot(this.shot.zoomed(ZOOM_STEP));
                                    cx.notify();
                                },
                            )))
                            .child(
                                Button::new("reset-shot")
                                    .label("Reset")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_shot(
                                            this.shot.of_subject(this.shot.subject.clone()),
                                        );
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Switch::new("follow")
                            .label("Follow the puppet")
                            .checked(self.shot.follow)
                            .on_click(cx.listener(|this, follow: &bool, _, cx| {
                                this.set_shot(Shot {
                                    follow: *follow,
                                    ..this.shot.clone()
                                });
                                cx.notify();
                            })),
                    )
                    .child(Label::new("Drag the preview to move, scroll to zoom"))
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
