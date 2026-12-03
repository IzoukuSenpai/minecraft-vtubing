//! Rendu wgpu : decor en plein cadre, puis avatar avec tampon de profondeur.
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::mem::offset_of;

use bytemuck::{Pod, Zeroable};
use glam::camera::rh;
use glam::{Mat4, Vec3};
use mcv_avatar::{build_mesh, part_transforms, Pose, Vertex, PART_COUNT};
use mcv_skin::{Skin, SkinModel, SKIN_SIZE};
use wgpu::util::DeviceExt;

use crate::background::{default_background, Background, MAX_BACKGROUND_DIM};

/// Format de la texture de sortie.
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Champ de vision vertical de la camera.
const FOV_Y_DEGREES: f32 = 30.0;
/// Hauteur visible a `z = 0` quand `scale = 1` : de y = 10 a y = 34.
const FRAME_HEIGHT: f32 = 24.0;
/// Point vise : milieu du cadre vertical.
const FRAME_CENTER: Vec3 = Vec3::new(0.0, 22.0, 0.0);
const NEAR: f32 = 1.0;
const FAR: f32 = 500.0;

// Le shader declare `array<mat4x4<f32>, 8>`.
const _: () = assert!(PART_COUNT == 8);

/// Contenu du tampon uniforme de l'avatar (meme disposition que `Globals` du shader).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    parts: [[[f32; 4]; 4]; PART_COUNT],
    light_dir: [f32; 4],
    eye: [f32; 4],
}

/// Contenu du tampon uniforme du decor (meme disposition que `BgParams`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BgParams {
    uv: [f32; 4],
}

const VERTEX_ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: offset_of!(Vertex, pos) as u64,
        shader_location: 0,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: offset_of!(Vertex, uv) as u64,
        shader_location: 1,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Uint32,
        offset: offset_of!(Vertex, part) as u64,
        shader_location: 2,
    },
    wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x3,
        offset: offset_of!(Vertex, normal) as u64,
        shader_location: 3,
    },
];

/// Dessine un decor puis l'avatar dans une texture hors ecran.
pub struct Renderer {
    size: (u32, u32),
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    output_view_unorm: wgpu::TextureView,
    _depth: wgpu::Texture,
    depth_view: wgpu::TextureView,

    bg_pipeline: wgpu::RenderPipeline,
    avatar_pipeline: wgpu::RenderPipeline,
    bg_layout: wgpu::BindGroupLayout,
    bg_sampler: wgpu::Sampler,
    bg_params: wgpu::Buffer,
    bg_size: (u32, u32),
    bg_bind: wgpu::BindGroup,

    globals: wgpu::Buffer,
    skin_texture: wgpu::Texture,
    avatar_bind: wgpu::BindGroup,
    model: SkinModel,
    vertex_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
    index_count: u32,
}

impl Renderer {
    /// Cree le rendu avec le decor par defaut et le skin de secours.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32) -> Self {
        let size = clamp_size(device, width, height);
        let (output, output_view, output_view_unorm, depth, depth_view) =
            create_targets(device, size);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mcv-render shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bg_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mcv-render background layout"),
            entries: &[
                texture_entry(0),
                sampler_entry(1),
                uniform_entry(2, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let avatar_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mcv-render avatar layout"),
            entries: &[
                uniform_entry(3, wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
                texture_entry(4),
                sampler_entry(5),
            ],
        });

        let bg_pipeline = {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mcv-render background pipeline layout"),
                bind_group_layouts: &[Some(&bg_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mcv-render background"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_bg"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                // Le decor ne touche pas au tampon de profondeur.
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_bg"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(OUTPUT_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let avatar_pipeline = {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mcv-render avatar pipeline layout"),
                bind_group_layouts: &[Some(&avatar_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("mcv-render avatar"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_avatar"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &VERTEX_ATTRIBUTES,
                    })],
                },
                // Pas de culling : la seconde couche est visible des deux cotes.
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..wgpu::PrimitiveState::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                // Pas de melange alpha : les texels transparents sont ecartes (`discard`).
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_avatar"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(OUTPUT_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let bg_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mcv-render background sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let skin_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mcv-render skin sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..wgpu::SamplerDescriptor::default()
        });

