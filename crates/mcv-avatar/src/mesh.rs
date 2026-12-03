//! Maillage du joueur Minecraft (UV du skin 64x64 inclus).

use mcv_skin::SkinModel;

pub const PART_COUNT: usize = 8;

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Head,
    Torso,
    RightArmUpper,
    RightArmLower,
    LeftArmUpper,
    LeftArmLower,
    RightLeg,
    LeftLeg,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub part: u32,
    pub normal: [f32; 3],
}

#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

/// Construit le maillage complet (couche de base et seconde couche).
pub fn build_mesh(model: SkinModel) -> Mesh {
    build_mesh_inner(model, true)
}

/// Une boite du joueur : position au repos, dimensions UV et pivot logique.
struct BoxSpec {
    part: Part,
    /// Coins min et max de la boite au repos.
    min: [f32; 3],
    max: [f32; 3],
    /// Origine UV de la couche de base et de la seconde couche.
    uv_base: (f32, f32),
    uv_overlay: (f32, f32),
    /// Dimensions UV (largeur, hauteur, profondeur) de la boite complete du skin.
    dims: (f32, f32, f32),
    /// Decalage vertical (en pixels) et hauteur de la tranche UV pour les cotes.
    v_slice: (f32, f32),
    /// Gonflement de la seconde couche.
    inflate: f32,
}

fn boxes(model: SkinModel) -> Vec<BoxSpec> {
    let aw: f32 = match model {
        SkinModel::Classic => 4.0,
        SkinModel::Slim => 3.0,
    };
    type Uv = (f32, f32);
    let arm =
        |part: Part, x0: f32, x1: f32, y0: f32, y1: f32, base: Uv, overlay: Uv, offset: f32| {
            BoxSpec {
                part,
                min: [x0, y0, -2.0],
                max: [x1, y1, 2.0],
                uv_base: base,
                uv_overlay: overlay,
                dims: (aw, 12.0, 4.0),
                v_slice: (offset, 6.0),
                inflate: 0.25,
            }
        };
    let simple = |part: Part,
                  min: [f32; 3],
                  max: [f32; 3],
                  base: Uv,
                  overlay: Uv,
                  dims: (f32, f32, f32),
                  inflate: f32| BoxSpec {
        part,
        min,
        max,
        uv_base: base,
        uv_overlay: overlay,
        dims,
        v_slice: (0.0, dims.1),
        inflate,
    };
    let r = (-4.0 - aw, -4.0);
    let l = (4.0, 4.0 + aw);
    vec![
        simple(
            Part::Head,
            [-4.0, 24.0, -4.0],
            [4.0, 32.0, 4.0],
            (0.0, 0.0),
            (32.0, 0.0),
            (8.0, 8.0, 8.0),
            0.5,
        ),
        simple(
            Part::Torso,
            [-4.0, 12.0, -2.0],
            [4.0, 24.0, 2.0],
            (16.0, 16.0),
            (16.0, 32.0),
            (8.0, 12.0, 4.0),
            0.25,
        ),
        arm(
            Part::RightArmUpper,
            r.0,
            r.1,
            18.0,
            24.0,
            (40.0, 16.0),
            (40.0, 32.0),
            0.0,
        ),
        arm(
            Part::RightArmLower,
            r.0,
            r.1,
            12.0,
            18.0,
            (40.0, 16.0),
            (40.0, 32.0),
            6.0,
        ),
        arm(
            Part::LeftArmUpper,
            l.0,
            l.1,
            18.0,
            24.0,
            (32.0, 48.0),
            (48.0, 48.0),
            0.0,
        ),
        arm(
            Part::LeftArmLower,
            l.0,
            l.1,
            12.0,
            18.0,
            (32.0, 48.0),
            (48.0, 48.0),
            6.0,
        ),
        simple(
            Part::RightLeg,
            [-4.0, 0.0, -2.0],
            [0.0, 12.0, 2.0],
            (0.0, 16.0),
            (0.0, 32.0),
            (4.0, 12.0, 4.0),
            0.25,
        ),
        simple(
            Part::LeftLeg,
            [0.0, 0.0, -2.0],
            [4.0, 12.0, 2.0],
            (16.0, 48.0),
            (0.0, 48.0),
            (4.0, 12.0, 4.0),
            0.25,
        ),
    ]
}

