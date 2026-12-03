//! Estimateur de pose : MoveNet sur ONNX Runtime, CPU, 2 threads intra-op, 1 inter-op (AzurHOSTS).
//!
//! Decision (controleur, ecart au plan "1 intra-op" valide) : 2 threads intra-op, jamais plus.
//! Base mesuree : sur le PC de dev (charge 55-63 %), 2 threads donnent environ 25-30 % de latence
//! en moins que 1 (`estimator_tuning_ab`), et la CI (runner Windows) passe de 10,85 ms a 6,89 ms
//! par image. Cout CPU : voir la sortie `INFERENCE_MS` de `estimator_speed_is_reported`
//! (`cpu_upper_ms` = temps mur x threads, borne haute ; `pct_core_30hz` = part d'un coeur a 30 Hz).
//! L'image est empruntee le temps de l'appel, jamais conservee, jamais ecrite.

use std::path::Path;

use ort::environment::Environment;
use ort::ep::CPU;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::{TensorElementType, TensorRef};

use crate::keypoints::Keypoints;
use crate::model::{parse_output, Letterbox, Preprocessor, RgbFrame, MODEL_BYTES};
use crate::runtime::{load_runtime, TrackingError};

/// Type d'entree du modele tel que lu dans la session, avec son tampon reutilise.
enum InputBuf {
    I32(Vec<i32>),
    F32(Vec<f32>),
}

pub struct PoseEstimator {
    session: Session,
    input_size: u32,
    pre: Preprocessor,
    input: InputBuf,
}

/// Reglages de session (mesures A/B dans `estimator_tuning_ab`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tuning {
    pub intra_threads: usize,
    pub spinning: bool,
    pub level: GraphOptimizationLevel,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            // Decision : 2 threads (voir le doc du module). L'attente active et le niveau
            // d'optimisation ne changent rien de significatif.
            intra_threads: 2,
            spinning: false,
            level: GraphOptimizationLevel::Level3,
        }
    }
}

fn build_session(env: &Environment, t: Tuning) -> ort::Result<Session> {
    let mut builder = Session::builder(env)?
        .with_optimization_level(t.level)?
        .with_intra_threads(t.intra_threads)?
        .with_inter_threads(1)?
        .with_parallel_execution(false)?
        .with_intra_op_spinning(t.spinning)?
        .with_inter_op_spinning(false)?
        .with_execution_providers([CPU::default().build()])?;
    builder.commit_from_memory(MODEL_BYTES)
}

impl PoseEstimator {
    /// `dll_dir` : dossier absolu contenant `onnxruntime.dll` (le dossier de l'exe en production).
    pub fn new(dll_dir: &Path) -> Result<Self, TrackingError> {
        Self::with_tuning(dll_dir, Tuning::default())
    }

    pub(crate) fn with_tuning(dll_dir: &Path, tuning: Tuning) -> Result<Self, TrackingError> {
        let env = load_runtime(dll_dir)?;
        let session = build_session(env, tuning).map_err(|_| TrackingError::Model)?;

        let outlet = session.inputs().first().ok_or(TrackingError::Model)?;
        let (ty, shape) = match outlet.dtype() {
            ort::value::ValueType::Tensor { ty, shape, .. } => (*ty, shape.clone()),
            _ => return Err(TrackingError::Model),
        };
        // Attendu : [1, S, S, 3] (NHWC), S carre.
        let dims: &[i64] = &shape;
        let size = match dims {
            [1, h, w, 3] if h == w && *h > 0 && *h <= 4096 => *h as u32,
            _ => return Err(TrackingError::Model),
        };
        let len = (size * size * 3) as usize;
        let input = match ty {
            TensorElementType::Int32 => InputBuf::I32(vec![0; len]),
            TensorElementType::Float32 => InputBuf::F32(vec![0.0; len]),
            _ => return Err(TrackingError::Model),
        };
        match session.outputs().first() {
            Some(o) if o.dtype().tensor_type() == Some(TensorElementType::Float32) => {}
            _ => return Err(TrackingError::Model),
        }
        Ok(PoseEstimator {
            session,
            input_size: size,
            pre: Preprocessor::new(size),
            input,
        })
    }

