//! The canvas as something to draw into.

use std::cell::RefCell;
use std::rc::Rc;

use wgpu::custom;
use wgpu::{SurfaceStatus, TextureFormat};

use super::context::Context;
use super::opaque;
use super::resources::{Texture, TextureHandle};

/// Frames go through a texture: colors blend in linear light, which a canvas
/// does not, and its rows run from the bottom up.
pub struct Surface {
    context: Rc<Context>,
    frame: RefCell<Option<Rc<Texture>>>,
}

impl Surface {
    pub const fn new(context: Rc<Context>) -> Self {
        Self {
            context,
            frame: RefCell::new(None),
        }
    }
}

impl custom::SurfaceInterface for Surface {
    fn get_capabilities(&self, _: &custom::DispatchAdapter) -> wgpu::SurfaceCapabilities {
        wgpu::SurfaceCapabilities {
            formats: vec![TextureFormat::Rgba8UnormSrgb],
            present_modes: vec![wgpu::PresentMode::Fifo],
            ..Default::default()
        }
    }

    fn configure(&self, _: &custom::DispatchDevice, config: &wgpu::SurfaceConfiguration) {
        let context = &self.context;
        context.canvas.set_width(config.width);
        context.canvas.set_height(config.height);
        let size = (config.width, config.height);
        let frame = Texture::new(context, config.format, size, 1);
        self.frame.replace(Some(Rc::new(frame)));
    }

    fn get_current_texture(
        &self,
    ) -> (
        Option<custom::DispatchTexture>,
        SurfaceStatus,
        custom::DispatchSurfaceOutputDetail,
    ) {
        let frame = self.frame.borrow().clone();
        let texture = frame
            .clone()
            .map(|frame| custom::DispatchTexture::custom(TextureHandle(frame)));
        let status = if self.context.is_lost() {
            // Skips the frame.
            SurfaceStatus::Timeout
        } else {
            SurfaceStatus::Good
        };
        let frame = custom::DispatchSurfaceOutputDetail::custom(Frame(frame));
        (texture, status, frame)
    }
}

/// What a queue presents.
pub struct Frame(pub Option<Rc<Texture>>);

impl custom::SurfaceOutputDetailInterface for Frame {
    fn texture_discard(&self) {}

    fn texture_release(&self) {}
}

opaque!(Surface, Frame);
