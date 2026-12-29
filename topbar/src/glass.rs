//! Liquid Glass: размытие фона, преломление у краёв и световые блики.
//! Пиксели в формате DIB: u32 = 0x00RRGGBB.

#[derive(Clone, Copy)]
pub struct Style {
    pub radius: f32,     // скругление
    pub blur: usize,     // радиус размытия
    pub bezel: f32,      // ширина "линзы" у края
    pub refraction: f32, // сила преломления
    pub tint: u32,       // цвет тонировки 0xRRGGBB
    pub tint_alpha: f32, // плотность тонировки
}

fn split(p: u32) -> [f32; 3] {
    [((p >> 16) & 255) as f32, ((p >> 8) & 255) as f32, (p & 255) as f32]
}

fn join(c: [f32; 3]) -> u32 {
    let b = |v: f32| v.clamp(0.0, 255.0) as u32;
    (b(c[0]) << 16) | (b(c[1]) << 8) | b(c[2])
}

// Расстояние до края скруглённого прямоугольника (< 0 внутри) и нормаль наружу.
fn sdf(x: f32, y: f32, w: f32, h: f32, radius: f32) -> (f32, f32, f32) {
    let radius = radius.min(w / 2.0).min(h / 2.0);
    let (dx, dy) = (x - w / 2.0, y - h / 2.0);
    let (qx, qy) = (dx.abs() - (w / 2.0 - radius), dy.abs() - (h / 2.0 - radius));
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let len = (ox * ox + oy * oy).sqrt();
    let d = len + qx.max(qy).min(0.0) - radius;
    let (nx, ny) = if len > 0.0 {
        (ox / len, oy / len)
    } else if qx > qy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    (d, nx.copysign(dx), ny.copysign(dy))
}

// Один проход box blur по строкам с транспонированием результата.
fn blur_pass(src: &[u32], w: usize, h: usize, r: usize) -> Vec<u32> {
    let mut out = vec![0u32; src.len()];
    let n = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize];
        let mut sum = [0u32; 3];
        let add = |s: &mut [u32; 3], p: u32| {
            s[0] += (p >> 16) & 255;
            s[1] += (p >> 8) & 255;
            s[2] += p & 255;
        };
        for i in -(r as isize)..=r as isize {
            add(&mut sum, at(i));
        }
        for x in 0..w {
            out[x * h + y] = ((sum[0] / n) << 16) | ((sum[1] / n) << 8) | (sum[2] / n);
            add(&mut sum, at((x + r + 1) as isize));
            let old = at(x as isize - r as isize);
            sum[0] -= (old >> 16) & 255;
            sum[1] -= (old >> 8) & 255;
            sum[2] -= old & 255;
        }
    }
    out
}

fn blur(src: &[u32], w: usize, h: usize, r: usize) -> Vec<u32> {
    let mut out = src.to_vec();
    for _ in 0..2 {
        out = blur_pass(&out, w, h, r);
        out = blur_pass(&out, h, w, r);
    }
    out
}

fn sample(src: &[u32], w: usize, h: usize, x: f32, y: f32) -> [f32; 3] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (a, b) = (split(src[y0 * w + x0]), split(src[y0 * w + x1]));
    let (c, d) = (split(src[y1 * w + x0]), split(src[y1 * w + x1]));
    let mut out = [0.0; 3];
    for i in 0..3 {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        out[i] = top + (bottom - top) * fy;
    }
    out
}

// Блик на кромке: ярче всего сверху слева, слабее снизу справа.
fn rim_light(depth: f32, nx: f32, ny: f32) -> f32 {
    let edge = (1.0 - depth / 1.6).clamp(0.0, 1.0);
    let facing = -(nx * 0.55 + ny * 0.83);
    edge * (0.16 + 0.62 * facing.max(0.0).powi(2) + 0.30 * (-facing).max(0.0).powi(2))
}

/// Стеклянная поверхность (область x, y, w, h внутри фона bw * bh).
/// Пишет пиксели в `out` и покрытие (альфу формы) в `mask`.
pub fn surface(
    bg: &[u32], bw: usize, bh: usize,
    (x, y, w, h): (usize, usize, usize, usize),
    style: Style, out: &mut [u32], mask: &mut [u8],
) {
    let soft = blur(bg, bw, bh, style.blur);
    for py in y..(y + h).min(bh) {
        for px in x..(x + w).min(bw) {
            let (d, nx, ny) = sdf((px - x) as f32 + 0.5, (py - y) as f32 + 0.5, w as f32, h as f32, style.radius);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let depth = (-d).max(0.0);
            let lens = (1.0 - depth / style.bezel).clamp(0.0, 1.0);
            let shift = style.refraction * lens * lens;

            // Разный сдвиг каналов даёт лёгкую дисперсию у края, как у настоящей линзы.
            let mut c = [0.0; 3];
            for (i, k) in [1.12f32, 1.0, 0.88].iter().enumerate() {
                let (sx, sy) = (px as f32 - nx * shift * k, py as f32 - ny * shift * k);
                c[i] = sample(&soft, bw, bh, sx, sy)[i];
            }

            let luma = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let tint = split(style.tint);
            // На светлом фоне стекло темнее, чтобы белый текст читался.
            let alpha = (style.tint_alpha + 0.30 * (luma / 255.0)).min(0.85);
            let light = rim_light(depth, nx, ny);
            for i in 0..3 {
                c[i] = luma + (c[i] - luma) * 1.35; // насыщенность
                c[i] = c[i].clamp(0.0, 255.0);
                c[i] += (tint[i] - c[i]) * alpha;
                c[i] += (255.0 - c[i]) * light.min(1.0);
            }
            out[py * bw + px] = join(c);
            mask[py * bw + px] = (cover * 255.0) as u8;
        }
    }
}

/// Полупрозрачная скруглённая плашка поверх стекла (карточки, кнопки, слайдеры).
pub fn plate(
    buf: &mut [u32], bw: usize, bh: usize,
    (x, y, w, h): (i32, i32, i32, i32),
    radius: f32, color: u32, alpha: f32,
) {
    let color = split(color);
    for py in y.max(0)..(y + h).min(bh as i32) {
        for px in x.max(0)..(x + w).min(bw as i32) {
            let (d, nx, ny) = sdf((px - x) as f32 + 0.5, (py - y) as f32 + 0.5, w as f32, h as f32, radius);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let i = py as usize * bw + px as usize;
            let mut c = split(buf[i]);
            let light = rim_light((-d).max(0.0), nx, ny) * 0.7;
            for k in 0..3 {
                c[k] += (color[k] - c[k]) * alpha * cover;
                c[k] += (255.0 - c[k]) * light * cover;
            }
            buf[i] = join(c);
        }
    }
}
