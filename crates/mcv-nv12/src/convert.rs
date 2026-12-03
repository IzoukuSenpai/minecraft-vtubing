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
    let w = width as usize;
    let h = height as usize;
    let (y_plane, uv_plane) = dst.split_at_mut(w * h);
    for (by, (rows, uv_row)) in y_plane
        .chunks_exact_mut(w * 2)
        .zip(uv_plane.chunks_exact_mut(w))
        .enumerate()
    {
        let y0 = (by * 2) as u32;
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
            let x0 = (bx * 2) as u32;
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
/// `nv12_len(width, height)` octets, sinon `BufferTooSmall`.
pub fn rgba_to_nv12(
    rgba: &[u8],
    width: u32,
    height: u32,
    rgba_stride: usize,
    dst: &mut [u8],
) -> Result<(), Nv12Error> {
    // Validation faite : chaque rang de `rgba` couvre au moins `width * 4` octets.
    nv12_len(width, height)?;
    check_source(rgba, width, height, rgba_stride)?;
    let len = nv12_len(width, height)?;
    if dst.len() != len {
        return Err(Nv12Error::BufferTooSmall);
    }
    let w = width as usize;
    let h = height as usize;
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

/// Comme [`rgba_to_nv12`] avec changement de taille (bilineaire, centre sur les
/// pixels). Chemin direct si les tailles sont egales.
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
    let sw = i64::from(src_width);
    let sh = i64::from(src_height);
    let dw = i64::from(dst_width);
    let dh = i64::from(dst_height);
    // Coordonnee source en 1/256 de pixel, centree sur le pixel, bornee a l'image.
    let coord = |d: u32, s: i64, dn: i64| -> (usize, usize, i32) {
        let f = ((2 * i64::from(d) + 1) * s * 256) / (2 * dn) - 128;
        let f = f.clamp(0, (s - 1) * 256);
        let i0 = (f >> 8) as usize;
        let i1 = (i0 + 1).min((s - 1) as usize);
        (i0, i1, (f & 255) as i32)
    };
    fill_nv12(dst_width, dst_height, dst, |x, y| {
        let (x0, x1, fx) = coord(x, sw, dw);
        let (y0, y1, fy) = coord(y, sh, dh);
        let at = |xx: usize, yy: usize, c: usize| i32::from(rgba[yy * rgba_stride + xx * 4 + c]);
        let mut out = [0u8; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let top = at(x0, y0, c) * (256 - fx) + at(x1, y0, c) * fx;
            let bot = at(x0, y1, c) * (256 - fx) + at(x1, y1, c) * fx;
            *o = ((top * (256 - fy) + bot * fy + 32768) >> 16).clamp(0, 255) as u8;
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

    fn near(a: u8, b: u8, tol: i32) -> bool {
        (i32::from(a) - i32::from(b)).abs() <= tol
    }

    #[test]
    fn known_colors_match_bt601_limited() {
        let cases: [([u8; 3], [u8; 3]); 5] = [
            ([0, 0, 0], [16, 128, 128]),
            ([255, 255, 255], [235, 128, 128]),
            ([255, 0, 0], [82, 90, 240]),
            ([0, 255, 0], [145, 54, 34]),
            ([0, 0, 255], [41, 240, 110]),
        ];
        for (rgb, yuv) in cases {
            let d = conv(&solid(4, 4, rgb), 4, 4);
            assert!(near(d[0], yuv[0], 1), "Y {rgb:?}: {} vs {}", d[0], yuv[0]);
            assert!(near(d[16], yuv[1], 1), "U {rgb:?}: {} vs {}", d[16], yuv[1]);
            assert!(near(d[17], yuv[2], 1), "V {rgb:?}: {} vs {}", d[17], yuv[2]);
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
        let (w, h) = (4u32, 4u32);
        let mut src = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 0 } else { 255 };
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let d = conv(&src, w, h);
        assert_eq!(d[0], 16);
        assert_eq!(d[1], 235);
        assert_eq!(d[4], 235);
        assert_eq!(d[5], 16);
        for &c in &d[16..] {
            assert_eq!(c, 128);
        }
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
        let t = std::time::Instant::now();
        for _ in 0..100 {
            rgba_to_nv12(&src, w, h, w as usize * 4, &mut d).unwrap();
            std::hint::black_box(&d);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 100.0;
        println!("rgba_to_nv12 1280x720: {ms:.3} ms/image");
        let t = std::time::Instant::now();
        for _ in 0..100 {
            rgba_to_nv12_scaled(
                &src,
                w,
                h,
                w as usize * 4,
                &mut d[..nv12_len(640, 360).unwrap()],
                640,
                360,
            )
            .unwrap();
            std::hint::black_box(&d);
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0 / 100.0;
        println!("rgba_to_nv12_scaled 1280x720 -> 640x360: {ms:.3} ms/image");
    }
}
