//! Скопи кольору з кадру прев'ю: гістограма, RGB-парейд, хвиля яскравості, вектороскоп.

use crate::theme;
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Vec2};
use er_media::frames::Frame;

const W: usize = 256;
const H: usize = 128;
const VS: usize = 128;

pub struct Scopes {
    seq: u64,
    tex: Option<[TextureHandle; 4]>,
}

/// Перетворює щільність (кількість влучань) у яскравість 0..255 з логарифмічною шкалою.
fn level(n: u32, norm: f32) -> u8 {
    if n == 0 {
        return 0;
    }
    ((n as f32).ln_1p() / norm.ln_1p() * 255.0).clamp(40.0, 255.0) as u8
}

fn images(f: &Frame) -> [ColorImage; 4] {
    let (fw, fh) = (f.width as usize, f.height as usize);
    let step = ((fw * fh) / 60_000).max(1);
    let mut hist = [[0u32; 256]; 3];
    let mut parade = vec![[0u32; 3]; W * H];
    let mut wave = vec![0u32; W * H];
    let mut vec_ = vec![0u32; VS * VS];
    let pw = W / 3;
    let mut n = 0u32;
    for (i, px) in f.rgba.chunks_exact(4).enumerate().step_by(step) {
        let x = i % fw;
        let (r, g, b) = (px[0] as usize, px[1] as usize, px[2] as usize);
        hist[0][r] += 1;
        hist[1][g] += 1;
        hist[2][b] += 1;
        let col = x * pw / fw;
        for (ch, v) in [r, g, b].into_iter().enumerate() {
            let y = (H - 1) - v * (H - 1) / 255;
            parade[y * W + ch * pw + col][ch] += 1;
        }
        let (rf, gf, bf) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        let luma = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
        let wx = x * W / fw;
        let wy = ((1.0 - luma) * (H - 1) as f32) as usize;
        wave[wy * W + wx] += 1;
        let cb = (bf - luma) / 1.8556;
        let cr = (rf - luma) / 1.5748;
        let vx = ((cb + 0.5) * (VS - 1) as f32).clamp(0.0, (VS - 1) as f32) as usize;
        let vy = ((0.5 - cr) * (VS - 1) as f32).clamp(0.0, (VS - 1) as f32) as usize;
        vec_[vy * VS + vx] += 1;
        n += 1;
    }
    // Гістограма: стовпчики трьох каналів з адитивним змішуванням.
    let mut hi = ColorImage::filled([W, H], Color32::TRANSPARENT);
    let peak = hist.iter().flat_map(|h| h[2..254].iter()).copied().max().unwrap_or(1).max(1) as f32;
    for x in 0..256 {
        for (ch, h) in hist.iter().enumerate() {
            let top = ((h[x] as f32 / peak).sqrt().min(1.0) * (H - 1) as f32) as usize;
            for y in (H - 1 - top)..H {
                let p = &mut hi.pixels_mut()[y * W + x];
                let mut c = p.to_array();
                c[ch] = 220;
                c[3] = 255;
                *p = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
            }
        }
    }
    let norm = (n as f32 / (W as f32 * 4.0)).max(4.0);
    let mut pa = ColorImage::filled([W, H], Color32::TRANSPARENT);
    for (i, c) in parade.iter().enumerate() {
        let ch = (i % W) / pw.max(1);
        let v = level(c[ch.min(2)], norm);
        if v > 0 {
            let mut rgb = [60u8, 60, 60];
            rgb[ch.min(2)] = v;
            pa.pixels_mut()[i] = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
        }
    }
    let mut wa = ColorImage::filled([W, H], Color32::TRANSPARENT);
    for (i, c) in wave.iter().enumerate() {
        let v = level(*c, norm);
        if v > 0 {
            wa.pixels_mut()[i] = Color32::from_rgb(v / 3, v, v / 2);
        }
    }
    let mut ve = ColorImage::filled([VS, VS], Color32::TRANSPARENT);
    let vnorm = (n as f32 / 400.0).max(4.0);
    for (i, c) in vec_.iter().enumerate() {
        let v = level(*c, vnorm);
        if v > 0 {
            ve.pixels_mut()[i] = Color32::from_rgb(v / 2, v, v / 2);
        }
    }
    [hi, pa, wa, ve]
}

