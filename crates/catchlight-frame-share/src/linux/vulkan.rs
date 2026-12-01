//! Vulkan images exported as DMA-BUFs, on a device wgpu drives.
//!
//! This is where the crate's unsafe Vulkan code lives. wgpu opens the
//! device and owns its queue; this module only adds the extensions export
//! needs, makes images wgpu then adopts, and records the two barriers wgpu
//! cannot express: handing a written image to another process and taking
//! it back.

use std::ffi::CStr;
use std::os::fd::{FromRawFd, OwnedFd};

use ash::vk;
use wgpu::hal::api::Vulkan;

use crate::Unavailable;
use crate::protocol::MODIFIER_LINEAR;

/// The shared buffers' format: R, G, B, A bytes, matching DRM `ABGR8888`.
/// Stage's sRGB-encoded frames are copied in unchanged.
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const WGPU_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// A frame size every exporting driver can share, to ask about at startup.
const PROBE_SIDE: u32 = 256;

/// How a device can lay out an exported image.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tiling {
    /// `VK_EXT_image_drm_format_modifier`: the driver picks one of these
    /// and reports which.
    Modifiers,
    /// No modifier extension: only a linear image has a layout another
    /// process can be told.
    Linear,
}

/// What a device opened by [`request_device`] can share.
#[derive(Debug, Clone)]
pub struct Exporter {
    device: wgpu::Device,
    tiling: Tiling,
    /// `VK_EXT_queue_family_foreign` is enabled.
    foreign: bool,
}

/// Opens a device like `adapter.request_device(desc)` with what exporting
/// DMA-BUFs needs switched on, and says whether it can share.
pub async fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue, Result<Exporter, Unavailable>), wgpu::RequestDeviceError> {
    let plan = match plan(adapter) {
        Ok(plan) => plan,
        Err(why) => {
            let (device, queue) = adapter.request_device(desc).await?;
            return Ok((device, queue, Err(why)));
        }
    };
    let opened = open(adapter, desc, &plan);
    match opened {
        Ok((device, queue)) => {
            let exporter = Exporter {
                device: device.clone(),
                tiling: plan.tiling,
                foreign: plan.foreign,
            };
            // Some drivers (lavapipe among them) list the extensions but can
            // only import DMA-BUFs, not export them.
            let exporter = if exporter.modifiers(PROBE_SIDE, PROBE_SIDE).is_empty() {
                Err(Unavailable::new(
                    "the GPU's Vulkan driver cannot export images as DMA-BUFs",
                ))
            } else {
                Ok(exporter)
            };
            Ok((device, queue, exporter))
        }
        Err(why) => {
            let (device, queue) = adapter.request_device(desc).await?;
            Ok((device, queue, Err(why)))
        }
    }
}

struct Plan {
    extensions: Vec<&'static CStr>,
    tiling: Tiling,
    foreign: bool,
}

fn plan(adapter: &wgpu::Adapter) -> Result<Plan, Unavailable> {
    // SAFETY: the guard is only used to read the adapter's reported
    // capabilities and is dropped before this function returns.
    let hal = unsafe { adapter.as_hal::<Vulkan>() }
        .ok_or_else(|| Unavailable::new("the GPU is not driven through Vulkan"))?;
    let caps = hal.physical_device_capabilities();
    let mut extensions = Vec::new();
    for required in [
        ash::khr::external_memory_fd::NAME,
        ash::ext::external_memory_dma_buf::NAME,
    ] {
        if !caps.supports_extension(required) {
            return Err(Unavailable::new(format!(
                "the GPU's Vulkan driver lacks {}",
                required.to_string_lossy()
            )));
        }
        extensions.push(required);
    }
    let tiling = if caps.supports_extension(ash::ext::image_drm_format_modifier::NAME) {
        extensions.push(ash::ext::image_drm_format_modifier::NAME);
        // Required by the modifier extension, and core only from 1.2.
        if caps.supports_extension(ash::khr::image_format_list::NAME) {
            extensions.push(ash::khr::image_format_list::NAME);
        }
        Tiling::Modifiers
    } else {
        Tiling::Linear
    };
    let foreign = caps.supports_extension(ash::ext::queue_family_foreign::NAME);
    if foreign {
        extensions.push(ash::ext::queue_family_foreign::NAME);
    }
    Ok(Plan {
        extensions,
        tiling,
        foreign,
    })
}

