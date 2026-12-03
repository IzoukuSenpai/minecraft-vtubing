//! Calibration et solveur : points 2D -> `Pose`.
//! Toutes les distances utilisent `x * aspect` pour etre isotropes (unite : hauteur d'image).
#![forbid(unsafe_code)]

use crate::keypoints::*;
use glam::{Mat3, Vec3};
use mcv_avatar::{ArmPose, Pose, Side};

/// Gain de l'axe de tangage de la tete (axe grossier, assume).
const HEAD_PITCH_GAIN: f32 = 1.2;
/// Longueurs de repli (en largeurs d'epaules) tant que le bras n'a pas ete vu.
const DEFAULT_UPPER_ARM: f32 = 0.8;
const DEFAULT_FOREARM: f32 = 0.7;
/// Decroissance par observation du maximum glissant des longueurs (~4 min de demi-vie a 30 Hz).
const LENGTH_DECAY: f32 = 0.9999;
/// Largeur d'epaules minimale exploitable (hauteur d'image = 1).
const MIN_WIDTH: f32 = 1e-3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Calibration {
    /// Milieu des epaules au repos, en coordonnees normalisees de l'image.
    pub center: (f32, f32),
    /// Largeur des epaules a l'echelle 1 (unite isotrope).
    pub shoulder_width: f32,
    /// Longueur du haut du bras, ramenee a l'echelle de `shoulder_width`.
    pub upper_arm: f32,
    /// Longueur de l'avant-bras, ramenee a l'echelle de `shoulder_width`.
    pub forearm: f32,
    /// Valeur de repos de `(nez.y - milieu_yeux.y) / distance_yeux`.
    pub head_pitch_ratio: f32,
}

#[derive(Debug, Clone)]
pub struct Calibrator {
    pending: bool,
    center: (f32, f32),
    shoulder_width: f32,
    upper_arm: Option<f32>,
    forearm: Option<f32>,
    head_pitch_ratio: f32,
    seen: bool,
}

impl Default for Calibrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calibrator {
    pub fn new() -> Self {
        Calibrator {
            pending: true,
            center: (0.5, 0.55),
            shoulder_width: 0.3,
            upper_arm: None,
            forearm: None,
            head_pitch_ratio: 0.5,
            seen: false,
        }
    }

    /// Apprend en continu : le centre et la largeur d'epaules a la premiere observation fiable
    /// (ou apres `recenter`), les longueurs de bras comme maximum glissant.
    pub fn observe(&mut self, kp: &Keypoints) {
        let kp = kp.sanitized();
        let (Some(rs), Some(ls)) = (kp.reliable(RIGHT_SHOULDER), kp.reliable(LEFT_SHOULDER)) else {
            return;
        };
        let width = dist(rs, ls, kp.aspect);
        if width < MIN_WIDTH {
            return;
        }
        if self.pending {
            self.center = ((rs.x + ls.x) / 2.0, (rs.y + ls.y) / 2.0);
            self.shoulder_width = width;
            if let Some(r) = head_ratio(&kp) {
                self.head_pitch_ratio = r;
            }
            self.pending = false;
            self.seen = true;
        }
        // Ramene les longueurs a l'echelle de la calibration (distance a la camera).
        let norm = self.shoulder_width / width;
        let mut upper = self.upper_arm.map(|v| v * LENGTH_DECAY);
        let mut fore = self.forearm.map(|v| v * LENGTH_DECAY);
        for (sh, el, wr) in [
            (RIGHT_SHOULDER, RIGHT_ELBOW, RIGHT_WRIST),
            (LEFT_SHOULDER, LEFT_ELBOW, LEFT_WRIST),
        ] {
            let Some(e) = kp.reliable(el) else { continue };
            let u = dist(kp.points[sh], e, kp.aspect) * norm;
            upper = Some(upper.map_or(u, |v| v.max(u)));
            if let Some(w) = kp.reliable(wr) {
                let f = dist(e, w, kp.aspect) * norm;
                fore = Some(fore.map_or(f, |v| v.max(f)));
            }
        }
        self.upper_arm = upper;
        self.forearm = fore;
    }

    /// La prochaine observation fiable redefinit le centre (et l'echelle de reference).
    pub fn recenter(&mut self) {
        self.pending = true;
    }