impl Scopes {
    pub fn new() -> Scopes {
        Scopes { seq: u64::MAX, tex: None }
    }

    /// Малює чотири скопи в колонку. `seq` — номер кадру (перерахунок лише для нового).
    pub fn ui(&mut self, ui: &mut egui::Ui, frame: Option<&Frame>, seq: u64) {
        if let Some(f) = frame {
            if seq != self.seq || self.tex.is_none() {
                self.seq = seq;
                let imgs = images(f);
                match &mut self.tex {
                    Some(t) => {
                        for (t, i) in t.iter_mut().zip(imgs) {
                            t.set(i, TextureOptions::LINEAR);
                        }
                    }
                    None => {
                        let ctx = ui.ctx().clone();
                        let [a, b, c, d] = imgs;
                        self.tex = Some([
                            ctx.load_texture("scope-hist", a, TextureOptions::LINEAR),
                            ctx.load_texture("scope-parade", b, TextureOptions::LINEAR),
                            ctx.load_texture("scope-wave", c, TextureOptions::LINEAR),
                            ctx.load_texture("scope-vec", d, TextureOptions::LINEAR),
                        ]);
                    }
                }
            }
        }
        let Some(tex) = &self.tex else {
            ui.label(egui::RichText::new("Немає кадру").color(theme::TEXT_FAINT));
            return;
        };
        let w = ui.available_width();
        let h = ((ui.available_height() - 4.0 * 18.0) / 4.0).clamp(40.0, 140.0);
        let grid = Stroke::new(1.0, Color32::from_white_alpha(22));
        for (i, title) in ["Гістограма", "RGB-парейд", "Хвиля яскравості", "Вектороскоп"].iter().enumerate() {
            ui.label(egui::RichText::new(*title).small().color(theme::TEXT_DIM));
            let size = if i == 3 { Vec2::splat(h.min(w)) } else { Vec2::new(w, h) };
            let (outer, _) = ui.allocate_exact_size(Vec2::new(w, size.y), egui::Sense::hover());
            let r = Rect::from_center_size(outer.center(), size);
            let p = ui.painter_at(outer);
            p.rect_filled(outer, 4.0, Color32::from_rgb(10, 11, 14));
            if i == 3 {
                let c = r.center();
                p.circle_stroke(c, r.width() * 0.5 * 0.9, grid);
                p.circle_stroke(c, r.width() * 0.5 * 0.45, grid);
                p.line_segment([Pos2::new(r.left(), c.y), Pos2::new(r.right(), c.y)], grid);
                p.line_segment([Pos2::new(c.x, r.top()), Pos2::new(c.x, r.bottom())], grid);
                // Лінія тону шкіри (≈123° на вектороскопі).
                let a = 123f32.to_radians();
                p.line_segment([c, c + Vec2::new(-a.cos(), -a.sin()) * r.width() * 0.48], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 180, 120, 70)));
                for (rgb, lbl) in [([1.0f32, 0.0, 0.0], "R"), ([0.0, 1.0, 0.0], "G"), ([0.0, 0.0, 1.0], "B"), ([1.0, 1.0, 0.0], "Yl"), ([0.0, 1.0, 1.0], "Cy"), ([1.0, 0.0, 1.0], "Mg")] {
                    let y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                    let (cb, cr) = ((rgb[2] - y) / 1.8556, (rgb[0] - y) / 1.5748);
                    let pos = Pos2::new(r.left() + (cb + 0.5) * r.width(), r.top() + (0.5 - cr) * r.height());
                    p.rect_stroke(Rect::from_center_size(pos, Vec2::splat(7.0)), 0.0, Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Middle);
                    p.text(pos + Vec2::new(6.0, -6.0), egui::Align2::LEFT_BOTTOM, lbl, egui::FontId::proportional(8.0), Color32::from_white_alpha(90));
                }
            } else {
                for k in 1..4 {
                    let y = r.top() + r.height() * k as f32 / 4.0;
                    p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], grid);
                }
                if i == 1 {
                    for k in 1..3 {
                        let x = r.left() + r.width() * k as f32 / 3.0;
                        p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], grid);
                    }
                }
            }
            p.image(tex[i].id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
    }
}
