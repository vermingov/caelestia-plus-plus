//! The graphics card, spoken to directly.
//!
//! The rest of the shell draws through wgpu, and for a window that changes
//! when somebody does something that is the right tool. What is drawn here
//! changes sixty times a second — the background's helix, the cinema — and
//! at that rate what wgpu does around every frame, tracking each resource,
//! validating each command, making an encoder and a view and a staging
//! buffer, cost more than the drawing did. Here a frame is a handful of calls
//! to the driver and a copy into memory the card reads directly.
//!
//! What lives here is what any of that needs: the instance, the device, the
//! memory a frame writes, pictures, render passes and pipelines, and a
//! canvas for a Wayland surface of the drawer's own (`canvas`), whose frames
//! reach the compositor handed over directly where it and the card can do
//! that (`direct`) and through a swapchain everywhere else (`chain`). What is
//! drawn, and with which shaders, is the drawer's.

mod canvas;
mod chain;
mod direct;
mod frame;
mod render;
mod resources;

use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use ash::vk;

pub use canvas::{Canvas, Spec};
pub use direct::{ARGB8888, Wayland, XRGB8888};
pub use frame::{Fault, Frame, LOOK_AGAIN, Painted};
pub use render::{Feed, Passes, Pipe, pipeline, shader};
pub use resources::{Exported, Mapped, OUT_FORMAT, Picture};

/// The loader and the instance: what a surface is made with, before there is
/// a card to show it.
///
/// One for the whole process, shared by everything that draws here, and
/// never destroyed. NVIDIA's driver tears down state that every instance in
/// the process shares when any one of them goes: the cinema letting go of
/// its own at the end of the film took GPUI's windows with it, and the shell
/// fell over on a call to address nought on the thread that draws them.
pub struct Vulkan {
    _entry: ash::Entry,
    pub instance: ash::Instance,
    pub surfaces: ash::khr::surface::Instance,
    wayland: ash::khr::wayland_surface::Instance,
}

impl Vulkan {
    /// The instance, made the first time anything asks for it.
    ///
    /// Made under the lock: two threads that each made one, and threw the
    /// spare away, would destroy an instance, which is the thing this exists
    /// never to do. One that cannot be made is not remembered, and is tried
    /// again by whoever asks next.
    pub fn shared() -> Result<&'static Vulkan, String> {
        static SHARED: Mutex<Option<&'static Vulkan>> = Mutex::new(None);
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(vulkan) = *shared {
            return Ok(vulkan);
        }
        let made: &'static Vulkan = Box::leak(Box::new(Vulkan::new()?));
        *shared = Some(made);
        Ok(made)
    }

    fn new() -> Result<Vulkan, String> {
        // SAFETY: loading the system's Vulkan loader, which is what it is for.
        let entry = unsafe { ash::Entry::load() }.map_err(|error| format!("no Vulkan here: {error}"))?;
        let application = vk::ApplicationInfo::default().application_name(c"cae").api_version(vk::API_VERSION_1_1);
        let extensions = [ash::khr::surface::NAME.as_ptr(), ash::khr::wayland_surface::NAME.as_ptr()];
        let asked = vk::InstanceCreateInfo::default().application_info(&application).enabled_extension_names(&extensions);
        // SAFETY: a well-formed create info whose pointers outlive the call.
        let instance = unsafe { entry.create_instance(&asked, None) }.map_err(|error| format!("Vulkan refused an instance: {error}"))?;
        let surfaces = ash::khr::surface::Instance::new(&entry, &instance);
        let wayland = ash::khr::wayland_surface::Instance::new(&entry, &instance);
        Ok(Vulkan { _entry: entry, instance, surfaces, wayland })
    }

    /// A Vulkan surface for a Wayland one.
    ///
    /// # Safety
    /// Both pointers must be what they are called, and both must outlive the
    /// surface that is returned.
    pub unsafe fn surface(&self, display: NonNull<c_void>, surface: NonNull<c_void>) -> Result<vk::SurfaceKHR, String> {
        let asked = vk::WaylandSurfaceCreateInfoKHR::default().display(display.as_ptr()).surface(surface.as_ptr());
        // SAFETY: the caller's promise is the one this asks for.
        unsafe { self.wayland.create_wayland_surface(&asked, None) }.map_err(|error| format!("no Vulkan surface: {error}"))
    }
}