    /// `None` tant que les epaules n'ont pas ete vues.
    pub fn calibration(&self) -> Option<Calibration> {
        self.seen.then(|| Calibration {
            center: self.center,
            shoulder_width: self.shoulder_width,
            upper_arm: self
                .upper_arm
                .unwrap_or(DEFAULT_UPPER_ARM * self.shoulder_width),
            forearm: self
                .forearm
                .unwrap_or(DEFAULT_FOREARM * self.shoulder_width),
            head_pitch_ratio: self.head_pitch_ratio,
        })
    }
}

fn dist(a: Keypoint, b: Keypoint, aspect: f32) -> f32 {
    ((a.x - b.x) * aspect).hypot(a.y - b.y)
}

/// `(nez.y - milieu_yeux.y) / distance_yeux`, si nez et yeux sont fiables.
fn head_ratio(kp: &Keypoints) -> Option<f32> {
    let n = kp.reliable(NOSE)?;
    let l = kp.reliable(LEFT_EYE)?;
    let r = kp.reliable(RIGHT_EYE)?;
    let d = dist(l, r, kp.aspect);
    (d > 1e-4).then(|| (n.y - (l.y + r.y) / 2.0) / d)
}

/// Roulis de la ligne droite-gauche (de la personne), dans la convention de `Pose` : negatif
/// (le haut part vers +X) quand le point gauche de la personne (a droite dans l'image) est
/// plus bas.
fn line_roll(right: Keypoint, left: Keypoint, aspect: f32) -> f32 {
    let dx = (left.x - right.x) * aspect;
    let dy = left.y - right.y;
    -dy.atan2(dx.abs().max(1e-6))
}

/// Tete : (yaw, pitch, roll absolu de la ligne des yeux).
fn head_angles(kp: &Keypoints, cal: &Calibration) -> (f32, f32, f32) {
    let Some(nose) = kp.reliable(NOSE) else {
        return (0.0, 0.0, 0.0);
    };
    let eyes = kp.reliable(LEFT_EYE).zip(kp.reliable(RIGHT_EYE));
    let ears = kp.reliable(LEFT_EAR).zip(kp.reliable(RIGHT_EAR));

    // Yaw : nez par rapport au milieu des oreilles, repli sur les yeux.
    let yaw = [ears, eyes]
        .into_iter()
        .flatten()
        .find_map(|(l, r)| {
            let half = dist(l, r, kp.aspect) / 2.0;
            (half > 1e-4).then(|| {
                let off = (nose.x - (l.x + r.x) / 2.0) * kp.aspect;
                (off / half).clamp(-1.0, 1.0).asin()
            })
        })
        .unwrap_or(0.0);

    let (pitch, roll) = match eyes {
        Some((l, r)) => {
            let pitch = head_ratio(kp)
                .map(|ratio| HEAD_PITCH_GAIN * (cal.head_pitch_ratio - ratio))
                .unwrap_or(0.0);
            (pitch, line_roll(r, l, kp.aspect))
        }
        None => (0.0, 0.0),
    };
    (yaw, pitch, roll)
}

/// Pose d'un bras. `torso_roll` : le bras est exprime dans le repere du buste.
fn solve_arm(
    kp: &Keypoints,
    cal: &Calibration,
    side: Side,
    torso_roll: f32,
    scale: f32,
) -> ArmPose {
    let (sh, el, wr) = match side {
        Side::Right => (RIGHT_SHOULDER, RIGHT_ELBOW, RIGHT_WRIST),
        Side::Left => (LEFT_SHOULDER, LEFT_ELBOW, LEFT_WRIST),
    };
    let (Some(s), Some(e)) = (kp.reliable(sh), kp.reliable(el)) else {
        return ArmPose::NEUTRAL;
    };
    let len = |l: f32| (l * scale).max(MIN_WIDTH);
    let u = Vec3::new((e.x - s.x) * kp.aspect, -(e.y - s.y), 0.0);
    let upper = with_depth(u, len(cal.upper_arm));
    let lower = match kp.reliable(wr) {
        Some(w) => {
            let f = Vec3::new((w.x - e.x) * kp.aspect, -(w.y - e.y), 0.0);
            with_depth(f, len(cal.forearm))
        }
        // Poignet absent : avant-bras dans le prolongement du haut du bras.
        None => upper,
    };
    let unroll = Mat3::from_rotation_z(-torso_roll);
    ArmPose::from_directions(side, unroll * upper, unroll * lower)
}

