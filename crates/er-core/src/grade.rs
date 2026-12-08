//! Кольорокорекція кліпа: колеса (lift / gamma / gain), криві, LUT, вторинна корекція
//! (кольоровий кваліфікатор і маска-вікно).

use serde::{Deserialize, Serialize};

/// Колесо кольору: зсув відтінку (точка в колі радіуса 1) і загальна яскравість.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Wheel {
    pub x: f32,
    pub y: f32,
    /// -1..1
    pub master: f32,
}

impl Wheel {
    pub fn is_default(&self) -> bool {
        *self == Wheel::default()
    }

    /// Зсув для каналів R, G, B (-1..1): проєкція точки колеса на напрями каналів (0°, 120°, 240°).
    pub fn rgb(&self) -> [f32; 3] {
        let mut out = [0.0; 3];
        for (i, o) in out.iter_mut().enumerate() {
            let a = (i as f32) * 2.0 * std::f32::consts::PI / 3.0;
            *o = self.x * a.cos() + self.y * a.sin();
        }
        out
    }

    /// Колір відтінку в напрямку `angle` (для малювання колеса), 0..1 на канал.
    pub fn hue_color(angle: f32) -> [f32; 3] {
        let w = Wheel { x: angle.cos(), y: angle.sin(), master: 0.0 };
        let c = w.rgb();
        [0.5 + c[0] * 0.5, 0.5 + c[1] * 0.5, 0.5 + c[2] * 0.5]
    }
}

/// Криві: точки (вхід, вихід) у межах 0..1. Порожній список — без змін.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Curves {
    #[serde(default)]
    pub master: Vec<[f32; 2]>,
    #[serde(default)]
    pub r: Vec<[f32; 2]>,
    #[serde(default)]
    pub g: Vec<[f32; 2]>,
    #[serde(default)]
    pub b: Vec<[f32; 2]>,
}

impl Curves {
    pub fn is_default(&self) -> bool {
        [&self.master, &self.r, &self.g, &self.b].iter().all(|c| is_identity(c))
    }
}

pub fn is_identity(c: &[[f32; 2]]) -> bool {
    c.iter().all(|p| (p[0] - p[1]).abs() < 1e-3)
}

/// Кваліфікатор: вибір пікселів, близьких до кольору.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Qualifier {
    pub color: [u8; 3],
    /// 0.01..1: наскільки далекі кольори ще потрапляють у вибір.
    pub similarity: f32,
    /// 0..1: м'якість краю вибору.
    pub softness: f32,
}

impl Default for Qualifier {
    fn default() -> Self {
        Qualifier { color: [220, 150, 120], similarity: 0.25, softness: 0.1 }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowShape {
    #[default]
    Ellipse,
    Rect,
}

/// Маска-вікно в кадрі (координати — частки кадру).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Window {
    pub shape: WindowShape,
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    /// М'якість краю 0..1.
    pub feather: f32,
    /// Корекція поза вікном.
    #[serde(default)]
    pub invert: bool,
}

impl Default for Window {
    fn default() -> Self {
        Window { shape: WindowShape::Ellipse, cx: 0.5, cy: 0.5, w: 0.5, h: 0.6, feather: 0.3, invert: false }
    }
}

/// Вторинна корекція: діє лише там, де кваліфікатор і/або вікно.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Secondary {
    #[serde(default)]
    pub qualifier: Option<Qualifier>,
    #[serde(default)]
    pub window: Option<Window>,
    /// Зсув відтінку, градуси.
    #[serde(default)]
    pub hue: f32,
    /// Множник насиченості (1 = без змін).
    #[serde(default = "one")]
    pub saturation: f32,
    /// Яскравість -1..1.
    #[serde(default)]
    pub brightness: f32,
    /// Показувати маску замість кадру (для налаштування).
    #[serde(default)]
    pub show_mask: bool,
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Grade {
    #[serde(default)]
    pub lift: Wheel,
    #[serde(default)]
    pub gamma: Wheel,
    #[serde(default)]
    pub gain: Wheel,
    /// Множник насиченості (1 = без змін).
    #[serde(default = "one")]
    pub saturation: f32,
    #[serde(default)]
    pub curves: Curves,
    /// Шлях до .cube LUT.
    #[serde(default)]
    pub lut: Option<String>,
    #[serde(default)]
    pub secondary: Option<Secondary>,
}

impl Default for Grade {
    fn default() -> Self {
        Grade { lift: Wheel::default(), gamma: Wheel::default(), gain: Wheel::default(), saturation: 1.0, curves: Curves::default(), lut: None, secondary: None }
    }
}

impl Grade {
    pub fn is_default(&self) -> bool {
        *self == Grade::default()
    }

    pub fn wheels_default(&self) -> bool {
        self.lift.is_default() && self.gamma.is_default() && self.gain.is_default()
    }

