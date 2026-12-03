//! Handing the show's frames to OBS, through the Catchlight Stage source
//! the OBS plugin adds.

use catchlight_frame_share::{Sender, Sent, Sharing, Unavailable};
use catchlight_wgpu::GpuContext;

/// Whether frames reach OBS, in the performer's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObsStatus {
    Waiting,
    /// Sending to this many Catchlight Stage sources.
    Sending(usize),
    Unavailable(String),
}

impl std::fmt::Display for ObsStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Waiting => f.write_str("Waiting for OBS"),
            Self::Sending(1) => f.write_str("Sending to OBS"),
            Self::Sending(sources) => write!(f, "Sending to OBS ({sources} sources)"),
            Self::Unavailable(why) => write!(f, "Cannot send to OBS: {why}"),
        }
    }
}

/// The device a show draws on, opened so its frames can be shared where
/// the GPU allows.
#[derive(Debug)]
pub struct Gpu {
    /// Kept to make surfaces the adapter can present to.
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub sharing: Result<Sharing, Unavailable>,
}

impl Gpu {
    pub async fn open() -> Result<Self, String> {
        let (instance, adapter) = GpuContext::headless_adapter()
            .await
            .map_err(|error| error.to_string())?;
        let desc = GpuContext::device_descriptor(&adapter);
        let opened = catchlight_frame_share::request_device(&adapter, &desc)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            instance,
            adapter,
            device: opened.device,
            queue: opened.queue,
            sharing: opened.sharing,
        })
    }
}

/// The show's link to OBS.
#[derive(Debug)]
pub struct Obs {
    sender: Result<Sender, Unavailable>,
    /// Why the last frame could not be sent, while that lasts.
    failing: Option<Unavailable>,
}

impl Obs {
    /// Starts listening for OBS, if frames from `gpu` can be shared.
    #[must_use]
    pub fn listen(gpu: &Gpu) -> Self {
        let sender = gpu
            .sharing
            .clone()
            .and_then(|sharing| Sender::listen(&sharing));
        Self {
            sender,
            failing: None,
        }
    }

    /// Takes in sources that connected or left, without a frame to send.
    pub fn idle(&mut self) {
        if let Ok(sender) = &mut self.sender {
            sender.listen_once();
        }
    }

    /// Sends `frame` to every connected source. Costs nothing when none is.
    pub fn send(&mut self, queue: &wgpu::Queue, frame: &wgpu::Texture) {
        if let Ok(sender) = &mut self.sender {
            self.failing = match sender.send(queue, frame) {
                Sent::Failed(why) => Some(why),
                Sent::NoReceiver | Sent::Dropped | Sent::Presented { .. } => None,
            };
        }
    }

    #[must_use]
    pub fn status(&self) -> ObsStatus {
        if let Some(why) = &self.failing {
            return ObsStatus::Unavailable(why.to_string());
        }
        match &self.sender {
            Err(why) => ObsStatus::Unavailable(why.to_string()),
            Ok(sender) => match sender.receivers() {
                0 => ObsStatus::Waiting,
                sources => ObsStatus::Sending(sources),
            },
        }
    }
}