        let bg_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mcv-render background params"),
            size: size_of::<BgParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mcv-render globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let default_bg = default_background();
        let bg_view = upload_texture(
            device,
            queue,
            "mcv-render background",
            (default_bg.width, default_bg.height),
            &default_bg.rgba,
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
        let bg_bind = background_bind_group(device, &bg_layout, &bg_view, &bg_sampler, &bg_params);

        let skin_texture = device.create_texture(&texture_descriptor(
            "mcv-render skin",
            (SKIN_SIZE, SKIN_SIZE),
        ));
        let skin = mcv_skin::fallback_skin();
        write_rgba(queue, &skin_texture, (SKIN_SIZE, SKIN_SIZE), &skin.rgba);
        let skin_view = skin_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let avatar_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mcv-render avatar bind group"),
            layout: &avatar_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&skin_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&skin_sampler),
                },
            ],
        });

        let (vertex_buf, index_buf, index_count) = mesh_buffers(device, skin.model);

        Self {
            size,
            output,
            output_view,
            output_view_unorm,
            _depth: depth,
            depth_view,
            bg_pipeline,
            avatar_pipeline,
            bg_layout,
            bg_sampler,
            bg_params,
            bg_size: (default_bg.width, default_bg.height),
            bg_bind,
            globals,
            skin_texture,
            avatar_bind,
            model: skin.model,
            vertex_buf,
            index_buf,
            index_count,
        }
    }

    /// Remplace le skin; reconstruit le maillage si le modele de bras change.
    /// Un skin dont la taille n'est pas 64x64 RGBA est ignore. Renvoie `true` si
    /// le skin a ete applique.
    pub fn set_skin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, skin: &Skin) -> bool {
        let side = SKIN_SIZE as usize;
        if skin.rgba.len() != side * side * 4 {
            return false;
        }
        write_rgba(
            queue,
            &self.skin_texture,
            (SKIN_SIZE, SKIN_SIZE),
            &skin.rgba,
        );
        if skin.model != self.model {
            let (vertex_buf, index_buf, index_count) = mesh_buffers(device, skin.model);
            self.vertex_buf = vertex_buf;
            self.index_buf = index_buf;
            self.index_count = index_count;
            self.model = skin.model;
        }
        true
    }

    /// Remplace le decor. Une image vide, incoherente ou trop grande pour le
    /// device est ignoree. Renvoie `true` si le decor a ete applique.
    pub fn set_background(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bg: &Background,
    ) -> bool {
        let max = device
            .limits()
            .max_texture_dimension_2d
            .min(MAX_BACKGROUND_DIM);
        let expected = u64::from(bg.width) * u64::from(bg.height) * 4;
        if bg.width == 0
            || bg.height == 0
            || bg.width > max
            || bg.height > max
            || bg.rgba.len() as u64 != expected
        {
            return false;
        }
        let view = upload_texture(
            device,
            queue,
            "mcv-render background",
            (bg.width, bg.height),
            &bg.rgba,
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
        self.bg_bind = background_bind_group(
            device,
            &self.bg_layout,
            &view,
            &self.bg_sampler,
            &self.bg_params,
        );
        self.bg_size = (bg.width, bg.height);
        true
    }

    /// Redimensionne la sortie (ignore si une dimension est nulle). La vue
    /// renvoyee par [`Renderer::output_view`] change alors.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let size = clamp_size(device, width, height);
        if size == self.size {
            return;
        }
        let (output, output_view, output_view_unorm, depth, depth_view) =
            create_targets(device, size);
        self.size = size;
        self.output = output;
        self.output_view = output_view;
        self.output_view_unorm = output_view_unorm;
        self._depth = depth;
        self.depth_view = depth_view;
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Dessine le decor puis l'avatar dans la texture de sortie.
    /// `mirror` retourne l'image finale (decor compris) horizontalement.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pose: &Pose,
        mirror: bool,
    ) {
        let pose = pose.clamped();
        let (width, height) = self.size;
        let aspect = width as f32 / height as f32;

        // Camera : vue de face (+Z), le cadre vertical couvre FRAME_HEIGHT / scale.
        let fov = FOV_Y_DEGREES.to_radians();
        let distance = (FRAME_HEIGHT / 2.0) / (fov / 2.0).tan() / pose.scale;
        let eye = FRAME_CENTER + Vec3::new(0.0, 0.0, distance);
        let view = rh::view::look_at_mat4(eye, FRAME_CENTER, Vec3::Y);
        let proj = rh::proj::directx::perspective(fov, aspect, NEAR, FAR);
        // Decalage dans le cadre (en coordonnees ecran normalisees), puis miroir.
        let shift = Mat4::from_translation(Vec3::new(pose.x, pose.y, 0.0));
        let flip = if mirror {
            Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0))
        } else {
            Mat4::IDENTITY
        };
        let view_proj = flip * shift * proj * view;

        let mut parts = [[[0.0; 4]; 4]; PART_COUNT];
        for (dst, m) in parts.iter_mut().zip(part_transforms(&pose)) {
            *dst = m.to_cols_array_2d();
        }
        let light = Vec3::new(-0.35, 0.55, 0.75).normalize();
        let globals = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            parts,
            light_dir: [light.x, light.y, light.z, 0.0],
            eye: [eye.x, eye.y, eye.z, 1.0],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        // Decor en mode "cover" : remplit le cadre, rogne ce qui depasse.
        let image_aspect = self.bg_size.0 as f32 / self.bg_size.1 as f32;
        let (su, sv) = if image_aspect > aspect {
            (aspect / image_aspect, 1.0)
        } else {
            (1.0, image_aspect / aspect)
        };
        let bg_params = BgParams {
            uv: [su, sv, if mirror { -1.0 } else { 1.0 }, 0.0],
        };
        queue.write_buffer(&self.bg_params, 0, bytemuck::bytes_of(&bg_params));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mcv-render encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mcv-render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.bg_pipeline);
            pass.set_bind_group(0, &self.bg_bind, &[]);
            pass.draw(0..3, 0..1);

            pass.set_pipeline(&self.avatar_pipeline);
            pass.set_bind_group(0, &self.avatar_bind, &[]);
            pass.set_vertex_buffer(0, self.vertex_buf.slice(..));
            pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.index_count, 0, 0..1);
        }
        queue.submit(Some(encoder.finish()));
    }

    /// Vue de la texture de sortie (`OUTPUT_FORMAT`).
    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.output_view
    }

    /// Vue `Rgba8Unorm` de la meme texture (octets sans conversion sRGB), pour
    /// l'afficher telle quelle dans egui. Recreee par [`Renderer::resize`].
    pub fn output_view_unorm(&self) -> &wgpu::TextureView {
        &self.output_view_unorm
    }

    /// Texture de sortie (`RENDER_ATTACHMENT | TEXTURE_BINDING | COPY_SRC`).
    pub fn output_texture(&self) -> &wgpu::Texture {
        &self.output
    }
}

