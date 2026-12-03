use crate::{Nv12Error, MAX_DIM};

/// Valide une dimension : non nulle, au plus `MAX_DIM`, paire.
pub(crate) fn check_dim(v: u32) -> Result<(), Nv12Error> {
    if v == 0 {
        Err(Nv12Error::ZeroDimension)
    } else if v > MAX_DIM {
        Err(Nv12Error::TooLarge)
    } else if !v.is_multiple_of(2) {
        Err(Nv12Error::OddDimension)
    } else {
        Ok(())
    }
}

/// Taille en octets d'une image NV12 : largeur * hauteur * 3 / 2.
pub fn nv12_len(width: u32, height: u32) -> Result<usize, Nv12Error> {
    check_dim(width)?;
    check_dim(height)?;
    let n = u64::from(width) * u64::from(height) * 3 / 2;
    usize::try_from(n).map_err(|_| Nv12Error::TooLarge)
}

/// Dimension deja validee (<= `MAX_DIM`) vers `usize` ; ne sature jamais en pratique.
#[inline]
fn dim_usize(v: u32) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

/// Indice deja borne par `MAX_DIM` vers `u32` ; ne sature jamais en pratique.
#[inline]
fn dim_u32(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

// Les valeurs sont bornees (0..=255 en entree), le `clamp` garantit l'intervalle u8.
#[inline]
fn luma(r: i32, g: i32, b: i32) -> u8 {
    (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)).clamp(0, 255) as u8
}

#[inline]
fn chroma(r: i32, g: i32, b: i32) -> (u8, u8) {
    let u = 128 + ((-38 * r - 74 * g + 112 * b + 128) >> 8);
    let v = 128 + ((112 * r - 94 * g - 18 * b + 128) >> 8);
    (u.clamp(0, 255) as u8, v.clamp(0, 255) as u8)
}

#[inline]
fn luma_px(p: [u8; 3]) -> u8 {
    luma(i32::from(p[0]), i32::from(p[1]), i32::from(p[2]))
}

/// Coeur commun. `pixel(x, y)` renvoie le RGB du pixel de destination ; il n'est
/// appele que pour `x < width` et `y < height`. `dst` doit faire exactement
/// `nv12_len(width, height)` octets.
pub(crate) fn fill_nv12<F: Fn(u32, u32) -> [u8; 3]>(
    width: u32,
    height: u32,
    dst: &mut [u8],
    pixel: F,
) -> Result<(), Nv12Error> {
    let len = nv12_len(width, height)?;
    if dst.len() != len {
        return Err(Nv12Error::BufferTooSmall);
    }
    let (w, h) = (dim_usize(width), dim_usize(height));
    let (y_plane, uv_plane) = dst.split_at_mut(w * h);
    for (by, (rows, uv_row)) in y_plane
        .chunks_exact_mut(w * 2)
        .zip(uv_plane.chunks_exact_mut(w))
        .enumerate()
    {
        let y0 = dim_u32(by * 2);
        let (row0, row1) = rows.split_at_mut(w);
        let (r0s, _) = row0.as_chunks_mut::<2>();
        let (r1s, _) = row1.as_chunks_mut::<2>();
        let (uvs, _) = uv_row.as_chunks_mut::<2>();
        for (bx, ((r0, r1), uv)) in r0s
            .iter_mut()
            .zip(r1s.iter_mut())
            .zip(uvs.iter_mut())
            .enumerate()
        {
            let x0 = dim_u32(bx * 2);
            let p = [
                pixel(x0, y0),
                pixel(x0 + 1, y0),
                pixel(x0, y0 + 1),
                pixel(x0 + 1, y0 + 1),
            ];
            r0[0] = luma_px(p[0]);
            r0[1] = luma_px(p[1]);
            r1[0] = luma_px(p[2]);
            r1[1] = luma_px(p[3]);
            let mut s = [0i32; 3];
            for q in &p {
                s[0] += i32::from(q[0]);
                s[1] += i32::from(q[1]);
                s[2] += i32::from(q[2]);
            }
            let (u, v) = chroma((s[0] + 2) >> 2, (s[1] + 2) >> 2, (s[2] + 2) >> 2);
            uv[0] = u;
            uv[1] = v;
        }
    }
    Ok(())
}

