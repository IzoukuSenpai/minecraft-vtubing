//! Lissage : filtre One Euro par champ de la `Pose`.
#![forbid(unsafe_code)]

use crate::keypoints::MIN_SCORE;
use mcv_avatar::{ArmPose, Pose};
use std::f32::consts::TAU;

const DEFAULT_DT: f32 = 1.0 / 30.0;
/// Duree sans detection avant le retour au neutre, puis duree de ce retour.
const HOLD: f32 = 0.5;
const FADE: f32 = 0.5;
const BETA: f32 = 0.02;
const D_CUTOFF: f32 = 1.0;

/// Bornes de `dt` : evite les depassements (derivee infinie) et un saut au neutre sur un
/// `dt` enorme.
const MIN_DT: f32 = 1e-4;
const MAX_DT: f32 = 0.25;

fn sane_dt(dt: f32) -> f32 {
    if dt.is_finite() && dt > 0.0 {
        dt.clamp(MIN_DT, MAX_DT)
    } else {
        DEFAULT_DT
    }
}

/// Filtre One Euro (Casiez et al.) : lisse au repos, reactif en mouvement rapide.
#[derive(Debug, Clone)]
pub struct OneEuro {
    min_cutoff: f32,
    beta: f32,
    d_cutoff: f32,
    /// (valeur filtree, derivee filtree)
    state: Option<(f32, f32)>,
}

impl OneEuro {
    pub fn new(min_cutoff: f32, beta: f32, d_cutoff: f32) -> Self {
        OneEuro {
            min_cutoff: positive(min_cutoff, 1.0),
            beta: if beta.is_finite() { beta.max(0.0) } else { 0.0 },
            d_cutoff: positive(d_cutoff, 1.0),
            state: None,
        }
    }

    pub fn set_min_cutoff(&mut self, min_cutoff: f32) {
        self.min_cutoff = positive(min_cutoff, self.min_cutoff);
    }

    /// Valeur non finie : la derniere sortie est conservee (0 au tout debut).
    pub fn filter(&mut self, value: f32, dt: f32) -> f32 {
        let dt = sane_dt(dt);
        if !value.is_finite() {
            return self.state.map_or(0.0, |(x, _)| x);
        }
        let Some((x_prev, dx_prev)) = self.state else {
            self.state = Some((value, 0.0));
            return value;
        };
        let dx = (value - x_prev) / dt;
        let dx_hat = dx_prev + alpha(self.d_cutoff, dt) * (dx - dx_prev);
        let cutoff = self.min_cutoff + self.beta * dx_hat.abs();
        let x_hat = x_prev + alpha(cutoff, dt) * (value - x_prev);
        if !(x_hat.is_finite() && dx_hat.is_finite()) {
            // Etat empoisonne (valeur enorme) : on repart de la valeur.
            self.state = Some((value, 0.0));
            return value;
        }
        self.state = Some((x_hat, dx_hat));
        x_hat
    }

    pub fn reset(&mut self) {
        self.state = None;
    }

    /// Place le filtre sur `value`, sans vitesse (reprise sans saut).
    fn seed(&mut self, value: f32) {
        if value.is_finite() {
            self.state = Some((value, 0.0));
        }
    }
}

fn positive(v: f32, default: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        default
    }
}

fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (TAU * cutoff);
    1.0 / (1.0 + tau / dt)
}

const FIELDS: usize = 20;

fn to_array(p: &Pose) -> [f32; FIELDS] {
    let arm = |a: &ArmPose| [a.pitch, a.roll, a.twist, a.elbow];
    let (r, l) = (arm(&p.right_arm), arm(&p.left_arm));
    [
        p.head_yaw,
        p.head_pitch,
        p.head_roll,
        p.torso_yaw,
        p.torso_roll,
        r[0],
        r[1],
        r[2],
        r[3],
        l[0],
        l[1],
        l[2],
        l[3],
        p.mouth_open,
        p.eye_left,
        p.eye_right,
        p.x,
        p.y,
        p.scale,
        p.confidence,
    ]
}

fn from_array(a: [f32; FIELDS]) -> Pose {
    let arm = |i: usize| ArmPose {
        pitch: a[i],
        roll: a[i + 1],
        twist: a[i + 2],
        elbow: a[i + 3],
    };
    Pose {
        head_yaw: a[0],
        head_pitch: a[1],
        head_roll: a[2],
        torso_yaw: a[3],
        torso_roll: a[4],
        right_arm: arm(5),
        left_arm: arm(9),
        mouth_open: a[13],
        eye_left: a[14],
        eye_right: a[15],
        x: a[16],
        y: a[17],
        scale: a[18],
        confidence: a[19],
    }
    .clamped()
}

fn min_cutoff_for(smoothing: f32) -> f32 {
    let s = if smoothing.is_finite() {
        smoothing.clamp(0.0, 1.0)
    } else {
        0.5
    };
    3.0 - s * 2.7
}