    /// Cote du carre d'entree du modele (192 pour Lightning).
    pub fn input_size(&self) -> u32 {
        self.input_size
    }

    pub fn estimate(&mut self, frame: &RgbFrame<'_>) -> Result<Keypoints, TrackingError> {
        let lb = self.pre.run(frame)?;
        self.run_model(&lb)
    }

    /// Inference sur `self.pre.rgb` (deja rempli par le pretraitement).
    fn run_model(&mut self, lb: &Letterbox) -> Result<Keypoints, TrackingError> {
        let s = self.input_size as usize;
        let shape = [1usize, s, s, 3];
        let outputs = match &mut self.input {
            InputBuf::I32(buf) => {
                for (d, &v) in buf.iter_mut().zip(&self.pre.rgb) {
                    *d = i32::from(v);
                }
                let t = TensorRef::from_array_view((shape, buf.as_slice()))
                    .map_err(|_| TrackingError::Inference)?;
                self.session.run(ort::inputs![t])
            }
            InputBuf::F32(buf) => {
                for (d, &v) in buf.iter_mut().zip(&self.pre.rgb) {
                    *d = f32::from(v);
                }
                let t = TensorRef::from_array_view((shape, buf.as_slice()))
                    .map_err(|_| TrackingError::Inference)?;
                self.session.run(ort::inputs![t])
            }
        }
        .map_err(|_| TrackingError::Inference)?;

        let (out_shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|_| TrackingError::Inference)?;
        let keypoints = parse_output(out_shape, data, lb)?;
        Ok(keypoints.sanitized())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keypoints::{
        LEFT_EAR, LEFT_EYE, LEFT_HIP, LEFT_SHOULDER, LEFT_WRIST, MIN_SCORE, NOSE, RIGHT_EAR,
        RIGHT_EYE, RIGHT_HIP, RIGHT_SHOULDER, RIGHT_WRIST,
    };
    use std::path::PathBuf;
    use std::time::Instant;

    /// `MCV_ORT_DIR` : obligatoire en CI (variable `CI`), sinon le test est ignore.
    fn ort_dir() -> Option<PathBuf> {
        match std::env::var_os("MCV_ORT_DIR") {
            Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
            _ if std::env::var_os("CI").is_some() => {
                panic!("MCV_ORT_DIR must be set in CI")
            }
            _ => {
                eprintln!("MCV_ORT_DIR not set: skipping");
                None
            }
        }
    }

    fn gray(w: u32, h: u32) -> Vec<u8> {
        vec![128u8; (w * h * 3) as usize]
    }

    #[test]
    fn estimator_runs_on_blank_frame() {
        let Some(dir) = ort_dir() else { return };
        let mut est = PoseEstimator::new(&dir).expect("estimator");
        assert_eq!(est.input_size(), 192);
        let data = gray(640, 480);
        let k = est
            .estimate(&RgbFrame::new(&data, 640, 480).unwrap())
            .expect("estimate");
        for p in &k.points {
            assert!(p.x.is_finite() && p.y.is_finite() && p.score.is_finite());
            assert!((0.0..=1.0).contains(&p.score));
            assert!(p.score < 0.5, "blank frame must not look like a person");
        }
        assert!((k.aspect - 4.0 / 3.0).abs() < 1e-5);
    }

    #[test]
    fn estimator_detects_a_person() {
        let Some(dir) = ort_dir() else { return };
        let mut est = PoseEstimator::new(&dir).expect("estimator");
        // Photo NASA (domaine public), voir testdata/README.md.
        let bytes = include_bytes!("../testdata/person_laptop_480x320.png");
        let mut reader = png::Decoder::new(std::io::Cursor::new(&bytes[..]))
            .read_info()
            .expect("png header");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("png size")];
        let info = reader.next_frame(&mut buf).expect("png frame");
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let (w, h) = (info.width, info.height);
        let k = est
            .estimate(&RgbFrame::new(&buf[..info.buffer_size()], w, h).unwrap())
            .expect("estimate");
        // Coordonnees de l'image source (480x320, non miroir), mesurees a la main sur la photo :
        // l'homme est assis de profil, tourne vers la DROITE de l'image, bras tendus vers
        // l'ordinateur portable. Les boites sont larges (environ +-15 px) mais excluent une
        // inversion x/y, et une lettre-boite non retiree (elle decale le nez de 17 px en y).
        let px = |i: usize| (k.points[i].x * w as f32, k.points[i].y * h as f32);
        let in_box = |i: usize, name: &str, x: (f32, f32), y: (f32, f32)| {
            let p = k.points[i];
            let (cx, cy) = px(i);
            assert!(p.score >= MIN_SCORE, "{name}: score {}", p.score);
            assert!(
                (x.0..=x.1).contains(&cx) && (y.0..=y.1).contains(&cy),
                "{name} at ({cx:.0}, {cy:.0}) outside x {x:?} y {y:?}"
            );
        };
        in_box(NOSE, "nose", (210.0, 245.0), (95.0, 122.0));
        in_box(
            LEFT_SHOULDER,
            "left shoulder",
            (185.0, 225.0),
            (120.0, 150.0),
        );
        in_box(
            RIGHT_SHOULDER,
            "right shoulder",
            (185.0, 225.0),
            (120.0, 150.0),
        );
        in_box(LEFT_WRIST, "left wrist", (250.0, 295.0), (125.0, 160.0));
        in_box(RIGHT_WRIST, "right wrist", (250.0, 295.0), (125.0, 160.0));
        in_box(LEFT_HIP, "left hip", (215.0, 250.0), (188.0, 215.0));
        in_box(RIGHT_HIP, "right hip", (215.0, 250.0), (188.0, 215.0));

        // Gauche/droite. Le sujet est de profil et regarde vers la droite de l'image : le nez est
        // a droite des oreilles, et l'oreille gauche du sujet (la plus eloignee de la camera, vue
        // de trois quarts) est a droite de son oreille droite. Une inversion gauche/droite des
        // indices ferait echouer ces ordres (ecart mesure : 7 px pour les oreilles).
        let (nose_x, lear_x, rear_x) = (px(NOSE).0, px(LEFT_EAR).0, px(RIGHT_EAR).0);
        assert!(nose_x > lear_x && nose_x > rear_x, "face points right");
        assert!(
            lear_x > rear_x,
            "left ear right of right ear: {lear_x} vs {rear_x}"
        );
        assert!(
            px(LEFT_EYE).0 > px(RIGHT_EYE).0,
            "left eye right of right eye"
        );
        // Cote vertical : la tete est au-dessus des epaules, elles-memes au-dessus des hanches.
        assert!(k.points[NOSE].y < k.points[LEFT_SHOULDER].y);
        assert!(k.points[LEFT_SHOULDER].y < k.points[LEFT_HIP].y);
    }

