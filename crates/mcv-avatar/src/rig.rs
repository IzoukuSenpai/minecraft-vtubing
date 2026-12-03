//! Squelette : une matrice par partie du corps.

use crate::mesh::PART_COUNT;
use crate::pose::Pose;
use glam::Mat4;

/// Matrices de transformation par partie (indexees par `Part as usize`).
pub fn part_transforms(pose: &Pose) -> [Mat4; PART_COUNT] {
    let _ = pose;
    [Mat4::IDENTITY; PART_COUNT]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Part;
    use crate::pose::ArmPose;
    use glam::Vec3;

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