/// Lisse une `Pose` complete et gere la perte de suivi.
#[derive(Debug, Clone)]
pub struct PoseFilter {
    filters: Vec<OneEuro>,
    held: Pose,
    lost: f32,
}

impl PoseFilter {
    /// `smoothing` : 0.0 = reactif, 1.0 = tres lisse.
    pub fn new(smoothing: f32) -> Self {
        let cutoff = min_cutoff_for(smoothing);
        PoseFilter {
            filters: (0..FIELDS)
                .map(|_| OneEuro::new(cutoff, BETA, D_CUTOFF))
                .collect(),
            held: Pose::NEUTRAL,
            lost: 0.0,
        }
    }

    pub fn set_smoothing(&mut self, smoothing: f32) {
        let cutoff = min_cutoff_for(smoothing);
        for f in &mut self.filters {
            f.set_min_cutoff(cutoff);
        }
    }

    /// La `confidence` de sortie reste celle de la derniere detection pendant la tenue
    /// (0,5 s), puis decroit avec le fondu : ne pas s'en servir comme indicateur de suivi.
    /// `None` : pas de detection sur cette image. Une detection de `confidence` inferieure a
    /// `MIN_SCORE` compte comme `None`. Apres 0,5 s sans detection, retour a `Pose::NEUTRAL`
    /// en 0,5 s ; la reprise part de la valeur atteinte (pas de saut).
    pub fn update(&mut self, raw: Option<Pose>, dt: f32) -> Pose {
        let dt = sane_dt(dt);
        let valid = raw
            .map(|p| p.clamped())
            .filter(|p| p.confidence >= MIN_SCORE);
        let Some(pose) = valid else {
            return self.lose(dt);
        };
        self.lost = 0.0;
        let input = to_array(&pose);
        let mut out = [0.0; FIELDS];
        for ((o, f), v) in out.iter_mut().zip(&mut self.filters).zip(input) {
            *o = f.filter(v, dt);
        }
        self.held = from_array(out);
        self.held
    }