/// The card chosen to draw on, and what every drawer needs made on it.
pub struct Card {
    pub vulkan: &'static Vulkan,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub swapchains: ash::khr::swapchain::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    pub format: vk::SurfaceFormatKHR,
    /// Whether the surface encodes what it is given, in which case the
    /// shaders must hand it linear light.
    pub encodes: bool,
    /// How an image's memory is handed to another process, where the card
    /// can do that.
    pub exports: Option<ash::khr::external_memory_fd::Device>,
    pub commands: vk::CommandPool,
}

/// A graphics card as the PCI bus knows it: whose it is, and which.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gpu {
    pub vendor: u32,
    pub device: u32,
}

impl Gpu {
    /// The card behind a device number: what the compositor gives as the one
    /// it draws with.
    pub fn of(number: u64) -> Option<Gpu> {
        let (major, minor) = device_number(number);
        let read = |what: &str| {
            let text = std::fs::read_to_string(format!("/sys/dev/char/{major}:{minor}/device/{what}")).ok()?;
            u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
        };
        Some(Gpu { vendor: read("vendor")?, device: read("device")? })
    }
}

/// A `dev_t` taken apart as glibc lays it out: twelve bits of major number
/// and twenty of minor, each split across the two halves.
fn device_number(number: u64) -> (u64, u64) {
    let major = ((number >> 8) & 0xfff) | ((number >> 32) & 0xffff_f000);
    let minor = (number & 0xff) | ((number >> 12) & 0xffff_ff00);
    (major, minor)
}

impl Card {
    /// The card to draw `surface` on: the one the compositor draws with,
    /// where it has said which (`theirs`). A frame from any other card
    /// reaches it through a copy at best, and NVIDIA's, handed one from
    /// another card, shows black. Where it has not said, the one that shows
    /// the surface for the least power: on a laptop with two, the one the
    /// screen is wired to, and the other stays asleep.
    pub fn for_surface(vulkan: &'static Vulkan, surface: vk::SurfaceKHR, theirs: Option<Gpu>) -> Result<Rc<Card>, String> {
        let instance = &vulkan.instance;
        // SAFETY: the instance is alive for as long as `vulkan` is.
        let physicals = unsafe { instance.enumerate_physical_devices() }.map_err(|error| error.to_string())?;
        let can_show = |physical: vk::PhysicalDevice| -> Option<u32> {
            // SAFETY: a physical device the instance just listed.
            let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
            families.iter().enumerate().find_map(|(index, family)| {
                let index = index as u32;
                let draws = family.queue_flags.contains(vk::QueueFlags::GRAPHICS);
                // SAFETY: as above, and a live surface.
                let shows = unsafe { vulkan.surfaces.get_physical_device_surface_support(physical, index, surface) }.unwrap_or(false);
                (draws && shows).then_some(index)
            })
        };
        // SAFETY: as above.
        let properties = |physical: vk::PhysicalDevice| unsafe { instance.get_physical_device_properties(physical) };
        let is_theirs = |physical: vk::PhysicalDevice| {
            let properties = properties(physical);
            theirs.is_some_and(|gpu| (gpu.vendor, gpu.device) == (properties.vendor_id, properties.device_id))
        };
        let thrift = |physical: vk::PhysicalDevice| match properties(physical).device_type {
            vk::PhysicalDeviceType::INTEGRATED_GPU => 0,
            vk::PhysicalDeviceType::DISCRETE_GPU => 1,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
            _ => 3,
        };
        let (physical, family) = physicals
            .into_iter()
            .filter_map(|physical| Some((physical, can_show(physical)?)))
            .min_by_key(|(physical, _)| (!is_theirs(*physical), thrift(*physical)))
            .ok_or("no graphics card here can show it")?;
        let name = properties(physical).device_name_as_c_str().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        log::info!("card: {name}{}", if is_theirs(physical) { ", which the compositor draws with" } else { "" });

        let priorities = [1.0];
        let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
        // Handing a frame to the compositor as a dma-buf needs two more,
        // where the card has them; without them it goes through a swapchain.
        let exporting = [ash::khr::external_memory_fd::NAME, ash::ext::external_memory_dma_buf::NAME];
        // SAFETY: a physical device the instance just listed.
        let offered = unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
        let exports = exporting.iter().all(|wanted| offered.iter().any(|extension| extension.extension_name_as_c_str() == Ok(*wanted)));
        let mut extensions = vec![ash::khr::swapchain::NAME.as_ptr()];
        if exports {
            extensions.extend(exporting.iter().map(|name| name.as_ptr()));
        }
        let asked = vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_extension_names(&extensions);
        // SAFETY: a device of the instance's, asked for with a well-formed
        // create info.
        let device = unsafe { instance.create_device(physical, &asked, None) }.map_err(|error| format!("the card refused a device: {error}"))?;
        Card::on(vulkan, physical, device, family, surface, exports).map(Rc::new)
    }

