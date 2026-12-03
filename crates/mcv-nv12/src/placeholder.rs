use crate::convert::fill_nv12;
use crate::Nv12Error;

const BG: [u8; 3] = [22, 24, 32];
const TEXT: [u8; 3] = [240, 240, 240];
const GREEN: [u8; 3] = [84, 176, 72];
const DARK: [u8; 3] = [28, 78, 34];
const PAUSE: [u8; 3] = [200, 200, 205];

const TEXT_STR: &str = "MINECRAFT VTUBING";
const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
/// Colonnes par caractere (5 de glyphe + 1 d'espacement).
const ADVANCE: u32 = 6;

/// Glyphe 5x7 : une ligne par octet, bit 4 = colonne de gauche. Espace et inconnus : vide.
fn glyph(c: char) -> [u8; 7] {
    match c {
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111,
        ],
        _ => [0; 7],
    }
}

/// Logo "bloc" 8x8 (visage carre) : 'g' vert, 'd' sombre, '.' vide (fond).
const LOGO: [&[u8; 8]; 8] = [
    b"gggggggg",
    b"gggggggg",
    b"gddggddg",
    b"gddggddg",
    b"gggddggg",
    b"ggddddgg",
    b"ggddddgg",
    b"gg.gg.gg",
];

fn text_cols() -> u32 {
    let n = u32::try_from(TEXT_STR.len()).unwrap_or(0);
    n * ADVANCE - (ADVANCE - GLYPH_W)
}

/// Couleur du pixel `(x, y)` pour une image `w` x `h` (calcul en `i64`, sans debordement).
fn shade(x: u32, y: u32, w: u32, h: u32) -> [u8; 3] {
    let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));

    // Logo : cases de `cell` pixels, centre en haut (10 % a 38 % de la hauteur).
    let cell = (h * 28 / 100 / 8).max(1);
    let lx = (w - 8 * cell) / 2;
    let ly = h / 10;
    let (rx, ry) = (x - lx, y - ly);
    if rx >= 0 && ry >= 0 && rx < 8 * cell && ry < 8 * cell {
        let (col, row) = ((rx / cell) as usize, (ry / cell) as usize);
        match LOGO[row][col] {
            b'g' => return GREEN,
            b'd' => return DARK,
            _ => {}
        }
    }

    // Texte : cases de `c` pixels, centre, haut a 42 % de la hauteur (moitie superieure).
    let cols = i64::from(text_cols());
    let c = (w * 6 / (10 * cols)).clamp(1, (h / 20).max(1));
    let tx = (w - cols * c) / 2;
    let ty = h * 42 / 100;
    let (rx, ry) = (x - tx, y - ty);
    if rx >= 0 && ry >= 0 && ry < i64::from(GLYPH_H) * c && rx < cols * c {
        let col = rx / c;
        let (ci, gx) = (col / i64::from(ADVANCE), col % i64::from(ADVANCE));
        if gx < i64::from(GLYPH_W) {
            let ch = TEXT_STR
                .chars()
                .nth(usize::try_from(ci).unwrap_or(usize::MAX));
            if let Some(ch) = ch {
                let rows = glyph(ch);
                let row = usize::try_from(ry / c).unwrap_or(usize::MAX);
                let bit = 4 - gx;
                if rows.get(row).is_some_and(|r| (r >> bit) & 1 == 1) {
                    return TEXT;
                }
            }
        }
    }

    // Symbole de pause : deux barres, de 62 % a 82 % de la hauteur.
    let bar = (h / 16).max(1);
    let (py0, py1) = (h * 62 / 100, h * 82 / 100);
    if y >= py0 && y < py1 {
        let left0 = w / 2 - bar - bar / 2;
        let right0 = w / 2 + bar / 2;
        if (x >= left0 && x < left0 + bar) || (x >= right0 && x < right0 + bar) {
            return PAUSE;
        }
    }

    BG
}

