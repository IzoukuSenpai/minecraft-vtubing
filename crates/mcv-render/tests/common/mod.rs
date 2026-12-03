//! Utilitaires de test : device wgpu sans surface et relecture des pixels.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::sync::OnceLock;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

static GPU: OnceLock<Option<Gpu>> = OnceLock::new();

/// Device partage par tous les tests. Sans adaptateur : echec en CI (variable
/// `CI` definie), sinon le test est ignore.
pub fn gpu() -> Option<&'static Gpu> {
    let gpu = GPU.get_or_init(init_gpu).as_ref();
    if gpu.is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "no wgpu adapter available in CI: render tests must not be skipped"
        );
        println!("skipped: no adapter");
    }
    gpu
}

fn init_gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    // Adaptateur materiel d'abord, puis logiciel (WARP sur les runners sans GPU).
    for fallback in [false, true] {
        let options = wgpu::RequestAdapterOptions {
            force_fallback_adapter: fallback,
            ..Default::default()
        };
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else {
            continue;
        };
        let info = format!("force_fallback_adapter={fallback} {:?}", adapter.get_info());
        println!("wgpu adapter: {info}");
        let desc = wgpu::DeviceDescriptor {
            label: Some("mcv-render tests"),
            required_limits: adapter.limits(),
            ..Default::default()
        };
        match pollster::block_on(adapter.request_device(&desc)) {
            Ok((device, queue)) => {
                if let Some(dir) = std::env::var_os("MCV_PREVIEW_DIR") {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::fs::write(std::path::Path::new(&dir).join("adapter.txt"), &info);
                }
                return Some(Gpu { device, queue });
            }
            Err(e) => println!("request_device failed: {e}"),
        }
    }
    None
}

/// Copie la texture RGBA 8 bits vers le CPU et renvoie `width * height * 4` octets.
pub fn read_pixels(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let unpadded = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit(Some(encoder.finish()));

    let (tx, rx) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        tx.send(r).unwrap();
    });
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    rx.recv().unwrap().unwrap();

    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    let mut out = Vec::with_capacity((unpadded * height) as usize);
    for row in mapped.chunks(padded as usize) {
        out.extend_from_slice(&row[..unpadded as usize]);
    }
    drop(mapped);
    buffer.unmap();
    out
}
