//! A second GPU device that imports shared buffers and reads them back,
//! standing in for another process.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test on any error"
)]

use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};

use ash::vk;
use catchlight_frame_share::{Opened, Plane, Pool};
use wgpu::hal::api::Vulkan;

/// Opens a sharing device on the preferred adapter of a fresh instance, or
/// says why the test cannot run here.
pub fn open() -> Result<Opened, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        display: None,
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .map_err(|error| format!("no Vulkan adapter: {error}"))?;
    let desc = wgpu::DeviceDescriptor {
        label: None,
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        memory_hints: Default::default(),
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::default(),
    };
    let info = adapter.get_info();
    eprintln!("adapter: {} ({})", info.name, info.driver);
    pollster::block_on(catchlight_frame_share::request_device(&adapter, &desc))
        .map_err(|error| format!("no device: {error}"))
}

/// Skips the calling test, saying why.
#[macro_export]
macro_rules! skip {
    ($($why:tt)*) => {{
        eprintln!("SKIPPED: {}", format!($($why)*));
        return;
    }};
}

/// An RGBA8 sRGB texture holding `pixels`, which the sender can copy from.
pub fn frame(opened: &Opened, width: u32, height: u32, pixels: &[u8]) -> wgpu::Texture {
    let texture = opened.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test frame"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write(opened, &texture, pixels);
    texture
}

pub fn write(opened: &Opened, texture: &wgpu::Texture, pixels: &[u8]) {
    opened.queue.write_texture(
        texture.as_image_copy(),
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 4),
            rows_per_image: None,
        },
        texture.size(),
    );
}

/// Distinct in every pixel and row, with partial alpha and different top
/// and bottom halves, so a flip, a swizzle or lost alpha all show.
pub fn pattern(width: u32, height: u32, salt: u8) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let top = y < height / 2;
            let alpha = if top { 255 } else { 64 + (x % 128) as u8 };
            // Premultiplied: no channel above alpha.
            let r = ((x * 3) as u8).wrapping_add(salt).min(alpha);
            let g = ((y * 5) as u8).min(alpha);
            let b = if top { 200u8.min(alpha) } else { 10 };
            pixels.extend_from_slice(&[r, g, b, alpha]);
        }
    }
    pixels
}

/// A Vulkan device of its own, on a separate instance, that imports
/// DMA-BUFs and copies them back to the CPU.
pub struct Importer {
    device: wgpu::Device,
    raw: ash::Device,
    ash_instance: ash::Instance,
    physical: vk::PhysicalDevice,
    queue: vk::Queue,
    family: u32,
    foreign: bool,
    pub modifiers: Vec<u64>,
    pub has_modifiers: bool,
}

impl Importer {
    pub fn new() -> Result<Self, String> {
        let opened = open()?;
        opened
            .sharing
            .as_ref()
            .map_err(|why| format!("importing device cannot share: {why}"))?;
        let device = opened.device;
        // SAFETY: test code; the handles are used while `device` lives.
        let hal = unsafe { device.as_hal::<Vulkan>() }.unwrap();
        let raw = hal.raw_device().clone();
        let ash_instance = hal.shared_instance().raw_instance().clone();
        let physical = hal.raw_physical_device();
        let queue = hal.raw_queue();
        let family = hal.queue_family_index();
        let foreign = hal
            .enabled_device_extensions()
            .contains(&ash::ext::queue_family_foreign::NAME);
        let has_modifiers = hal
            .enabled_device_extensions()
            .contains(&ash::ext::image_drm_format_modifier::NAME);
        drop(hal);
        let mut importer = Self {
            device,
            raw,
            ash_instance,
            physical,
            queue,
            family,
            foreign,
            modifiers: Vec::new(),
            has_modifiers,
        };
        importer.modifiers = importer.importable_modifiers();
        Ok(importer)
    }