/// Ajoute la profondeur d'un segment de longueur `len` dont on voit la projection `v`
/// (toujours vers la camera, +Z).
fn with_depth(v: Vec3, len: f32) -> Vec3 {
    let z = (len * len - v.length_squared()).max(0.0).sqrt();
    Vec3::new(v.x, v.y, z)
}

fn finite_or(v: f32, default: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        default
    }
}

/// Calcule la pose a partir des points. Les entrees sont non fiables : le resultat est toujours
/// fini et borne.
pub fn solve(kp: &Keypoints, cal: &Calibration) -> Pose {
    let kp = kp.sanitized();
    let confidence =
        (kp.points[NOSE].score + kp.points[LEFT_SHOULDER].score + kp.points[RIGHT_SHOULDER].score)
            / 3.0;
    let (Some(rs), Some(ls)) = (kp.reliable(RIGHT_SHOULDER), kp.reliable(LEFT_SHOULDER)) else {
        return Pose {
            confidence,
            ..Pose::NEUTRAL
        }
        .clamped();
    };

    let mid = ((rs.x + ls.x) / 2.0, (rs.y + ls.y) / 2.0);
    let width = dist(rs, ls, kp.aspect);
    let scale = if cal.shoulder_width.is_finite() && cal.shoulder_width > MIN_WIDTH {
        width / cal.shoulder_width
    } else {
        1.0
    };
    let (cx, cy) = if cal.center.0.is_finite() && cal.center.1.is_finite() {
        cal.center
    } else {
        (0.5, 0.5)
    };
    let cal = Calibration {
        upper_arm: finite_or(cal.upper_arm, DEFAULT_UPPER_ARM * 0.3),
        forearm: finite_or(cal.forearm, DEFAULT_FOREARM * 0.3),
        head_pitch_ratio: if cal.head_pitch_ratio.is_finite() {
            cal.head_pitch_ratio
        } else {
            0.5
        },
        ..*cal
    };

    let torso_roll = line_roll(rs, ls, kp.aspect).clamp(-0.4, 0.4);
    let (head_yaw, head_pitch, eye_roll) = head_angles(&kp, &cal);
    // Les longueurs de bras suivent la distance a la camera.
    let arm_scale = scale.clamp(0.5, 2.0);

    Pose {
        head_yaw,
        head_pitch,
        // La tete herite du roulis du buste.
        head_roll: eye_roll - torso_roll,
        torso_yaw: 0.0,
        torso_roll,
        right_arm: solve_arm(&kp, &cal, Side::Right, torso_roll, arm_scale),
        left_arm: solve_arm(&kp, &cal, Side::Left, torso_roll, arm_scale),
        x: 2.0 * (mid.0 - cx),
        y: -2.0 * (mid.1 - cy),
        scale,
        confidence,
        ..Pose::NEUTRAL
    }
    .clamped()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use mcv_avatar::{part_transforms, Part};

    fn kp(x: f32, y: f32) -> Keypoint {
        Keypoint { x, y, score: 0.9 }
    }

    /// Personne assise de face, au centre, bras le long du corps.
    fn seated() -> Keypoints {
        let mut points = [kp(0.5, 0.9); KP_COUNT];
        points[NOSE] = kp(0.5, 0.36);
        points[LEFT_EYE] = kp(0.54, 0.32);
        points[RIGHT_EYE] = kp(0.46, 0.32);
        points[LEFT_EAR] = kp(0.60, 0.33);
        points[RIGHT_EAR] = kp(0.40, 0.33);
        points[LEFT_SHOULDER] = kp(0.65, 0.55);
        points[RIGHT_SHOULDER] = kp(0.35, 0.55);
        points[LEFT_ELBOW] = kp(0.65, 0.75);
        points[RIGHT_ELBOW] = kp(0.35, 0.75);
        points[LEFT_WRIST] = kp(0.65, 0.95);
        points[RIGHT_WRIST] = kp(0.35, 0.95);
        Keypoints {
            points,
            aspect: 1.0,
        }
    }

    fn cal() -> Calibration {
        Calibration {
            center: (0.5, 0.55),
            shoulder_width: 0.30,
            upper_arm: 0.2,
            forearm: 0.2,
            head_pitch_ratio: 0.5,
        }
    }

    fn set(k: &mut Keypoints, i: usize, x: f32, y: f32) {
        k.points[i].x = x;
        k.points[i].y = y;
    }

    fn at(p: &Pose, part: Part, v: Vec3) -> Vec3 {
        part_transforms(p)[part as usize].transform_point3(v)
    }

    fn shifted(mut k: Keypoints, dx: f32, dy: f32) -> Keypoints {
        for p in &mut k.points {
            p.x += dx;
            p.y += dy;
        }
        k
    }

    #[test]
    fn rest_pose_is_near_neutral() {
        let p = solve(&seated(), &cal());
        for v in [
            p.head_yaw,
            p.head_pitch,
            p.head_roll,
            p.torso_yaw,
            p.torso_roll,
            p.right_arm.pitch,
            p.right_arm.roll,
            p.right_arm.twist,
            p.right_arm.elbow,
            p.left_arm.pitch,
            p.left_arm.roll,
            p.left_arm.twist,
            p.left_arm.elbow,
        ] {
            assert!(v.abs() < 0.1, "{p:?}");
        }
        assert!(p.x.abs() < 1e-3 && p.y.abs() < 1e-3, "{p:?}");
        assert!((p.scale - 1.0).abs() < 1e-3, "{p:?}");
        assert!((p.confidence - 0.9).abs() < 1e-3);
    }

    #[test]
    fn moving_right_in_image_moves_avatar_right() {
        let p = solve(&shifted(seated(), 0.2, 0.0), &cal());
        assert!(p.x > 0.3, "{p:?}");
        let p = solve(&shifted(seated(), 0.0, 0.1), &cal());
        assert!(p.y < -0.1, "{p:?}");
    }

    #[test]
    fn moving_closer_scales_up() {
        let mut k = seated();
        set(&mut k, LEFT_SHOULDER, 0.725, 0.55);
        set(&mut k, RIGHT_SHOULDER, 0.275, 0.55);
        let p = solve(&k, &cal());
        assert!((p.scale - 1.5).abs() < 0.01, "{p:?}");
    }

    #[test]
    fn isotropic_with_aspect() {
        let mut k = seated();
        k.aspect = 2.0;
        for p in &mut k.points {
            p.x = 0.5 + (p.x - 0.5) / 2.0;
        }
        let p = solve(&k, &cal());
        assert!((p.scale - 1.0).abs() < 0.01, "{p:?}");
        assert!(p.torso_roll.abs() < 1e-3);
    }

    #[test]
    fn leaning_tilts_torso_same_way_on_screen() {
        let mut k = seated();
        // Epaule gauche de la personne (image droite) plus basse.
        set(&mut k, LEFT_SHOULDER, 0.65, 0.60);
        let p = solve(&k, &cal());
        let top = Vec3::new(0.0, 24.0, 0.0);
        assert!(at(&p, Part::Torso, top).x > 0.5, "{p:?}");
        // Et dans l'autre sens.
        let mut k = seated();
        set(&mut k, RIGHT_SHOULDER, 0.35, 0.60);
        let p = solve(&k, &cal());
        assert!(at(&p, Part::Torso, top).x < -0.5, "{p:?}");
    }

    #[test]
    fn head_turn_follows_nose() {
        let front = Vec3::new(0.0, 28.0, 4.0);
        let mut k = seated();
        set(&mut k, NOSE, 0.54, 0.36);
        let p = solve(&k, &cal());
        assert!(at(&p, Part::Head, front).x > 0.5, "{p:?}");
        let mut k = seated();
        set(&mut k, NOSE, 0.46, 0.36);
        let p = solve(&k, &cal());
        assert!(at(&p, Part::Head, front).x < -0.5, "{p:?}");
    }

    #[test]
    fn head_tilt_follows_eye_line() {
        let mut k = seated();
        // Oeil gauche de la personne (image droite) plus bas : le haut de la tete part vers +X.
        set(&mut k, LEFT_EYE, 0.54, 0.35);
        let p = solve(&k, &cal());
        assert!(p.head_roll < -0.1, "{p:?}");
        assert!(
            at(&p, Part::Head, Vec3::new(0.0, 32.0, 0.0)).x > 0.5,
            "{p:?}"
        );
        assert!(p.torso_roll.abs() < 1e-3);
    }

    #[test]
    fn looking_up_raises_pitch() {
        let mut k = seated();
        set(&mut k, NOSE, 0.5, 0.33);
        let p = solve(&k, &cal());
        assert!(p.head_pitch > 0.2, "{p:?}");
        let mut k = seated();
        set(&mut k, NOSE, 0.5, 0.40);
        assert!(solve(&k, &cal()).head_pitch < 0.0);
    }

    #[test]
    fn raised_arm_puts_avatar_wrist_above_shoulder() {
        let mut k = seated();
        // Bras droit de la personne (image gauche) leve.
        set(&mut k, RIGHT_ELBOW, 0.25, 0.38);
        set(&mut k, RIGHT_WRIST, 0.20, 0.19);
        let p = solve(&k, &cal());
        let wrist = at(&p, Part::RightArmLower, Vec3::new(-6.0, 12.0, 0.0));
        assert!(wrist.y > 24.0, "{wrist:?} {p:?}");
        assert!(wrist.x < 0.0, "{wrist:?}");
        // Le bras gauche n'a pas bouge.
        assert_eq!(p.left_arm, solve(&seated(), &cal()).left_arm);
    }

    #[test]
    fn arm_out_to_the_side_extends_sideways() {
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.15, 0.55);
        set(&mut k, RIGHT_WRIST, -0.05, 0.55);
        let p = solve(&k, &cal());
        let wrist = at(&p, Part::RightArmLower, Vec3::new(-6.0, 12.0, 0.0));
        assert!(wrist.x < -12.0, "{wrist:?} {p:?}");
        assert!((wrist.y - 23.0).abs() < 2.0, "{wrist:?}");
        // Cote gauche : symetrique.
        let mut k = seated();
        set(&mut k, LEFT_ELBOW, 0.85, 0.55);
        set(&mut k, LEFT_WRIST, 1.05, 0.55);
        let p = solve(&k, &cal());
        let wrist = at(&p, Part::LeftArmLower, Vec3::new(6.0, 12.0, 0.0));
        assert!(wrist.x > 12.0, "{wrist:?}");
        assert!((wrist.y - 23.0).abs() < 2.0, "{wrist:?}");
    }

    #[test]
    fn waving_forearm_points_up() {
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.15, 0.55);
        set(&mut k, RIGHT_WRIST, 0.15, 0.35);
        let p = solve(&k, &cal());
        let elbow = at(&p, Part::RightArmUpper, Vec3::new(-6.0, 18.0, 0.0));
        let wrist = at(&p, Part::RightArmLower, Vec3::new(-6.0, 12.0, 0.0));
        assert!(wrist.y > elbow.y + 3.0, "{elbow:?} {wrist:?}");
        assert!(wrist.z.abs() < 1.5, "{wrist:?}");
    }

    #[test]
    fn foreshortened_arm_points_at_camera() {
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.35, 0.55 + 0.06);
        set(&mut k, RIGHT_WRIST, 0.35, 0.55 + 0.12);
        let p = solve(&k, &cal());
        let elbow = at(&p, Part::RightArmUpper, Vec3::new(-6.0, 18.0, 0.0));
        assert!(elbow.z > 3.0, "{elbow:?} {p:?}");
    }

    #[test]
    fn right_arm_drives_right_arm_only() {
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.15, 0.55);
        set(&mut k, RIGHT_WRIST, 0.15, 0.35);
        let moved = part_transforms(&solve(&k, &cal()));
        let rest = part_transforms(&solve(&seated(), &cal()));
        for part in [Part::LeftArmUpper, Part::LeftArmLower] {
            assert!(moved[part as usize].abs_diff_eq(rest[part as usize], 1e-6));
        }
        let ru = Part::RightArmUpper as usize;
        assert!(!moved[ru].abs_diff_eq(rest[ru], 1e-3));
    }

    #[test]
    fn low_score_arm_relaxes_to_rest() {
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.15, 0.55);
        k.points[RIGHT_ELBOW].score = 0.1;
        let p = solve(&k, &cal());
        assert_eq!(p.right_arm, ArmPose::NEUTRAL);
        // Poignet seul absent : l'avant-bras prolonge le haut du bras.
        let mut k = seated();
        set(&mut k, RIGHT_ELBOW, 0.15, 0.55);
        k.points[RIGHT_WRIST].score = 0.0;
        let p = solve(&k, &cal());
        assert!(p.right_arm.elbow < 0.1, "{p:?}");
        assert!(p.right_arm.roll > 1.0, "{p:?}");
    }

    #[test]
    fn missing_shoulder_gives_neutral_with_confidence() {
        let mut k = seated();
        k.points[LEFT_SHOULDER].score = 0.1;
        let p = solve(&k, &cal());
        let expected = Pose {
            confidence: (0.9 + 0.1 + 0.9) / 3.0,
            ..Pose::NEUTRAL
        };
        assert_eq!(p, expected);
    }

    #[test]
    fn turned_head_with_hidden_ear_keeps_yaw() {
        let mut k = seated();
        set(&mut k, NOSE, 0.55, 0.36);
        k.points[RIGHT_EAR].score = 0.0;
        let p = solve(&k, &cal());
        assert!(p.head_yaw.abs() > 0.3, "{p:?}");
        assert!(p.head_yaw > 0.0);
    }

    #[test]
    fn nan_keypoints_never_reach_pose() {
        let bad = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e9,
            -1e9,
            f32::MAX,
        ];
        for (n, &b) in bad.iter().enumerate() {
            for i in 0..KP_COUNT {
                let mut k = seated();
                k.points[i].x = b;
                k.points[(i + n) % KP_COUNT].y = b;
                k.points[(i + 3) % KP_COUNT].score = b;
                let p = solve(&k, &cal());
                assert_eq!(p, p.clamped(), "{b} {i}: {p:?}");
            }
            let mut k = seated();
            for p in &mut k.points {
                p.x = b;
                p.y = b;
            }
            k.aspect = b;
            let p = solve(&k, &cal());
            assert_eq!(p, p.clamped(), "{b}: {p:?}");
        }
        // Calibration hostile.
        let hostile = Calibration {
            center: (f32::NAN, f32::INFINITY),
            shoulder_width: f32::NAN,
            upper_arm: f32::NEG_INFINITY,
            forearm: 0.0,
            head_pitch_ratio: f32::NAN,
        };
        let p = solve(&seated(), &hostile);
        assert_eq!(p, p.clamped(), "{p:?}");
    }

    #[test]
    fn calibrator_learns_lengths_and_recenter() {
        let mut c = Calibrator::new();
        assert!(c.calibration().is_none());
        let mut hidden = seated();
        hidden.points[LEFT_SHOULDER].score = 0.0;
        c.observe(&hidden);
        assert!(c.calibration().is_none());

        // Longueurs par defaut tant que les bras n'ont pas ete vus.
        let mut no_arms = seated();
        for i in [LEFT_ELBOW, RIGHT_ELBOW, LEFT_WRIST, RIGHT_WRIST] {
            no_arms.points[i].score = 0.0;
        }
        c.observe(&no_arms);
        let d = c.calibration().unwrap();
        assert!((d.upper_arm - 0.24).abs() < 1e-3 && (d.forearm - 0.21).abs() < 1e-3);

        c.observe(&seated());
        let k = c.calibration().unwrap();
        assert!((k.center.0 - 0.5).abs() < 1e-4 && (k.center.1 - 0.55).abs() < 1e-4);
        assert!((k.shoulder_width - 0.30).abs() < 1e-4);
        assert!((k.upper_arm - 0.2).abs() < 1e-4, "{k:?}");
        assert!((k.forearm - 0.2).abs() < 1e-4, "{k:?}");
        assert!((k.head_pitch_ratio - 0.5).abs() < 1e-3, "{k:?}");

        // Un bras raccourci (perspective) ne reduit pas la longueur apprise.
        let mut short = seated();
        set(&mut short, RIGHT_ELBOW, 0.35, 0.60);
        set(&mut short, LEFT_ELBOW, 0.65, 0.60);
        c.observe(&short);
        assert!((c.calibration().unwrap().upper_arm - 0.2).abs() < 1e-3);

        // Le centre ne bouge pas tout seul...
        c.observe(&shifted(seated(), 0.1, 0.0));
        assert!((c.calibration().unwrap().center.0 - 0.5).abs() < 1e-4);
        // ... mais suit apres recenter.
        c.recenter();
        c.observe(&shifted(seated(), 0.1, 0.05));
        let k = c.calibration().unwrap();
        assert!((k.center.0 - 0.6).abs() < 1e-4 && (k.center.1 - 0.60).abs() < 1e-4);
    }

    #[test]
    fn calibrator_ignores_hostile_input() {
        let mut c = Calibrator::new();
        let mut k = seated();
        for p in &mut k.points {
            p.x = f32::NAN;
        }
        c.observe(&k);
        assert!(c.calibration().is_none());
        let mut k = seated();
        k.points[LEFT_SHOULDER].x = 1e9;
        c.observe(&k);
        let cal = c.calibration().unwrap();
        assert!(cal.center.0.is_finite() && cal.shoulder_width.is_finite());
    }
}
