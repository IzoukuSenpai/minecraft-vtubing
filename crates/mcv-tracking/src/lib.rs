//! Suivi du corps : points cles, calibration, solveur de pose et lissage (AzurHOSTS).
//! Mathematiques pures : aucune image n'entre ici, seulement des points.
#![forbid(unsafe_code)]

mod filter;
mod keypoints;
mod solver;

pub use filter::{OneEuro, PoseFilter};
pub use keypoints::{
    Keypoint, Keypoints, KP_COUNT, LEFT_EAR, LEFT_ELBOW, LEFT_EYE, LEFT_HIP, LEFT_SHOULDER,
    LEFT_WRIST, MIN_SCORE, NOSE, RIGHT_EAR, RIGHT_ELBOW, RIGHT_EYE, RIGHT_HIP, RIGHT_SHOULDER,
    RIGHT_WRIST,
};
pub use solver::{solve, Calibration, Calibrator, Solver};
