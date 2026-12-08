//! Композитинг: хромакей, режими накладання доріжок, стабілізація, анімація тексту.

use crate::time::Time;
use serde::{Deserialize, Serialize};

/// Хромакей: прибрати фон кольору (зелений/синій екран).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChromaKey {
    pub color: [u8; 3],
    /// 0.01..1: наскільки далекі від ключового кольори теж прибираються.
    pub similarity: f32,
    /// 0..1: м'якість краю.
    pub blend: f32,
    /// Прибрати зелений/синій відсвіт на краях об'єкта.
    #[serde(default = "yes")]
    pub despill: bool,
}

fn yes() -> bool {
    true
}

impl Default for ChromaKey {
    fn default() -> Self {
        ChromaKey { color: [0, 177, 64], similarity: 0.18, blend: 0.06, despill: true }
    }
}

impl ChromaKey {
    pub fn clamped(&self) -> ChromaKey {
        ChromaKey { similarity: self.similarity.clamp(0.01, 1.0), blend: self.blend.clamp(0.0, 1.0), ..*self }
    }

    /// Зелений чи синій ключ (для despill).
    pub fn is_blue(&self) -> bool {
        self.color[2] > self.color[1]
    }
}

/// Режим накладання доріжки на нижні шари.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    Add,
    Lighten,
    Darken,
    Difference,
}

impl BlendMode {
    pub const ALL: [BlendMode; 9] =
        [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay, BlendMode::SoftLight, BlendMode::Add, BlendMode::Lighten, BlendMode::Darken, BlendMode::Difference];

    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Звичайний",
            BlendMode::Multiply => "Множення",
            BlendMode::Screen => "Екран",
            BlendMode::Overlay => "Перекриття",
            BlendMode::SoftLight => "М'яке світло",
            BlendMode::Add => "Додавання",
            BlendMode::Lighten => "Світліше",
            BlendMode::Darken => "Темніше",
            BlendMode::Difference => "Різниця",
        }
    }

    /// Назва режиму фільтра ffmpeg `blend`.
    pub fn ffmpeg(self) -> &'static str {
        match self {
            BlendMode::Normal => "normal",
            BlendMode::Multiply => "multiply",
            BlendMode::Screen => "screen",
            BlendMode::Overlay => "overlay",
            BlendMode::SoftLight => "softlight",
            BlendMode::Add => "addition",
            BlendMode::Lighten => "lighten",
            BlendMode::Darken => "darken",
            BlendMode::Difference => "difference",
        }
    }
}

/// Результат аналізу тремтіння (файл трансформацій vidstab) для діапазону джерела.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StabAnalysis {
    pub trf: String,
    pub start: Time,
    pub len: Time,
}

/// Стабілізація кліпа.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Stabilize {
    /// 0..1: наскільки сильно згладжувати рух камери.
    pub strength: f32,
    /// Аналіз (якщо зроблено й покриває кліп — точна двопрохідна стабілізація; інакше — швидка).
    #[serde(default)]
    pub analysis: Option<StabAnalysis>,
}

impl Default for Stabilize {
    fn default() -> Self {
        Stabilize { strength: 0.5, analysis: None }
    }
}

/// Анімація появи/зникнення тексту.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextAnim {
    #[default]
    None,
    /// Плавна поява і зникнення.
    Fade,
    /// Виїзд збоку з появою.
    Slide,
    /// Підйом знизу з появою.
    Rise,
}

impl TextAnim {
    pub const ALL: [TextAnim; 4] = [TextAnim::None, TextAnim::Fade, TextAnim::Slide, TextAnim::Rise];

    pub fn label(self) -> &'static str {
        match self {
            TextAnim::None => "Без анімації",
            TextAnim::Fade => "Поява",
            TextAnim::Slide => "Виїзд збоку",
            TextAnim::Rise => "Підйом",
        }
    }
}

/// Вирівнювання тексту по горизонталі.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// Як заповнювати проміжні кадри при сповільненні.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FrameInterp {
    /// Повтор кадрів.
    #[default]
    None,
    /// Змішування сусідніх кадрів.
    Blend,
    /// Оптичний потік: домальовування проміжних кадрів за рухом (повільно, але плавно).
    Flow,
}

impl FrameInterp {
    pub const ALL: [FrameInterp; 3] = [FrameInterp::None, FrameInterp::Blend, FrameInterp::Flow];

    pub fn label(self) -> &'static str {
        match self {
            FrameInterp::None => "Повтор кадрів",
            FrameInterp::Blend => "Змішування кадрів",
            FrameInterp::Flow => "Оптичний потік",
        }
    }

    pub fn is_none(&self) -> bool {
        *self == FrameInterp::None
    }
}

/// Вирізання нерухомого фону (камера на штативі): усе, що збігається з першим кадром, стає прозорим.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct BgRemove {
    /// 0.01..0.5: поріг зміни кадру, за якого фон оновлюється заново (зміна сцени).
    pub threshold: f32,
    /// 0.01..0.5: наскільки піксель може відрізнятись від фону, щоб вважатись фоном.
    pub similarity: f32,
    /// 0..0.5: м'якість краю.
    pub blend: f32,
}

impl Default for BgRemove {
    fn default() -> Self {
        BgRemove { threshold: 0.08, similarity: 0.1, blend: 0.05 }
    }
}

impl BgRemove {
    pub fn clamped(&self) -> BgRemove {
        BgRemove { threshold: self.threshold.clamp(0.01, 0.5), similarity: self.similarity.clamp(0.01, 0.5), blend: self.blend.clamp(0.0, 0.5) }
    }
}
