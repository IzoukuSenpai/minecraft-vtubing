//! Utilitaires de test : device wgpu sans surface et relecture des pixels.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use mcv_skin::{Skin, SkinModel};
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

/// Origine UV, (largeur, hauteur, profondeur) et couleur de base d'une boite.
type BodyBox = ((u32, u32), (u32, u32, u32), [u8; 3]);

fn mix(c: [u8; 3], to: u8, t: f32) -> [u8; 3] {
    c.map(|v| (f32::from(v) + (f32::from(to) - f32::from(v)) * t).round() as u8)
}

/// Couleur plate d'une face : 0 droite, 1 avant, 2 gauche, 3 arriere, 4 dessus, 5 dessous.
fn face_color(base: [u8; 3], kind: usize) -> [u8; 4] {
    let [r, g, b] = base;
    let c = match kind {
        0 => [r / 2 + 120, g / 2, b / 2],
        1 => mix(base, 255, 0.55),
        2 => [r / 2, g / 2 + 120, b / 2],
        3 => mix(base, 0, 0.6),
        4 => mix(base, 255, 0.85),
        _ => mix(base, 0, 0.8),
    };
    [c[0], c[1], c[2], 255]
}

/// Skin de test (64x64, Classic) : chaque face de la couche de base d'une
/// partie a sa propre couleur plate (une famille de teintes par partie), avec
/// des reperes sur le visage (yeux, bouche, pixel blanc en haut a gauche de la
/// face avant) et sur le buste (carre blanc 2x2). Seconde couche : bandeau
/// jaune au front, le reste transparent.
pub fn test_skin() -> Skin {
    let mut rgba = vec![0u8; 64 * 64 * 4];
    let mut fill = |x0: u32, y0: u32, w: u32, h: u32, c: [u8; 4]| {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let i = ((y * 64 + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&c);
            }
        }
    };
    // (origine UV, (largeur, hauteur, profondeur), couleur de base)
    let parts: [BodyBox; 6] = [
        ((0, 0), (8, 8, 8), [230, 170, 90]),
        ((16, 16), (8, 12, 4), [60, 110, 220]),
        ((40, 16), (4, 12, 4), [60, 190, 90]),
        ((32, 48), (4, 12, 4), [170, 80, 200]),
        ((0, 16), (4, 12, 4), [40, 170, 170]),
        ((16, 48), (4, 12, 4), [220, 90, 150]),
    ];
    for ((u, v), (w, h, d), base) in parts {
        let faces = [
            (u, v + d, d, h),
            (u + d, v + d, w, h),
            (u + d + w, v + d, d, h),
            (u + 2 * d + w, v + d, w, h),
            (u + d, v, w, d),
            (u + d + w, v, w, d),
        ];
        for (kind, (fx, fy, fw, fh)) in faces.into_iter().enumerate() {
            fill(fx, fy, fw, fh, face_color(base, kind));
        }
    }
    let dark = [30, 20, 30, 255];
    fill(9, 12, 2, 1, dark); // oeil gauche (a l'ecran)
    fill(13, 12, 2, 1, dark); // oeil droit
    fill(10, 14, 4, 1, dark); // bouche
    fill(8, 8, 1, 1, [255, 255, 255, 255]); // coin haut gauche de la face avant
    fill(20, 20, 2, 2, [255, 255, 255, 255]); // carre blanc du buste
    fill(41, 8, 7, 1, [255, 220, 0, 255]); // bandeau de chapeau (seconde couche)
    Skin {
        rgba,
        model: SkinModel::Classic,
    }
}
