//! Ключові кадри, трансформація і крива швидкості кліпа.
//!
//! Час ключа — локальний час кліпа на таймлайні (0 = початок кліпа). Коли змінюється
//! голова кліпа (обрізання, розрізання), ключі зсуваються разом з ним, тож анімація
//! лишається прив'язаною до того самого моменту на таймлайні.
//!
//! Крива швидкості задається в нормованій позиції 0..1 по тривалості кліпа. Поле
//! `Clip::speed` тоді дорівнює середній швидкості кривої, тому `source_len()` лишається
//! правильним і всі старі розрахунки працюють без змін.

use crate::model::Clip;
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Параметр, який можна анімувати.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Param {
    /// Зсув по горизонталі, частка ширини кадру (0 = центр, 0.5 = на пів кадру вправо).
    X,
    /// Зсув по вертикалі, частка висоти кадру (додатний — вниз).
    Y,
    /// Масштаб (1 = без змін).
    Scale,
    /// Поворот у градусах (за годинниковою стрілкою).
    Rotation,
    /// Непрозорість 0..1.
    Opacity,
    /// Гучність 0..4.
    Volume,
}

impl Param {
    pub const ALL: [Param; 6] = [Param::X, Param::Y, Param::Scale, Param::Rotation, Param::Opacity, Param::Volume];

    pub fn label(self) -> &'static str {
        match self {
            Param::X => "Позиція X",
            Param::Y => "Позиція Y",
            Param::Scale => "Масштаб",
            Param::Rotation => "Поворот",
            Param::Opacity => "Непрозорість",
            Param::Volume => "Гучність",
        }
    }

    pub fn range(self) -> (f32, f32) {
        match self {
            Param::X | Param::Y => (-1.5, 1.5),
            Param::Scale => (0.05, 5.0),
            Param::Rotation => (-720.0, 720.0),
            Param::Opacity => (0.0, 1.0),
            Param::Volume => (0.0, 4.0),
        }
    }

    pub fn clamp_value(self, v: f32) -> f32 {
        let (a, b) = self.range();
        v.clamp(a, b)
    }
}

/// Як значення переходить від цього ключа до наступного.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Ease {
    #[default]
    Linear,
    /// Плавний розгін і гальмування.
    Smooth,
    /// Значення тримається до наступного ключа (стрибок).
    Hold,
}

impl Ease {
    pub fn apply(self, u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        match self {
            Ease::Linear => u,
            Ease::Smooth => u * u * (3.0 - 2.0 * u),
            Ease::Hold => 0.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Ease::Linear => "Лінійно",
            Ease::Smooth => "Плавно",
            Ease::Hold => "Стрибком",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Key {
    /// Локальний час у кліпі.
    pub at: Time,
    pub value: f32,
    #[serde(default)]
    pub ease: Ease,
}

/// Анімації кліпа: для кожного параметра — відсортований список ключів.
pub type Keyframes = BTreeMap<Param, Vec<Key>>;

/// Статична трансформація (коли в параметра немає ключів).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Transform {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub rotation: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Transform { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0 }
    }
}

impl Transform {
    pub fn is_default(&self) -> bool {
        *self == Transform::default()
    }
}

/// Точка кривої швидкості: позиція 0..1 у кліпі і швидкість.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpeedPoint {
    pub pos: f32,
    pub speed: f32,
}

/// Значення ключів у момент `t` (локальний час).
pub fn eval_keys(keys: &[Key], t: Time) -> Option<f32> {
    let first = keys.first()?;
    if t <= first.at {
        return Some(first.value);
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t < b.at {
            let u = (t - a.at).secs() / (b.at - a.at).secs().max(1e-9);
            return Some(a.value + (b.value - a.value) * a.ease.apply(u) as f32);
        }
    }
    Some(keys.last().unwrap().value)
}

/// Перехід ключа, що діє в момент `t` (для нового ключа між існуючими).
pub fn eval_ease(keys: &[Key], t: Time) -> Option<Ease> {
    keys.iter().rev().find(|k| k.at <= t).or(keys.first()).map(|k| k.ease)
}

/// Вставляє ключ або замінює існуючий у межах 1 мс.
pub fn upsert_key(keys: &mut Vec<Key>, k: Key) {
    let eps = crate::time::TICKS_PER_SEC / 1000;
    if let Some(e) = keys.iter_mut().find(|e| (e.at - k.at).0.abs() <= eps) {
        *e = k;
    } else {
        keys.push(k);
        keys.sort_by_key(|k| k.at);
    }
}