    /// Обмежує всі значення допустимими межами.
    pub fn clamped(&self) -> Grade {
        let w = |w: Wheel| {
            let r = (w.x * w.x + w.y * w.y).sqrt();
            let k = if r > 1.0 { 1.0 / r } else { 1.0 };
            Wheel { x: w.x * k, y: w.y * k, master: w.master.clamp(-1.0, 1.0) }
        };
        let c = |v: &Vec<[f32; 2]>| {
            let mut v: Vec<[f32; 2]> = v.iter().filter(|p| p[0].is_finite() && p[1].is_finite()).map(|p| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)]).collect();
            v.sort_by(|a, b| a[0].total_cmp(&b[0]));
            v.dedup_by(|b, a| (a[0] - b[0]).abs() < 1e-3);
            v
        };
        let mut g = self.clone();
        g.lift = w(g.lift);
        g.gamma = w(g.gamma);
        g.gain = w(g.gain);
        g.saturation = g.saturation.clamp(0.0, 3.0);
        g.curves = Curves { master: c(&g.curves.master), r: c(&g.curves.r), g: c(&g.curves.g), b: c(&g.curves.b) };
        if let Some(s) = &mut g.secondary {
            s.hue = s.hue.clamp(-180.0, 180.0);
            s.saturation = s.saturation.clamp(0.0, 3.0);
            s.brightness = s.brightness.clamp(-1.0, 1.0);
            if let Some(q) = &mut s.qualifier {
                q.similarity = q.similarity.clamp(0.01, 1.0);
                q.softness = q.softness.clamp(0.0, 1.0);
            }
            if let Some(wn) = &mut s.window {
                wn.cx = wn.cx.clamp(-0.5, 1.5);
                wn.cy = wn.cy.clamp(-0.5, 1.5);
                wn.w = wn.w.clamp(0.01, 3.0);
                wn.h = wn.h.clamp(0.01, 3.0);
                wn.feather = wn.feather.clamp(0.0, 1.0);
            }
        }
        g
    }

    /// Параметри каналу для формули lift/gamma/gain: (множник, підйом, показник степеня).
    pub fn channel(&self, i: usize) -> (f64, f64, f64) {
        let (l, g, k) = (self.lift.rgb()[i] as f64, self.gamma.rgb()[i] as f64, self.gain.rgb()[i] as f64);
        let gain = (1.0 + self.gain.master as f64 + 0.35 * k).max(0.0);
        let lift = 0.25 * self.lift.master as f64 + 0.12 * l;
        let exp = 2f64.powf(-(self.gamma.master as f64 + 0.4 * g));
        (gain, lift, exp)
    }

    /// Значення каналу після коліс (0..1 → 0..1), як у рендері.
    pub fn apply_wheels(&self, i: usize, v: f64) -> f64 {
        let (gain, lift, exp) = self.channel(i);
        (v * gain + lift * (1.0 - v)).clamp(0.0, 1.0).powf(exp)
    }
}

/// Готові «образи».
pub fn grade_preset(name: &str) -> Option<Grade> {
    let mut g = Grade::default();
    match name {
        // Холодні тіні, теплі світла.
        "teal_orange" => {
            g.lift = Wheel { x: -0.25, y: -0.45, master: 0.0 };
            g.gain = Wheel { x: 0.35, y: 0.15, master: 0.05 };
            g.saturation = 1.15;
            g.curves.master = vec![[0.0, 0.0], [0.25, 0.2], [0.75, 0.8], [1.0, 1.0]];
        }
        // Вицвіла плівка: підняті тіні, приглушені світла.
        "film" => {
            g.curves.master = vec![[0.0, 0.08], [0.5, 0.5], [1.0, 0.92]];
            g.gain = Wheel { x: 0.15, y: 0.1, master: 0.0 };
            g.saturation = 0.85;
        }
        // Контрастний холодний.
        "cold" => {
            g.gain = Wheel { x: -0.3, y: -0.35, master: 0.0 };
            g.gamma = Wheel { x: -0.15, y: -0.2, master: 0.0 };
            g.curves.master = vec![[0.0, 0.0], [0.25, 0.2], [0.75, 0.82], [1.0, 1.0]];
        }
        // Теплий захід.
        "warm" => {
            g.gamma = Wheel { x: 0.3, y: 0.2, master: 0.05 };
            g.gain = Wheel { x: 0.25, y: 0.25, master: 0.0 };
            g.saturation = 1.1;
        }
        // Чорно-білий з контрастом.
        "noir" => {
            g.saturation = 0.0;
            g.curves.master = vec![[0.0, 0.0], [0.3, 0.22], [0.7, 0.8], [1.0, 1.0]];
        }
        _ => return None,
    }
    Some(g)
}

pub const GRADE_PRESETS: [(&str, &str); 5] = [("teal_orange", "Бірюза й помаранч"), ("film", "Плівка"), ("cold", "Холодний"), ("warm", "Теплий"), ("noir", "Нуар")];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheels() {
        let g = Grade::default();
        assert_eq!(g.apply_wheels(0, 0.5), 0.5);
        let red = Wheel { x: 1.0, y: 0.0, master: 0.0 }.rgb();
        assert!(red[0] > 0.99 && red[1] < 0.0 && red[2] < 0.0);
        let mut g = Grade::default();
        g.gain.master = 0.5;
        assert!(g.apply_wheels(1, 0.5) > 0.7);
    }
}
