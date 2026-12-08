//! Трекінг об'єкта: стеження за точкою кадру (зіставлення шаблону з нормованою кореляцією)
//! на готових кадрах монтажу. Результат — траєкторія в частках кадру, з якої будуються
//! ключові кадри руху для тексту чи накладки.

use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::{Ease, Key, Param, Project, Time};
use std::io::Read;

/// Точка траєкторії: час від початку відрізка, позиція (частки кадру), впевненість 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackPt {
    pub t: Time,
    pub x: f32,
    pub y: f32,
    pub conf: f32,
}

/// Кадри монтажу в градаціях сірого (`w`x`h`, `fps`) для відрізка `from..from+len`.
pub fn render_gray(p: &Project, from: Time, len: Time, w: u32, h: u32, fps: f64) -> Result<Vec<Vec<u8>>> {
    let job = crate::export::preview_video(p, from, len, w, h, fps)?;
    let mut args = job.args.clone();
    // preview_video віддає RGBA; просимо сірий, щоб не конвертувати тут.
    if let Some(i) = args.iter().position(|a| a == "rgba") {
        args[i] = "gray".into();
    }
    let mut child = command(ffmpeg_bin()).args(&args).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().context("не вдалося запустити ffmpeg")?;
    let mut buf = vec![];
    child.stdout.take().unwrap().read_to_end(&mut buf)?;
    let _ = child.wait();
    let n = (w * h) as usize;
    let frames: Vec<Vec<u8>> = buf.chunks_exact(n).map(|c| c.to_vec()).collect();
    if frames.is_empty() {
        bail!("не вдалося отримати кадри для трекінгу");
    }
    Ok(frames)
}