/// Verifie `rgba`/`stride` pour une source `width` x `height` (deja validee).
fn check_source(rgba: &[u8], width: u32, height: u32, stride: usize) -> Result<(), Nv12Error> {
    let row = u64::from(width) * 4;
    let stride64 = u64::try_from(stride).map_err(|_| Nv12Error::BadStride)?;
    if stride64 < row {
        return Err(Nv12Error::BadStride);
    }
    let need = stride64
        .checked_mul(u64::from(height) - 1)
        .and_then(|v| v.checked_add(row))
        .ok_or(Nv12Error::TooLarge)?;
    if u64::try_from(rgba.len()).map_or(true, |have| have < need) {
        return Err(Nv12Error::BufferTooSmall);
    }
    Ok(())
}

/// RGBA 8 bits (octets sRGB tels quels, alpha ignore) vers NV12, BT.601 plage limitee.
///
/// `rgba_stride` est en octets (>= largeur * 4). `dst` doit faire exactement
/// `nv12_len(width, height)` octets. Un `dst` de taille differente (trop petit
/// comme trop grand) est refuse avec `BufferTooSmall` : la taille exacte est exigee.
pub fn rgba_to_nv12(
    rgba: &[u8],
    width: u32,
    height: u32,
    rgba_stride: usize,
    dst: &mut [u8],
) -> Result<(), Nv12Error> {
    let len = nv12_len(width, height)?;
    // Apres ce controle, chaque rang de `rgba` couvre au moins `width * 4` octets.
    check_source(rgba, width, height, rgba_stride)?;
    if dst.len() != len {
        return Err(Nv12Error::BufferTooSmall);
    }
    let (w, h) = (dim_usize(width), dim_usize(height));
    let (y_plane, uv_plane) = dst.split_at_mut(w * h);
    for (by, (rows, uv_row)) in y_plane
        .chunks_exact_mut(w * 2)
        .zip(uv_plane.chunks_exact_mut(w))
        .enumerate()
    {
        let off = by * 2 * rgba_stride;
        let (Some(s0), Some(s1)) = (
            rgba.get(off..off + w * 4),
            rgba.get(off + rgba_stride..off + rgba_stride + w * 4),
        ) else {
            return Err(Nv12Error::BufferTooSmall);
        };
        let (row0, row1) = rows.split_at_mut(w);
        let (a, _) = s0.as_chunks::<8>();
        let (b, _) = s1.as_chunks::<8>();
        let (r0s, _) = row0.as_chunks_mut::<2>();
        let (r1s, _) = row1.as_chunks_mut::<2>();
        let (uvs, _) = uv_row.as_chunks_mut::<2>();
        for ((((pa, pb), r0), r1), uv) in a.iter().zip(b).zip(r0s).zip(r1s).zip(uvs) {
            let p = [
                [pa[0], pa[1], pa[2]],
                [pa[4], pa[5], pa[6]],
                [pb[0], pb[1], pb[2]],
                [pb[4], pb[5], pb[6]],
            ];
            r0[0] = luma_px(p[0]);
            r0[1] = luma_px(p[1]);
            r1[0] = luma_px(p[2]);
            r1[1] = luma_px(p[3]);
            let sum = |k: usize| {
                i32::from(p[0][k]) + i32::from(p[1][k]) + i32::from(p[2][k]) + i32::from(p[3][k])
            };
            let (u, v) = chroma((sum(0) + 2) >> 2, (sum(1) + 2) >> 2, (sum(2) + 2) >> 2);
            uv[0] = u;
            uv[1] = v;
        }
    }
    Ok(())
}

/// Axe de reechantillonnage : remplace la division par pixel par une multiplication
/// par l'inverse (arrondi superieur de 2^64 / n), exacte pour tous les numerateurs
/// utilises (< 2^33) car l'erreur reste inferieure a 2^-31 < 1/n.
struct Axis {
    src: u64,
    recip: u64,
}

impl Axis {
    /// `src` et `dst` sont deja valides (non nuls, au plus `MAX_DIM`).
    fn new(src: u32, dst: u32) -> Self {
        Axis {
            src: u64::from(src),
            recip: (u64::MAX / u64::from(dst.max(1))) + 1,
        }
    }

