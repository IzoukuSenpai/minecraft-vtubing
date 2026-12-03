//! Squelette : une matrice par partie du corps.

use crate::mesh::{Part, PART_COUNT};
use crate::pose::{ArmPose, Pose};
use glam::{Mat4, Vec3};

/// Matrices de transformation par partie (indexees par `Part as usize`).
pub fn part_transforms(pose: &Pose) -> [Mat4; PART_COUNT] {
    let p = pose.clamped();

    // Buste : pivote autour de (0, 12, 0).
    let torso = about(
        Vec3::new(0.0, 12.0, 0.0),
        Mat4::from_rotation_z(p.torso_roll) * Mat4::from_rotation_y(p.torso_yaw),
    );
    // Tete : yaw positif vers +X, pitch positif regarde vers le haut.
    let head = torso
        * about(
            Vec3::new(0.0, 24.0, 0.0),
            Mat4::from_rotation_y(p.head_yaw)
                * Mat4::from_rotation_x(-p.head_pitch)
                * Mat4::from_rotation_z(p.head_roll),
        );

    let (ru, rl) = arm(&torso, Vec3::new(-5.0, 22.0, 0.0), p.right_arm, -1.0);
    let (lu, ll) = arm(&torso, Vec3::new(5.0, 22.0, 0.0), p.left_arm, 1.0);

    let mut out = [Mat4::IDENTITY; PART_COUNT];
    out[Part::Head as usize] = head;
    out[Part::Torso as usize] = torso;
    out[Part::RightArmUpper as usize] = ru;
    out[Part::RightArmLower as usize] = rl;
    out[Part::LeftArmUpper as usize] = lu;
    out[Part::LeftArmLower as usize] = ll;
    // Jambes fixes : identite.
    out
}

/// Applique `rotation` autour du point `pivot`.
fn about(pivot: Vec3, rotation: Mat4) -> Mat4 {
    Mat4::from_translation(pivot) * rotation * Mat4::from_translation(-pivot)
}

/// Haut du bras et avant-bras. `side` : -1 pour le bras droit (x negatif), +1 pour le gauche.
fn arm(torso: &Mat4, shoulder: Vec3, a: ArmPose, side: f32) -> (Mat4, Mat4) {
    // pitch < 0 leve le bras vers l'avant (+Z); roll > 0 l'ecarte du corps.
    let upper = *torso
        * about(
            shoulder,
            Mat4::from_rotation_z(side * a.roll) * Mat4::from_rotation_x(a.pitch),
        );
    // Le coude est a y = 18; elbow > 0 plie l'avant-bras vers l'avant (+Z).
    let elbow = Vec3::new(shoulder.x, ELBOW_Y, 0.0);
    let lower = upper * about(elbow, Mat4::from_rotation_x(-a.elbow));
    (upper, lower)
}

