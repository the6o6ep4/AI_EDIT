//! Звук: ефекти кліпа (EQ, компресор, шумозаглушення), мікшер доріжок, майстер.

use serde::{Deserialize, Serialize};

/// Трисмуговий еквалайзер (дБ) з фільтром низьких частот.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Eq {
    pub low_db: f32,
    pub mid_db: f32,
    pub mid_hz: f32,
    pub high_db: f32,
    /// Зрізати гул нижче 80 Гц.
    #[serde(default)]
    pub low_cut: bool,
}

impl Default for Eq {
    fn default() -> Self {
        Eq { low_db: 0.0, mid_db: 0.0, mid_hz: 1500.0, high_db: 0.0, low_cut: false }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Compressor {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_db: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Compressor { threshold_db: -20.0, ratio: 3.0, attack_ms: 15.0, release_ms: 200.0, makeup_db: 3.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AudioFx {
    #[serde(default)]
    pub eq: Option<Eq>,
    #[serde(default)]
    pub compressor: Option<Compressor>,
    /// Шумозаглушення 0..1.
    #[serde(default)]
    pub denoise: Option<f32>,
}

impl AudioFx {
    pub fn is_default(&self) -> bool {
        *self == AudioFx::default()
    }

    pub fn clamped(&self) -> AudioFx {
        let mut f = *self;
        if let Some(e) = &mut f.eq {
            e.low_db = e.low_db.clamp(-24.0, 24.0);
            e.mid_db = e.mid_db.clamp(-24.0, 24.0);
            e.high_db = e.high_db.clamp(-24.0, 24.0);
            e.mid_hz = e.mid_hz.clamp(200.0, 8000.0);
        }
        if let Some(c) = &mut f.compressor {
            c.threshold_db = c.threshold_db.clamp(-60.0, 0.0);
            c.ratio = c.ratio.clamp(1.0, 20.0);
            c.attack_ms = c.attack_ms.clamp(0.1, 1000.0);
            c.release_ms = c.release_ms.clamp(10.0, 5000.0);
            c.makeup_db = c.makeup_db.clamp(0.0, 24.0);
        }
        if let Some(d) = &mut f.denoise {
            *d = d.clamp(0.0, 1.0);
        }
        f
    }
}

/// Майстер-шина: обмежувач і нормалізація гучності при експорті.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct MasterAudio {
    /// Обмежувач піків на виході (-1 dBFS).
    pub limiter: bool,
    /// Ціль гучності в LUFS при експорті (YouTube/соцмережі: -14, подкаст: -16).
    pub loudness_lufs: Option<f32>,
}

impl Default for MasterAudio {
    fn default() -> Self {
        MasterAudio { limiter: true, loudness_lufs: None }
    }
}

impl MasterAudio {
    pub fn is_default(&self) -> bool {
        *self == MasterAudio::default()
    }
}

pub fn db_to_lin(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}
