//! Render passes, shader compilation and graphics pipelines shared by the drawers.

use std::ffi::CStr;
use std::rc::Rc;

use ash::vk;

use super::Card;

impl Card {
    /// The two render passes a canvas's frames are drawn in: one ending in
    /// the layout a swapchain presents from, one in a layout another process
    /// may read. `clearing` starts each frame from nothing, for a surface
    /// that is seen through; without it the drawer covers every pixel itself.
    pub fn passes(self: &Rc<Card>, clearing: bool) -> Result<Passes, String> {
        let load = if clearing { vk::AttachmentLoadOp::CLEAR } else { vk::AttachmentLoadOp::DONT_CARE };
        let attachment = [vk::AttachmentDescription::default()
            .format(self.format.format)
            .samples(vk::SampleCountFlags::TYPE_1)
            .load_op(load)
            .store_op(vk::AttachmentStoreOp::STORE)
            .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE)
            .stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .final_layout(vk::ImageLayout::PRESENT_SRC_KHR)];
        let colour = [vk::AttachmentReference { attachment: 0, layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL }];
        let subpass = [vk::SubpassDescription::default().pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS).color_attachments(&colour)];
        let after_acquiring = [vk::SubpassDependency::default()
            .src_subpass(vk::SUBPASS_EXTERNAL)
            .dst_subpass(0)
            .src_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
            .dst_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
            .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)];
        let handed_over = [attachment[0].final_layout(vk::ImageLayout::GENERAL)];
        let mut passes = Passes { card: self.clone(), presented: vk::RenderPass::null(), handed: vk::RenderPass::null() };
        // SAFETY: a live device and create infos whose pointers outlive each
        // call; what is made belongs to `passes`, which destroys it.
        unsafe {
            let presented = vk::RenderPassCreateInfo::default().attachments(&attachment).subpasses(&subpass).dependencies(&after_acquiring);
            passes.presented = self.device.create_render_pass(&presented, None).map_err(|error| error.to_string())?;
            let handed = vk::RenderPassCreateInfo::default().attachments(&handed_over).subpasses(&subpass);
            passes.handed = self.device.create_render_pass(&handed, None).map_err(|error| error.to_string())?;
        }
        Ok(passes)
    }
}

/// A canvas's two render passes; see `Card::passes`. A pipeline made for
/// one draws in the other too: they differ only in what happens after.
pub struct Passes {
    card: Rc<Card>,
    pub presented: vk::RenderPass,
    pub handed: vk::RenderPass,
}

impl Drop for Passes {
    fn drop(&mut self) {
        // SAFETY: nothing in flight is drawn in them: every canvas holding
        // them waits for its frames before it goes.
        unsafe {
            self.card.device.destroy_render_pass(self.presented, None);
            self.card.device.destroy_render_pass(self.handed, None);
        }
    }
}

/// WGSL compiled to SPIR-V, by the same compiler wgpu uses, and handed to
/// the driver as a module.
pub fn shader(device: &ash::Device, source: &str) -> Result<vk::ShaderModule, String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|error| error.emit_to_string(source))?;
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::IMMEDIATES)
        .validate(&module)
        .map_err(|error| error.emit_to_string(source))?;
    // Written for Vulkan's own coordinates, so nothing is to be flipped.
    let options = naga::back::spv::Options { flags: naga::back::spv::WriterFlags::empty(), ..Default::default() };
    let words = naga::back::spv::write_vec(&module, &info, &options, None).map_err(|error| error.to_string())?;
    // SAFETY: SPIR-V the compiler just validated and wrote.
    unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None) }.map_err(|error| error.to_string())
}

/// What a pipeline is fed.
pub enum Feed {
    /// One triangle over the whole target, made up from nothing.
    Screen,
    /// A strip of four corners per instance, each instance `vec4s` of four
    /// floats from the buffer at binding nought, at locations from nought.
    Instances { vec4s: u32 },
}

/// A pipeline as a drawer describes it.
pub struct Pipe<'a> {
    pub layout: vk::PipelineLayout,
    pub module: vk::ShaderModule,
    pub vertex: &'a CStr,
    pub fragment: &'a CStr,
    pub feed: Feed,
    /// Laid over what is there, premultiplied, rather than replacing it.
    pub blend: bool,
}

pub fn pipeline(card: &Card, pass: vk::RenderPass, pipe: &Pipe) -> Result<vk::Pipeline, String> {
    let stages = [
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::VERTEX).module(pipe.module).name(pipe.vertex),
        vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::FRAGMENT).module(pipe.module).name(pipe.fragment),
    ];
    let vec4s = match pipe.feed {
        Feed::Screen => 0,
        Feed::Instances { vec4s } => vec4s,
    };
    let binding = [vk::VertexInputBindingDescription { binding: 0, stride: vec4s * 16, input_rate: vk::VertexInputRate::INSTANCE }];
    let attributes: Vec<vk::VertexInputAttributeDescription> = (0..vec4s)
        .map(|location| vk::VertexInputAttributeDescription { location, binding: 0, format: vk::Format::R32G32B32A32_SFLOAT, offset: location * 16 })
        .collect();
    let (input, topology) = match pipe.feed {
        Feed::Screen => (vk::PipelineVertexInputStateCreateInfo::default(), vk::PrimitiveTopology::TRIANGLE_LIST),
        Feed::Instances { .. } => (
            vk::PipelineVertexInputStateCreateInfo::default().vertex_binding_descriptions(&binding).vertex_attribute_descriptions(&attributes),
            vk::PrimitiveTopology::TRIANGLE_STRIP,
        ),
    };
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(topology);
    let viewport = vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default().polygon_mode(vk::PolygonMode::FILL).cull_mode(vk::CullModeFlags::NONE).line_width(1.);
    let samples = vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1);
    // Premultiplied: what a shape covers replaces as much of what is behind,
    // and light that covers nothing is added to it.
    let over = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(pipe.blend)
        .src_color_blend_factor(vk::BlendFactor::ONE)
        .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .color_blend_op(vk::BlendOp::ADD)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
        .alpha_blend_op(vk::BlendOp::ADD)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blending = vk::PipelineColorBlendStateCreateInfo::default().attachments(&over);
    let dynamic = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
    let asked = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&input)
        .input_assembly_state(&assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&samples)
        .color_blend_state(&blending)
        .dynamic_state(&dynamic)
        .layout(pipe.layout)
        .render_pass(pass);
    // SAFETY: a live device, and a create info whose pointers outlive the call.
    unsafe { card.device.create_graphics_pipelines(vk::PipelineCache::null(), &[asked], None) }
        .map(|made| made[0])
        .map_err(|(_, error)| error.to_string())
}
