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

fn build_mesh_inner(_model: SkinModel, _include_overlay: bool) -> Mesh {
    // Stub (RED).
    Mesh::default()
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
    fn normals_are_unit_axes() {
        let m = build_mesh(SkinModel::Classic);
        assert!(!m.vertices.is_empty());
        for v in m.vertices {
            let n = glam::Vec3::from(v.normal);
            assert!((n.length() - 1.0).abs() < 1e-6);
        }
    }
}
