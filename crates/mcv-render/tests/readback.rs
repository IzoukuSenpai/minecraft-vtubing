//! Tests de la lecture GPU par anneau (adaptateur materiel, sinon logiciel WARP).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

mod common;

use common::{gpu, read_pixels, test_skin, Gpu};
use mcv_avatar::Pose;
use mcv_render::{Background, Readback, Renderer, RING_LEN};

/// Image livree par `Readback::poll` : octets, largeur, hauteur, numero.
type Delivered = (Vec<u8>, u32, u32, u64);

/// Decor sans symetrie : rouge a gauche, bleu a droite, vert en bas a gauche.
fn asymmetric_background() -> Background {
    let mut rgba = Vec::new();
    for color in [
        [255u8, 0, 0, 255],
        [0, 0, 255, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
    ] {
        rgba.extend_from_slice(&color);
    }
    Background {
        rgba,
        width: 2,
        height: 2,
    }
}

fn new_renderer(gpu: &Gpu, width: u32, height: u32) -> Renderer {
    let mut r = Renderer::new(&gpu.device, &gpu.queue, width, height);
    assert!(r.set_background(&gpu.device, &gpu.queue, &asymmetric_background()));
    assert!(r.set_skin(&gpu.device, &gpu.queue, &test_skin()));
    r
}

/// Un appel a `poll`, copie des images livrees.
fn poll(gpu: &Gpu, rb: &mut Readback) -> Vec<Delivered> {
    let mut out = Vec::new();
    rb.poll(&gpu.device, &mut |rgba, w, h, frame| {
        out.push((rgba.to_vec(), w, h, frame));
    });
    out
}

/// Attend la fin du travail GPU soumis (le temps d'une image, dans l'app).
fn wait_gpu(gpu: &Gpu) {
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

fn render_and_check(gpu: &Gpu, width: u32, height: u32) {
    let mut r = new_renderer(gpu, width, height);
    let mut rb = Readback::new(&gpu.device, width, height);
    assert_eq!(rb.size(), (width, height));
    r.render(&gpu.device, &gpu.queue, &Pose::NEUTRAL, false);
    let expected = read_pixels(gpu, r.output_texture());
    assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 7));
    wait_gpu(gpu);
    let frames = poll(gpu, &mut rb);
    assert_eq!(frames.len(), 1);
    let (rgba, w, h, frame) = &frames[0];
    assert_eq!((*w, *h, *frame), (width, height, 7));
    assert_eq!(rgba.len(), (width * height * 4) as usize);
    assert!(rgba == &expected, "readback differs from the texture");
    // L'image n'est pas un aplat : le decor et l'avatar y sont.
    assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[..] != rgba[..4]));
    assert_eq!(rb.pending(), 0);
    assert_eq!(rb.dropped_frames(), 0);
}

#[test]
fn readback_matches_rendered_pixels() {
    let Some(gpu) = gpu() else { return };
    render_and_check(gpu, 320, 180);
}

#[test]
fn readback_handles_non_aligned_widths() {
    let Some(gpu) = gpu() else { return };
    render_and_check(gpu, 641, 359);
}

#[test]
fn readback_resize_drops_inflight_frames_safely() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, 320, 180);
    let mut rb = Readback::new(&gpu.device, 320, 180);
    r.render(&gpu.device, &gpu.queue, &Pose::NEUTRAL, false);
    assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 1));
    assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 2));
    assert_eq!(rb.pending(), 2);

    r.resize(&gpu.device, 201, 100);
    rb.resize(&gpu.device, 201, 100);
    assert_eq!(rb.pending(), 0);
    assert_eq!(rb.dropped_frames(), 2);
    // Les reponses tardives des anciens tampons ne livrent rien.
    wait_gpu(gpu);
    assert!(poll(gpu, &mut rb).is_empty());

    r.render(&gpu.device, &gpu.queue, &Pose::NEUTRAL, false);
    let expected = read_pixels(gpu, r.output_texture());
    assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 3));
    wait_gpu(gpu);
    let frames = poll(gpu, &mut rb);
    assert_eq!(frames.len(), 1);
    assert_eq!((frames[0].1, frames[0].2, frames[0].3), (201, 100, 3));
    assert!(frames[0].0 == expected);
    assert_eq!(rb.dropped_frames(), 2);

    // Une texture a la mauvaise taille est refusee, sans copie.
    let other = Renderer::new(&gpu.device, &gpu.queue, 64, 64);
    assert!(!rb.submit(&gpu.device, &gpu.queue, other.output_texture(), 4));
    assert_eq!(rb.dropped_frames(), 3);
    assert_eq!(rb.pending(), 0);
}

#[test]
fn readback_one_frame_latency_at_most() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, 320, 180);
    let mut rb = Readback::new(&gpu.device, 320, 180);
    let mut delivered = Vec::new();
    for frame in 0..10u64 {
        let pose = Pose {
            head_yaw: frame as f32 * 0.05,
            ..Pose::NEUTRAL
        };
        r.render(&gpu.device, &gpu.queue, &pose, false);
        assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), frame));
        // Appel N : l'image N-1 (au moins) doit etre sortie apres lui.
        delivered.extend(poll(gpu, &mut rb).into_iter().map(|f| f.3));
        if frame > 0 {
            assert!(
                delivered.contains(&(frame - 1)),
                "frame {} not delivered by poll {frame}",
                frame - 1
            );
        }
        assert!(rb.pending() <= 1);
        // Le GPU termine son travail pendant l'intervalle entre deux images.
        wait_gpu(gpu);
    }
    delivered.extend(poll(gpu, &mut rb).into_iter().map(|f| f.3));
    assert_eq!(delivered, (0..10).collect::<Vec<u64>>());
    assert_eq!(rb.dropped_frames(), 0);
}

#[test]
fn readback_drops_frames_when_the_ring_is_full() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, 64, 64);
    let mut rb = Readback::new(&gpu.device, 64, 64);
    r.render(&gpu.device, &gpu.queue, &Pose::NEUTRAL, false);
    for frame in 0..RING_LEN as u64 {
        assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), frame));
    }
    assert!(!rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 99));
    assert_eq!(rb.dropped_frames(), 1);
    wait_gpu(gpu);
    let frames: Vec<u64> = poll(gpu, &mut rb).into_iter().map(|f| f.3).collect();
    assert_eq!(frames, vec![0, 1, 2]);
    assert!(rb.submit(&gpu.device, &gpu.queue, r.output_texture(), 3));
}
