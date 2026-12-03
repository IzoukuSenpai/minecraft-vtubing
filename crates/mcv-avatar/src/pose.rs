//! Pose du personnage (angles en radians).

/// Pose d'un bras. `elbow` : 0 = tendu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmPose {
    pub pitch: f32,
    pub roll: f32,
    pub elbow: f32,
}

impl ArmPose {
    pub const NEUTRAL: ArmPose = ArmPose {
        pitch: 0.0,
        roll: 0.0,
        elbow: 0.0,
    };

    fn clamped(self) -> ArmPose {
        ArmPose {
            pitch: limit(self.pitch, -3.2, 1.0, 0.0),
            roll: limit(self.roll, -0.2, 2.8, 0.0),
            elbow: limit(self.elbow, 0.0, 2.4, 0.0),
        }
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
    fn neutral_is_stable_under_clamp() {
        assert_eq!(Pose::NEUTRAL.clamped(), Pose::NEUTRAL);
    }
}
