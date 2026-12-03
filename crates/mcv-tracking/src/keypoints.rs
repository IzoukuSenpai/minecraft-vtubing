//! Les 17 points du corps (ordre MoveNet / COCO).
#![forbid(unsafe_code)]

pub const KP_COUNT: usize = 17;
// "left" = gauche de la personne (donc a droite dans l'image).
pub const NOSE: usize = 0;
pub const LEFT_EYE: usize = 1;
pub const RIGHT_EYE: usize = 2;
pub const LEFT_EAR: usize = 3;
pub const RIGHT_EAR: usize = 4;
pub const LEFT_SHOULDER: usize = 5;
pub const RIGHT_SHOULDER: usize = 6;
pub const LEFT_ELBOW: usize = 7;
pub const RIGHT_ELBOW: usize = 8;
pub const LEFT_WRIST: usize = 9;
pub const RIGHT_WRIST: usize = 10;
pub const LEFT_HIP: usize = 11;
pub const RIGHT_HIP: usize = 12;
// 13..16 : genoux et chevilles (inutilises).

/// Score minimal pour qu'un point soit utilise.
pub const MIN_SCORE: f32 = 0.3;

/// Point normalise : x vers la droite, y vers le bas, 0..1 dans l'image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keypoint {
    pub x: f32,
    pub y: f32,
    pub score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Keypoints {
    pub points: [Keypoint; KP_COUNT],
    /// Largeur / hauteur de l'image.
    pub aspect: f32,
}

impl Keypoints {
    /// Rend les points sains : non fini -> score 0 (et position au centre), x et y bornes a
    /// -0.5..=1.5, score borne a 0..=1, aspect fini et dans 0.1..=10 (sinon 1).
    pub fn sanitized(self) -> Keypoints {
        let mut out = self;
        for p in &mut out.points {
            if p.x.is_finite() && p.y.is_finite() && p.score.is_finite() {
                p.x = p.x.clamp(-0.5, 1.5);
                p.y = p.y.clamp(-0.5, 1.5);
                p.score = p.score.clamp(0.0, 1.0);
            } else {
                *p = Keypoint {
                    x: 0.5,
                    y: 0.5,
                    score: 0.0,
                };
            }
        }
        out.aspect = if self.aspect.is_finite() {
            self.aspect.clamp(0.1, 10.0)
        } else {
            1.0
        };
        out
    }

    /// Point `i` s'il est assez fiable.
    pub(crate) fn reliable(&self, i: usize) -> Option<Keypoint> {
        let p = self.points[i];
        (p.score >= MIN_SCORE).then_some(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> Keypoints {
        Keypoints {
            points: [Keypoint {
                x: 0.5,
                y: 0.5,
                score: 0.9,
            }; KP_COUNT],
            aspect: 1.0,
        }
    }

    #[test]
    fn sanitized_zeroes_non_finite_and_clamps() {
        let mut k = blank();
        k.points[0].x = f32::NAN;
        k.points[1].y = f32::INFINITY;
        k.points[2].score = f32::NEG_INFINITY;
        k.points[3].x = 1e9;
        k.points[4].y = -1e9;
        k.points[5].score = 7.0;
        k.aspect = f32::NAN;
        let s = k.sanitized();
        for p in &s.points[..3] {
            assert_eq!(p.score, 0.0);
            assert!(p.x.is_finite() && p.y.is_finite());
        }
        assert_eq!(s.points[3].x, 1.5);
        assert_eq!(s.points[4].y, -0.5);
        assert_eq!(s.points[5].score, 1.0);
        assert_eq!(s.aspect, 1.0);
    }

    #[test]
    fn sanitized_keeps_good_points() {
        assert_eq!(blank().sanitized(), blank());
    }
}