    /// Plancher de `num / n` sans division.
    #[inline]
    fn div(&self, num: u64) -> u64 {
        u64::try_from((u128::from(num) * u128::from(self.recip)) >> 64).unwrap_or(0)
    }

    /// Coordonnee source du pixel de destination `d`, en 1/256 de pixel, centree sur
    /// le pixel et bornee a l'image : `(i0, i1, fraction)` avec `i0, i1 < src`.
    #[inline]
    fn at(&self, d: u32) -> (usize, usize, i32) {
        let num = (2 * u64::from(d) + 1) * self.src * 128; // < 2^33 (d < 4096, src <= 4096)
        let q = i64::try_from(self.div(num)).unwrap_or(0);
        let max = i64::try_from((self.src - 1) * 256).unwrap_or(0);
        let f = (q - 128).clamp(0, max);
        let i0 = usize::try_from(f >> 8).unwrap_or(0);
        let last = usize::try_from(self.src - 1).unwrap_or(0);
        (i0, (i0 + 1).min(last), i32::try_from(f & 255).unwrap_or(0))
    }
}

/// Comme [`rgba_to_nv12`] avec changement de taille (bilineaire, centre sur les
/// pixels, sans pre-filtrage : au-dela d'un facteur 2 de reduction, de
/// l'aliasing est attendu ; rendre a la taille de la camera evite ce chemin).
/// Chemin direct si les tailles sont egales. Les deux tailles doivent etre
/// valides (paires, <= `MAX_DIM`) ; `dst` doit faire exactement
/// `nv12_len(dst_width, dst_height)`.
pub fn rgba_to_nv12_scaled(
    rgba: &[u8],
    src_width: u32,
    src_height: u32,
    rgba_stride: usize,
    dst: &mut [u8],
    dst_width: u32,
    dst_height: u32,
) -> Result<(), Nv12Error> {
    nv12_len(src_width, src_height)?;
    nv12_len(dst_width, dst_height)?;
    if src_width == dst_width && src_height == dst_height {
        return rgba_to_nv12(rgba, src_width, src_height, rgba_stride, dst);
    }
    check_source(rgba, src_width, src_height, rgba_stride)?;
    let ax = Axis::new(src_width, dst_width);
    let ay = Axis::new(src_height, dst_height);
    fill_nv12(dst_width, dst_height, dst, |x, y| {
        let (x0, x1, fx) = ax.at(x);
        let (y0, y1, fy) = ay.at(y);
        // Indices < dimensions source (Axis::at) et source validee par check_source ;
        // `get` evite malgre tout toute panique si cet invariant etait affaibli.
        let texel = |xx: usize, yy: usize| -> [i32; 3] {
            let i = yy * rgba_stride + xx * 4;
            match rgba.get(i..i + 3) {
                Some([r, g, b]) => [i32::from(*r), i32::from(*g), i32::from(*b)],
                _ => [0; 3],
            }
        };
        let (t00, t10) = (texel(x0, y0), texel(x1, y0));
        let (t01, t11) = (texel(x0, y1), texel(x1, y1));
        // Poids (somme = 65536) : meme resultat entier que deux interpolations lineaires.
        let (w00, w10) = ((256 - fx) * (256 - fy), fx * (256 - fy));
        let (w01, w11) = ((256 - fx) * fy, fx * fy);
        let mut out = [0u8; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let v = t00[c] * w00 + t10[c] * w10 + t01[c] * w01 + t11[c] * w11;
            *o = u8::try_from(((v + 32768) >> 16).clamp(0, 255)).unwrap_or(0);
        }
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| [c[0], c[1], c[2], 255]).collect()
    }

    fn conv(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
        let mut d = vec![0u8; nv12_len(w, h).unwrap()];
        rgba_to_nv12(rgba, w, h, w as usize * 4, &mut d).unwrap();
        d
    }

    #[test]
    fn known_colors_match_bt601_limited() {
        let cases: [([u8; 3], [u8; 3]); 5] = [
            ([0, 0, 0], [16, 128, 128]),
            ([255, 255, 255], [235, 128, 128]),
            ([255, 0, 0], [82, 90, 240]),
            ([0, 255, 0], [144, 54, 34]),
            ([0, 0, 255], [41, 240, 110]),
        ];
        for (rgb, yuv) in cases {
            let d = conv(&solid(4, 4, rgb), 4, 4);
            // Le code est entier : valeurs exactes (le brief tolere +-1, on fige).
            assert_eq!([d[0], d[16], d[17]], yuv, "couleur {rgb:?}");
        }
    }

    #[test]
    fn nv12_len_matches_formula() {
        assert_eq!(nv12_len(1280, 720), Ok(1_382_400));
        assert_eq!(nv12_len(640, 360), Ok(345_600));
        assert_eq!(nv12_len(1920, 1080), Ok(3_110_400));
    }

    #[test]
    fn odd_dimensions_rejected() {
        assert_eq!(nv12_len(641, 360), Err(Nv12Error::OddDimension));
        assert_eq!(nv12_len(640, 361), Err(Nv12Error::OddDimension));
        let mut d = vec![0u8; 64];
        assert_eq!(
            rgba_to_nv12(&[0; 256], 3, 4, 12, &mut d),
            Err(Nv12Error::OddDimension)
        );
        assert_eq!(
            rgba_to_nv12_scaled(&[0; 256], 4, 4, 16, &mut d, 5, 4),
            Err(Nv12Error::OddDimension)
        );
    }

    #[test]
    fn zero_and_huge_dimensions_rejected() {
        assert_eq!(nv12_len(0, 720), Err(Nv12Error::ZeroDimension));
        assert_eq!(nv12_len(720, 0), Err(Nv12Error::ZeroDimension));
        assert_eq!(nv12_len(4098, 720), Err(Nv12Error::TooLarge));
        assert_eq!(nv12_len(u32::MAX, u32::MAX), Err(Nv12Error::TooLarge));
        assert_eq!(nv12_len(MAX_DIM, MAX_DIM), Ok(25_165_824));
        let mut d = [0u8; 8];
        assert_eq!(
            rgba_to_nv12(&[], u32::MAX, 2, usize::MAX, &mut d),
            Err(Nv12Error::TooLarge)
        );
        assert_eq!(
            rgba_to_nv12(&[], 0, 0, 0, &mut d),
            Err(Nv12Error::ZeroDimension)
        );
        assert_eq!(
            rgba_to_nv12_scaled(&[], 2, 2, 8, &mut d, 4098, 2),
            Err(Nv12Error::TooLarge)
        );
        // Stride geant : pas de debordement, erreur propre.
        assert!(rgba_to_nv12(&[0; 64], 4, 4, usize::MAX, &mut [0u8; 24]).is_err());
    }

    #[test]
    fn short_buffers_rejected() {
        let src = solid(4, 4, [1, 2, 3]);
        let mut d = vec![0u8; 24];
        assert_eq!(
            rgba_to_nv12(&src[..src.len() - 1], 4, 4, 16, &mut d),
            Err(Nv12Error::BufferTooSmall)
        );
        let mut short = vec![0u8; 23];
        assert_eq!(
            rgba_to_nv12(&src, 4, 4, 16, &mut short),
            Err(Nv12Error::BufferTooSmall)
        );
        let mut long = vec![0u8; 25];
        assert_eq!(
            rgba_to_nv12(&src, 4, 4, 16, &mut long),
            Err(Nv12Error::BufferTooSmall)
        );
        assert_eq!(
            rgba_to_nv12_scaled(&src[..10], 4, 4, 16, &mut [0u8; 12], 2, 2),
            Err(Nv12Error::BufferTooSmall)
        );
    }

    #[test]
    fn stride_larger_than_width_is_honoured() {
        let (w, h) = (4u32, 4u32);
        let tight: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i * 13) as u8, (i * 7) as u8, (i * 3) as u8, 9])
            .collect();
        let stride = 24usize;
        let mut padded = vec![0xEEu8; stride * h as usize];
        for y in 0..h as usize {
            padded[y * stride..y * stride + 16].copy_from_slice(&tight[y * 16..y * 16 + 16]);
        }
        let mut a = vec![0u8; 24];
        let mut b = vec![0u8; 24];
        rgba_to_nv12(&tight, w, h, 16, &mut a).unwrap();
        // Dernier rang sans padding final : longueur minimale acceptee.
        rgba_to_nv12(&padded[..stride * 3 + 16], w, h, stride, &mut b).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn stride_smaller_than_width_rejected() {
        let src = solid(4, 4, [0, 0, 0]);
        assert_eq!(
            rgba_to_nv12(&src, 4, 4, 15, &mut [0u8; 24]),
            Err(Nv12Error::BadStride)
        );
    }

    #[test]
    fn chroma_is_average_of_2x2() {
        // Damier noir/blanc : gris, U = V = 128 (cas de base).
        let (w, h) = (4u32, 4u32);
        let mut src = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let d = conv(&src, w, h);
        assert_eq!([d[0], d[1], d[4], d[5]], [16, 235, 235, 16]);
        assert!(d[16..].iter().all(|&c| c == 128));

        // Bloc colore rouge, vert / bleu, noir a trois positions. Moyenne RGB arrondie
        // ((255 + 2) >> 2) = 64 par canal : U = 128 + ((-38*64 - 74*64 + 112*64 + 128) >> 8)
        // = 128, V = 128 + ((112*64 - 94*64 - 18*64 + 128) >> 8) = 128. Un echantillon
        // d'un seul pixel donnerait un U/V tres different ; Y localise chaque couleur.
        let block = [[255u8, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]];
        for (bx, by) in [(0usize, 0usize), (1, 1), (1, 0)] {
            let mut src = solid(4, 4, [0, 0, 0]);
            for (k, c) in block.iter().enumerate() {
                let (x, y) = (bx * 2 + k % 2, by * 2 + k / 2);
                let i = (y * 4 + x) * 4;
                src[i..i + 3].copy_from_slice(c);
            }
            let d = conv(&src, 4, 4);
            let uv = 16 + by * 4 + bx * 2;
            assert_eq!([d[uv], d[uv + 1]], [128, 128], "bloc ({bx},{by})");
            let y0 = by * 2 * 4 + bx * 2;
            assert_eq!([d[y0], d[y0 + 1], d[y0 + 4], d[y0 + 5]], [82, 144, 41, 16]);
        }

        // Bloc non gris : deux pixels rouges en haut, deux noirs en bas.
        // R = (510 + 2) >> 2 = 128, G = B = (0 + 2) >> 2 = 0.
        // U = 128 + ((-38*128 + 128) >> 8) = 128 - 19 = 109 ; V = 128 + ((112*128 + 128) >> 8) = 184.
        let mut src = solid(4, 4, [0, 0, 0]);
        for x in [2usize, 3] {
            let i = (2 * 4 + x) * 4;
            src[i..i + 3].copy_from_slice(&[255, 0, 0]);
        }
        let d = conv(&src, 4, 4);
        assert_eq!([d[16 + 4 + 2], d[16 + 4 + 3]], [109, 184]);
        // Le bloc voisin (noir) n'est pas contamine.
        assert_eq!([d[16 + 4], d[16 + 4 + 1]], [128, 128]);
    }

    #[test]
    fn axis_reciprocal_division_is_exact() {
        for (src, dst) in [
            (1280u32, 640u32),
            (1280, 1920),
            (1920, 1080),
            (16, 4096),
            (4096, 2),
            (2, 4096),
            (4096, 4094),
        ] {
            let ax = Axis::new(src, dst);
            for d in 0..dst {
                let num = (2 * u64::from(d) + 1) * u64::from(src) * 128;
                assert_eq!(ax.div(num), num / u64::from(dst), "{src}->{dst} d={d}");
            }
        }
    }

    // Source de test : quadrants distincts en gris (Y connu), `w` x `h` pairs.
    // Haut-gauche 0, haut-droite 80, bas-gauche 160, bas-droite 240.
    fn quadrants(w: u32, h: u32, stride: usize) -> Vec<u8> {
        let mut v = vec![0xEEu8; stride * h as usize];
        for y in 0..h {
            for x in 0..w {
                let g = match (x >= w / 2, y >= h / 2) {
                    (false, false) => 0,
                    (true, false) => 80,
                    (false, true) => 160,
                    (true, true) => 240,
                };
                let i = y as usize * stride + x as usize * 4;
                v[i..i + 4].copy_from_slice(&[g, g, g, 255]);
            }
        }
        v
    }

    fn y_of(g: i32) -> u8 {
        u8::try_from(16 + ((66 * g + 129 * g + 25 * g + 128) >> 8)).unwrap()
    }

    #[test]
    fn scaled_path_has_correct_orientation_and_values() {
        // 8x8 -> 4x4 (reduction exacte x2) et 8x8 -> 16x16 (agrandissement).
        let src = quadrants(8, 8, 32);
        let mut d = vec![0u8; nv12_len(4, 4).unwrap()];
        rgba_to_nv12_scaled(&src, 8, 8, 32, &mut d, 4, 4).unwrap();
        // Coin haut-gauche : source (0..1, 0..1) = 0 ; les 4 quadrants sont conserves.
        let (tl, tr, bl, br) = (d[0], d[3], d[3 * 4], d[3 * 4 + 3]);
        assert_eq!([tl, tr, bl, br], [y_of(0), y_of(80), y_of(160), y_of(240)]);
        // Pixels internes du quadrant (reduction): ni melange ni decalage.
        assert_eq!(d[4 + 1], y_of(0));
        assert_eq!(d[4 + 2], y_of(80));
        assert_eq!(d[2 * 4 + 1], y_of(160));
        assert_eq!(d[2 * 4 + 2], y_of(240));

        let mut d = vec![0u8; nv12_len(16, 16).unwrap()];
        rgba_to_nv12_scaled(&src, 8, 8, 32, &mut d, 16, 16).unwrap();
        // Coins : bornes (clamp), valeurs pures. Orientation : haut < bas, gauche < droite.
        assert_eq!(
            [d[0], d[15], d[15 * 16], d[15 * 16 + 15]],
            [y_of(0), y_of(80), y_of(160), y_of(240)]
        );
        // Transition horizontale au centre de la ligne 0, entre 0 et 80 : milieu exact
        // (x = 7 et 8 sont a mi-chemin du saut source 3 -> 4).
        let (a, b) = (d[7], d[8]);
        assert!(a < b && a > y_of(0) && b < y_of(80), "transition {a} {b}");
        // Symetrie du centrage : valeurs en miroir autour du centre.
        assert!(
            (i32::from(a) + i32::from(b) - i32::from(y_of(0)) - i32::from(y_of(80))).abs() <= 1
        );
        // Meme chose en vertical (colonne 0, entre 0 et 160).
        let (c, e) = (d[7 * 16], d[8 * 16]);
        assert!(c < e && c > y_of(0) && e < y_of(160), "transition {c} {e}");
        assert!(
            (i32::from(c) + i32::from(e) - i32::from(y_of(0)) - i32::from(y_of(160))).abs() <= 1
        );
    }

    #[test]
    fn scaled_honours_stride_larger_than_width() {
        let tight = quadrants(8, 8, 32);
        let padded = quadrants(8, 8, 48);
        let mut a = vec![0u8; nv12_len(4, 4).unwrap()];
        let mut b = vec![0u8; a.len()];
        rgba_to_nv12_scaled(&tight, 8, 8, 32, &mut a, 4, 4).unwrap();
        rgba_to_nv12_scaled(&padded, 8, 8, 48, &mut b, 4, 4).unwrap();
        assert_eq!(a, b);
        let mut a = vec![0u8; nv12_len(16, 16).unwrap()];
        let mut b = vec![0u8; a.len()];
        rgba_to_nv12_scaled(&tight, 8, 8, 32, &mut a, 16, 16).unwrap();
        rgba_to_nv12_scaled(&padded, 8, 8, 48, &mut b, 16, 16).unwrap();
        assert_eq!(a, b);
    }

    // Reference de test : NV12 vers RGB, BT.601 plage limitee.
    fn nv12_to_rgb(d: &[u8], w: usize, h: usize, x: usize, y: usize) -> [i32; 3] {
        let yy = i32::from(d[y * w + x]) - 16;
        let u = i32::from(d[w * h + (y / 2) * w + (x / 2) * 2]) - 128;
        let v = i32::from(d[w * h + (y / 2) * w + (x / 2) * 2 + 1]) - 128;
        let c = 298 * yy;
        [
            ((c + 409 * v + 128) >> 8).clamp(0, 255),
            ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255),
            ((c + 516 * u + 128) >> 8).clamp(0, 255),
        ]
    }

    #[test]
    fn gradient_roundtrip_stays_close() {
        let (w, h) = (256u32, 64u32);
        let mut src = Vec::new();
        for y in 0..h {
            for x in 0..w {
                src.extend_from_slice(&[x as u8, (y * 2) as u8, 128, 255]);
            }
        }
        let d = conv(&src, w, h);
        let mut worst = 0;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let rgb = nv12_to_rgb(&d, w as usize, h as usize, x, y);
                let exp = [x as i32, y as i32 * 2, 128];
                for k in 0..3 {
                    worst = worst.max((rgb[k] - exp[k]).abs());
                }
            }
        }
        assert!(worst <= 3, "ecart max {worst}");
    }

    #[test]
    fn scaled_same_size_equals_unscaled() {
        let (w, h) = (16u32, 8u32);
        let src: Vec<u8> = (0..w * h)
            .flat_map(|i| [(i * 5) as u8, (i * 11) as u8, (i * 17) as u8, 255])
            .collect();
        let a = conv(&src, w, h);
        let mut b = vec![0u8; a.len()];
        rgba_to_nv12_scaled(&src, w, h, 64, &mut b, w, h).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn scaled_down_and_up_have_correct_length() {
        let src = solid(1280, 720, [10, 20, 30]);
        for (dw, dh) in [(640u32, 360u32), (1920, 1080)] {
            let mut d = vec![0u8; nv12_len(dw, dh).unwrap()];
            rgba_to_nv12_scaled(&src, 1280, 720, 1280 * 4, &mut d, dw, dh).unwrap();
        }
        let mut wrong = vec![0u8; 10];
        assert_eq!(
            rgba_to_nv12_scaled(&src, 1280, 720, 1280 * 4, &mut wrong, 640, 360),
            Err(Nv12Error::BufferTooSmall)
        );
    }

    #[test]
    fn scaled_uniform_color_stays_uniform() {
        let src = solid(64, 36, [200, 100, 50]);
        let reference = conv(&solid(2, 2, [200, 100, 50]), 2, 2);
        for (dw, dh) in [(32u32, 18u32), (128, 72), (30, 14)] {
            let mut d = vec![0u8; nv12_len(dw, dh).unwrap()];
            rgba_to_nv12_scaled(&src, 64, 36, 256, &mut d, dw, dh).unwrap();
            let n = (dw * dh) as usize;
            assert!(d[..n].iter().all(|&v| v == reference[0]));
            for uv in d[n..].chunks(2) {
                assert_eq!((uv[0], uv[1]), (reference[4], reference[5]));
            }
        }
    }

    #[test]
    fn conversion_speed_is_reported() {
        let (w, h) = (1280u32, 720u32);
        let src: Vec<u8> = (0..w as usize * h as usize * 4)
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        let mut d = vec![0u8; nv12_len(w, h).unwrap()];
        // 5 series de 20 images : on rapporte la meilleure (et la moyenne), pour limiter
        // le bruit d'une machine partagee.
        let best = |name: &str, f: &mut dyn FnMut()| {
            let (mut min, mut sum) = (f64::MAX, 0.0);
            for _ in 0..5 {
                let t = std::time::Instant::now();
                for _ in 0..20 {
                    f();
                }
                let ms = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
                min = min.min(ms);
                sum += ms;
            }
            println!(
                "{name}: best {min:.3} ms/image, mean {:.3} ms/image",
                sum / 5.0
            );
        };
        best("rgba_to_nv12 1280x720", &mut || {
            rgba_to_nv12(&src, w, h, w as usize * 4, &mut d).unwrap();
            std::hint::black_box(&d);
        });
        let mut small = vec![0u8; nv12_len(640, 360).unwrap()];
        best("rgba_to_nv12_scaled 1280x720 -> 640x360", &mut || {
            rgba_to_nv12_scaled(&src, w, h, w as usize * 4, &mut small, 640, 360).unwrap();
            std::hint::black_box(&small);
        });
    }
}
