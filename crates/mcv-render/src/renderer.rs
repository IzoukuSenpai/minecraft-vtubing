//! Rendu wgpu (stub de la phase RED).

use crate::Background;

/// Format de la texture de sortie.
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

pub struct Renderer {
    size: (u32, u32),
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue, width: u32, height: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("mcv-render output"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            size: (width.max(1), height.max(1)),
            texture,
            view,
        }
    }

    pub fn set_skin(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _skin: &mcv_skin::Skin,
    ) {
    }

    pub fn set_background(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _bg: &Background,
    ) {
    }

    pub fn resize(&mut self, _device: &wgpu::Device, _width: u32, _height: u32) {}

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn render(
        &mut self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _pose: &mcv_avatar::Pose,
        _mirror: bool,
    ) {
    }

    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.view
    }

    pub fn output_texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}