fn clamp_size(device: &wgpu::Device, width: u32, height: u32) -> (u32, u32) {
    let max = device.limits().max_texture_dimension_2d.max(1);
    (width.clamp(1, max), height.clamp(1, max))
}

/// Sortie, ses vues (sRGB puis Unorm), profondeur et sa vue.
type Targets = (
    wgpu::Texture,
    wgpu::TextureView,
    wgpu::TextureView,
    wgpu::Texture,
    wgpu::TextureView,
);

/// Texture de sortie, tampon de profondeur et leurs vues.
fn create_targets(device: &wgpu::Device, (width, height): (u32, u32)) -> Targets {
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mcv-render output"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: OUTPUT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        // Vue Unorm de la meme texture : l'apercu egui lit les octets tels quels.
        view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
    });
    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mcv-render depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
    let output_view_unorm = output.create_view(&wgpu::TextureViewDescriptor {
        label: Some("mcv-render output (unorm)"),
        format: Some(wgpu::TextureFormat::Rgba8Unorm),
        ..Default::default()
    });
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    (output, output_view, output_view_unorm, depth, depth_view)
}

fn texture_descriptor(
    label: &'static str,
    (width, height): (u32, u32),
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    }
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &'static str,
    size: (u32, u32),
    rgba: &[u8],
) -> wgpu::Texture {
    let texture = device.create_texture(&texture_descriptor(label, size));
    write_rgba(queue, &texture, size, rgba);
    texture
}

fn write_rgba(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    (width, height): (u32, u32),
    rgba: &[u8],
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn background_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("mcv-render background bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params.as_entire_binding(),
            },
        ],
    })
}

/// Tampons de sommets et d'indices du maillage du joueur.
fn mesh_buffers(device: &wgpu::Device, model: SkinModel) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    let mesh = build_mesh(model);
    let vertex_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mcv-render vertices"),
        contents: bytemuck::cast_slice(&mesh.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mcv-render indices"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    (vertex_buf, index_buf, mesh.indices.len() as u32)
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