fn open(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
    plan: &Plan,
) -> Result<(wgpu::Device, wgpu::Queue), Unavailable> {
    let extensions = plan.extensions.clone();
    let open = {
        // SAFETY: the guard lives only for this block, while the hal
        // adapter opens a device; wgpu keeps using the adapter afterwards.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }
            .ok_or_else(|| Unavailable::new("the GPU is not driven through Vulkan"))?;
        let add: Box<wgpu::hal::vulkan::CreateDeviceCallback<'_>> = Box::new(move |args| {
            for extension in extensions {
                if !args.extensions.contains(&extension) {
                    args.extensions.push(extension);
                }
            }
        });
        // SAFETY: `open_with_callback` has `Adapter::open`'s contract plus
        // the callback's: the features and limits are the caller's
        // descriptor, which wgpu validates against the same adapter, and the
        // callback only adds extensions `plan` found the adapter supports.
        unsafe {
            hal.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(add),
            )
        }
        .map_err(|error| Unavailable::new(format!("could not open the GPU for sharing: {error}")))?
    };
    // SAFETY: `open` was made by this adapter's hal adapter with exactly
    // `desc`'s features and limits.
    unsafe { adapter.create_device_from_hal(open, desc) }
        .map_err(|error| Unavailable::new(format!("could not open the GPU for sharing: {error}")))
}

/// One exported image: the texture wgpu writes, and how another process
/// finds its memory.
#[derive(Debug)]
pub struct ExportedBuffer {
    pub texture: wgpu::Texture,
    pub handle: OwnedFd,
    pub offset: u32,
    pub stride: u32,
    pub modifier: u64,
}

impl Exporter {
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The modifiers this device can export a `width` x `height` image
    /// with, best first by the driver's own order.
    pub fn modifiers(&self, width: u32, height: u32) -> Vec<u64> {
        let Ok(raw) = Raw::of(&self.device) else {
            return Vec::new();
        };
        match self.tiling {
            Tiling::Linear => {
                if raw.exportable(width, height, vk::ImageTiling::LINEAR, None) {
                    vec![MODIFIER_LINEAR]
                } else {
                    Vec::new()
                }
            }
            Tiling::Modifiers => raw
                .single_plane_modifiers()
                .into_iter()
                .filter(|&modifier| {
                    raw.exportable(
                        width,
                        height,
                        vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
                        Some(modifier),
                    )
                })
                .collect(),
        }
    }

    /// Makes a shareable `width` x `height` image laid out by one of
    /// `modifiers`, which must come from [`Self::modifiers`] at this size.
    pub fn export(
        &self,
        width: u32,
        height: u32,
        modifiers: &[u64],
    ) -> Result<ExportedBuffer, Unavailable> {
        if width == 0 || height == 0 {
            return Err(Unavailable::new("a shared buffer cannot be empty"));
        }
        let tiling = match self.tiling {
            Tiling::Linear if modifiers.contains(&MODIFIER_LINEAR) => vk::ImageTiling::LINEAR,
            Tiling::Linear => {
                return Err(Unavailable::new(
                    "the GPU can only share linear buffers and the receiver does not take them",
                ));
            }
            Tiling::Modifiers if modifiers.is_empty() => {
                return Err(Unavailable::new("no buffer layout suits both ends"));
            }
            Tiling::Modifiers => vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
        };
        let raw = Raw::of(&self.device)?;
        let image = raw.create_image(width, height, tiling, modifiers)?;
        let (handle, offset, stride, modifier) = image.export(tiling)?;
        let texture = image.into_texture(&self.device, width, height)?;
        Ok(ExportedBuffer {
            texture,
            handle,
            offset,
            stride,
            modifier,
        })
    }

    /// Records, into its own command buffer, that `texture` may be
    /// overwritten without keeping its contents. It must come before the
    /// commands that write it this frame.
    pub fn take_back(&self, texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        self.barrier(texture, Handoff::TakeBack)
    }

    /// Records, into its own command buffer, the release of a written
    /// `texture` to whichever process imports it.
    pub fn hand_over(&self, texture: &wgpu::Texture) -> wgpu::CommandBuffer {
        self.barrier(texture, Handoff::HandOver)
    }