/// Image de remplacement : fond sombre, logo "bloc", texte "MINECRAFT VTUBING"
/// (police 5x7 integree) et symbole de pause. Deterministe, sans allocation.
/// `dst` doit faire exactement `nv12_len(width, height)` octets.
pub fn render_placeholder(width: u32, height: u32, dst: &mut [u8]) -> Result<(), Nv12Error> {
    fill_nv12(width, height, dst, |x, y| shade(x, y, width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nv12_len;

    fn fnv(data: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in data {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    fn render(w: u32, h: u32) -> Vec<u8> {
        let mut v = vec![0u8; nv12_len(w, h).unwrap()];
        render_placeholder(w, h, &mut v).unwrap();
        v
    }

    #[test]
    fn placeholder_is_deterministic_and_nonblank() {
        let a = render(1280, 720);
        let b = render(1280, 720);
        assert_eq!(a, b);
        let y = &a[..1280 * 720];
        assert!(y.iter().any(|&p| p != y[0]), "Y uniforme");
        // Empreinte figee : toute modification du rendu doit etre deliberee.
        assert_eq!(fnv(&a), PLACEHOLDER_HASH_720P);
    }

    const PLACEHOLDER_HASH_720P: u64 = 5_191_798_952_074_200_325;

    #[test]
    fn placeholder_supports_all_advertised_sizes() {
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            let v = render(w, h);
            let y = &v[..(w * h) as usize];
            assert!(y.iter().any(|&p| p != y[0]));
        }
    }

    #[test]
    fn placeholder_rejects_bad_input_without_panic() {
        let mut d = vec![0u8; 16];
        assert_eq!(
            render_placeholder(0, 0, &mut d),
            Err(Nv12Error::ZeroDimension)
        );
        assert_eq!(
            render_placeholder(15, 16, &mut d),
            Err(Nv12Error::OddDimension)
        );
        assert_eq!(
            render_placeholder(u32::MAX, 16, &mut d),
            Err(Nv12Error::TooLarge)
        );
        assert_eq!(
            render_placeholder(16, 16, &mut d),
            Err(Nv12Error::BufferTooSmall)
        );
        for (w, h) in [(2, 2), (16, 16), (18, 34), (4096, 2)] {
            let _ = render(w, h);
        }
    }

    /// Luma attendu (BT.601 limitee) d'une couleur RGB, formule du brief.
    fn y_rgb(c: [u8; 3]) -> u8 {
        let (r, g, b) = (i32::from(c[0]), i32::from(c[1]), i32::from(c[2]));
        u8::try_from(16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)).unwrap()
    }

    // Geometrie a 1280x720 (derivee des formules de `shade`) :
    // texte : c = 7, tx = 286, ty = 302 ; glyphe i, colonne k : x = 286 + (6i + k) * 7.
    // logo : cell = 25, origine (540, 72) ; pause : barres x 573..618 et 662..707, y 446..590.
    const W: usize = 1280;
    const H: usize = 720;

    fn y_at(v: &[u8], x: usize, y: usize) -> u8 {
        v[y * W + x]
    }

    /// Pixel (centre de case) du glyphe `gi`, colonne `col`, ligne `row` de la police.
    fn glyph_px(v: &[u8], gi: usize, col: usize, row: usize) -> u8 {
        y_at(v, 286 + (gi * 6 + col) * 7 + 3, 302 + row * 7 + 3)
    }

    fn logo_px(v: &[u8], col: usize, row: usize) -> u8 {
        y_at(v, 540 + col * 25 + 12, 72 + row * 25 + 12)
    }

    #[test]
    fn placeholder_is_upright() {
        let v = render(W as u32, H as u32);
        let on = y_rgb(TEXT);
        let off = y_rgb(BG);
        let set = |gi: usize, col: usize, row: usize| glyph_px(&v, gi, col, row) == on;
        let clear = |gi: usize, col: usize, row: usize| glyph_px(&v, gi, col, row) == off;

        // 'M' (glyphe 0) : lignes 10001 / 11011 / 10101 -> pas de miroir ni de retournement
        // (le haut a deux montants et un creux au centre, le centre est plein en ligne 2).
        assert!(set(0, 0, 0) && set(0, 4, 0) && clear(0, 2, 0));
        assert!(set(0, 1, 1) && set(0, 3, 1) && clear(0, 2, 1));
        assert!(set(0, 2, 2) && clear(0, 1, 2));
        // 'F' (glyphe 7) : barre pleine en haut, barre de 4 colonnes en ligne 3, tige a gauche.
        for col in 0..5 {
            assert!(set(7, col, 0), "F haut col {col}");
        }
        assert!(set(7, 0, 1) && clear(7, 1, 1) && clear(7, 4, 1));
        for col in 0..4 {
            assert!(set(7, col, 3), "F milieu col {col}");
        }
        assert!(clear(7, 4, 3));
        assert!(set(7, 0, 6) && clear(7, 1, 6) && clear(7, 4, 6)); // pas de barre en bas
                                                                   // 'T' (glyphe 8) : barre en haut, tige au centre, rien aux bords en bas.
        assert!(set(8, 0, 0) && set(8, 4, 0) && set(8, 2, 6) && clear(8, 0, 6) && clear(8, 4, 6));
        // 'G' (glyphe 16, dernier) : ligne 3 = 10111 -> col 1 vide, col 2 pleine.
        assert!(set(16, 0, 3) && clear(16, 1, 3) && set(16, 2, 3) && set(16, 4, 3));
        // L'espace (glyphe 9) est vide, le texte lit de gauche a droite : 'M' est a gauche.
        assert!(clear(9, 0, 0) && clear(9, 2, 3));
        let first_bright_x = (0..W).find(|&x| (302..351).any(|y| y_at(&v, x, y) == on));
        assert_eq!(first_bright_x, Some(286));

        // Logo (haut) : ligne 0 toute verte, ligne 7 avec deux trous (fond) en colonnes 2 et 5,
        // yeux sombres lignes 2-3 colonnes 1-2 et 4-5.
        let green = y_rgb(GREEN);
        let dark = y_rgb(DARK);
        assert_ne!(green, dark);
        for col in 0..8 {
            assert_eq!(logo_px(&v, col, 0), green, "logo ligne 0 col {col}");
        }
        assert_eq!(logo_px(&v, 0, 7), green);
        assert_eq!(logo_px(&v, 2, 7), off);
        assert_eq!(logo_px(&v, 5, 7), off);
        assert_eq!(logo_px(&v, 1, 2), dark);
        assert_eq!(logo_px(&v, 3, 2), green);
        assert_eq!(logo_px(&v, 3, 4), dark); // bouche "gggddggg" : colonnes 3 et 4
        assert_eq!(logo_px(&v, 0, 4), green);

        // Pause (bas) : deux barres de 45 px, entre les deux le fond ; au-dessus et en
        // dessous de la plage verticale 446..590 le fond.
        let pause = y_rgb(PAUSE);
        assert_eq!(y_at(&v, 590, 500), pause);
        assert_eq!(y_at(&v, 680, 500), pause);
        assert_eq!(y_at(&v, 640, 500), off);
        assert_eq!(y_at(&v, 590, 440), off);
        assert_eq!(y_at(&v, 590, 595), off);
        assert_eq!(y_at(&v, 590, 446), pause);
        assert_eq!(y_at(&v, 590, 589), pause);
    }

    #[test]
    fn placeholder_is_stable_on_small_and_odd_aspect_sizes() {
        for (w, h) in [(2, 2), (16, 16), (18, 34), (64, 2), (4096, 2), (2, 4096)] {
            let v = render(w, h);
            assert_eq!(v.len(), nv12_len(w, h).unwrap());
        }
    }

    /// Affichage ASCII de la luma, a regarder a l'oeil :
    /// `cargo test -p mcv-nv12 -- --ignored --nocapture ascii_dump`.
    /// Partie 1 : image entiere (1 caractere = 10 x 20 pixels, maximum de la cellule).
    /// Partie 2 : bande du texte, 1 caractere = 1 case de police (7 x 7 pixels).
    #[test]
    #[ignore]
    fn ascii_dump() {
        let v = render(W as u32, H as u32);
        let ramp: Vec<char> = " .:-=+*#%@".chars().collect();
        let shade = |m: u8| ramp[usize::from(m.saturating_sub(16)) * (ramp.len() - 1) / 219];
        for y in (0..H).step_by(20) {
            let line: String = (0..W)
                .step_by(10)
                .map(|x| {
                    let m = (y..y + 20)
                        .flat_map(|yy| (x..x + 10).map(move |xx| (xx, yy)))
                        .map(|(xx, yy)| y_at(&v, xx, yy))
                        .max()
                        .unwrap_or(0);
                    shade(m)
                })
                .collect();
            println!("{}", line.trim_end());
        }
        println!("--- texte (1 caractere = 1 case de police) ---");
        for row in 0..7 {
            let line: String = (0..101)
                .map(|col| {
                    if glyph_px(&v, 0, col, row) > 128 {
                        '#'
                    } else {
                        '.'
                    }
                })
                .collect();
            println!("{line}");
        }
    }
}
