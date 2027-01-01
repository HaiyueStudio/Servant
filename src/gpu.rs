use crate::hya::Pose;
use anyhow::{Context, Result, ensure};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};
use std::num::NonZeroIsize;
use wgpu as w;

pub struct Gpu {
    surface: w::Surface<'static>,
    config: w::SurfaceConfiguration,
    device: w::Device,
    queue: w::Queue,
    pipeline: w::RenderPipeline,
    bind: w::BindGroup,
    texture: w::Texture,
    uniform: w::Buffer,
    pub adapter: String,
}

impl Gpu {
    /// SAFETY: The event loop must keep the HWND alive until Gpu is dropped.
    pub unsafe fn new(
        hwnd: NonZeroIsize,
        size: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<Self> {
        let mut desc = w::InstanceDescriptor::new_without_display_handle();
        desc.backends = w::Backends::DX12;
        desc.backend_options.dx12.presentation_system = w::Dx12SwapchainKind::DxgiFromVisual;
        let instance = w::Instance::new(desc);
        let surface = unsafe {
            instance.create_surface_unsafe(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
                raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(hwnd)),
            })?
        };
        let adapter = pollster::block_on(instance.request_adapter(&w::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: w::PowerPreference::LowPower,
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let caps = surface.get_capabilities(&adapter);
        ensure!(
            caps.alpha_modes
                .contains(&w::CompositeAlphaMode::PreMultiplied),
            "No transparent DirectComposition surface: {:?}",
            caps.alpha_modes
        );
        let mut config = surface
            .get_default_config(&adapter, size, size)
            .context("No DXGI configuration")?;
        config.alpha_mode = w::CompositeAlphaMode::PreMultiplied;
        // The compositor expects premultiplied display-space values, including at antialiased edges.
        config.format = *caps
            .formats
            .iter()
            .find(|f| {
                matches!(
                    f,
                    w::TextureFormat::Bgra8Unorm | w::TextureFormat::Rgba8Unorm
                )
            })
            .context("No SDR format")?;
        surface.configure(&device, &config);

        let extent = w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&w::TextureDescriptor {
            label: Some("Pet atlas"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            texture_binding_view_dimension: None,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            rgba,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            extent,
        );
        let view = texture.create_view(&Default::default());
        let sampler = device.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&w::BufferDescriptor {
            label: Some("HYA pose"),
            size: 32,
            usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shader = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("HYA sprite"),
            source: w::ShaderSource::Wgsl(include_str!("sprite.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("Pet"),
            layout: None,
            vertex: w::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(w::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: w::PrimitiveState {
                topology: w::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let bind = device.create_bind_group(&w::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                w::BindGroupEntry {
                    binding: 0,
                    resource: w::BindingResource::TextureView(&view),
                },
                w::BindGroupEntry {
                    binding: 1,
                    resource: w::BindingResource::Sampler(&sampler),
                },
                w::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        Ok(Self {
            device,
            queue,
            surface,
            config,
            pipeline,
            bind,
            texture,
            uniform,
            adapter: format!(
                "{} / {:?} / {:?} / {:?}",
                info.name, info.backend, info.device_type, caps.alpha_modes
            ),
        })
    }

    pub fn switch_atlas(&self, a: &crate::hya::Atlas) {
        self.queue.write_texture(
            self.texture.as_image_copy(),
            &a.rgba,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(a.w * 4),
                rows_per_image: Some(a.h),
            },
            self.texture.size(),
        );
    }
    pub fn draw(&mut self, size: u32, pose: Pose) -> Result<bool> {
        if self.config.width != size {
            self.config.width = size;
            self.config.height = size;
            self.surface.configure(&self.device, &self.config);
        }
        let frame = match self.surface.get_current_texture() {
            w::CurrentSurfaceTexture::Success(f) | w::CurrentSurfaceTexture::Suboptimal(f) => f,
            w::CurrentSurfaceTexture::Timeout | w::CurrentSurfaceTexture::Occluded => {
                return Ok(false);
            }
            w::CurrentSurfaceTexture::Lost | w::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(false);
            }
            w::CurrentSurfaceTexture::Validation => anyhow::bail!("Invalid surface"),
        };
        self.queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&pose));
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::TRANSPARENT),
                        store: w::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.draw(0..4, 0..1);
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        Ok(true)
    }
}