/// Стеження за точкою `start` (частки кадру) з першого кадру. `size` — розмір шаблону
/// як частка ширини кадру. Якщо об'єкт загублено (низька кореляція), позиція тримається.
pub fn track(frames: &[Vec<u8>], w: usize, h: usize, fps: f64, start: (f32, f32), size: f32) -> Vec<TrackPt> {
    let rmax = (w.min(h) / 3) as isize;
    let mut r = ((size * w as f32 / 2.0).round() as isize).clamp(4, rmax);
    let mut cx = (start.0 * w as f32).round() as isize;
    let mut cy = (start.1 * h as f32).round() as isize;
    // Однорідна латка (клік у середину суцільного об'єкта) не має за що зачепитись —
    // збільшуємо її, поки не захопить краї об'єкта.
    loop {
        let (x, y) = (cx.clamp(r, w as isize - r - 1), cy.clamp(r, h as isize - r - 1));
        let mut v = vec![];
        for yy in y - r..=y + r {
            for xx in x - r..=x + r {
                v.push(frames[0][yy as usize * w + xx as usize] as f32);
            }
        }
        let m = v.iter().sum::<f32>() / v.len() as f32;
        let sd = (v.iter().map(|a| (a - m) * (a - m)).sum::<f32>() / v.len() as f32).sqrt();
        if sd >= 12.0 || r >= rmax {
            break;
        }
        r = (r * 3 / 2).min(rmax);
    }
    // Пошук ±search навколо передбаченої позиції; великі шаблони рахуємо через піксель.
    let search = 20isize;
    let step = if r > 20 { 2 } else { 1 };
    let clampc = |x: isize, y: isize| (x.clamp(r, w as isize - r - 1), y.clamp(r, h as isize - r - 1));
    (cx, cy) = clampc(cx, cy);
    // Гаусове вікно: центр шаблону важливіший за тло навколо об'єкта.
    let sig = r as f32 * 0.6;
    let mut offs: Vec<(isize, isize, f32)> = vec![];
    for dy in (-r..=r).step_by(step) {
        for dx in (-r..=r).step_by(step) {
            offs.push((dx, dy, (-((dx * dx + dy * dy) as f32) / (2.0 * sig * sig)).exp()));
        }
    }
    let wsum: f32 = offs.iter().map(|o| o.2).sum();
    // Зважений нормований шаблон: t_i = w_i (p_i - m) / sqrt(Σ w (p - m)²).
    let make_tpl = |f: &[u8], x: isize, y: isize| -> Vec<f32> {
        let px = |o: &(isize, isize, f32)| f[(y + o.1) as usize * w + (x + o.0) as usize] as f32;
        let m = offs.iter().map(|o| o.2 * px(o)).sum::<f32>() / wsum;
        let n = offs.iter().map(|o| o.2 * (px(o) - m).powi(2)).sum::<f32>().sqrt().max(1e-3);
        offs.iter().map(|o| o.2 * (px(o) - m) / n).collect()
    };
    let score = |f: &[u8], x: isize, y: isize, tpl: &[f32]| -> f32 {
        let mut m = 0.0;
        for o in &offs {
            m += o.2 * f[(y + o.1) as usize * w + (x + o.0) as usize] as f32;
        }
        let m = m / wsum;
        let (mut s, mut ss) = (0.0f32, 0.0f32);
        for (o, t) in offs.iter().zip(tpl) {
            let d = f[(y + o.1) as usize * w + (x + o.0) as usize] as f32 - m;
            s += t * d;
            ss += o.2 * d * d;
        }
        s / ss.sqrt().max(1e-3)
    };
    let mut tpl = make_tpl(&frames[0], cx, cy);
    let mut vx = 0isize;
    let mut vy = 0isize;
    let mut out = vec![TrackPt { t: Time::ZERO, x: cx as f32 / w as f32, y: cy as f32 / h as f32, conf: 1.0 }];
    for (i, f) in frames.iter().enumerate().skip(1) {
        let (px, py) = clampc(cx + vx, cy + vy);
        let (mut best, mut bx, mut by) = (-2.0f32, px, py);
        // Грубо через 2 пікселі, потім уточнення навколо найкращого.
        for pass in 0..2 {
            let (rad, st, ox, oy) = if pass == 0 { (search, 2, px, py) } else { (2, 1, bx, by) };
            for y in ((oy - rad).max(r)..=(oy + rad).min(h as isize - r - 1)).step_by(st) {
                for x in ((ox - rad).max(r)..=(ox + rad).min(w as isize - r - 1)).step_by(st) {
                    let c = score(f, x, y, &tpl);
                    if c > best {
                        (best, bx, by) = (c, x, y);
                    }
                }
            }
        }
        let t = Time::from_secs(i as f64 / fps);
        if best >= 0.45 {
            (vx, vy) = (bx - cx, by - cy);
            (cx, cy) = (bx, by);
            // Шаблон повільно оновлюється: об'єкт може змінювати вигляд.
            let np = make_tpl(f, cx, cy);
            for (a, b) in tpl.iter_mut().zip(&np) {
                *a = *a * 0.85 + b * 0.15;
            }
        }
        out.push(TrackPt { t, x: cx as f32 / w as f32, y: cy as f32 / h as f32, conf: best.max(0.0) });
    }
    out
}

