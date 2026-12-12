//! Mapped buffers and images owned by a card, including partially built resources.

use std::num::NonZeroUsize;
use std::os::fd::{FromRawFd, OwnedFd};
use std::rc::Rc;

use ash::vk::{self, MemoryPropertyFlags as Flags};

use super::Card;

fn failed(error: vk::Result) -> String {
    error.to_string()
}

/// Restrict every choice to the resource's bit mask. These resources are
/// unprotected and non-transient, and the device requests no AMD memory features.
fn memory_type(memory: &vk::PhysicalDeviceMemoryProperties, allowed: u32, required: Flags, preferred: Flags) -> Option<u32> {
    let unsupported = Flags::PROTECTED | Flags::LAZILY_ALLOCATED | Flags::DEVICE_COHERENT_AMD;
    let mut fallback = None;
    for (index, kind) in memory.memory_types.iter().take(memory.memory_type_count as usize).enumerate() {
        let flags = kind.property_flags;
        if allowed & (1 << index) == 0 || !flags.contains(required) || flags.intersects(unsupported) {
            continue;
        }
        if flags.contains(preferred) {
            return Some(index as u32);
        }
        fallback.get_or_insert(index as u32);
    }
    fallback
}

fn colour_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange::default().aspect_mask(vk::ImageAspectFlags::COLOR).level_count(1).layer_count(1)
}

