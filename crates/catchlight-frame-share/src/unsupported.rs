//! Platforms without frame sharing yet. Windows (NT shared handles) and
//! macOS (`IOSurface`) each get a module of their own beside `linux`, with
//! these same names.

use std::io;
use std::path::{Path, PathBuf};

use crate::Unavailable;
use crate::protocol::MAX_MESSAGE;

const NOT_YET: &str = "sending to OBS is not available on this platform yet";

#[cfg(feature = "send")]
pub async fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue, Result<Exporter, Unavailable>), wgpu::RequestDeviceError> {
    let (device, queue) = adapter.request_device(desc).await?;
    Ok((device, queue, Err(Unavailable::new(NOT_YET))))
}

pub fn default_address() -> Result<PathBuf, Unavailable> {
    Err(Unavailable::new(NOT_YET))
}

#[derive(Debug)]
pub enum Handle {}

#[cfg(feature = "send")]
#[derive(Debug, Clone)]
pub enum Exporter {}

#[cfg(feature = "send")]
#[derive(Debug)]
pub struct ExportedBuffer {
    pub texture: wgpu::Texture,
    pub fd: Handle,
    pub offset: u32,
    pub stride: u32,
    pub modifier: u64,
}

#[cfg(feature = "send")]
impl Exporter {
    pub const fn device(&self) -> &wgpu::Device {
        match *self {}
    }

    pub const fn modifiers(&self, _: u32, _: u32) -> Vec<u64> {
        match *self {}
    }

    pub const fn export(&self, _: u32, _: u32, _: &[u64]) -> Result<ExportedBuffer, Unavailable> {
        match *self {}
    }

    pub const fn take_back(&self, _: &wgpu::Texture) -> wgpu::CommandBuffer {
        match *self {}
    }

    pub const fn hand_over(&self, _: &wgpu::Texture) -> wgpu::CommandBuffer {
        match *self {}
    }
}

#[cfg(feature = "send")]
#[derive(Debug)]
pub enum Listener {}

#[cfg(feature = "send")]
impl Listener {
    pub fn bind(_: &Path) -> Result<Self, Unavailable> {
        Err(Unavailable::new(NOT_YET))
    }

    pub const fn path(&self) -> &Path {
        match *self {}
    }

    pub const fn accept(&self) -> io::Result<Option<Connection>> {
        match *self {}
    }
}

#[derive(Debug)]
#[expect(dead_code, reason = "no connection exists to receive on")]
pub enum Received {
    Message(usize, Vec<Handle>),
    Nothing,
    Closed,
}

#[derive(Debug)]
pub enum Connection {}

impl Connection {
    pub fn connect(_: &Path) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, NOT_YET))
    }

    pub const fn send(&self, _: &[u8], _: &[&Handle]) -> io::Result<()> {
        match *self {}
    }

    pub const fn receive(&self, _: &mut [u8; MAX_MESSAGE]) -> io::Result<Received> {
        match *self {}
    }
}
