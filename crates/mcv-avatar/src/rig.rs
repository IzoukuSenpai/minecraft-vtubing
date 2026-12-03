//! Squelette : une matrice par partie du corps.

use crate::mesh::{Part, PART_COUNT};
use crate::pose::{ArmPose, Pose, Side};
use glam::{Mat3, Mat4, Vec3};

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
    // La torsion tourne autour de l'axe du bras (x = +-6), puis roll et pitch l'orientent.
    let axis = Vec3::new(side * ARM_AXIS_X, shoulder.y, 0.0);
    let upper = *torso
        * about(
            shoulder,
            Mat4::from_rotation_z(side * a.roll) * Mat4::from_rotation_x(a.pitch),
        )
        * about(axis, Mat4::from_rotation_y(a.twist));
    // Le coude est a y = 18; elbow > 0 plie l'avant-bras vers l'avant (+Z).
    let elbow = Vec3::new(shoulder.x, ELBOW_Y, 0.0);
    let lower = upper * about(elbow, Mat4::from_rotation_x(-a.elbow));
    (upper, lower)
}

/// Hauteur du pivot du coude.
const ELBOW_Y: f32 = 18.0;

/// Abscisse (en valeur absolue) de l'axe du bras.
const ARM_AXIS_X: f32 = 6.0;