impl Card {
    /// A buffer mapped for its entire lifetime. Failed setup drops the
    /// same owner as successful setup, with null handles for missing parts.
    pub fn mapped(self: &Rc<Card>, size: u64, usage: vk::BufferUsageFlags) -> Result<Mapped, String> {
        if size == 0 || size > isize::MAX as u64 {
            return Err("invalid size for a mapped buffer".into());
        }
        let asked = vk::BufferCreateInfo::default().size(size).usage(usage).sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: the live device owns the buffer. Its allocation satisfies
        // the driver's requirements and the mapped range fits the allocation.
        unsafe {
            let mut mapped = Mapped {
                card: self.clone(),
                buffer: self.device.create_buffer(&asked, None).map_err(failed)?,
                memory: vk::DeviceMemory::null(),
                at: std::ptr::null_mut(),
                size: size as usize,
            };
            let needs = self.device.get_buffer_memory_requirements(mapped.buffer);
            let shared = Flags::HOST_VISIBLE | Flags::HOST_COHERENT;
            let kind = memory_type(&self.memory, needs.memory_type_bits, shared, Flags::empty())
                .ok_or("no memory both the card and the processor can reach")?;
            let allocate = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind);
            mapped.memory = self.device.allocate_memory(&allocate, None).map_err(failed)?;
            self.device.bind_buffer_memory(mapped.buffer, mapped.memory, 0).map_err(failed)?;
            mapped.at = self.device.map_memory(mapped.memory, 0, size, vk::MemoryMapFlags::empty()).map_err(failed)?.cast();
            Ok(mapped)
        }
    }

    /// The same owner holds a sampled texture or a linear image for Wayland.
    /// Only the latter needs a dedicated, exportable allocation.
    fn image(self: &Rc<Card>, extent: vk::Extent3D, format: vk::Format, export: bool) -> Result<Picture, String> {
        if extent.width == 0 || extent.height == 0 {
            return Err("empty image".into());
        }
        let mut asked = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent)
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMA_BUF);
        asked = if export {
            asked.tiling(vk::ImageTiling::LINEAR).usage(vk::ImageUsageFlags::COLOR_ATTACHMENT).push_next(&mut external)
        } else {
            asked.tiling(vk::ImageTiling::OPTIMAL).usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST)
        };

        // SAFETY: every extension structure outlives the corresponding call.
        // Picture owns each handle as soon as the driver returns it.
        unsafe {
            let mut picture = Picture {
                card: self.clone(),
                image: self.device.create_image(&asked, None).map_err(failed)?,
                memory: vk::DeviceMemory::null(),
                view: vk::ImageView::null(),
            };
            let needs = self.device.get_image_memory_requirements(picture.image);
            let kind = memory_type(&self.memory, needs.memory_type_bits, Flags::empty(), Flags::DEVICE_LOCAL)
                .ok_or("no compatible memory for the image")?;
            let mut allocate = vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind);
            let mut exportable = vk::ExportMemoryAllocateInfo::default().handle_types(DMA_BUF);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(picture.image);
            if export {
                allocate = allocate.push_next(&mut exportable).push_next(&mut dedicated);
            }
            picture.memory = self.device.allocate_memory(&allocate, None).map_err(failed)?;
            self.device.bind_image_memory(picture.image, picture.memory, 0).map_err(failed)?;
            let view = vk::ImageViewCreateInfo::default().image(picture.image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(colour_range());
            picture.view = self.device.create_image_view(&view, None).map_err(failed)?;
            Ok(picture)
        }
    }

    /// `pixels`, uploaded, for a shader to sample: taken as they are, or
    /// decoded on the way in where the surface will encode them again.
    pub fn picture(self: &Rc<Card>, pixels: &image::RgbaImage) -> Result<Picture, String> {
        let (width, height) = pixels.dimensions();
        let format = if self.encodes { vk::Format::R8G8B8A8_SRGB } else { vk::Format::R8G8B8A8_UNORM };
        let extent = vk::Extent3D { width, height, depth: 1 };
        let staging = self.mapped(u64::from(width) * u64::from(height) * 4, vk::BufferUsageFlags::TRANSFER_SRC)?;
        staging.write(0, pixels.as_raw());
        let picture = self.image(extent, format, false)?;
        let image = picture.image;
        let whole = colour_range();
        // SAFETY: the image and staging buffer outlive the one-shot submission.
        unsafe {
            self.once(|commands| {
                let to_copy = vk::ImageMemoryBarrier::default()
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .image(image)
                    .subresource_range(whole);
                self.device.cmd_pipeline_barrier(commands, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[to_copy]);
                let region = vk::BufferImageCopy::default()
                    .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
                    .image_extent(extent);
                self.device.cmd_copy_buffer_to_image(commands, staging.buffer, image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);
                let to_sample = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .image(image)
                    .subresource_range(whole);
                self.device.cmd_pipeline_barrier(commands, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::FRAGMENT_SHADER, vk::DependencyFlags::empty(), &[], &[], &[to_sample]);
            })?;
        }
        Ok(picture)
    }

    /// An image the compositor can be handed directly: its memory a dma-buf,
    /// laid out plainly, so that whatever reads it needs to know nothing
    /// about this card. The dma-buf itself is `Exported::fd`, for the
    /// caller to hand over and close.
    pub fn exported(self: &Rc<Card>, width: u32, height: u32) -> Result<Exported, String> {
        let exports = self.exports.as_ref().ok_or("the card cannot hand its memory over")?;
        let picture = self.image(vk::Extent3D { width, height, depth: 1 }, OUT_FORMAT, true)?;
        // SAFETY: this is a bound linear image created for dma-buf export.
        // A successful export transfers one new file descriptor to us.
        unsafe {
            let plane = self.device.get_image_subresource_layout(
                picture.image,
                vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, array_layer: 0 },
            );
            let info = vk::MemoryGetFdInfoKHR::default().memory(picture.memory).handle_type(DMA_BUF);
            let fd = OwnedFd::from_raw_fd(exports.get_memory_fd(&info).map_err(failed)?);
            Ok(Exported { picture, fd: Some(fd), offset: plane.offset, stride: plane.row_pitch })
        }
    }

    /// Records `work` into a command buffer of its own, runs it, and waits
    /// for it: for the rare thing that happens once, like an upload.
    fn once(&self, work: impl FnOnce(vk::CommandBuffer)) -> Result<(), String> {
        let asked = vk::CommandBufferAllocateInfo::default().command_pool(self.commands).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1);
        // SAFETY: a live device and pool; the buffer and fence are freed
        // before this returns, and the wait means nothing is still using them.
        unsafe {
            let commands = self.device.allocate_command_buffers(&asked).map_err(failed)?[0];
            let mut fence = vk::Fence::null();
            let ran = (|| {
                fence = self.device.create_fence(&vk::FenceCreateInfo::default(), None)?;
                self.device.begin_command_buffer(commands, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
                work(commands);
                self.device.end_command_buffer(commands)?;
                let buffers = [commands];
                self.device.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&buffers)], fence)?;
                self.device.wait_for_fences(&[fence], true, u64::MAX)
            })();
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.commands, &[commands]);
            ran.map_err(failed)
        }
    }
}

/// A buffer the processor writes into directly, for as long as it lives.
pub struct Mapped {
    card: Rc<Card>,
    pub buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    at: *mut u8,
    size: usize,
}