    fn importable_modifiers(&self) -> Vec<u64> {
        if !self.has_modifiers {
            return vec![catchlight_frame_share::MODIFIER_LINEAR];
        }
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: test code.
        unsafe {
            self.ash_instance.get_physical_device_format_properties2(
                self.physical,
                vk::Format::R8G8B8A8_UNORM,
                &mut properties,
            );
        }
        let mut all = vec![
            vk::DrmFormatModifierPropertiesEXT::default();
            list.drm_format_modifier_count as usize
        ];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut all);
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: test code.
        unsafe {
            self.ash_instance.get_physical_device_format_properties2(
                self.physical,
                vk::Format::R8G8B8A8_UNORM,
                &mut properties,
            );
        }
        all.iter()
            .filter(|m| {
                m.drm_format_modifier_plane_count == 1
                    && m.drm_format_modifier_tiling_features
                        .contains(vk::FormatFeatureFlags::TRANSFER_SRC)
            })
            .map(|m| m.drm_format_modifier)
            .collect()
    }

    /// Imports buffer `index` of `pool` and returns its pixels, tightly
    /// packed, top row first.
    pub fn read(&self, pool: &Pool, index: usize) -> Vec<u8> {
        let plane: &Plane = &pool.buffers[index].planes[0];
        let (width, height) = (pool.width, pool.height);
        let fd: OwnedFd = plane.handle.try_clone().unwrap();
        let layouts = [vk::SubresourceLayout {
            offset: u64::from(plane.offset),
            size: 0,
            row_pitch: u64::from(plane.stride),
            array_pitch: 0,
            depth_pitch: 0,
        }];
        let mut explicit = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(pool.modifier)
            .plane_layouts(&layouts);
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let tiling = if self.has_modifiers {
            vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT
        } else {
            vk::ImageTiling::LINEAR
        };
        let mut info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(tiling)
            .usage(vk::ImageUsageFlags::TRANSFER_SRC)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external);
        if self.has_modifiers {
            info = info.push_next(&mut explicit);
        }
        let raw = &self.raw;
        // SAFETY: test code; every handle below is destroyed before return.
        unsafe {
            let image = raw.create_image(&info, None).unwrap();
            if !self.has_modifiers {
                let layout = raw.get_image_subresource_layout(
                    image,
                    vk::ImageSubresource {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        array_layer: 0,
                    },
                );
                assert_eq!(
                    layout.row_pitch,
                    u64::from(plane.stride),
                    "linear layouts differ"
                );
            }
            let fds = ash::khr::external_memory_fd::Device::new(&self.ash_instance, raw);
            let mut fd_properties = vk::MemoryFdPropertiesKHR::default();
            fds.get_memory_fd_properties(
                vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
                fd.as_raw_fd(),
                &mut fd_properties,
            )
            .unwrap();
            let requirements = raw.get_image_memory_requirements(image);
            let bits = requirements.memory_type_bits & fd_properties.memory_type_bits;
            let index_of_type = (0..32).find(|i| bits & (1 << i) != 0).unwrap();
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
                .fd(fd.into_raw_fd());
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let memory = raw
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(requirements.size)
                        .memory_type_index(index_of_type)
                        .push_next(&mut import)
                        .push_next(&mut dedicated),
                    None,
                )
                .unwrap();
            raw.bind_image_memory(image, memory, 0).unwrap();

            let size = u64::from(width) * u64::from(height) * 4;
            let buffer = raw
                .create_buffer(
                    &vk::BufferCreateInfo::default()
                        .size(size)
                        .usage(vk::BufferUsageFlags::TRANSFER_DST),
                    None,
                )
                .unwrap();
            let buffer_requirements = raw.get_buffer_memory_requirements(buffer);
            let types = self
                .ash_instance
                .get_physical_device_memory_properties(self.physical);
            let host = (0..types.memory_type_count)
                .find(|&i| {
                    buffer_requirements.memory_type_bits & (1 << i) != 0
                        && types.memory_types[i as usize].property_flags.contains(
                            vk::MemoryPropertyFlags::HOST_VISIBLE
                                | vk::MemoryPropertyFlags::HOST_COHERENT,
                        )
                })
                .unwrap();
            let buffer_memory = raw
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(buffer_requirements.size)
                        .memory_type_index(host),
                    None,
                )
                .unwrap();
            raw.bind_buffer_memory(buffer, buffer_memory, 0).unwrap();

            let pool_handle = raw
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default().queue_family_index(self.family),
                    None,
                )
                .unwrap();
            let commands = raw
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool_handle)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .unwrap()[0];
            raw.begin_command_buffer(
                commands,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )
            .unwrap();
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            // Acquire from the exporting process, keeping the contents.
            let acquire = vk::ImageMemoryBarrier::default()
                .src_access_mask(vk::AccessFlags::empty())
                .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .src_queue_family_index(if self.foreign {
                    vk::QUEUE_FAMILY_FOREIGN_EXT
                } else {
                    vk::QUEUE_FAMILY_EXTERNAL
                })
                .dst_queue_family_index(self.family)
                .image(image)
                .subresource_range(range);
            raw.cmd_pipeline_barrier(
                commands,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[acquire],
            );
            raw.cmd_copy_image_to_buffer(
                commands,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer,
                &[vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D {
                        width,
                        height,
                        depth: 1,
                    },
                }],
            );
            raw.end_command_buffer(commands).unwrap();
            let fence = raw
                .create_fence(&vk::FenceCreateInfo::default(), None)
                .unwrap();
            let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&commands));
            raw.queue_submit(self.queue, &[submit], fence).unwrap();
            raw.wait_for_fences(&[fence], true, u64::MAX).unwrap();

            let mapped = raw
                .map_memory(buffer_memory, 0, size, vk::MemoryMapFlags::empty())
                .unwrap();
            let pixels = std::slice::from_raw_parts(mapped.cast::<u8>(), size as usize).to_vec();
            raw.unmap_memory(buffer_memory);
            raw.destroy_fence(fence, None);
            raw.destroy_command_pool(pool_handle, None);
            raw.destroy_buffer(buffer, None);
            raw.free_memory(buffer_memory, None);
            raw.destroy_image(image, None);
            raw.free_memory(memory, None);
            let _ = &self.device;
            pixels
        }
    }
}