/// Площа під кривою швидкості на [0, p] (p може виходити за 0..1: швидкість країв подовжується).
pub fn curve_integral(curve: &[SpeedPoint], p: f64) -> f64 {
    let Some(first) = curve.first() else { return p };
    if p <= 0.0 {
        return p * first.speed as f64;
    }
    let mut acc = 0.0;
    for w in curve.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (pa, pb) = (a.pos as f64, b.pos as f64);
        if p <= pa {
            break;
        }
        let end = p.min(pb);
        let vb = speed_at(curve, end);
        acc += (end - pa) * (a.speed as f64 + vb) / 2.0;
        if p <= pb {
            return acc;
        }
    }
    let last = curve.last().unwrap();
    acc + (p - last.pos as f64).max(0.0) * last.speed as f64
}

/// Швидкість кривої в позиції `p`.
pub fn speed_at(curve: &[SpeedPoint], p: f64) -> f64 {
    let Some(first) = curve.first() else { return 1.0 };
    if p <= first.pos as f64 {
        return first.speed as f64;
    }
    for w in curve.windows(2) {
        let (a, b) = (w[0], w[1]);
        if p <= b.pos as f64 {
            let u = (p - a.pos as f64) / (b.pos as f64 - a.pos as f64).max(1e-9);
            return a.speed as f64 + (b.speed as f64 - a.speed as f64) * u;
        }
    }
    curve.last().unwrap().speed as f64
}

/// Нормалізує криву: сортування, межі 0 і 1, швидкості 0.1..10.
pub fn normalize_curve(points: &[SpeedPoint]) -> Vec<SpeedPoint> {
    let mut c: Vec<SpeedPoint> = points
        .iter()
        .filter(|p| p.pos.is_finite() && p.speed.is_finite())
        .map(|p| SpeedPoint { pos: p.pos.clamp(0.0, 1.0), speed: p.speed.clamp(0.1, 10.0) })
        .collect();
    c.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    c.dedup_by(|b, a| (a.pos - b.pos).abs() < 1e-4);
    if c.is_empty() {
        return c;
    }
    if c[0].pos > 0.0 {
        let s = c[0].speed;
        c.insert(0, SpeedPoint { pos: 0.0, speed: s });
    }
    if c.last().unwrap().pos < 1.0 {
        let s = c.last().unwrap().speed;
        c.push(SpeedPoint { pos: 1.0, speed: s });
    }
    c
}

/// Частина кривої між позиціями `p0`..`p1` (можуть виходити за 0..1), перенормована в 0..1.
pub fn restrict_curve(curve: &[SpeedPoint], p0: f64, p1: f64) -> Vec<SpeedPoint> {
    if curve.is_empty() || p1 <= p0 {
        return curve.to_vec();
    }
    let span = p1 - p0;
    let mut out = vec![SpeedPoint { pos: 0.0, speed: speed_at(curve, p0) as f32 }];
    for pt in curve {
        let p = pt.pos as f64;
        if p > p0 && p < p1 {
            out.push(SpeedPoint { pos: ((p - p0) / span) as f32, speed: pt.speed });
        }
    }
    out.push(SpeedPoint { pos: 1.0, speed: speed_at(curve, p1) as f32 });
    normalize_curve(&out)
}

/// Готові криві швидкості.
pub fn speed_preset(name: &str) -> Option<Vec<SpeedPoint>> {
    let pts: &[(f32, f32)] = match name {
        // Швидко — повільно в середині — швидко.
        "hero" => &[(0.0, 2.0), (0.35, 2.0), (0.5, 0.3), (0.65, 2.0), (1.0, 2.0)],
        // Повільно — швидко в середині — повільно.
        "montage" => &[(0.0, 0.6), (0.3, 0.6), (0.5, 3.0), (0.7, 0.6), (1.0, 0.6)],
        // Сповільнення до кінця.
        "slow_down" => &[(0.0, 2.0), (1.0, 0.3)],
        // Розгін до кінця.
        "speed_up" => &[(0.0, 0.3), (1.0, 2.5)],
        // Різке сповільнення посередині.
        "bullet" => &[(0.0, 1.5), (0.4, 1.5), (0.45, 0.15), (0.7, 0.15), (0.75, 1.5), (1.0, 1.5)],
        _ => return None,
    };
    Some(pts.iter().map(|&(pos, speed)| SpeedPoint { pos, speed }).collect())
}

pub const SPEED_PRESETS: [(&str, &str); 5] =
    [("hero", "Герой"), ("montage", "Монтаж"), ("bullet", "Куля"), ("slow_down", "Сповільнення"), ("speed_up", "Розгін")];

impl Clip {
    /// Значення параметра в локальний момент `t` (ключі або статичне значення).
    pub fn value_at(&self, param: Param, t: Time) -> f32 {
        if let Some(v) = self.keys.get(&param).and_then(|k| eval_keys(k, t)) {
            return v;
        }
        self.static_value(param)
    }