/// No destination pointer may be formed for an out-of-range offset,
/// even when there would be zero bytes to copy.
fn write_size(size: usize, offset: usize, requested: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new(requested.min(size.saturating_sub(offset)))
}

impl Mapped {
    /// Copies the prefix of bytes that fits in this mapping.
    pub fn write(&self, offset: usize, bytes: &[u8]) {
        let Some(count) = write_size(self.size, offset, bytes.len()) else { return };
        // SAFETY: a nonzero count places the start and the whole copy
        // inside the live mapping. The caller has waited for this frame's fence.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.at.add(offset), count.get()) };
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the canvas waits for its frames before releasing their
        // buffers. Unbound buffers and null memory handles are also valid here.
        unsafe {
            if !self.at.is_null() {
                self.card.device.unmap_memory(self.memory);
            }
            self.card.device.destroy_buffer(self.buffer, None);
            self.card.device.free_memory(self.memory, None);
        }
    }
}

/// What an image handed to the compositor is drawn in: what Wayland calls
/// XRGB8888 or ARGB8888 depending on whether it is seen through, and which
/// every compositor that takes a dma-buf takes.
pub const OUT_FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

/// An image of the card's that the compositor reads directly.
pub struct Exported {
    picture: Picture,
    /// The memory as a dma-buf, until it has been handed over.
    pub fd: Option<OwnedFd>,
    /// Where the picture starts in it, and how far apart its rows are.
    pub offset: u64,
    pub stride: u64,
}

/// Expose the image and view without duplicating their handles or ownership.
impl std::ops::Deref for Exported {
    type Target = Picture;

    fn deref(&self) -> &Picture {
        &self.picture
    }
}

/// A picture on the card.
pub struct Picture {
    card: Rc<Card>,
    pub image: vk::Image,
    memory: vk::DeviceMemory,
    pub view: vk::ImageView,
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: as for `Mapped`.
        unsafe {
            self.card.device.destroy_image_view(self.view, None);
            self.card.device.destroy_image(self.image, None);
            self.card.device.free_memory(self.memory, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_clip_to_the_mapping_before_forming_a_pointer() {
        let fits = |offset, len| write_size(8, offset, len).map(NonZeroUsize::get);
        assert_eq!(fits(0, 8), Some(8));
        assert_eq!(fits(2, 1), Some(1));
        assert_eq!(fits(6, usize::MAX), Some(2));
        assert_eq!(fits(1, 0), None);
        assert_eq!(fits(8, 1), None);
        assert_eq!(fits(9, 1), None);
        assert_eq!(fits(usize::MAX, usize::MAX), None);
    }

    #[test]
    fn image_memory_prefers_local_but_never_uses_an_incompatible_index() {
        let mut memory = vk::PhysicalDeviceMemoryProperties { memory_type_count: 5, ..Default::default() };
        memory.memory_types[0].property_flags = Flags::DEVICE_LOCAL;
        memory.memory_types[1].property_flags = Flags::HOST_VISIBLE;
        memory.memory_types[2].property_flags = Flags::DEVICE_LOCAL;
        memory.memory_types[3].property_flags = Flags::DEVICE_LOCAL | Flags::LAZILY_ALLOCATED;
        memory.memory_types[4].property_flags = Flags::PROTECTED;
        let image = |allowed| memory_type(&memory, allowed, Flags::empty(), Flags::DEVICE_LOCAL);
        assert_eq!(image(0b0111), Some(0));
        assert_eq!(image(0b0110), Some(2));
        assert_eq!(image(0b1010), Some(1));
        assert_eq!(image(0b11_1000), None);
        assert_eq!(image(0), None);
    }

    #[test]
    fn mapped_buffers_require_visible_coherent_memory() {
        let shared = Flags::HOST_VISIBLE | Flags::HOST_COHERENT;
        let mut memory = vk::PhysicalDeviceMemoryProperties { memory_type_count: 3, ..Default::default() };
        memory.memory_types[0].property_flags = Flags::HOST_VISIBLE;
        memory.memory_types[1].property_flags = shared | Flags::DEVICE_COHERENT_AMD;
        memory.memory_types[2].property_flags = shared;
        assert_eq!(memory_type(&memory, 0b111, shared, Flags::empty()), Some(2));
        assert_eq!(memory_type(&memory, 0b011, shared, Flags::empty()), None);
    }
}