    fn lose(&mut self, dt: f32) -> Pose {
        self.lost = (self.lost + dt).min(1e6);
        if self.lost <= HOLD {
            return self.held;
        }
        let t = ((self.lost - HOLD) / FADE).clamp(0.0, 1.0);
        let (from, to) = (to_array(&self.held), to_array(&Pose::NEUTRAL));
        let mut out = [0.0; FIELDS];
        for (i, o) in out.iter_mut().enumerate() {
            *o = from[i] + (to[i] - from[i]) * t;
        }
        // Les filtres suivent la sortie : la reprise part d'ici.
        for (f, v) in self.filters.iter_mut().zip(out) {
            f.seed(v);
        }
        from_array(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;

    fn detected(x: f32) -> Pose {
        Pose {
            x,
            confidence: 0.9,
            ..Pose::NEUTRAL
        }
    }

    fn std_dev(v: &[f32]) -> f32 {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|a| (a - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn one_euro_converges_to_constant() {
        let mut f = OneEuro::new(1.0, 0.02, 1.0);
        f.filter(0.0, DT);
        let mut v = 0.0;
        for _ in 0..300 {
            v = f.filter(0.7, DT);
        }
        assert!((v - 0.7).abs() < 1e-3, "{v}");
    }

    #[test]
    fn one_euro_reduces_jitter() {
        let mut f = OneEuro::new(0.3, 0.02, 1.0);
        // Bruit pseudo-aleatoire deterministe (LCG) de +-0.05.
        let mut s: u32 = 12345;
        let mut noise = || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.1
        };
        let input: Vec<f32> = (0..600).map(|_| 0.5 + noise()).collect();
        let out: Vec<f32> = input.iter().map(|&v| f.filter(v, DT)).collect();
        let (si, so) = (std_dev(&input[60..]), std_dev(&out[60..]));
        assert!(so < 0.3 * si, "{so} vs {si}");
    }

    #[test]
    fn one_euro_follows_fast_motion() {
        let mut f = PoseFilter::new(0.3);
        for _ in 0..30 {
            f.update(Some(detected(0.0)), DT);
        }
        // Valeurs a 30 Hz, smoothing 0.3 : 4e image 0.798 (juste sous 0.8), 5e image 0.864.
        // Echelon de 0 a 1 : temps ecoule depuis l'image qui porte l'echelon.
        let mut frames = 0;
        let mut x = 0.0;
        while x <= 0.8 {
            frames += 1;
            x = f.update(Some(detected(1.0)), DT).x;
            assert!(frames < 20, "trop lent : {x}");
        }
        let t = (frames - 1) as f32 * DT;
        assert!(t < 0.15, "atteint en {t} s ({frames} images)");
    }

    #[test]
    fn lost_tracking_returns_to_neutral() {
        let mut f = PoseFilter::new(0.0);
        let mut last = Pose::NEUTRAL;
        for _ in 0..60 {
            last = f.update(Some(detected(0.8)), DT);
        }
        assert!(last.x > 0.7);
        let mut out = last;
        for _ in 0..15 {
            out = f.update(None, DT);
        }
        assert!((out.x - last.x).abs() < 1e-3, "{out:?}");
        for _ in 0..16 {
            out = f.update(None, DT);
        }
        for (a, b) in to_array(&out).iter().zip(to_array(&Pose::NEUTRAL)) {
            assert!((a - b).abs() < 1e-3, "{out:?}");
        }
        // Retour progressif, pas instantane.
        let mut f = PoseFilter::new(0.0);
        for _ in 0..60 {
            f.update(Some(detected(0.8)), DT);
        }
        let xs: Vec<f32> = (0..30).map(|_| f.update(None, DT).x).collect();
        assert!(xs.windows(2).all(|w| w[1] <= w[0] + 1e-6));
        assert!(xs[20] > 0.0 && xs[20] < 0.8);
    }

    #[test]
    fn recovery_after_loss_does_not_jump() {
        let mut f = PoseFilter::new(0.5);
        for _ in 0..30 {
            f.update(Some(detected(0.0)), DT);
        }
        for _ in 0..60 {
            f.update(None, DT);
        }
        let first = f.update(Some(detected(1.0)), DT);
        assert!(first.x < 0.6, "saut : {}", first.x);
        let mut x = first.x;
        for _ in 0..90 {
            x = f.update(Some(detected(1.0)), DT).x;
        }
        assert!(x > 0.95, "{x}");
    }

    #[test]
    fn low_confidence_counts_as_missing() {
        let mut f = PoseFilter::new(0.0);
        for _ in 0..30 {
            f.update(Some(detected(0.8)), DT);
        }
        let weak = Pose {
            x: -1.0,
            confidence: 0.1,
            ..Pose::NEUTRAL
        };
        let mut out = Pose::NEUTRAL;
        for _ in 0..15 {
            out = f.update(Some(weak), DT);
        }
        assert!(out.x > 0.7, "{out:?}");
        for _ in 0..20 {
            out = f.update(Some(weak), DT);
        }
        assert!(out.x.abs() < 1e-3, "{out:?}");
    }

    #[test]
    fn bad_dt_is_tolerated() {
        let mut f = PoseFilter::new(0.5);
        for dt in [0.0, -1.0, f32::NAN, f32::INFINITY, 1e30] {
            for _ in 0..3 {
                let p = f.update(Some(detected(0.5)), dt);
                assert_eq!(p, p.clamped());
                assert!(p.x.is_finite());
                let p = f.update(None, dt);
                assert_eq!(p, p.clamped());
            }
        }
        let mut e = OneEuro::new(1.0, 0.02, 1.0);
        for dt in [0.0, -1.0, f32::NAN] {
            assert!(e.filter(0.3, dt).is_finite());
        }
        assert_eq!(e.filter(f32::NAN, DT), e.filter(f32::NAN, DT));
        e.reset();
        assert_eq!(e.filter(0.9, DT), 0.9);
    }

    #[test]
    fn smoothing_can_change_and_is_sanitized() {
        let mut f = PoseFilter::new(f32::NAN);
        f.set_smoothing(5.0);
        f.set_smoothing(f32::NAN);
        f.set_smoothing(0.0);
        let p = f.update(Some(detected(0.4)), DT);
        assert!((p.x - 0.4).abs() < 1e-6);
    }

    #[test]
    fn invalid_dt_behaves_like_default() {
        let run = |dt: f32| {
            let mut f = PoseFilter::new(0.5);
            let mut out = vec![];
            for i in 0..40 {
                let raw = (i < 30).then(|| detected(if i % 7 < 3 { 0.2 } else { 0.6 }));
                out.push(f.update(raw, dt));
            }
            out
        };
        let reference = run(DT);
        for dt in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(run(dt), reference, "dt {dt}");
        }
    }

    #[test]
    fn huge_dt_is_bounded_and_does_not_snap_to_neutral() {
        let mut f = PoseFilter::new(0.0);
        for _ in 0..30 {
            f.update(Some(detected(0.8)), DT);
        }
        // Un dt enorme en absence compte pour 0,25 s au plus : toujours en tenue.
        let out = f.update(None, 1e30);
        assert!((out.x - 0.8).abs() < 1e-3, "{out:?}");
        // Subnormal ou valeur enorme : l'etat reste sain.
        let mut e = OneEuro::new(1.0, 0.02, 1.0);
        e.filter(0.0, DT);
        for (v, dt) in [
            (1e30, 1e-39),
            (f32::MAX, 1e-30),
            (-f32::MAX, 1e-4),
            (0.5, DT),
        ] {
            assert!(e.filter(v, dt).is_finite());
        }
        assert!(e.filter(0.5, DT).is_finite());
    }
}
