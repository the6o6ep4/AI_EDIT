//! Час на таймлайні як ціле число тиків.
//!
//! 1 секунда = 705_600_000 тиків ("flicks"). Це число ділиться без остачі на
//! всі поширені частоти кадрів (23.976, 24, 25, 29.97, 30, 50, 60, 120) та
//! частоти дискретизації аудіо (44.1k, 48k), тож не буде похибок плаваючої коми.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::ops::{Add, Sub};

pub const TICKS_PER_SEC: i64 = 705_600_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Time(pub i64);

impl Time {
    pub const ZERO: Time = Time(0);

    pub fn from_secs(s: f64) -> Time {
        Time((s * TICKS_PER_SEC as f64).round() as i64)
    }

    pub fn secs(self) -> f64 {
        self.0 as f64 / TICKS_PER_SEC as f64
    }

    /// Округлює до найближчого кадру при заданій частоті кадрів.
    pub fn snap_to_frame(self, fps_num: u32, fps_den: u32) -> Time {
        let frame = TICKS_PER_SEC as i128 * fps_den as i128 / fps_num as i128;
        let n = (self.0 as i128 + frame / 2).div_euclid(frame);
        Time((n * frame) as i64)
    }

    pub fn scale(self, k: f64) -> Time {
        Time((self.0 as f64 * k).round() as i64)
    }

    pub fn max(self, o: Time) -> Time {
        if self >= o { self } else { o }
    }

    pub fn min(self, o: Time) -> Time {
        if self <= o { self } else { o }
    }
}

impl Add for Time {
    type Output = Time;
    fn add(self, o: Time) -> Time {
        Time(self.0 + o.0)
    }
}

impl Sub for Time {
    type Output = Time;
    fn sub(self, o: Time) -> Time {
        Time(self.0 - o.0)
    }
}

impl fmt::Display for Time {
    /// Формат `хв:сс.д` (наприклад, `1:04.2`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total = self.secs().max(0.0);
        let m = (total / 60.0).floor() as i64;
        let s = total - m as f64 * 60.0;
        write!(f, "{}:{:04.1}", m, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_snap() {
        let t = Time::from_secs(1.5);
        assert_eq!(t.secs(), 1.5);
        // 29.97 fps
        let snapped = Time::from_secs(1.01).snap_to_frame(30000, 1001);
        let frame = 1001.0 / 30000.0;
        let frames = snapped.secs() / frame;
        assert!((frames - frames.round()).abs() < 1e-9);
        assert_eq!(format!("{}", Time::from_secs(64.2)), "1:04.2");
    }
}
