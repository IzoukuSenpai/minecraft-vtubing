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

    #[test]
    fn placeholder_is_upright() {
        let (w, h) = (1280usize, 720usize);
        let v = render(w as u32, h as u32);
        let bright = |x0: usize, x1: usize, y0: usize, y1: usize| {
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter(|&(x, y)| v[y * w + x] > 200)
                .count()
        };
        // Ligne de texte : bande 0.42h..0.52h, au centre, dans la moitie superieure.
        let text = bright(w / 5, w * 4 / 5, h * 42 / 100, h / 2);
        assert!(text > 500, "texte absent de la bande attendue : {text}");
        // Rien de clair dans la meme bande miroir (moitie inferieure, 0.50h..0.58h) au-dessus du symbole pause.
        let mirrored = bright(w / 5, w * 4 / 5, h / 2, h * 58 / 100);
        assert_eq!(mirrored, 0);
    }
}