/// Hauteur du pivot du coude.
const ELBOW_Y: f32 = 18.0;

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    fn assert_identity(m: Mat4) {
        assert!(m.abs_diff_eq(Mat4::IDENTITY, EPS), "pas identite : {m:?}");
    }

    fn at(m: Mat4, p: Vec3) -> Vec3 {
        m.transform_point3(p)
    }

    #[test]
    fn neutral_is_identity() {
        for m in part_transforms(&Pose::NEUTRAL) {
            assert_identity(m);
        }
    }

    #[test]
    fn head_yaw_keeps_pivot_fixed() {
        let pose = Pose {
            head_yaw: 0.5,
            ..Pose::NEUTRAL
        };
        let m = part_transforms(&pose)[Part::Head as usize];
        let pivot = Vec3::new(0.0, 24.0, 0.0);
        assert!(at(m, pivot).abs_diff_eq(pivot, EPS));
        let nose = Vec3::new(0.0, 28.0, 4.0);
        assert!(at(m, nose).distance(nose) > 0.5);
    }

    #[test]
    fn head_yaw_positive_turns_towards_plus_x() {
        let pose = Pose {
            head_yaw: 0.5,
            ..Pose::NEUTRAL
        };
        let m = part_transforms(&pose)[Part::Head as usize];
        assert!(at(m, Vec3::new(0.0, 28.0, 4.0)).x > 0.0);
    }

    #[test]
    fn head_pitch_positive_looks_up() {
        let pose = Pose {
            head_pitch: 0.5,
            ..Pose::NEUTRAL
        };
        let m = part_transforms(&pose)[Part::Head as usize];
        assert!(at(m, Vec3::new(0.0, 28.0, 4.0)).y > 28.0);
    }

    #[test]
    fn torso_roll_carries_head_and_arms() {
        let pose = Pose {
            torso_roll: 0.3,
            ..Pose::NEUTRAL
        };
        let t = part_transforms(&pose);
        for part in [
            Part::Head,
            Part::Torso,
            Part::RightArmUpper,
            Part::RightArmLower,
            Part::LeftArmUpper,
            Part::LeftArmLower,
        ] {
            assert!(
                !t[part as usize].abs_diff_eq(Mat4::IDENTITY, EPS),
                "{part:?} devrait bouger"
            );
        }
        assert_identity(t[Part::RightLeg as usize]);
        assert_identity(t[Part::LeftLeg as usize]);
    }

    #[test]
    fn elbow_moves_only_lower_arm() {
        let pose = Pose {
            right_arm: ArmPose {
                elbow: 1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let t = part_transforms(&pose);
        assert!(!t[Part::RightArmLower as usize].abs_diff_eq(Mat4::IDENTITY, EPS));
        assert_identity(t[Part::RightArmUpper as usize]);
        assert_identity(t[Part::LeftArmLower as usize]);
    }

    #[test]
    fn elbow_bends_forearm_forward() {
        let pose = Pose {
            right_arm: ArmPose {
                elbow: 1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let m = part_transforms(&pose)[Part::RightArmLower as usize];
        assert!(at(m, Vec3::new(-6.0, 12.0, 0.0)).z > 1.0);
    }

    #[test]
    fn torso_and_elbow_compose_in_order() {
        let pose = Pose {
            torso_roll: 0.3,
            right_arm: ArmPose {
                elbow: 1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let t = part_transforms(&pose);
        let pivot = Vec3::new(-6.0, 18.0, 0.0);
        let via_torso = at(t[Part::Torso as usize], pivot);
        assert!(via_torso.distance(pivot) > 0.5, "le buste doit bouger");
        // Epaule a 0 : le haut du bras suit le buste ; le pivot du coude est sur
        // l'axe de pliage, donc l'avant-bras le laisse la ou le buste le met.
        assert!(at(t[Part::RightArmUpper as usize], pivot).abs_diff_eq(via_torso, EPS));
        assert!(at(t[Part::RightArmLower as usize], pivot).abs_diff_eq(via_torso, EPS));
        // Un point de l'avant-bras, lui, est deplace par le pliage du coude.
        let forearm = Vec3::new(-6.0, 12.0, 0.0);
        let upper = at(t[Part::RightArmUpper as usize], forearm);
        let lower = at(t[Part::RightArmLower as usize], forearm);
        assert!(upper.distance(lower) > 1.0, "{upper:?} {lower:?}");
    }

    #[test]
    fn lower_arm_follows_shoulder() {
        let pose = Pose {
            right_arm: ArmPose {
                pitch: 1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let t = part_transforms(&pose);
        let elbow = Vec3::new(-6.0, 18.0, 0.0);
        let upper = at(t[Part::RightArmUpper as usize], elbow);
        let lower = at(t[Part::RightArmLower as usize], elbow);
        assert!(upper.distance(elbow) > 0.5, "le bras doit bouger");
        assert!(upper.abs_diff_eq(lower, EPS));
    }

    #[test]
    fn arm_pitch_negative_raises_forward() {
        let pose = Pose {
            right_arm: ArmPose {
                pitch: -1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let m = part_transforms(&pose)[Part::RightArmUpper as usize];
        assert!(at(m, Vec3::new(-5.0, 12.0, 0.0)).z > 1.0);
    }

    #[test]
    fn arm_roll_positive_lifts_away_from_body() {
        let pose = Pose {
            right_arm: ArmPose {
                roll: 1.0,
                ..ArmPose::NEUTRAL
            },
            left_arm: ArmPose {
                roll: 1.0,
                ..ArmPose::NEUTRAL
            },
            ..Pose::NEUTRAL
        };
        let t = part_transforms(&pose);
        assert!(at(t[Part::RightArmUpper as usize], Vec3::new(-5.0, 12.0, 0.0)).x < -5.0);
        assert!(at(t[Part::LeftArmUpper as usize], Vec3::new(5.0, 12.0, 0.0)).x > 5.0);
    }

    #[test]
    fn out_of_range_pose_is_clamped() {
        let pose = Pose {
            head_yaw: 9.0,
            ..Pose::NEUTRAL
        };
        let clamped = Pose {
            head_yaw: 1.2,
            ..Pose::NEUTRAL
        };
        assert_eq!(part_transforms(&pose), part_transforms(&clamped));
    }
}
