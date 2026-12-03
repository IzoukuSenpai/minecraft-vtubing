//! Tests de rendu sans ecran (adaptateur materiel, sinon logiciel WARP).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

mod common;

use common::{gpu, read_pixels, test_skin, Gpu};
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

fn avatar_pixels(buf: &[u8], width: u32, height: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if !near(px(buf, width, x, y), RED, 8) {
                out.push((x, y));
            }
        }
    }
    out
}

fn red_green_renderer(gpu: &Gpu) -> Renderer {
    new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN))
}

#[test]
fn pose_x_moves_avatar() {
    let Some(gpu) = gpu() else { return };
    let mut r = red_green_renderer(gpu);
    let pose = Pose {
        x: 0.8,
        ..Pose::NEUTRAL
    };
    let buf = render(gpu, &mut r, &pose, false);
    let p = px(&buf, W, W / 2, H / 2);
    assert!(near(p, RED, 2), "{p:?}");
    // L'avatar est entierement dans la moitie droite de l'image.
    let pixels = avatar_pixels(&buf, W, H);
    assert!(!pixels.is_empty());
    assert!(pixels.iter().all(|&(x, _)| x >= W / 2), "avatar a gauche");
}

#[test]
fn pose_y_moves_avatar_up() {
    let Some(gpu) = gpu() else { return };
    let mut r = red_green_renderer(gpu);
    // Haut du bras droit (colonne 110, hors de la tete) : rangee du premier pixel d'avatar.
    let centroid = |buf: &[u8]| {
        let top = (0..H).find(|&y| !near(px(buf, W, 110, y), RED, 8));
        top.expect("avatar absent de la colonne") as f32
    };
    let neutral = centroid(&render(gpu, &mut r, &Pose::NEUTRAL, false));
    let up = Pose {
        y: 0.5,
        ..Pose::NEUTRAL
    };
    let moved = centroid(&render(gpu, &mut r, &up, false));
    assert!(moved < neutral - 20.0, "{moved} vs {neutral}");
}

#[test]
fn pose_scale_zooms() {
    let Some(gpu) = gpu() else { return };
    let mut r = red_green_renderer(gpu);
    // Rangee 20, colonne centrale : sur la tete a l'echelle 2, au-dessus a l'echelle 0.5.
    let zoomed = Pose {
        scale: 2.0,
        ..Pose::NEUTRAL
    };
    let buf = render(gpu, &mut r, &zoomed, false);
    let p = px(&buf, W, W / 2, 20);
    assert!(is_green(p), "echelle 2: {p:?}");
    let far = Pose {
        scale: 0.5,
        ..Pose::NEUTRAL
    };
    let buf = render(gpu, &mut r, &far, false);
    let p = px(&buf, W, W / 2, 20);
    assert!(near(p, RED, 2), "echelle 0.5: {p:?}");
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
fn unorm_view_exists_after_resize() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    let _view: &wgpu::TextureView = r.output_view_unorm();
    r.resize(&gpu.device, 160, 90);
    let _view: &wgpu::TextureView = r.output_view_unorm();
    // La texture reste utilisable et lisible apres le changement de taille.
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert_eq!(buf.len(), 160 * 90 * 4);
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
fn set_skin_reports_whether_it_was_applied() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    assert!(r.set_skin(&gpu.device, &gpu.queue, &solid_skin(BLUE)));
    let wrong_size = Skin {
        rgba: vec![255; 32 * 32 * 4],
        model: SkinModel::Classic,
    };
    assert!(!r.set_skin(&gpu.device, &gpu.queue, &wrong_size));
    // Le skin precedent reste affiche.
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert!(is_blue(px(&buf, W, W / 2, H / 2)));
}

#[test]
fn set_background_reports_whether_it_was_applied() {
    let Some(gpu) = gpu() else { return };
    let mut r = new_renderer(gpu, &solid_background(RED), &solid_skin(GREEN));
    assert!(r.set_background(&gpu.device, &gpu.queue, &solid_background(BLUE)));
    let bad = [
        Background {
            rgba: Vec::new(),
            width: 0,
            height: 0,
        },
        // Taille de donnees incoherente avec les dimensions.
        Background {
            rgba: vec![0; 4],
            width: 2,
            height: 2,
        },
        // Trop grande pour la limite de decor.
        Background {
            rgba: Vec::new(),
            width: 100_000,
            height: 1,
        },
    ];
    for bg in &bad {
        assert!(!r.set_background(&gpu.device, &gpu.queue, bg));
    }
    // Le decor precedent reste affiche.
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    assert!(near(px(&buf, W, 2, 2), BLUE, 2));
}

/// Position ecran (en pixels, fractionnaire) d'un point du monde, camera neutre :
/// visee (0, 22, 0) depuis +Z, champ vertical 30 degres, cadre y = 10..34 a z = 0.
fn project(x: f32, y: f32, z: f32, width: u32, height: u32) -> (f32, f32) {
    let t = 15f32.to_radians().tan();
    let distance = 12.0 / t;
    let half_height = (distance - z) * t;
    let aspect = width as f32 / height as f32;
    let ndc_x = x / (half_height * aspect);
    let ndc_y = (y - 22.0) / half_height;
    (
        (ndc_x + 1.0) / 2.0 * width as f32,
        (1.0 - ndc_y) / 2.0 * height as f32,
    )
}

/// Point du monde au centre d'un texel de la face avant de la tete (z = 4,
/// x de -4 a 4 pour u = 8..16, y de 32 a 24 pour v = 8..16).
fn head_front(u: f32, v: f32) -> (f32, f32, f32) {
    (u - 12.0, 32.0 - (v - 8.0), 4.0)
}

