//! Pose du personnage (angles en radians).

use crate::rig::arm_directions;
use glam::{Mat3, Vec3};

/// Cote du personnage (et non de l'ecran) : `Right` est le bras a x negatif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Right,
    Left,
}

impl Side {
    /// -1 pour le bras droit (x negatif), +1 pour le gauche.
    pub(crate) fn sign(self) -> f32 {
        match self {
            Side::Right => -1.0,
            Side::Left => 1.0,
        }
    }
}

/// Borne de la torsion, en radians.
const TWIST_MAX: f32 = 1.6;

/// Poids du haut du bras dans le score de `from_directions`.
const UPPER_WEIGHT: f32 = 100.0;

/// Pose d'un bras. `elbow` : 0 = tendu. `twist` : torsion du haut du bras autour de son axe.
///
/// Attention : le signe de `twist` est relatif au monde (positif : l'avant-bras part vers +X,
/// pour les deux bras), contrairement a `roll` qui est miroir selon le cote. Pour mettre une
/// pose en miroir, il faut donc inverser `twist`.
///
/// Zone morte de `from_directions` : un haut du bras leve presque a la verticale avec une
/// inclinaison vers l'exterieur d'environ 0.20 a 0.34 rad n'est pas atteignable avec les
/// bornes de `roll` (erreur maximale d'environ 0.07 rad) ; la pose bornee la plus proche
/// est renvoyee.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmPose {
    pub pitch: f32,
    pub roll: f32,
    pub twist: f32,
    pub elbow: f32,
}

impl ArmPose {
    pub const NEUTRAL: ArmPose = ArmPose {
        pitch: 0.0,
        roll: 0.0,
        twist: 0.0,
        elbow: 0.0,
    };

    pub(crate) fn clamped(self) -> ArmPose {
        ArmPose {
            pitch: limit(self.pitch, -3.2, 1.0, 0.0),
            roll: limit(self.roll, -0.2, 2.8, 0.0),
            twist: limit(self.twist, -TWIST_MAX, TWIST_MAX, 0.0),
            elbow: limit(self.elbow, 0.0, 2.4, 0.0),
        }
    }

    /// Angles tels que, une fois passes a `part_transforms`, le haut du bras pointe vers
    /// `upper` et l'avant-bras vers `lower` (vecteurs monde, +X droite ecran, +Y haut,
    /// +Z camera ; non normalises acceptes). Entrees non finies ou nulles : repos (0, -1, 0).
    /// Direction hors des bornes : on vise la pose bornee la plus proche.
    pub fn from_directions(side: Side, upper: Vec3, lower: Vec3) -> ArmPose {
        let u = unit_or_rest(upper);
        let l = unit_or_rest(lower);
        let s = side.sign();

        // Haut du bras : U = (cos p sin a, -cos p cos a, -sin p) avec a = s * roll.
        // Deux branches : p0 = asin(-Uz) et p1 = -pi - p0 (bras leve au-dessus de la tete).
        let p0 = (-u.z).clamp(-1.0, 1.0).asin();
        let mut best: Option<(f32, ArmPose)> = None;
        for p in [p0, -std::f32::consts::PI - p0] {
            let c = p.cos();
            let a = if c.abs() < 1e-4 {
                0.0
            } else {
                (u.x / c).atan2(-u.y / c)
            };
            let upper_pose = ArmPose {
                pitch: p,
                roll: s * a,
                twist: 0.0,
                elbow: 0.0,
            }
            .clamped();
            // Avant-bras, dans le repere du haut du bras (roll et pitch deja bornes).
            let rot = Mat3::from_rotation_z(s * upper_pose.roll)
                * Mat3::from_rotation_x(upper_pose.pitch);
            let local = rot.inverse() * l;
            let twist = if local.x.hypot(local.z) < 1e-4 {
                0.0
            } else {
                local.x.atan2(local.z)
            };
            // Torsions candidates : la torsion exacte bornee et, si elle sort des bornes,
            // les deux bornes (le meilleur cote est choisi par le score, sans saut arbitraire).
            let twists = [twist.clamp(-TWIST_MAX, TWIST_MAX), TWIST_MAX, -TWIST_MAX];
            let n = if twist.abs() > TWIST_MAX { 3 } else { 1 };
            for &tw in &twists[..n] {
                // Coude recalcule pour la torsion retenue : angle dans le plan (y, z)
                // apres avoir defait la torsion.
                let flat = Mat3::from_rotation_y(-tw) * local;
                let elbow = flat.z.atan2(-flat.y);
                let pose = ArmPose {
                    twist: tw,
                    elbow,
                    ..upper_pose
                }
                .clamped();
                let (got_u, got_l) = arm_directions(side, pose);
                // Le haut du bras prime (quasi lexicographique) : la torsion et le coude ne
                // doivent pas faire deriver le haut du bras.
                let score = UPPER_WEIGHT * got_u.dot(u) + got_l.dot(l);
                if best.is_none_or(|(b, _)| score > b) {
                    best = Some((score, pose));
                }
            }
        }
        best.map_or(ArmPose::NEUTRAL, |(_, pose)| pose)
    }
}