    fn barrier(&self, texture: &wgpu::Texture, handoff: Handoff) -> wgpu::CommandBuffer {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame share handoff"),
            });
        let raw = Raw::of(&self.device).ok();
        // SAFETY: only an image this exporter made is handed here (see
        // `Sender`), so its handle is a live VkImage on this device; the
        // guard is dropped before the encoder is touched again.
        let image = unsafe { texture.as_hal::<Vulkan>() }.map(|texture| {
            // SAFETY: the handle is only recorded into a barrier, never
            // destroyed.
            unsafe { texture.raw_handle() }
        });
        if let (Some(raw), Some(image)) = (raw, image) {
            let foreign = if self.foreign {
                vk::QUEUE_FAMILY_FOREIGN_EXT
            } else {
                vk::QUEUE_FAMILY_EXTERNAL
            };
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            let (barrier, source_stage, destination_stage) = match handoff {
                // The old contents are discarded, so no ownership transfer
                // is needed to take the image back; only the layout wgpu
                // believes the image is in.
                Handoff::TakeBack => (
                    vk::ImageMemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::empty())
                        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED),
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    vk::PipelineStageFlags::TRANSFER,
                ),
                Handoff::HandOver => (
                    vk::ImageMemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                        .dst_access_mask(vk::AccessFlags::empty())
                        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(raw.family)
                        .dst_queue_family_index(foreign),
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                ),
            };
            let barrier = barrier.image(image).subresource_range(range);
            // SAFETY: the callback records one pipeline barrier into the
            // command buffer wgpu has open for this encoder, touches no wgpu
            // state, and does not end the buffer.
            unsafe {
                encoder.as_hal_mut::<Vulkan, _, _>(|encoder| {
                    if let Some(encoder) = encoder {
                        raw.device.cmd_pipeline_barrier(
                            encoder.raw_handle(),
                            source_stage,
                            destination_stage,
                            vk::DependencyFlags::empty(),
                            &[],
                            &[],
                            &[barrier],
                        );
                    }
                });
            }
        }
        encoder.finish()
    }
}

#[derive(Debug, Clone, Copy)]
enum Handoff {
    TakeBack,
    HandOver,
}

/// The raw Vulkan objects behind a wgpu device, cloned out of wgpu's guard.
struct Raw {
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    device: ash::Device,
    family: u32,
}

impl Raw {
    fn of(device: &wgpu::Device) -> Result<Self, Unavailable> {
        // SAFETY: the handles are copied out and the guard dropped at once.
        // `ash::Instance` and `ash::Device` are tables of function pointers
        // over handles wgpu keeps alive for as long as `device` lives, and
        // every caller holds `device` (or a texture of it) while using them.
        let hal = unsafe { device.as_hal::<Vulkan>() }
            .ok_or_else(|| Unavailable::new("the GPU is not driven through Vulkan"))?;
        Ok(Self {
            instance: hal.shared_instance().raw_instance().clone(),
            physical: hal.raw_physical_device(),
            device: hal.raw_device().clone(),
            family: hal.queue_family_index(),
        })
    }