    /// Everything that follows the device, made in the order it is needed.
    fn on(vulkan: &'static Vulkan, physical: vk::PhysicalDevice, device: ash::Device, family: u32, surface: vk::SurfaceKHR, exports: bool) -> Result<Card, String> {
        let instance = &vulkan.instance;
        // SAFETY: a device just made on the instance, and a live surface.
        let (queue, memory, formats) = unsafe {
            (
                device.get_device_queue(family, 0),
                instance.get_physical_device_memory_properties(physical),
                vulkan.surfaces.get_physical_device_surface_formats(physical, surface).unwrap_or_default(),
            )
        };
        // What is drawn is already what the screen should show, so a surface
        // that would encode it a second time is the second choice, and the
        // shaders are told when they have been given one.
        let given = [vk::Format::B8G8R8A8_UNORM, vk::Format::R8G8B8A8_UNORM];
        let encoded = [vk::Format::B8G8R8A8_SRGB, vk::Format::R8G8B8A8_SRGB];
        let pick = given.iter().chain(&encoded).find_map(|wanted| formats.iter().find(|offered| offered.format == *wanted).copied());
        let pool = vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        // SAFETY: a live device and a well-formed create info.
        let commands = pick.map(|_| unsafe { device.create_command_pool(&pool, None) });
        let (Some(format), Some(Ok(commands))) = (pick, commands) else {
            // SAFETY: nothing has been made on the device that is still alive.
            unsafe { device.destroy_device(None) };
            return Err("the screen takes no format this draws in, or the card no commands".to_string());
        };
        Ok(Card {
            vulkan,
            physical,
            swapchains: ash::khr::swapchain::Device::new(instance, &device),
            exports: exports.then(|| ash::khr::external_memory_fd::Device::new(instance, &device)),
            device,
            queue,
            memory,
            encodes: encoded.contains(&format.format),
            format,
            commands,
        })
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: everything made on the card holds an `Rc` of it, so all of
        // it is gone, and the wait leaves nothing in flight.
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_command_pool(self.commands, None);
            self.device.destroy_device(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// glibc's `makedev`, written out: the other half of what is tested.
    fn makedev(major: u64, minor: u64) -> u64 {
        ((major & 0xffff_f000) << 32) | ((major & 0xfff) << 8) | ((minor & 0xffff_ff00) << 12) | (minor & 0xff)
    }

    #[test]
    fn a_device_number_comes_apart_the_way_glibc_puts_it_together() {
        // The first render node, and numbers too big for the old eight bits
        // a side, which live in both halves.
        for (major, minor) in [(226, 128), (4000, 300_000), (0x12345, 0x6789a)] {
            assert_eq!(device_number(makedev(major, minor)), (major, minor));
        }
    }

    #[test]
    fn a_render_node_is_found_on_the_bus() {
        use std::os::unix::fs::MetadataExt;
        // Whatever this machine has, if it has one at all.
        let Ok(node) = std::fs::metadata("/dev/dri/renderD128") else { return };
        let gpu = Gpu::of(node.rdev()).expect("a render node has a card behind it");
        let vendor = std::fs::read_to_string("/sys/class/drm/renderD128/device/vendor").expect("a vendor");
        assert_eq!(gpu.vendor, u32::from_str_radix(vendor.trim().trim_start_matches("0x"), 16).expect("hexadecimal"));
    }

    #[test]
    fn there_is_one_instance_whoever_asks() {
        // A machine without Vulkan has nothing to share.
        let Ok(first) = Vulkan::shared() else { return };
        let other = std::thread::spawn(|| Vulkan::shared().map(|vulkan| vulkan as *const Vulkan as usize)).join().expect("the thread");
        assert_eq!(other, Ok(first as *const Vulkan as usize));
    }
}
