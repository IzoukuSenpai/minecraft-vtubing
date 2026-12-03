//! Modele 3D du joueur Minecraft, pose et squelette (AzurHOSTS).
#![forbid(unsafe_code)]

mod mesh;
mod pose;
mod rig;

pub use mesh::{build_mesh, Mesh, Part, Vertex, PART_COUNT};
pub use pose::{ArmPose, Pose, Side};
pub use rig::part_transforms;
