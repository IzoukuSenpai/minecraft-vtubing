//! Generated NV12 test pattern (BT.601 limited range). Safe code only.
//! Orientation/colour reference: top-left white, top-right red, bottom-left blue,
//! bottom-right green, plus a moving vertical bar and a horizontally scrolling gradient.

/// Fills `buf` (NV12: Y plane `pitch * h` bytes, then interleaved UV plane `pitch * h / 2`).
/// Never reads or writes outside `buf`; returns without writing if `buf` is too small.
pub fn fill_nv12(buf: &mut [u8], pitch: usize, w: usize, h: usize, frame: u64) {
    let need = match pitch.checked_mul(h).and_then(|n| n.checked_add(n / 2)) {
        Some(n) => n,
        None => return,
    };
    if w == 0 || h < 2 || pitch < w || buf.len() < need {
        return;
    }
    let (ybuf, uvbuf) = buf.split_at_mut(pitch * h);
    let bw = (w / 8).max(2) & !1;
    let bh = (h / 8).max(2) & !1;
    let bar_x = ((frame as usize).wrapping_mul(8)) % w;
    let shift = (frame as usize).wrapping_mul(4);
    for y in 0..h {
        let row = &mut ybuf[y * pitch..y * pitch + w];
        for (x, px) in row.iter_mut().enumerate() {
            let g = ((x + shift) % w) * 219 / w + 16;
            *px = g as u8;
        }
        // Moving bar, 16 px wide.
        let end = (bar_x + 16).min(w);
        for px in &mut row[bar_x..end] {
            *px = 235;
        }
        if y < bh {
            for px in &mut row[..bw] {
                *px = 235;
            }
            for px in &mut row[w - bw..] {
                *px = 81;
            }
        } else if y >= h - bh {
            for px in &mut row[..bw] {
                *px = 41;
            }
            for px in &mut row[w - bw..] {
                *px = 145;
            }
        }
    }
    for j in 0..h / 2 {
        let row = &mut uvbuf[j * pitch..j * pitch + w];
        for i in 0..w / 2 {
            let x = 2 * i;
            let y = 2 * j;
            let top = y < bh;
            let bottom = y >= h - bh;
            let left = x < bw;
            let right = x >= w - bw;
            let (u, v) = match (top, bottom, left, right) {
                (true, _, true, _) => (128, 128),
                (true, _, _, true) => (90, 240),
                (_, true, true, _) => (240, 110),
                (_, true, _, true) => (54, 34),
                _ => (128, 128),
            };
            row[2 * i] = u;
            row[2 * i + 1] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_buffer_is_left_alone() {
        let mut b = vec![7u8; 10];
        fill_nv12(&mut b, 16, 16, 16, 0);
        assert!(b.iter().all(|&x| x == 7));
    }

    #[test]
    fn fills_exact_size() {
        let (w, h) = (64usize, 36usize);
        let mut b = vec![0u8; w * h * 3 / 2];
        fill_nv12(&mut b, w, w, h, 3);
        assert_eq!(b[0], 235);
    }
}