/// Normalise `v` ; vecteur nul ou non fini : direction de repos (0, -1, 0).
fn unit_or_rest(v: Vec3) -> Vec3 {
    const REST: Vec3 = Vec3::new(0.0, -1.0, 0.0);
    if !v.is_finite() {
        return REST;
    }
    // Mise a l'echelle prealable : evite le depassement de capacite du carre.
    let m = v.abs().max_element();
    if m < 1e-12 {
        return REST;
    }
    let n = (v / m).normalize_or_zero();
    if n == Vec3::ZERO {
        REST
    } else {
        n
    }
}

/// Angles en radians. Repere : +X a droite de l'ecran, +Y vers le haut, +Z vers la camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub head_yaw: f32,
    pub head_pitch: f32,
    pub head_roll: f32,
    pub torso_yaw: f32,
    pub torso_roll: f32,
    pub right_arm: ArmPose,
    pub left_arm: ArmPose,
    /// 0.0..=1.0
    pub mouth_open: f32,
    /// 0.0..=1.0, 1.0 = ouvert
    pub eye_left: f32,
    /// 0.0..=1.0, 1.0 = ouvert
    pub eye_right: f32,
    /// Decalage dans le cadre, -1.0..=1.0, 0 = centre.
    pub x: f32,
    /// Decalage dans le cadre, -1.0..=1.0, 0 = centre.
    pub y: f32,
    /// 1.0 = plan buste par defaut.
    pub scale: f32,
    /// 0.0..=1.0
    pub confidence: f32,
}

impl Pose {
    pub const NEUTRAL: Pose = Pose {
        head_yaw: 0.0,
        head_pitch: 0.0,
        head_roll: 0.0,
        torso_yaw: 0.0,
        torso_roll: 0.0,
        right_arm: ArmPose::NEUTRAL,
        left_arm: ArmPose::NEUTRAL,
        mouth_open: 0.0,
        eye_left: 1.0,
        eye_right: 1.0,
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        confidence: 0.0,
    };

    /// Borne tous les champs; les valeurs non finies deviennent la valeur neutre.
    pub fn clamped(self) -> Pose {
        Pose {
            head_yaw: limit(self.head_yaw, -1.2, 1.2, 0.0),
            head_pitch: limit(self.head_pitch, -0.9, 0.9, 0.0),
            head_roll: limit(self.head_roll, -0.6, 0.6, 0.0),
            torso_yaw: limit(self.torso_yaw, -0.6, 0.6, 0.0),
            torso_roll: limit(self.torso_roll, -0.4, 0.4, 0.0),
            right_arm: self.right_arm.clamped(),
            left_arm: self.left_arm.clamped(),
            mouth_open: limit(self.mouth_open, 0.0, 1.0, 0.0),
            eye_left: limit(self.eye_left, 0.0, 1.0, 1.0),
            eye_right: limit(self.eye_right, 0.0, 1.0, 1.0),
            x: limit(self.x, -1.0, 1.0, 0.0),
            y: limit(self.y, -1.0, 1.0, 0.0),
            scale: limit(self.scale, 0.5, 2.0, 1.0),
            confidence: limit(self.confidence, 0.0, 1.0, 0.0),
        }
    }
}

/// Borne `v` dans `lo..=hi`; une valeur non finie est remplacee par `neutral`.
fn limit(v: f32, lo: f32, hi: f32, neutral: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        neutral
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamped_limits_and_nan() {
        let p = Pose {
            head_yaw: 9.0,
            scale: f32::NAN,
            x: f32::INFINITY,
            ..Pose::NEUTRAL
        }
        .clamped();
        assert_eq!(p.head_yaw, 1.2);
        assert_eq!(p.scale, 1.0);
        assert_eq!(p.x, 0.0);
    }

    #[test]
    fn clamped_arm_and_eye_bounds() {
        let p = Pose {
            right_arm: ArmPose {
                pitch: -10.0,
                roll: 10.0,
                twist: 0.0,
                elbow: -1.0,
            },
            eye_left: f32::NAN,
            ..Pose::NEUTRAL
        }
        .clamped();
        assert_eq!(p.right_arm.pitch, -3.2);
        assert_eq!(p.right_arm.roll, 2.8);
        assert_eq!(p.right_arm.elbow, 0.0);
        assert_eq!(p.eye_left, 1.0);
    }

    #[test]
    fn clamped_twist_bounds_and_nan() {
        let t = |v: f32| {
            ArmPose {
                twist: v,
                ..ArmPose::NEUTRAL
            }
            .clamped()
            .twist
        };
        assert_eq!(t(9.0), 1.6);
        assert_eq!(t(-9.0), -1.6);
        assert_eq!(t(f32::NAN), 0.0);
    }

    #[test]
    fn neutral_is_stable_under_clamp() {
        assert_eq!(Pose::NEUTRAL.clamped(), Pose::NEUTRAL);
    }
}
