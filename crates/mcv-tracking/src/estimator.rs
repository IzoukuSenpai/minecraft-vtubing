//! Estimateur de pose : MoveNet sur ONNX Runtime, CPU, 1 thread (AzurHOSTS).
//! L'image est empruntee le temps de l'appel, jamais conservee, jamais ecrite.

use std::path::Path;

use ort::environment::Environment;
use ort::ep::CPU;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::{TensorElementType, TensorRef};

use crate::keypoints::Keypoints;
use crate::model::{parse_output, Preprocessor, RgbFrame, MODEL_BYTES};
use crate::runtime::{load_runtime, TrackingError};

/// Type d'entree du modele tel que lu dans la session, avec son tampon reutilise.
enum InputBuf {
    I32(Vec<i32>),
    F32(Vec<f32>),
}

pub struct PoseEstimator {
    session: Session,
    input_name: String,
    input_size: u32,
    pre: Preprocessor,
    input: InputBuf,
}

fn build_session(env: &Environment) -> ort::Result<Session> {
    let mut builder = Session::builder(env)?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        .with_parallel_execution(false)?
        // Pas d'attente active : le thread de suivi ne doit pas consommer du CPU a vide.
        .with_intra_op_spinning(false)?
        .with_inter_op_spinning(false)?
        .with_execution_providers([CPU::default().build()])?;
    builder.commit_from_memory(MODEL_BYTES)
}

impl PoseEstimator {
    /// `dll_dir` : dossier absolu contenant `onnxruntime.dll` (le dossier de l'exe en production).
    pub fn new(dll_dir: &Path) -> Result<Self, TrackingError> {
        let env = load_runtime(dll_dir)?;
        let session = build_session(env).map_err(|_| TrackingError::Model)?;

        let outlet = session.inputs().first().ok_or(TrackingError::Model)?;
        let input_name = outlet.name().to_owned();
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
            input_name,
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
        let s = self.input_size as usize;
        let shape = [1usize, s, s, 3];
        let _ = &self.input_name; // une seule entree : passage positionnel.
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
        let keypoints = parse_output(out_shape, data, &lb)?;
        Ok(keypoints.sanitized())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keypoints::{LEFT_SHOULDER, MIN_SCORE, NOSE, RIGHT_SHOULDER};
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
        let (nose, ls, rs) = (
            k.points[NOSE],
            k.points[LEFT_SHOULDER],
            k.points[RIGHT_SHOULDER],
        );
        for p in [nose, ls, rs] {
            assert!(p.score >= MIN_SCORE, "score {}", p.score);
            assert!((0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y));
        }
        assert!(nose.y < ls.y && nose.y < rs.y, "head above shoulders");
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
        let mut est = PoseEstimator::new(&dir).expect("estimator");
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
        println!(
            "INFERENCE_MS runs={runs} mean={mean:.2} p95={p95:.2} min={:.2}",
            ms[0]
        );
    }
}