    fn single_plane_modifiers(&self) -> Vec<u64> {
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: a valid physical device of this instance, and a chain of
        // structures the call is specified to fill.
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical,
                FORMAT,
                &mut properties,
            );
        }
        let count = list.drm_format_modifier_count as usize;
        let mut modifiers = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut modifiers);
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: as above, now with room for `count` entries, which the
        // driver reported a moment ago and does not exceed.
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical,
                FORMAT,
                &mut properties,
            );
        }
        let filled = (list.drm_format_modifier_count as usize).min(modifiers.len());
        modifiers
            .iter()
            .take(filled)
            .filter(|modifier| {
                modifier.drm_format_modifier_plane_count == 1
                    && modifier
                        .drm_format_modifier_tiling_features
                        .contains(vk::FormatFeatureFlags::TRANSFER_DST)
            })
            .map(|modifier| modifier.drm_format_modifier)
            .collect()
    }

    fn exportable(
        &self,
        width: u32,
        height: u32,
        tiling: vk::ImageTiling,
        modifier: Option<u64>,
    ) -> bool {
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut drm = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(modifier.unwrap_or_default())
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let mut info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(FORMAT)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(tiling)
            .usage(vk::ImageUsageFlags::TRANSFER_DST)
            .push_next(&mut external);
        if modifier.is_some() {
            info = info.push_next(&mut drm);
        }
        let mut external_properties = vk::ExternalImageFormatProperties::default();
        let mut properties =
            vk::ImageFormatProperties2::default().push_next(&mut external_properties);
        // SAFETY: a valid physical device and well-formed input and output
        // chains, all living across the call.
        let supported = unsafe {
            self.instance.get_physical_device_image_format_properties2(
                self.physical,
                &info,
                &mut properties,
            )
        };
        let extent = properties.image_format_properties.max_extent;
        supported.is_ok()
            && extent.width >= width
            && extent.height >= height
            && external_properties
                .external_memory_properties
                .external_memory_features
                .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
    }

    fn create_image(
        self,
        width: u32,
        height: u32,
        tiling: vk::ImageTiling,
        modifiers: &[u64],
    ) -> Result<OwnedImage, Unavailable> {
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut list =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(modifiers);
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(FORMAT)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(tiling)
            .usage(vk::ImageUsageFlags::TRANSFER_DST)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external);
        if tiling == vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT {
            info = info.push_next(&mut list);
        }
        // SAFETY: a well-formed create info for a device that enabled the
        // external-memory (and, for modifier tiling, modifier) extensions.
        let image = unsafe { self.device.create_image(&info, None) }
            .map_err(|error| Unavailable::new(format!("could not make a shared image: {error}")))?;
        let mut owned = OwnedImage {
            raw: self,
            image,
            memory: vk::DeviceMemory::null(),
        };
        owned.allocate()?;
        Ok(owned)
    }
}

/// An image and its dedicated memory, destroyed on drop until wgpu adopts
/// them.
struct OwnedImage {
    raw: Raw,
    image: vk::Image,
    memory: vk::DeviceMemory,
}

impl OwnedImage {
    fn allocate(&mut self) -> Result<(), Unavailable> {
        let device = &self.raw.device;
        // SAFETY: `self.image` is a live image of `device`.
        let requirements = unsafe { device.get_image_memory_requirements(self.image) };
        // SAFETY: a valid physical device of this instance.
        let types = unsafe {
            self.raw
                .instance
                .get_physical_device_memory_properties(self.raw.physical)
        };
        let usable = |index: usize| requirements.memory_type_bits & (1 << index) != 0;
        let count = (types.memory_type_count as usize).min(types.memory_types.len());
        let local = (0..count).find(|&index| {
            usable(index)
                && types.memory_types.get(index).is_some_and(|kind| {
                    kind.property_flags
                        .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
                })
        });
        let Some(index) = local.or_else(|| (0..count).find(|&index| usable(index))) else {
            return Err(Unavailable::new("no GPU memory can hold a shared image"));
        };
        let mut export = vk::ExportMemoryAllocateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(self.image);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(index as u32)
            .push_next(&mut export)
            .push_next(&mut dedicated);
        // SAFETY: a well-formed allocation of a type the image accepts.
        self.memory = unsafe { device.allocate_memory(&info, None) }.map_err(|error| {
            Unavailable::new(format!("could not allocate a shared image: {error}"))
        })?;
        // SAFETY: fresh, unbound memory sized by the image's requirements.
        unsafe { device.bind_image_memory(self.image, self.memory, 0) }
            .map_err(|error| Unavailable::new(format!("could not bind a shared image: {error}")))
    }