/// Pixel de l'image (miroir applique) pour un point du monde.
fn sample(buf: &[u8], (w, h): (u32, u32), p: (f32, f32, f32), mirror: bool) -> [u8; 4] {
    let (sx, sy) = project(p.0, p.1, p.2, w, h);
    let sx = if mirror { w as f32 - sx } else { sx };
    px(buf, w, sx.floor() as u32, sy.floor() as u32)
}

fn is_dark(p: [u8; 4]) -> bool {
    p[0] < 80 && p[1] < 80 && p[2] < 80
}

fn is_white(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] > 200 && p[2] > 200
}

#[test]
fn head_front_face_is_upright_and_unmirrored() {
    let Some(gpu) = gpu() else { return };
    let size = (640, 360);
    let mut r = Renderer::new(&gpu.device, &gpu.queue, size.0, size.1);
    r.set_background(&gpu.device, &gpu.queue, &solid_background(RED));
    r.set_skin(&gpu.device, &gpu.queue, &test_skin());
    let buf = render(gpu, &mut r, &Pose::NEUTRAL, false);
    let at = |u, v| sample(&buf, size, head_front(u, v), false);

    // Yeux (texels 9 et 13, rangee 12) au-dessus de la bouche (rangee 14).
    assert!(is_dark(at(9.5, 12.5)), "oeil gauche");
    assert!(is_dark(at(13.5, 12.5)), "oeil droit");
    assert!(is_dark(at(11.5, 14.5)), "bouche");
    // Le visage clair entoure les reperes : un retournement vertical les deplacerait.
    assert!(!is_dark(at(11.5, 12.5)), "entre les yeux");
    assert!(!is_dark(at(9.5, 14.5)), "sous l'oeil");
    assert!(!is_dark(at(11.5, 10.5)), "front");
    let (_, eye_row) = project(0.0, 27.5, 4.0, size.0, size.1);
    let (_, mouth_row) = project(0.0, 25.5, 4.0, size.0, size.1);
    assert!(eye_row < mouth_row);

    // Pixel blanc (texel 8,8) : en haut a gauche a l'ecran sans miroir.
    let corner = head_front(8.5, 8.5);
    let (cx, cy) = project(corner.0, corner.1, corner.2, size.0, size.1);
    assert!(cx < size.0 as f32 / 2.0 && cy < size.1 as f32 / 2.0);
    assert!(is_white(at(8.5, 8.5)), "coin blanc");
    // L'autre coin haut (texel 15,8) est sous le bandeau jaune, pas blanc.
    assert!(!is_white(at(15.5, 8.5)));

    // Bandeau de chapeau : seconde couche (z = 4.5), colonne 44 (u = 4), rangee 8.
    let p = sample(&buf, size, (0.5625, 31.94, 4.5), false);
    assert!(p[0] > 200 && p[1] > 150 && p[2] < 80, "bandeau {p:?}");

    // Carre blanc du buste (face avant z = 2, texels 20..22 : x = -4..-2, y = 24..22).
    assert!(
        is_white(sample(&buf, size, (-3.0, 23.0, 2.0), false)),
        "carre buste"
    );
    assert!(!is_white(sample(&buf, size, (2.5, 23.5, 2.0), false)));

    // Miroir : le coin blanc passe en haut a droite.
    let mirrored = render(gpu, &mut r, &Pose::NEUTRAL, true);
    assert!(
        is_white(sample(&mirrored, size, corner, true)),
        "coin blanc miroir"
    );
    assert!(!is_white(sample(&mirrored, size, corner, false)));
    assert!(is_dark(sample(
        &mirrored,
        size,
        head_front(11.5, 14.5),
        true
    )));
}

fn save_png(dir: &std::path::Path, name: &str, buf: &[u8], (w, h): (u32, u32)) {
    let path = dir.join(name);
    image::save_buffer(&path, buf, w, h, image::ColorType::Rgba8).unwrap();
    println!("preview written to {}", path.display());
}

#[test]
fn writes_preview_png() {
    let Some(gpu) = gpu() else { return };
    let pose = Pose {
        head_yaw: 0.4,
        right_arm: ArmPose {
            pitch: -1.2,
            roll: 0.0,
            twist: 0.0,
            elbow: 0.8,
        },
        ..Pose::NEUTRAL
    };
    let mut r = Renderer::new(&gpu.device, &gpu.queue, 640, 360);
    r.set_background(&gpu.device, &gpu.queue, &default_background());
    r.set_skin(&gpu.device, &gpu.queue, &fallback_skin());
    let buf = render(gpu, &mut r, &pose, false);

    // Decor par defaut : sombre en haut, bleu en bas.
    let top = px(&buf, 640, 2, 2);
    let bottom = px(&buf, 640, 2, 357);
    assert!(top[2] < 80 && bottom[2] > 200, "{top:?} {bottom:?}");
    // L'avatar occupe le centre.
    assert_ne!(px(&buf, 640, 320, 180), px(&buf, 640, 2, 180));

    // Skin de test, deux poses, 960x540.
    let mut r = Renderer::new(&gpu.device, &gpu.queue, 960, 540);
    r.set_background(&gpu.device, &gpu.queue, &default_background());
    r.set_skin(&gpu.device, &gpu.queue, &test_skin());
    let posed = render(gpu, &mut r, &pose, false);
    let neutral = render(gpu, &mut r, &Pose::NEUTRAL, false);

    if let Some(dir) = std::env::var_os("MCV_PREVIEW_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::path::Path::new(&dir);
        save_png(dir, "preview.png", &buf, (640, 360));
        save_png(dir, "preview-test-skin.png", &posed, (960, 540));
        save_png(dir, "preview-test-skin-neutral.png", &neutral, (960, 540));
    }
}
