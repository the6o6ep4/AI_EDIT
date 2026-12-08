//! Модель проєкту: медіа, доріжки, кліпи. Серіалізується в JSON (`*.erproj`).

use crate::audio::{AudioFx, MasterAudio};
use crate::compose::{BgRemove, BlendMode, ChromaKey, FrameInterp, Stabilize, TextAlign, TextAnim};
use crate::grade::Grade;
use crate::keys::{Keyframes, SpeedPoint, Transform};
use crate::time::Time;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { width: 1920, height: 1080, fps_num: 30, fps_den: 1 }
    }
}

impl Settings {
    pub fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den as f64
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    pub start: Time,
    pub end: Time,
    /// Опис сцени від моделі (хто в кадрі, що відбувається, якість).
    pub description: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Word {
    pub start: Time,
    pub end: Time,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MediaAnalysis {
    pub scenes: Vec<Scene>,
    /// Транскрипт сегментами (фрази).
    pub transcript: Vec<Word>,
    /// Пословний транскрипт (для монтажу за текстом і вирізання паразитів).
    #[serde(default)]
    pub words: Vec<Word>,
    pub silences: Vec<(Time, Time)>,
    pub beats: Vec<Time>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MediaAsset {
    pub id: String,
    pub path: String,
    pub name: String,
    pub duration: Time,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub analysis: MediaAnalysis,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Text,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum EditOrigin {
    #[default]
    User,
    Agent { run: u32 },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    Dissolve,
    FadeBlack,
    SlideLeft,
    SlideRight,
    Zoom,
    Wipe,
    Blur,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: Time,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    Color { exposure: f32, contrast: f32, saturation: f32, temperature: f32 },
    Blur { radius: f32 },
    Sharpen { amount: f32 },
    Vignette { amount: f32 },
    Zoom { from: f32, to: f32 },
    BlackAndWhite,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    /// Вписати весь кадр (з полями).
    #[default]
    Fit,
    /// Заповнити кадр (з обрізанням країв) — напр. 16:9 у 9:16.
    Fill,
}

/// Кадрування: вписування, масштаб і зсув зображення в кадрі.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Framing {
    pub mode: FitMode,
    /// 1.0 = без масштабування.
    pub zoom: f32,
    /// Зсув -1..1 по горизонталі та вертикалі (0 = центр).
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for Framing {
    fn default() -> Self {
        Framing { mode: FitMode::Fit, zoom: 1.0, pan_x: 0.0, pan_y: 0.0 }
    }
}

impl Framing {
    pub fn is_default(&self) -> bool {
        *self == Framing::default()
    }

    /// Заповнити кадр `out_w`x`out_h` джерелом `src_w`x`src_h` так, щоб точка (cx, cy)
    /// (частки кадру джерела) опинилась якомога ближче до центру.
    pub fn focus(src: (u32, u32), out: (u32, u32), cx: f32, cy: f32, zoom: f32) -> Framing {
        let (sw, sh) = (src.0.max(1) as f32, src.1.max(1) as f32);
        let (w, h) = (out.0.max(1) as f32, out.1.max(1) as f32);
        let z = zoom.max(1.0);
        let k = (w / sw).max(h / sh) * z;
        let (iw, ih) = (sw * k, sh * k);
        let pan = |c: f32, i: f32, o: f32| if i - o > 1.0 { ((c * i - o / 2.0) / (i - o)).clamp(0.0, 1.0) * 2.0 - 1.0 } else { 0.0 };
        Framing { mode: FitMode::Fill, zoom: z, pan_x: pan(cx, iw, w), pan_y: pan(cy, ih, h) }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub color: [u8; 4],
    pub outline: bool,
    pub background: bool,
    /// Вертикальна позиція 0.0 (верх) .. 1.0 (низ).
    pub y: f32,
    pub highlight_words: bool,
    #[serde(default)]
    pub align: TextAlign,
    /// Відступ від краю (для лівого/правого вирівнювання), частка ширини.
    #[serde(default = "margin")]
    pub margin: f32,
    #[serde(default)]
    pub anim: TextAnim,
}

fn margin() -> f32 {
    0.06
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle { size: 48.0, color: [255, 255, 255, 255], outline: true, background: false, y: 0.85, highlight_words: false, align: TextAlign::Center, margin: 0.06, anim: TextAnim::None }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClipKind {
    Media { asset: String, source_in: Time },
    Text { text: String, style: TextStyle },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Clip {
    pub id: String,
    pub kind: ClipKind,
    /// Початок на таймлайні.
    pub start: Time,
    /// Тривалість на таймлайні (з урахуванням швидкості).
    pub duration: Time,
    pub speed: f64,
    pub volume: f32,
    pub opacity: f32,
    #[serde(default)]
    pub effects: Vec<Effect>,
    pub transition_in: Option<Transition>,
    #[serde(default)]
    pub origin: EditOrigin,
    #[serde(default)]
    pub locked: bool,
    /// Плавна поява/згасання звуку.
    #[serde(default)]
    pub fade_in: Time,
    #[serde(default)]
    pub fade_out: Time,
    #[serde(default)]
    pub framing: Framing,
    /// Зсув, масштаб і поворот поверх кадрування.
    #[serde(default, skip_serializing_if = "Transform::is_default")]
    pub transform: Transform,
    /// Ключові кадри параметрів.
    #[serde(default, skip_serializing_if = "Keyframes::is_empty")]
    pub keys: Keyframes,
    /// Крива швидкості (порожня — стала швидкість `speed`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speed_curve: Vec<SpeedPoint>,
    /// Кольорокорекція.
    #[serde(default, skip_serializing_if = "Grade::is_default")]
    pub grade: Grade,
    /// Звукові ефекти кліпа.
    #[serde(default, skip_serializing_if = "AudioFx::is_default")]
    pub audio_fx: AudioFx,
    /// Хромакей.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chroma: Option<ChromaKey>,
    /// Стабілізація.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stabilize: Option<Stabilize>,
    /// Проміжні кадри при сповільненні (оптичний потік / змішування).
    #[serde(default, skip_serializing_if = "FrameInterp::is_none")]
    pub interp: FrameInterp,
    /// Вирізання нерухомого фону.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg_remove: Option<BgRemove>,
}

impl Clip {
    pub fn end(&self) -> Time {
        self.start + self.duration
    }

    /// Скільки секунд джерела займає кліп.
    pub fn source_len(&self) -> Time {
        self.duration.scale(self.speed)
    }

    pub fn source_in(&self) -> Option<Time> {
        match &self.kind {
            ClipKind::Media { source_in, .. } => Some(*source_in),
            ClipKind::Text { .. } => None,
        }
    }

    pub fn asset(&self) -> Option<&str> {
        match &self.kind {
            ClipKind::Media { asset, .. } => Some(asset),
            ClipKind::Text { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: String,
    pub kind: TrackKind,
    pub name: String,
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub hidden: bool,
    /// Заблокована доріжка: ні ти, ні агент не змінюєте її кліпи.
    #[serde(default)]
    pub locked: bool,
    /// Мікшер: гучність доріжки (1 = 0 дБ), панорама -1..1, соло.
    #[serde(default = "one")]
    pub volume: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default)]
    pub solo: bool,
    /// Автоприглушення (дакінг): доріжка тихшає, коли звучать інші (голос). 0..1 — сила.
    #[serde(default)]
    pub duck: Option<f32>,
    /// Режим накладання відеодоріжки на нижні.
    #[serde(default)]
    pub blend: BlendMode,
}

fn one() -> f32 {
    1.0
}

impl Track {
    pub fn new(id: String, kind: TrackKind, name: String) -> Track {
        Track { id, kind, name, clips: vec![], muted: false, hidden: false, locked: false, volume: 1.0, pan: 0.0, solo: false, duck: None, blend: BlendMode::Normal }
    }
}

impl Track {
    pub fn end(&self) -> Time {
        self.clips.iter().map(|c| c.end()).max().unwrap_or(Time::ZERO)
    }

    pub fn sort(&mut self) {
        self.clips.sort_by_key(|c| c.start);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Marker {
    pub id: String,
    pub at: Time,
    pub label: String,
    pub origin: EditOrigin,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub name: String,
    pub settings: Settings,
    pub media: Vec<MediaAsset>,
    pub tracks: Vec<Track>,
    pub markers: Vec<Marker>,
    next_id: u64,
    #[serde(default, skip_serializing_if = "MasterAudio::is_default")]
    pub master: MasterAudio,
}

impl Default for Project {
    fn default() -> Self {
        Project::new("Новий проєкт")
    }
}

impl Project {
    /// Новий проєкт з однією відео-, однією аудіо- і однією текстовою доріжкою.
    pub fn new(name: &str) -> Project {
        let mut p = Project {
            name: name.to_string(),
            settings: Settings::default(),
            media: vec![],
            tracks: vec![],
            markers: vec![],
            next_id: 1,
            master: MasterAudio::default(),
        };
        for (kind, name) in [(TrackKind::Video, "Відео 1"), (TrackKind::Audio, "Аудіо 1"), (TrackKind::Text, "Текст 1")] {
            let id = p.new_id("t");
            p.tracks.push(Track::new(id, kind, name.into()));
        }
        p
    }

    /// Короткі ID (`c12`, `t3`, `m4`), зручні для людини та агента.
    pub fn new_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}{}", self.next_id);
        self.next_id += 1;
        id
    }

    pub fn duration(&self) -> Time {
        self.tracks.iter().map(|t| t.end()).max().unwrap_or(Time::ZERO)
    }

    pub fn asset(&self, id: &str) -> Option<&MediaAsset> {
        self.media.iter().find(|m| m.id == id)
    }

    pub fn asset_mut(&mut self, id: &str) -> Option<&mut MediaAsset> {
        self.media.iter_mut().find(|m| m.id == id)
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: &str) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    /// Повертає (індекс доріжки, індекс кліпа).
    pub fn find_clip(&self, id: &str) -> Option<(usize, usize)> {
        for (ti, t) in self.tracks.iter().enumerate() {
            if let Some(ci) = t.clips.iter().position(|c| c.id == id) {
                return Some((ti, ci));
            }
        }
        None
    }

    pub fn clip(&self, id: &str) -> Option<&Clip> {
        self.find_clip(id).map(|(t, c)| &self.tracks[t].clips[c])
    }

    pub fn clip_mut(&mut self, id: &str) -> Option<&mut Clip> {
        self.find_clip(id).map(move |(t, c)| &mut self.tracks[t].clips[c])
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(s: &str) -> serde_json::Result<Project> {
        serde_json::from_str(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_focus() {
        // 16:9 → 9:16, об'єкт праворуч на 3/4 ширини.
        let f = Framing::focus((1920, 1080), (1080, 1920), 0.75, 0.5, 1.0);
        assert_eq!(f.mode, FitMode::Fill);
        assert!((f.pan_x - 0.731).abs() < 0.01, "{}", f.pan_x);
        assert_eq!(f.pan_y, 0.0);
        assert_eq!(Framing::focus((1920, 1080), (1080, 1920), 1.0, 0.5, 1.0).pan_x, 1.0);
    }
}