/// Спростити траєкторію до ключів: лишаємо точки, без яких лінійна інтерполяція
/// відхиляється більше ніж на `tol` (частки кадру). Алгоритм Рамера — Дугласа — Пекера.
pub fn simplify(pts: &[TrackPt], tol: f32) -> Vec<TrackPt> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (pts[a], pts[b]);
        let span = (pb.t - pa.t).secs().max(1e-9) as f32;
        let (mut worst, mut wi) = (0.0f32, 0);
        for (i, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let u = (p.t - pa.t).secs() as f32 / span;
            let (ex, ey) = (pa.x + (pb.x - pa.x) * u, pa.y + (pb.y - pa.y) * u);
            let d = (p.x - ex).abs().max((p.y - ey).abs());
            if d > worst {
                (worst, wi) = (d, i);
            }
        }
        if worst > tol {
            keep[wi] = true;
            stack.push((a, wi));
            stack.push((wi, b));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// Результат «прив'язки до об'єкта»: нові ключі X/Y кліпа і траєкторія для звіту.
pub struct Follow {
    pub x: Vec<Key>,
    pub y: Vec<Key>,
    pub points: usize,
    /// Частка кадрів, де об'єкт упевнено знайдено.
    pub confidence: f32,
}

/// Прив'язати кліп `clip` (текст або накладку) до об'єкта в точці `point` (частки кадру)
/// у момент `at` таймлайну: стежимо за об'єктом на кадрах монтажу без цього кліпа
/// до кінця кліпа і рухаємо кліп разом з об'єктом.
pub fn follow(p: &Project, clip: &str, at: Time, point: (f32, f32), size: f32) -> Result<Follow> {
    let c = p.clip(clip).context("немає кліпа")?.clone();
    let from = at.max(c.start).min(c.end());
    let len = c.end() - from;
    if len < Time::from_secs(0.2) {
        bail!("до кінця кліпа замало часу для трекінгу");
    }
    let mut q = p.clone();
    if let Some((ti, ci)) = q.find_clip(clip) {
        q.tracks[ti].clips.remove(ci);
    }
    let w = 320u32;
    let h = ((320.0 * p.settings.height as f64 / p.settings.width.max(1) as f64 / 2.0).round() as u32 * 2).max(2);
    let fps = 15.0;
    let frames = render_gray(&q, from, len, w, h, fps)?;
    let pts = track(&frames, w as usize, h as usize, fps, point, size);
    let good = pts.iter().filter(|p| p.conf >= 0.45).count() as f32 / pts.len() as f32;
    let keys = simplify(&pts, 0.004);
    let local0 = from - c.start;
    let (x0, y0) = (c.value_at(Param::X, local0), c.value_at(Param::Y, local0));
    let (sx, sy) = (pts[0].x, pts[0].y);
    let mk = |v: f32, pt: &TrackPt| Key { at: local0 + pt.t, value: v, ease: Ease::Linear };
    let mut kx: Vec<Key> = keys.iter().map(|pt| mk(x0 + (pt.x - sx), pt)).collect();
    let mut ky: Vec<Key> = keys.iter().map(|pt| mk(y0 + (pt.y - sy), pt)).collect();
    if local0 > Time::ZERO {
        // До початку трекінгу кліп стоїть там, де був.
        kx.insert(0, Key { at: Time::ZERO, value: c.value_at(Param::X, Time::ZERO), ease: Ease::Linear });
        ky.insert(0, Key { at: Time::ZERO, value: c.value_at(Param::Y, Time::ZERO), ease: Ease::Linear });
    }
    Ok(Follow { x: kx, y: ky, points: keys.len(), confidence: good })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_moving_square() {
        let (w, h) = (160usize, 90usize);
        let frames: Vec<Vec<u8>> = (0..20)
            .map(|i| {
                let mut f: Vec<u8> = (0..w * h).map(|k| ((k * 7919) % 31) as u8 + 40).collect(); // шумне тло
                let (x0, y0) = (20 + i * 4, 30 + i);
                for y in y0..y0 + 14 {
                    for x in x0..x0 + 14 {
                        f[y * w + x] = 230 - ((x + y) % 3) as u8 * 20;
                    }
                }
                f
            })
            .collect();
        let tr = track(&frames, w, h, 10.0, (27.0 / w as f32, 37.0 / h as f32), 0.1);
        let last = tr.last().unwrap();
        assert!((last.x * w as f32 - (27.0 + 76.0)).abs() <= 2.0, "{last:?}");
        assert!((last.y * h as f32 - (37.0 + 19.0)).abs() <= 2.0, "{last:?}");
        let s = simplify(&tr, 0.01);
        assert!(s.len() < 6, "{}", s.len());
    }
}