/// Rectangle UV en pixels : (u0, v0, largeur, hauteur).
type Rect = (f32, f32, f32, f32);

/// Ajoute une boite (4 sommets et 6 indices par face), triangles CCW vus de l'exterieur.
fn push_box(mesh: &mut Mesh, spec: &BoxSpec, uv_origin: (f32, f32), inflate: f32) {
    let (u, v) = uv_origin;
    let (w, _h, d) = spec.dims;
    let (off, sh) = spec.v_slice;
    let [x0, y0, z0] = spec.min.map(|c| c - inflate);
    let [x1, y1, z1] = spec.max.map(|c| c + inflate);
    let side_v = v + d + off;
    let top: Rect = (u + d, v, w, d);
    let bottom: Rect = (u + d + w, v, w, d);
    let right: Rect = (u, side_v, d, sh);
    let front: Rect = (u + d, side_v, w, sh);
    let left: Rect = (u + d + w, side_v, d, sh);
    let back: Rect = (u + 2.0 * d + w, side_v, w, sh);

    // Pour chaque face : normale, 4 coins (bas-gauche, bas-droit, haut-droit,
    // haut-gauche vus de l'exterieur) et rectangle UV. Les UV vont du coin
    // bas-gauche (u0, v1) au coin haut-droit (u1, v0) de l'image.
    let faces: [([f32; 3], [[f32; 3]; 4], Rect); 6] = [
        // +Z (face avant, non miroir)
        (
            [0.0, 0.0, 1.0],
            [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
            front,
        ),
        // -Z (dos)
        (
            [0.0, 0.0, -1.0],
            [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
            back,
        ),
        // -X (cote droit du personnage)
        (
            [-1.0, 0.0, 0.0],
            [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
            right,
        ),
        // +X (cote gauche du personnage)
        (
            [1.0, 0.0, 0.0],
            [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
            left,
        ),
        // +Y (dessus) : bord bas de l'image = avant
        (
            [0.0, 1.0, 0.0],
            [[x0, y1, z1], [x1, y1, z1], [x1, y1, z0], [x0, y1, z0]],
            top,
        ),
        // -Y (dessous) : bord haut de l'image = avant
        (
            [0.0, -1.0, 0.0],
            [[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]],
            bottom,
        ),
    ];

    for (normal, corners, (ru, rv, rw, rh)) in faces {
        let base = mesh.vertices.len() as u32;
        let (u0, u1) = (ru / ATLAS, (ru + rw) / ATLAS);
        let (v0, v1) = (rv / ATLAS, (rv + rh) / ATLAS);
        let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        for (pos, uv) in corners.into_iter().zip(uvs) {
            mesh.vertices.push(Vertex {
                pos,
                uv,
                part: spec.part as u32,
                normal,
            });
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

/// Taille de l'atlas du skin (pixels).
const ATLAS: f32 = 64.0;

fn build_mesh_inner(model: SkinModel, include_overlay: bool) -> Mesh {
    let mut mesh = Mesh::default();
    let specs = boxes(model);
    for spec in &specs {
        push_box(&mut mesh, spec, spec.uv_base, 0.0);
    }
    if include_overlay {
        for spec in &specs {
            push_box(&mut mesh, spec, spec.uv_overlay, spec.inflate);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(model: SkinModel) -> Mesh {
        build_mesh_inner(model, false)
    }

    fn part_verts(mesh: &Mesh, part: Part) -> Vec<&Vertex> {
        mesh.vertices
            .iter()
            .filter(|v| v.part == part as u32)
            .collect()
    }

    fn front_verts(mesh: &Mesh, part: Part) -> Vec<&Vertex> {
        part_verts(mesh, part)
            .into_iter()
            .filter(|v| v.normal == [0.0, 0.0, 1.0])
            .collect()
    }

    fn extent(vs: &[&Vertex], axis: usize) -> f32 {
        let max = vs.iter().map(|v| v.pos[axis]).fold(f32::MIN, f32::max);
        let min = vs.iter().map(|v| v.pos[axis]).fold(f32::MAX, f32::min);
        max - min
    }

    /// Plage v (en pixels) de la face +Z d'une partie, couche de base.
    fn front_v_range(mesh: &Mesh, part: Part) -> (f32, f32) {
        let vs = front_verts(mesh, part);
        assert_eq!(vs.len(), 4);
        let lo = vs.iter().map(|v| v.uv[1]).fold(f32::MAX, f32::min);
        let hi = vs.iter().map(|v| v.uv[1]).fold(f32::MIN, f32::max);
        (lo * 64.0, hi * 64.0)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn classic_mesh_counts() {
        let m = build_mesh(SkinModel::Classic);
        assert_eq!(m.vertices.len(), 384);
        assert_eq!(m.indices.len(), 576);
        for part in 0..PART_COUNT as u32 {
            assert_eq!(m.vertices.iter().filter(|v| v.part == part).count(), 48);
        }
    }

    #[test]
    fn uvs_are_normalized() {
        for model in [SkinModel::Classic, SkinModel::Slim] {
            let m = build_mesh(model);
            assert!(!m.vertices.is_empty());
            for v in m.vertices {
                assert!((0.0..=1.0).contains(&v.uv[0]), "{:?}", v.uv);
                assert!((0.0..=1.0).contains(&v.uv[1]), "{:?}", v.uv);
            }
        }
    }

    #[test]
    fn head_front_face_uv() {
        let m = base(SkinModel::Classic);
        let vs = front_verts(&m, Part::Head);
        assert_eq!(vs.len(), 4);
        for (u, v) in [(8.0, 8.0), (16.0, 8.0), (8.0, 16.0), (16.0, 16.0)] {
            assert!(
                vs.iter()
                    .any(|p| close(p.uv[0] * 64.0, u) && close(p.uv[1] * 64.0, v)),
                "coin ({u},{v}) manquant"
            );
        }
    }

    #[test]
    fn front_face_is_not_mirrored() {
        let m = base(SkinModel::Classic);
        let vs = front_verts(&m, Part::Head);
        assert_eq!(vs.len(), 4);
        for v in vs {
            let expected_u = if v.pos[0] < 0.0 { 8.0 } else { 16.0 };
            assert!(close(v.uv[0] * 64.0, expected_u));
            let expected_v = if v.pos[1] > 28.0 { 8.0 } else { 16.0 };
            assert!(close(v.uv[1] * 64.0, expected_v));
        }
    }

    #[test]
    fn slim_arms_are_3_wide() {
        let slim = base(SkinModel::Slim);
        let classic = base(SkinModel::Classic);
        assert_eq!(extent(&part_verts(&slim, Part::RightArmUpper), 0), 3.0);
        assert_eq!(extent(&part_verts(&classic, Part::RightArmUpper), 0), 4.0);
    }

    #[test]
    fn mesh_bounds() {
        let m = base(SkinModel::Classic);
        assert!(!m.vertices.is_empty());
        for v in &m.vertices {
            assert!((-8.0..=8.0).contains(&v.pos[0]));
            assert!((0.0..=32.0).contains(&v.pos[1]));
            assert!((-4.0..=4.0).contains(&v.pos[2]));
        }
        let all: Vec<&Vertex> = m.vertices.iter().collect();
        assert_eq!(extent(&all, 0), 16.0);
        assert_eq!(extent(&all, 1), 32.0);
        assert_eq!(extent(&all, 2), 8.0);
    }

    #[test]
    fn arm_halves_split_uv() {
        let m = base(SkinModel::Classic);
        let (a, b) = front_v_range(&m, Part::RightArmUpper);
        assert!(close(a, 20.0) && close(b, 26.0), "{a} {b}");
        let (a, b) = front_v_range(&m, Part::RightArmLower);
        assert!(close(a, 26.0) && close(b, 32.0), "{a} {b}");
    }

    #[test]
    fn indices_in_range() {
        let m = build_mesh(SkinModel::Slim);
        assert!(!m.indices.is_empty());
        assert!(m.indices.iter().all(|&i| (i as usize) < m.vertices.len()));
    }

    #[test]
    fn triangles_wind_counter_clockwise_outwards() {
        use glam::Vec3;
        let m = build_mesh(SkinModel::Classic);
        assert!(!m.indices.is_empty());
        for tri in m.indices.chunks(3) {
            let p = |i: u32| Vec3::from(m.vertices[i as usize].pos);
            let n = Vec3::from(m.vertices[tri[0] as usize].normal);
            let geo = (p(tri[1]) - p(tri[0])).cross(p(tri[2]) - p(tri[0]));
            assert!(geo.dot(n) > 0.0, "triangle mal oriente");
        }
    }

    #[test]
    fn face_normals_point_away_from_the_box_center() {
        use glam::Vec3;
        for model in [SkinModel::Classic, SkinModel::Slim] {
            let m = build_mesh(model);
            let specs = boxes(model);
            // 6 faces de 4 sommets par boite, couche de base puis seconde couche.
            assert_eq!(m.vertices.len(), specs.len() * 2 * 24);
            for (face_idx, face) in m.vertices.chunks(4).enumerate() {
                let spec = &specs[(face_idx / 6) % specs.len()];
                let center = (Vec3::from(spec.min) + Vec3::from(spec.max)) / 2.0;
                let face_center = face.iter().map(|v| Vec3::from(v.pos)).sum::<Vec3>() / 4.0;
                let normal = Vec3::from(face[0].normal);
                assert!(
                    normal.dot(face_center - center) > 0.0,
                    "face {face_idx} ({:?}) : normale rentrante",
                    spec.part
                );
            }
        }
    }

    /// Coins min et max d'une suite de sommets.
    fn bounds(vs: &[Vertex]) -> ([f32; 3], [f32; 3]) {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        for v in vs {
            for a in 0..3 {
                min[a] = min[a].min(v.pos[a]);
                max[a] = max[a].max(v.pos[a]);
            }
        }
        (min, max)
    }

    #[test]
    fn overlay_layer_uv_origins_and_inflate() {
        let m = build_mesh(SkinModel::Classic);
        let specs = boxes(SkinModel::Classic);
        let n = specs.len();
        // (partie, origine UV attendue de la face avant de la seconde couche)
        let expected = [
            (Part::Head, (40.0, 8.0)),
            (Part::Torso, (20.0, 36.0)),
            (Part::RightArmUpper, (44.0, 36.0)),
            (Part::LeftArmUpper, (52.0, 52.0)),
            (Part::RightLeg, (4.0, 36.0)),
            (Part::LeftLeg, (4.0, 52.0)),
        ];
        for (part, (eu, ev)) in expected {
            let i = specs.iter().position(|s| s.part == part).unwrap();
            // La face avant (+Z) est la premiere face de la boite : sommets
            // bas-gauche (u0, v1) puis, en 4e position, haut-gauche (u0, v0).
            let front = &m.vertices[(n + i) * 24..(n + i) * 24 + 4];
            assert_eq!(front[0].normal, [0.0, 0.0, 1.0]);
            assert!(close(front[3].uv[0] * 64.0, eu), "{part:?} u");
            assert!(close(front[3].uv[1] * 64.0, ev), "{part:?} v");
        }
        for (i, spec) in specs.iter().enumerate() {
            let (bmin, bmax) = bounds(&m.vertices[i * 24..(i + 1) * 24]);
            let (omin, omax) = bounds(&m.vertices[(n + i) * 24..(n + i + 1) * 24]);
            let inflate = if spec.part == Part::Head { 0.5 } else { 0.25 };
            for a in 0..3 {
                assert!(close(bmin[a] - omin[a], inflate), "{:?} min {a}", spec.part);
                assert!(close(omax[a] - bmax[a], inflate), "{:?} max {a}", spec.part);
            }
        }
    }

    #[test]
    fn normals_are_unit_axes() {
        let m = build_mesh(SkinModel::Classic);
        assert!(!m.vertices.is_empty());
        for v in m.vertices {
            let n = glam::Vec3::from(v.normal);
            assert!((n.length() - 1.0).abs() < 1e-6);
        }
    }
}