    #[test]
    fn estimator_is_deterministic() {
        let Some(dir) = ort_dir() else { return };
        let mut est = PoseEstimator::new(&dir).expect("estimator");
        let data: Vec<u8> = (0..640 * 480 * 3).map(|i| ((i * 31) % 251) as u8).collect();
        let frame = RgbFrame::new(&data, 640, 480).unwrap();
        let a = est.estimate(&frame).unwrap();
        let b = est.estimate(&frame).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn estimator_rejects_bad_frame_without_running() {
        let Some(dir) = ort_dir() else { return };
        let mut est = PoseEstimator::new(&dir).expect("estimator");
        let forged = RgbFrame {
            data: &[0u8; 3],
            width: 640,
            height: 480,
        };
        assert!(matches!(
            est.estimate(&forged),
            Err(TrackingError::BadFrame)
        ));
    }

    #[test]
    fn estimator_speed_is_reported() {
        let Some(dir) = ort_dir() else { return };
        // MCV_BENCH_THREADS : nombre de threads intra-op (defaut : celui de la production).
        let threads = std::env::var("MCV_BENCH_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(Tuning::default().intra_threads)
            .clamp(1, 2);
        let tuning = Tuning {
            intra_threads: threads,
            ..Tuning::default()
        };
        let mut est = PoseEstimator::with_tuning(&dir, tuning).expect("estimator");
        let data: Vec<u8> = (0..640 * 480 * 3).map(|i| ((i * 7) % 253) as u8).collect();
        let frame = RgbFrame::new(&data, 640, 480).unwrap();
        for _ in 0..5 {
            est.estimate(&frame).unwrap();
        }
        let runs = std::env::var("MCV_BENCH_RUNS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(50)
            .clamp(1, 5000);
        let mut ms: Vec<f64> = Vec::with_capacity(runs);
        for _ in 0..runs {
            let t = Instant::now();
            est.estimate(&frame).unwrap();
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        ms.sort_by(|a, b| a.total_cmp(b));
        let mean = ms.iter().sum::<f64>() / ms.len() as f64;
        let p95 = ms[((ms.len() * 95).div_ceil(100))
            .saturating_sub(1)
            .min(ms.len() - 1)];
        // std ne donne pas le temps CPU du process sans unsafe : borne haute = temps mur x threads.
        let cpu_upper = mean * threads as f64;
        println!(
            "INFERENCE_MS threads={threads} runs={runs} mean={mean:.2} p95={p95:.2} min={:.2}              cpu_upper_ms={cpu_upper:.2} pct_core_30hz<={:.1}",
            ms[0],
            cpu_upper * 30.0 / 10.0
        );
    }

    fn stats(mut ms: Vec<f64>) -> (f64, f64, f64) {
        ms.sort_by(|a, b| a.total_cmp(b));
        let mean = ms.iter().sum::<f64>() / ms.len() as f64;
        let p95 = ms[(ms.len() * 95)
            .div_ceil(100)
            .saturating_sub(1)
            .min(ms.len() - 1)];
        (mean, p95, ms[ms.len() / 2])
    }

    /// Mesure A/B des reglages de session, preprocessing et inference separes. Les configurations
    /// sont alternees (tours) pour subir la meme charge machine.
    /// `cargo test --release -p mcv-tracking estimator_tuning_ab -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn estimator_tuning_ab() {
        use GraphOptimizationLevel::{All, Level3};
        let Some(dir) = ort_dir() else { return };
        let rounds = std::env::var("MCV_BENCH_RUNS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(10)
            .clamp(1, 200);
        let data: Vec<u8> = (0..640 * 480 * 3).map(|i| ((i * 7) % 253) as u8).collect();
        let frame = RgbFrame::new(&data, 640, 480).unwrap();
        let configs = [
            (1, false, Level3),
            (1, false, All),
            (1, true, Level3),
            (2, false, Level3),
            (2, false, All),
            (2, true, Level3),
        ];
        let mut ests: Vec<_> = configs
            .iter()
            .map(|&(intra_threads, spinning, level)| {
                let t = Tuning {
                    intra_threads,
                    spinning,
                    level,
                };
                let mut e = PoseEstimator::with_tuning(&dir, t).expect("estimator");
                for _ in 0..10 {
                    e.estimate(&frame).unwrap();
                }
                e
            })
            .collect();
        let mut acc = vec![(vec![], vec![], vec![]); configs.len()];
        for _ in 0..rounds {
            for (est, (total, pre, run)) in ests.iter_mut().zip(acc.iter_mut()) {
                for _ in 0..20 {
                    let t0 = Instant::now();
                    let lb = est.pre.run(&frame).unwrap();
                    let t1 = Instant::now();
                    est.run_model(&lb).unwrap();
                    let t2 = Instant::now();
                    total.push((t2 - t0).as_secs_f64() * 1000.0);
                    pre.push((t1 - t0).as_secs_f64() * 1000.0);
                    run.push((t2 - t1).as_secs_f64() * 1000.0);
                }
            }
        }
        for (&(intra, spinning, level), (total, pre, run)) in configs.iter().zip(acc) {
            let (m, p, med) = stats(total);
            println!(
                "AB intra={intra} spin={spinning} level={level:?} n={} mean={m:.2} p95={p:.2} median={med:.2} pre={:.2} run={:.2}",
                rounds * 20,
                stats(pre).0,
                stats(run).0
            );
        }
    }
}
