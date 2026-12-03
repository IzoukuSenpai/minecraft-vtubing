//! Tests de rendu sans ecran (adaptateur materiel, sinon logiciel WARP).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

mod common;

use common::{gpu, read_pixels, Gpu};
use mcv_avatar::{ArmPose, Pose};
use mcv_render::{default_background, Background, Renderer};
use mcv_skin::{fallback_skin, Skin, SkinModel};

const W: u32 = 320;
const H: u32 = 180;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

fn solid_background(color: [u8; 4]) -> Background {
    Background {
        rgba: color.repeat(4),
        width: 2,
        height: 2,
    }
}

fn skin_from(model: SkinModel, f: impl Fn(u32, u32) -> [u8; 4]) -> Skin {
    let mut rgba = Vec::with_capacity(64 * 64 * 4);
    for y in 0..64 {
        for x in 0..64 {
            rgba.extend_from_slice(&f(x, y));
        }
    }
    Skin { rgba, model }
}

fn solid_skin(color: [u8; 4]) -> Skin {
    skin_from(SkinModel::Classic, |_, _| color)
}

/// Vrai si le texel appartient a la seconde couche (tete, buste, bras, jambes).
fn is_overlay(x: u32, y: u32) -> bool {
    (x >= 32 && y < 16) || ((32..48).contains(&y) && x < 56) || (y >= 48 && !(16..48).contains(&x))
}

fn new_renderer(gpu: &Gpu, bg: &Background, skin: &Skin) -> Renderer {
    let mut r = Renderer::new(&gpu.device, &gpu.queue, W, H);
    r.set_background(&gpu.device, &gpu.queue, bg);
    r.set_skin(&gpu.device, &gpu.queue, skin);
    r
}

fn render(gpu: &Gpu, r: &mut Renderer, pose: &Pose, mirror: bool) -> Vec<u8> {
    r.render(&gpu.device, &gpu.queue, pose, mirror);
    read_pixels(gpu, r.output_texture())
}

fn px(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

fn near(p: [u8; 4], expected: [u8; 4], tol: u8) -> bool {
    p.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= tol)
}

fn is_green(p: [u8; 4]) -> bool {
    p[1] > 150 && p[0] < 60 && p[2] < 60
}

fn is_blue(p: [u8; 4]) -> bool {
    p[2] > 150 && p[0] < 60 && p[1] < 60
}

#[test]
fn corner_shows_background() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let p = px(&buf, W, 2, 2);
    assert!(near(p, RED, 2), "{p:?}");
}

#[test]
fn center_shows_avatar() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(is_green(p), "{p:?}");
}

#[test]
fn transparent_overlay_is_invisible() {
    let Some(gpu) = gpu() else { return };
    let skin = skin_from(SkinModel::Classic, |x, y| {
        if is_overlay(x, y) {
            [0, 0, 0, 0]
        } else {
            GREEN
        }
    });
    let mut r = new_renderer(gpu, &solid_background(RED), &skin);
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(is_green(p), "{p:?}");
}

#[test]
fn mirror_flips_horizontally() {
    let Some(gpu) = gpu() else { return };
    // Seul le bras droit du joueur (x negatif, a gauche de l'ecran) est bleu.
    let skin = skin_from(SkinModel::Classic, |x, y| {
        if (40..56).contains(&x) && (16..48).contains(&y) {
            BLUE
        } else {
            GREEN
        }
    });
    let mut r = new_renderer(gpu, &solid_background(RED), &skin);
    let (left, right) = (115, 205);
    let y = 105;

    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let (l, rt) = (px(&buf, W, left, y), px(&buf, W, right, y));
    assert!(is_blue(l), "sans miroir, gauche: {l:?}");
    assert!(is_green(rt), "sans miroir, droite: {rt:?}");

    let buf = render(gpu, &mut r, &Pose::NEUTRAL, true);
    let (l, rt) = (px(&buf, W, left, y), px(&buf, W, right, y));
    assert!(is_green(l), "miroir, gauche: {l:?}");
    assert!(is_blue(rt), "miroir, droite: {rt:?}");
}

#[test]
fn pose_x_moves_avatar() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let pose = Pose {
        x: 0.8,
        ..Pose::NEUTRAL
    };
    let buf = render(gpu, &mut r, &pose, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(near(p, RED, 2), "{p:?}");
}

#[test]
fn resize_to_zero_is_ignored() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    r.resize(&gpu.device, 0, 0);
    r.resize(&gpu.device, W, 0);
    r.resize(&gpu.device, 0, H);
    assert_eq!(r.size(), (W, H));
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert_eq!(buf.len(), (W * H * 4) as usize);
    assert!(is_green(px(&buf, W, W / 2, H / 2)));
}

#[test]
fn resize_recreates_output() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    r.resize(&gpu.device, 160, 90);
    assert_eq!(r.size(), (160, 90));
    assert_eq!(
        (r.output_texture().width(), r.output_texture().height()),
        (160, 90)
    );
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert_eq!(buf.len(), 160 * 90 * 4);
    assert!(near(px(&buf, 160, 2, 2), RED, 2));
    assert!(is_green(px(&buf, 160, 80, 45)));
}

#[test]
fn skin_swap_updates_output() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert!(is_green(px(&buf, W, W / 2, H / 2)));

    r.set_skin(&gpu.device, &gpu.queue, &solid_skin(BLUE));
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(is_blue(p), "{p:?}");
}

#[test]
fn slim_skin_renders() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let slim = skin_from(SkinModel::Slim, |_, _| BLUE);
    r.set_skin(&gpu.device, &gpu.queue, &slim);
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(is_blue(p), "{p:?}");
}

#[test]
fn writes_preview_png() {
    let Some(gpu) = gpu() else { return };
    let mut r = Renderer::new(&gpu.device, &gpu.queue, 640, 360);
    r.set_background(&gpu.device, &gpu.queue, &default_background());
    r.set_skin(&gpu.device, &gpu.queue, &fallback_skin());
    let pose = Pose {
        head_yaw: 0.4,
        right_arm: ArmPose {
            pitch: -1.2,
            roll: 0.0,
            elbow: 0.8,
        },
        ..Pose::NEUTRAL
    };
    let buf = render(gpu, &mut r, &pose, false);

    // Decor par defaut : sombre en haut, bleu en bas.
    let top = px(&buf, 640, 2, 2);
    let bottom = px(&buf, 640, 2, 357);
    assert!(top[2] < 80 && bottom[2] > 200, "{top:?} {bottom:?}");
    // L'avatar occupe le centre.
    assert_ne!(px(&buf, 640, 320, 180), px(&buf, 640, 2, 180));

    if let Some(dir) = std::env::var_os("MCV_PREVIEW_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::path::Path::new(&dir).join("preview.png");
        image::save_buffer(&path, &buf, 640, 360, image::ColorType::Rgba8).unwrap();
        println!("preview written to {}", path.display());
    }
}