    /// The image's DMA-BUF and the layout of its single plane.
    fn export(&self, tiling: vk::ImageTiling) -> Result<(OwnedFd, u32, u32, u64), Unavailable> {
        let device = &self.raw.device;
        let fds = ash::khr::external_memory_fd::Device::new(&self.raw.instance, device);
        let info = vk::MemoryGetFdInfoKHR::default()
            .memory(self.memory)
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        // SAFETY: memory allocated for DMA-BUF export on a device that
        // enabled `VK_KHR_external_memory_fd`.
        let fd = unsafe { fds.get_memory_fd(&info) }.map_err(|error| {
            Unavailable::new(format!("could not export a shared image: {error}"))
        })?;
        if fd < 0 {
            return Err(Unavailable::new("the driver exported no file descriptor"));
        }
        // SAFETY: `vkGetMemoryFdKHR` returns a new descriptor that the
        // caller owns and nothing else will close.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };

        let (aspect, modifier) = if tiling == vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT {
            let modifiers =
                ash::ext::image_drm_format_modifier::Device::new(&self.raw.instance, device);
            let mut properties = vk::ImageDrmFormatModifierPropertiesEXT::default();
            // SAFETY: an image created with modifier tiling on a device that
            // enabled the modifier extension.
            unsafe {
                modifiers.get_image_drm_format_modifier_properties(self.image, &mut properties)
            }
            .map_err(|error| {
                Unavailable::new(format!("could not read a shared image's layout: {error}"))
            })?;
            (
                vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
                properties.drm_format_modifier,
            )
        } else {
            (vk::ImageAspectFlags::COLOR, MODIFIER_LINEAR)
        };
        let subresource = vk::ImageSubresource {
            aspect_mask: aspect,
            mip_level: 0,
            array_layer: 0,
        };
        // SAFETY: the subresource exists: one mip, one layer, and the aspect
        // that this tiling's layout is queried through.
        let layout = unsafe { device.get_image_subresource_layout(self.image, subresource) };
        let (Ok(offset), Ok(stride)) = (
            u32::try_from(layout.offset),
            u32::try_from(layout.row_pitch),
        ) else {
            return Err(Unavailable::new(
                "a shared image's layout does not fit the protocol",
            ));
        };
        Ok((fd, offset, stride, modifier))
    }

    fn into_texture(
        self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<wgpu::Texture, Unavailable> {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_desc = wgpu::hal::TextureDescriptor {
            label: Some("frame share buffer"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: WGPU_FORMAT,
            usage: wgpu::TextureUses::COPY_DST,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("frame share buffer"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: WGPU_FORMAT,
            usage: wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        // SAFETY: the hal device is the one this image was made on; the
        // guard is dropped before wgpu adopts the texture.
        let Some(hal) = (unsafe { device.as_hal::<Vulkan>() }) else {
            return Err(Unavailable::new("the GPU is not driven through Vulkan"));
        };
        // From here ownership of the image and memory moves into the drop
        // callback.
        let this = std::mem::ManuallyDrop::new(self);
        let (raw_device, image, memory) = (this.raw.device.clone(), this.image, this.memory);
        let destroy: wgpu::hal::DropCallback = Box::new(move || {
            // SAFETY: wgpu calls this once, after the GPU has finished with
            // the texture; nothing else refers to the image or its memory.
            unsafe {
                raw_device.destroy_image(image, None);
                raw_device.free_memory(memory, None);
            }
        });
        // SAFETY: `image` was created to match `hal_desc` (2D, one mip, one
        // sample, RGBA8 without a mutable format, transfer-destination use)
        // and is bound to `memory`, which the drop callback keeps alive and
        // frees after wgpu is done with the texture.
        let hal_texture = unsafe {
            hal.texture_from_raw(
                image,
                &hal_desc,
                Some(destroy),
                wgpu::hal::vulkan::TextureMemory::External,
            )
        };
        drop(hal);
        // SAFETY: `hal_texture` is an image of this device matching `desc`,
        // and still in the `UNDEFINED` layout it was created in, which is
        // what `UNINITIALIZED` declares. wgpu never clears an adopted
        // texture, and the sender writes the whole image before any receiver
        // is told of it.
        Ok(unsafe {
            device.create_texture_from_hal::<Vulkan>(
                hal_texture,
                &desc,
                wgpu::TextureUses::UNINITIALIZED,
            )
        })
    }
}

impl Drop for OwnedImage {
    fn drop(&mut self) {
        // SAFETY: the image and memory were made on this device, have not
        // been handed to wgpu (`into_texture` skips this drop), and no GPU
        // work has used them yet.
        unsafe {
            self.raw.device.destroy_image(self.image, None);
            if self.memory != vk::DeviceMemory::null() {
                self.raw.device.free_memory(self.memory, None);
            }
        }
    }
}