    pub fn static_value(&self, param: Param) -> f32 {
        match param {
            Param::X => self.transform.x,
            Param::Y => self.transform.y,
            Param::Scale => self.transform.scale,
            Param::Rotation => self.transform.rotation,
            Param::Opacity => self.opacity,
            Param::Volume => self.volume,
        }
    }

    pub fn set_static(&mut self, param: Param, v: f32) {
        let v = param.clamp_value(v);
        match param {
            Param::X => self.transform.x = v,
            Param::Y => self.transform.y = v,
            Param::Scale => self.transform.scale = v,
            Param::Rotation => self.transform.rotation = v,
            Param::Opacity => self.opacity = v,
            Param::Volume => self.volume = v,
        }
    }

    pub fn is_animated(&self, param: Param) -> bool {
        self.keys.get(&param).is_some_and(|k| !k.is_empty())
    }

    /// Чи потрібна трансформація при рендері (зсув, масштаб, поворот).
    pub fn has_transform(&self) -> bool {
        !self.transform.is_default() || [Param::X, Param::Y, Param::Scale, Param::Rotation].iter().any(|p| self.is_animated(*p))
    }

    /// Скільки джерела пройдено від початку кліпа до локального моменту `t`.
    pub fn src_at(&self, t: Time) -> Time {
        if self.speed_curve.is_empty() || self.duration <= Time::ZERO {
            return t.scale(self.speed);
        }
        let d = self.duration.secs();
        Time::from_secs(d * curve_integral(&self.speed_curve, t.secs() / d))
    }

    /// Нові межі: зсув голови на `head` (локальний час, може бути від'ємним) і нова тривалість.
    /// Джерело, ключі й крива швидкості перераховуються.
    pub fn reshape(&mut self, head: Time, new_dur: Time) -> Result<(), String> {
        if new_dur <= Time::ZERO {
            return Err("кліп став би порожнім".into());
        }
        let shift = self.src_at(head);
        if let crate::model::ClipKind::Media { source_in, .. } = &mut self.kind {
            let ns = *source_in + shift;
            if ns < Time::ZERO {
                return Err("не можна розтягнути кліп раніше за початок медіа".into());
            }
            *source_in = ns;
        }
        if !self.speed_curve.is_empty() {
            let d = self.duration.secs().max(1e-9);
            self.speed_curve = restrict_curve(&self.speed_curve, head.secs() / d, (head + new_dur).secs() / d);
            self.speed = curve_integral(&self.speed_curve, 1.0);
        }
        if head != Time::ZERO {
            for keys in self.keys.values_mut() {
                for k in keys.iter_mut() {
                    k.at = k.at - head;
                }
            }
        }
        self.start = self.start + head;
        self.duration = new_dur;
        Ok(())
    }

    /// Масштабує час ключів (при зміні швидкості чи розтягуванні).
    pub fn scale_keys(&mut self, k: f64) {
        for keys in self.keys.values_mut() {
            for key in keys.iter_mut() {
                key.at = key.at.scale(k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_math() {
        let c = normalize_curve(&[SpeedPoint { pos: 0.0, speed: 1.0 }, SpeedPoint { pos: 1.0, speed: 3.0 }]);
        assert!((curve_integral(&c, 1.0) - 2.0).abs() < 1e-9);
        assert!((curve_integral(&c, 0.5) - 0.75).abs() < 1e-9);
        let r = restrict_curve(&c, 0.5, 1.0);
        assert!((r[0].speed - 2.0).abs() < 1e-6 && (r[1].speed - 3.0).abs() < 1e-6);
        // За межами — швидкість країв.
        assert!((curve_integral(&c, 1.5) - 3.5).abs() < 1e-9);
        assert!((curve_integral(&c, -0.5) + 0.5).abs() < 1e-9);
    }

    #[test]
    fn key_eval() {
        let keys = vec![
            Key { at: Time::from_secs(1.0), value: 0.0, ease: Ease::Linear },
            Key { at: Time::from_secs(3.0), value: 1.0, ease: Ease::Hold },
            Key { at: Time::from_secs(4.0), value: 5.0, ease: Ease::Linear },
        ];
        assert_eq!(eval_keys(&keys, Time::ZERO), Some(0.0));
        assert_eq!(eval_keys(&keys, Time::from_secs(2.0)), Some(0.5));
        assert_eq!(eval_keys(&keys, Time::from_secs(3.5)), Some(1.0));
        assert_eq!(eval_keys(&keys, Time::from_secs(9.0)), Some(5.0));
    }
}