/// Directions monde (haut du bras, avant-bras) obtenues pour `pose` (buste neutre),
/// a partir des os de repos (0, -1, 0). Meme composition que `arm`.
pub(crate) fn arm_directions(side: Side, pose: ArmPose) -> (Vec3, Vec3) {
    let a = pose.clamped();
    let rest = Vec3::new(0.0, -1.0, 0.0);
    let upper = Mat3::from_rotation_z(side.sign() * a.roll) * Mat3::from_rotation_x(a.pitch);
    let forearm = upper * Mat3::from_rotation_y(a.twist) * Mat3::from_rotation_x(-a.elbow);
    (upper * rest, forearm * rest)
}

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

    fn pose_of(side: Side, arm: ArmPose) -> Pose {
        match side {
            Side::Right => Pose {
                right_arm: arm,
                ..Pose::NEUTRAL
            },
            Side::Left => Pose {
                left_arm: arm,
                ..Pose::NEUTRAL
            },
        }
    }

    /// Directions (haut du bras, avant-bras) mesurees sur les os de repos transformes.
    fn measured(arm: ArmPose, side: Side) -> (Vec3, Vec3) {
        let x = side.sign() * 6.0;
        let t = part_transforms(&pose_of(side, arm));
        let (u, l) = match side {
            Side::Right => (Part::RightArmUpper, Part::RightArmLower),
            Side::Left => (Part::LeftArmUpper, Part::LeftArmLower),
        };
        let shoulder = at(t[u as usize], Vec3::new(x, 24.0, 0.0));
        let elbow_u = at(t[u as usize], Vec3::new(x, 18.0, 0.0));
        let elbow_l = at(t[l as usize], Vec3::new(x, 18.0, 0.0));
        let wrist = at(t[l as usize], Vec3::new(x, 12.0, 0.0));
        assert!(elbow_u.distance(elbow_l) < 1e-3, "coude disjoint");
        (
            (elbow_u - shoulder).normalize(),
            (wrist - elbow_l).normalize(),
        )
    }

    fn mirror(v: Vec3) -> Vec3 {
        Vec3::new(-v.x, v.y, v.z)
    }

    #[test]
    fn neutral_twist_changes_nothing() {
        for (side, part) in [
            (Side::Right, Part::RightArmUpper),
            (Side::Left, Part::LeftArmUpper),
        ] {
            let pose = pose_of(
                side,
                ArmPose {
                    pitch: -0.7,
                    roll: 0.5,
                    twist: 0.0,
                    elbow: 0.9,
                },
            );
            let upper = part_transforms(&pose)[part as usize];
            let shoulder = Vec3::new(side.sign() * 5.0, 22.0, 0.0);
            let expected = about(
                shoulder,
                Mat4::from_rotation_z(side.sign() * 0.5) * Mat4::from_rotation_x(-0.7),
            );
            assert!(upper.abs_diff_eq(expected, EPS), "{side:?}");
        }
    }

    #[test]
    fn twist_alone_keeps_upper_arm_axis() {
        for side in [Side::Right, Side::Left] {
            let x = side.sign() * 6.0;
            let pose = pose_of(
                side,
                ArmPose {
                    twist: 1.0,
                    ..ArmPose::NEUTRAL
                },
            );
            let part = match side {
                Side::Right => Part::RightArmUpper,
                Side::Left => Part::LeftArmUpper,
            };
            let m = part_transforms(&pose)[part as usize];
            let elbow = Vec3::new(x, 18.0, 0.0);
            let wrist = Vec3::new(x, 12.0, 0.0);
            assert!(at(m, elbow).abs_diff_eq(elbow, EPS));
            assert!(at(m, wrist).abs_diff_eq(wrist, EPS));
            // Un point hors de l'axe, lui, tourne.
            let off = Vec3::new(x - 2.0, 18.0, 0.0);
            assert!(at(m, off).distance(off) > 0.5);
        }
    }

    #[test]
    fn arm_directions_matches_part_transforms() {
        let pose = ArmPose {
            pitch: -0.8,
            roll: 0.6,
            twist: 0.7,
            elbow: 1.1,
        };
        for side in [Side::Right, Side::Left] {
            let (mu, ml) = measured(pose, side);
            let (au, al) = arm_directions(side, pose);
            assert!(mu.abs_diff_eq(au, 1e-4), "{mu:?} {au:?}");
            assert!(ml.abs_diff_eq(al, 1e-4), "{ml:?} {al:?}");
        }
    }

    #[test]
    fn from_directions_rest_pose() {
        let down = Vec3::new(0.0, -1.0, 0.0);
        for side in [Side::Right, Side::Left] {
            let p = ArmPose::from_directions(side, down, down);
            assert!(p.pitch.abs() < 1e-3, "{p:?}");
            assert!(p.roll.abs() < 1e-3, "{p:?}");
            assert!(p.twist.abs() < 1e-3, "{p:?}");
            assert!(p.elbow.abs() < 1e-3, "{p:?}");
        }
    }

    /// Couples (haut du bras, avant-bras) pour le bras droit (exterieur = -X).
    fn right_arm_cases() -> Vec<(Vec3, Vec3)> {
        let v = Vec3::new;
        vec![
            // Tendu sur le cote.
            (v(-1.0, 0.0, 0.0), v(-1.0, 0.0, 0.0)),
            // Tendu vers l'avant.
            (v(0.0, 0.0, 1.0), v(0.0, 0.0, 1.0)),
            // Leve au-dessus de la tete : verticale exacte (pitch = -pi), legere
            // inclinaison vers l'interieur / l'exterieur, et leve vers l'avant.
            (v(0.0, 1.0, 0.0), v(0.0, 1.0, 0.0)),
            (v(0.2, 1.0, 0.0), v(0.2, 1.0, 0.0)),
            (v(-0.1, 1.0, 0.0), v(-0.1, 1.0, 0.0)),
            (v(-0.4, 1.0, 0.4), v(-0.4, 1.0, 0.4)),
            // Signe de la main : haut du bras horizontal, avant-bras vertical.
            (v(-1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)),
            // Main sur le bureau : haut du bras vers le bas, avant-bras vers la camera.
            (v(0.0, -1.0, 0.0), v(0.0, 0.0, 1.0)),
            // Main vers la camera.
            (v(0.0, 0.0, 1.0), v(0.0, 0.0, 1.0)),
            // Divers plausibles.
            (v(-1.0, -1.0, 0.0), v(-1.0, -1.0, 0.0)),
            (v(-0.5, -1.0, 0.5), v(0.0, -0.2, 1.0)),
            (v(0.0, -1.0, 0.3), v(0.0, 0.5, 1.0)),
            (v(-1.0, -0.3, 0.3), v(-0.3, 1.0, 0.2)),
            (v(-0.6, 0.2, 1.0), v(-0.6, 0.2, 1.0)),
            (v(-0.2, -1.0, 0.0), v(0.0, -0.5, 1.0)),
            (v(-1.0, 0.5, 0.2), v(-1.0, 0.5, 0.2)),
        ]
    }

    #[test]
    fn from_directions_roundtrip() {
        for (u, l) in right_arm_cases() {
            for side in [Side::Right, Side::Left] {
                let (uu, ll) = match side {
                    Side::Right => (u, l),
                    Side::Left => (mirror(u), mirror(l)),
                };
                let pose = ArmPose::from_directions(side, uu, ll);
                let (gu, gl) = measured(pose, side);
                let eu = gu.angle_between(uu.normalize());
                let el = gl.angle_between(ll.normalize());
                assert!(eu < 0.05, "{side:?} upper {uu:?}: {eu} ({pose:?})");
                assert!(el < 0.05, "{side:?} lower {ll:?}: {el} ({pose:?})");
            }
        }
    }

    #[test]
    fn from_directions_handles_degenerate_input() {
        let nan = Vec3::new(f32::NAN, 0.0, 1.0);
        let inf = Vec3::new(f32::INFINITY, 1.0, 0.0);
        let huge = Vec3::new(1e30, -1e30, 1e30);
        let tiny = Vec3::new(1e-30, 0.0, 0.0);
        let up = Vec3::new(0.0, 1.0, 0.0);
        let down = Vec3::new(0.0, -1.0, 0.0);
        let cases = [
            (Vec3::ZERO, Vec3::ZERO),
            (nan, nan),
            (inf, down),
            (huge, huge),
            (tiny, tiny),
            (up, up),
            (up, down),
            (down, up),
            (Vec3::Z, -Vec3::Z),
            (Vec3::X, -Vec3::X),
        ];
        for (u, l) in cases {
            for side in [Side::Right, Side::Left] {
                let p = ArmPose::from_directions(side, u, l);
                assert!(
                    p.pitch.is_finite()
                        && p.roll.is_finite()
                        && p.twist.is_finite()
                        && p.elbow.is_finite(),
                    "{p:?}"
                );
                assert_eq!(p, p.clamped(), "hors bornes : {p:?}");
            }
        }
    }

    #[test]
    fn from_directions_respects_clamp() {
        // Bras tendu droit vers l'arriere : le pitch est borne a 1.0, la pose bornee la
        // plus proche est renvoyee (et non le repos).
        for side in [Side::Right, Side::Left] {
            let back = Vec3::new(0.0, 0.0, -1.0);
            let p = ArmPose::from_directions(side, back, back);
            assert!((-3.2..=1.0).contains(&p.pitch), "{p:?}");
            assert!((-0.2..=2.8).contains(&p.roll), "{p:?}");
            assert!((-1.6..=1.6).contains(&p.twist), "{p:?}");
            assert!((0.0..=2.4).contains(&p.elbow), "{p:?}");
            assert!((p.pitch - 1.0).abs() < 1e-3, "{p:?}");
            let (gu, _) = arm_directions(side, p);
            let rest = Vec3::new(0.0, -1.0, 0.0);
            assert!(gu.angle_between(back) < rest.angle_between(back) - 0.5);
        }
    }

    #[test]
    fn from_directions_overhead_outward_lean_dead_zone_is_small() {
        // Documente la zone morte (inclinaison exterieure 0.2 a 0.34 rad).
        for theta in [0.2_f32, 0.25, 0.27, 0.3, 0.34] {
            let dir = Vec3::new(-theta.sin(), theta.cos(), 0.0);
            let pose = ArmPose::from_directions(Side::Right, dir, dir);
            let (gu, _) = measured(pose, Side::Right);
            assert!(gu.angle_between(dir) < 0.1, "theta {theta}: {pose:?}");
        }
    }

    #[test]
    fn from_directions_twist_sign_is_stable_when_forearm_points_back() {
        // Haut du bras vers le bas, avant-bras vers l'arriere avec une petite composante
        // laterale : la torsion doit suivre le signe de cette composante, sans saut.
        for side in [Side::Right, Side::Left] {
            for x in [0.05_f32, 0.051, 0.049, -0.05, -0.051, -0.049] {
                let down = Vec3::new(0.0, -1.0, 0.0);
                let pose = ArmPose::from_directions(side, down, Vec3::new(x, 0.0, -1.0));
                assert!(
                    pose.twist.signum() == x.signum() && pose.twist.abs() > 1.5,
                    "{side:?} x {x}: {pose:?}"
                );
                assert!(pose.elbow.is_finite());
            }
        }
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
