// Rendu du decor puis de l'avatar. Developped by AzurHOSTS.com and powered by AzurWare.fr.
//
// Les liaisons 0 a 2 servent au decor, 3 a 5 a l'avatar (deux pipelines, deux
// dispositions de groupe 0 distinctes).

// ---------------------------------------------------------------- Decor

struct BgParams {
    // xy : echelle UV du mode "cover", z : -1.0 si miroir, sinon 1.0.
    uv: vec4<f32>,
}

@group(0) @binding(0) var bg_tex: texture_2d<f32>;
@group(0) @binding(1) var bg_samp: sampler;
@group(0) @binding(2) var<uniform> bg: BgParams;

struct BgOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Triangle plein ecran sans tampon de sommets.
@vertex
fn vs_bg(@builtin(vertex_index) i: u32) -> BgOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: BgOut;
    o.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}

@fragment
fn fs_bg(in: BgOut) -> @location(0) vec4<f32> {
    let scale = vec2<f32>(bg.uv.x * bg.uv.z, bg.uv.y);
    let c = (in.uv - vec2<f32>(0.5, 0.5)) * scale + vec2<f32>(0.5, 0.5);
    return vec4<f32>(textureSample(bg_tex, bg_samp, c).rgb, 1.0);
}

// --------------------------------------------------------------- Avatar

struct Globals {
    view_proj: mat4x4<f32>,
    parts: array<mat4x4<f32>, 8>,
    // Direction vers la lumiere (xyz, normalisee).
    light_dir: vec4<f32>,
    // Position de la camera (xyz).
    eye: vec4<f32>,
}

@group(0) @binding(3) var<uniform> g: Globals;
@group(0) @binding(4) var skin_tex: texture_2d<f32>;
@group(0) @binding(5) var skin_samp: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) part: u32,
    @location(3) normal: vec3<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) normal: vec3<f32>,
}

@vertex
fn vs_avatar(v: VsIn) -> VsOut {
    let m = g.parts[v.part];
    let world = m * vec4<f32>(v.pos, 1.0);
    var o: VsOut;
    o.clip = g.view_proj * world;
    o.uv = v.uv;
    o.world_pos = world.xyz;
    o.normal = (m * vec4<f32>(v.normal, 0.0)).xyz;
    return o;
}

@fragment
fn fs_avatar(in: VsOut) -> @location(0) vec4<f32> {
    let texel = textureSample(skin_tex, skin_samp, in.uv);
    if texel.a < 0.5 {
        discard;
    }
    // Culling desactive : les faces vues par l'arriere ont leur normale inversee.
    var n = normalize(in.normal);
    if dot(n, g.eye.xyz - in.world_pos) < 0.0 {
        n = -n;
    }
    let light = 0.75 + 0.25 * max(dot(n, g.light_dir.xyz), 0.0);
    return vec4<f32>(texel.rgb * light, 1.0);
}
