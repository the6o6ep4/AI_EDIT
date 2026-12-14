//! Інструменти агента. Кожен інструмент редагування — тонка обгортка над `er_core::Command`,
//! тож агент робить рівно те, що може зробити людина кнопками, і все потрапляє в історію.

use base64::Engine;
use er_core::*;
use schemars::{schema_for, JsonSchema};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const MAX_FRAMES: usize = 6;
const FRAME_WIDTH: u32 = 512;

pub struct ToolCtx {
    pub editor: Arc<Mutex<Editor>>,
    pub origin: EditOrigin,
    /// Якщо задано — усі зміни виклику зливаються в один крок скасування (кнопки в інтерфейсі).
    pub merge: Option<String>,
}

/// Що інструмент просить зробити цикл агента.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    Plan(Vec<String>),
    Ask(String),
    Finish(String),
}

#[derive(Clone, Debug)]
pub struct ToolResult {
    /// Вміст `tool_result` для моделі.
    pub content: Vec<Value>,
    pub is_error: bool,
    /// Короткий людський опис для стрічки дій.
    pub summary: String,
    /// ID змінених кліпів/доріжок — для підсвічування на таймлайні.
    pub changed: Vec<String>,
    pub control: Option<Control>,
}

impl ToolResult {
    fn text(summary: impl Into<String>, body: impl Into<String>) -> ToolResult {
        ToolResult { content: vec![json!({"type":"text","text": body.into()})], is_error: false, summary: summary.into(), changed: vec![], control: None }
    }

    fn error(msg: impl Into<String>) -> ToolResult {
        let m = msg.into();
        ToolResult { content: vec![json!({"type":"text","text": format!("Помилка: {m}")})], is_error: true, summary: format!("Помилка: {m}"), changed: vec![], control: None }
    }
}

// ---------------------------------------------------------------------------
// Аргументи інструментів. Час — у секундах (f64).
// ---------------------------------------------------------------------------

#[derive(Deserialize, JsonSchema)]
pub struct Empty {}

#[derive(Deserialize, JsonSchema)]
pub struct GetTimeline {
    /// Початок діапазону таймлайну, секунди. За замовчуванням 0.
    pub start_sec: Option<f64>,
    /// Кінець діапазону, секунди. За замовчуванням — кінець проєкту.
    pub end_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AssetArg {
    pub asset_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct GetTranscript {
    pub asset_id: String,
    pub start_sec: Option<f64>,
    pub end_sec: Option<f64>,
    /// Пословно з таймкодами кожного слова (для точного монтажу за текстом).
    pub words: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ViewFrames {
    pub asset_id: String,
    /// Моменти у файлі-джерелі (секунди), до 6 штук.
    pub times_sec: Vec<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct PreviewFrames {
    /// Моменти на таймлайні (секунди), до 6 штук.
    pub times_sec: Vec<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddClip {
    pub track_id: String,
    pub asset_id: String,
    pub source_start_sec: f64,
    pub source_end_sec: f64,
    /// Де поставити кліп на таймлайні. Якщо не задано — в кінець доріжки.
    pub timeline_start_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SplitClip {
    pub clip_id: String,
    /// Точка розрізу на таймлайні (секунди), строго всередині кліпа.
    pub at_sec: f64,
}

#[derive(Deserialize, JsonSchema)]
pub struct TrimClip {
    pub clip_id: String,
    /// Новий початок кліпа на таймлайні.
    pub new_start_sec: Option<f64>,
    /// Новий кінець кліпа на таймлайні.
    pub new_end_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MoveClip {
    pub clip_id: String,
    pub start_sec: f64,
    /// Інша доріжка того ж типу (необов'язково).
    pub track_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct DeleteClips {
    pub clip_ids: Vec<String>,
    /// true — зсунути наступні кліпи вліво, щоб не лишилося дірки.
    pub ripple: bool,
}

#[derive(Deserialize, JsonSchema)]
pub struct CutRange {
    /// Доріжка; якщо не задано — вирізати на всіх доріжках (синхронно відео, звук, текст).
    pub track_id: Option<String>,
    pub start_sec: f64,
    pub end_sec: f64,
    pub ripple: bool,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetSpeed {
    pub clip_id: String,
    /// 0.1 .. 10.0
    pub speed: f64,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetVolume {
    pub clip_id: String,
    /// 0.0 (тиша) .. 4.0; 1.0 — без змін.
    pub volume: f32,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetFades {
    pub clip_id: String,
    /// Плавна поява звуку на початку кліпа, секунди (0 — без).
    pub fade_in_sec: f64,
    /// Плавне згасання звуку в кінці кліпа, секунди (0 — без).
    pub fade_out_sec: f64,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum FitArg {
    /// Вписати весь кадр (з чорними полями, якщо пропорції інші).
    Fit,
    /// Заповнити кадр без полів (краї обрізаються). Для вертикального відео з горизонтального.
    Fill,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetFraming {
    pub clip_id: String,
    pub mode: FitArg,
    /// Масштаб 0.5..3.0, 1.0 — без змін.
    pub zoom: Option<f32>,
    /// Зсув кадру по горизонталі -1 (лівий край) .. 1 (правий), 0 — центр.
    pub pan_x: Option<f32>,
    /// Зсув по вертикалі -1 (верх) .. 1 (низ), 0 — центр.
    pub pan_y: Option<f32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetTransformArg {
    pub clip_id: String,
    /// Зсув по горизонталі, частка ширини кадру: 0 — центр, 0.25 — на чверть кадру вправо.
    pub x: Option<f32>,
    /// Зсув по вертикалі, частка висоти кадру (додатний — вниз).
    pub y: Option<f32>,
    /// Масштаб: 1 — без змін, 0.4 — картинка в картинці, 1.2 — наближення.
    pub scale: Option<f32>,
    /// Поворот у градусах за годинниковою стрілкою.
    pub rotation: Option<f32>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum ParamArg {
    X,
    Y,
    Scale,
    Rotation,
    Opacity,
    Volume,
}

#[derive(Deserialize, JsonSchema, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
pub enum EaseArg {
    #[default]
    Linear,
    Smooth,
    Hold,
}

#[derive(Deserialize, JsonSchema)]
pub struct KeyArg {
    /// Момент на ТАЙМЛАЙНІ в секундах (не в кліпі).
    pub time_sec: f64,
    pub value: f32,
    /// Як іти до наступного ключа: linear, smooth (плавно), hold (стрибком).
    pub ease: Option<EaseArg>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetKeyframes {
    pub clip_id: String,
    /// x, y (частки кадру), scale (1 = без змін), rotation (градуси), opacity (0..1), volume (0..4).
    pub param: ParamArg,
    /// Ключі параметра; замінюють попередні. Порожній список прибирає анімацію.
    pub keys: Vec<KeyArg>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum SpeedPresetArg {
    /// Швидко — різке сповільнення посередині — швидко.
    Hero,
    /// Повільно — прискорення посередині — повільно.
    Montage,
    /// Майже стоп-кадр посередині.
    Bullet,
    SlowDown,
    SpeedUp,
    /// Прибрати криву (стала швидкість).
    Constant,
}

#[derive(Deserialize, JsonSchema)]
pub struct SpeedPointArg {
    /// Позиція в кліпі 0..1.
    pub pos: f32,
    /// Швидкість 0.1..10.
    pub speed: f32,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetSpeedCurveArg {
    pub clip_id: String,
    /// Готова крива. Або задай `points`.
    pub preset: Option<SpeedPresetArg>,
    pub points: Option<Vec<SpeedPointArg>>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
pub struct WheelArg {
    /// Зсув відтінку: точка в колі радіуса 1. Напрям: 0° (x=1) — червоний, 120° — зелений, 240° — синій;
    /// x=-1 — бірюзовий. Розумні значення до 0.5.
    pub x: f32,
    pub y: f32,
    /// Яскравість -1..1 (для тіней/півтонів/світел окремо).
    pub master: f32,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum LookArg {
    TealOrange,
    Film,
    Cold,
    Warm,
    Noir,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetColorGrade {
    pub clip_id: String,
    /// Почати з готового образу (інші поля застосовуються поверх).
    pub look: Option<LookArg>,
    /// Скинути корекцію перед застосуванням.
    pub reset: Option<bool>,
    /// Тіні (lift).
    pub shadows: Option<WheelArg>,
    /// Півтони (gamma).
    pub midtones: Option<WheelArg>,
    /// Світла (gain).
    pub highlights: Option<WheelArg>,
    /// Множник насиченості 0..2 (1 — без змін).
    pub saturation: Option<f32>,
    /// Крива яскравості: точки [вхід, вихід] 0..1, напр. [[0,0],[0.25,0.2],[0.75,0.8],[1,1]] — S-крива контрасту.
    pub luma_curve: Option<Vec<[f32; 2]>>,
    /// Шлях до .cube LUT на диску ("" — прибрати).
    pub lut_path: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct WindowArg {
    pub shape: Option<String>,
    /// Центр і розмір у частках кадру (0..1).
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    /// М'якість краю 0..1.
    pub feather: Option<f32>,
    /// true — корекція ПОЗА вікном (напр. затемнити краї).
    pub invert: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetSecondary {
    pub clip_id: String,
    /// Прибрати вторинну корекцію.
    pub remove: Option<bool>,
    /// Вибір за кольором [r, g, b] 0..255 (напр. колір неба чи шкіри).
    pub color: Option<[u8; 3]>,
    /// Схожість кольору 0.01..1 (типово 0.25).
    pub similarity: Option<f32>,
    pub window: Option<WindowArg>,
    /// Зсув відтінку в градусах.
    pub hue_shift: Option<f32>,
    /// Множник насиченості 0..2.
    pub saturation: Option<f32>,
    /// Яскравість -1..1.
    pub brightness: Option<f32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ColorStatsArg {
    /// Моменти на таймлайні (до 6).
    pub times_sec: Vec<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TrackMixArg {
    pub track_id: String,
    /// Гучність доріжки в дБ (-60..+12, 0 — без змін).
    pub volume_db: Option<f32>,
    /// Панорама -1 (ліво) .. 1 (право).
    pub pan: Option<f32>,
    pub solo: Option<bool>,
    /// Автоприглушення: доріжка (музика) тихшає, коли звучать інші (голос). 0 — вимкнути, 0.3 — легко, 0.8 — сильно.
    pub ducking: Option<f32>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum AudioPresetArg {
    /// Зріз гулу, шумозаглушення, розбірливість, компресор — для мови.
    CleanVoice,
    /// Прибрати всі ефекти.
    None,
}

#[derive(Deserialize, JsonSchema)]
pub struct EqArg {
    pub low_db: f32,
    pub mid_db: f32,
    pub mid_hz: Option<f32>,
    pub high_db: f32,
    pub low_cut: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct CompArg {
    pub threshold_db: f32,
    pub ratio: f32,
    pub makeup_db: Option<f32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AudioFxArg {
    pub clip_id: String,
    pub preset: Option<AudioPresetArg>,
    /// Шумозаглушення 0..1 (0 — вимкнути).
    pub denoise: Option<f32>,
    pub eq: Option<EqArg>,
    pub compressor: Option<CompArg>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MasterArg {
    /// Ціль гучності експорту в LUFS: -14 (YouTube, соцмережі), -16 (подкаст), -23 (ТБ). 0 — без нормалізації.
    pub loudness_lufs: Option<f32>,
    /// Обмежувач піків -1 дБ на виході.
    pub limiter: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ProbeArg {
    pub asset_id: String,
    /// Також виміряти гучність (EBU R128: LUFS, справжній пік). Довше на кілька секунд.
    pub loudness: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct FillersArg {
    pub asset_id: String,
    /// Також змістовні паразити («ну», «типу», «коротше», «like», «you know»). Типово лише вагання («е-е», «ммм»).
    pub extended: Option<bool>,
    /// Лише показати знайдене, нічого не вирізати.
    pub dry_run: Option<bool>,
    /// Доріжка, за кліпами якої рахувати час (типово перша відеодоріжка з цим файлом).
    pub track_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SrcRange {
    /// Початок у секундах ДЖЕРЕЛА (як у get_transcript).
    pub start: f64,
    pub end: f64,
}

#[derive(Deserialize, JsonSchema)]
pub struct RemoveSourceRanges {
    pub asset_id: String,
    /// Відрізки джерела для вирізання: невдалі дублі, зайві фрази, помилки.
    pub ranges: Vec<SrcRange>,
    /// Доріжка, за кліпами якої рахувати час (типово перша доріжка з цим файлом).
    pub track_id: Option<String>,
    /// Різати всі доріжки разом, щоб звук, відео й титри лишились синхронними (типово так).
    pub sync: Option<bool>,
    /// Запас з кожного боку, с (типово 0.03).
    pub padding_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReframeArg {
    /// "9:16", "1:1", "4:5" або "16:9".
    pub aspect: String,
    /// Шукати головний об'єкт у кожному кліпі й тримати його в кадрі (типово так). Інакше — по центру.
    pub auto_focus: Option<bool>,
    /// Додаткове наближення 1–2 (типово 1).
    pub zoom: Option<f32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct CheckArg {
    /// Також відрендерити монтаж у малій роздільності й перевірити чорні кадри, тишу, застиглі кадри, гучність. Типово так.
    pub render: Option<bool>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum InterpArg {
    None,
    /// Змішування сусідніх кадрів.
    Blend,
    /// Оптичний потік: найплавніше, рендер довший.
    OpticalFlow,
}

#[derive(Deserialize, JsonSchema)]
pub struct InterpToolArg {
    pub clip_id: String,
    pub mode: InterpArg,
}

#[derive(Deserialize, JsonSchema)]
pub struct BgRemoveArg {
    pub clip_id: String,
    /// false — вимкнути.
    pub enabled: Option<bool>,
    /// 0.01–0.5: наскільки піксель може відрізнятися від фону (типово 0.1).
    pub similarity: Option<f32>,
    /// 0–0.5: м'якість краю (типово 0.05).
    pub softness: Option<f32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TrackObjectArg {
    /// Кліп (текст, стікер, накладка), який має рухатися за об'єктом.
    pub clip_id: String,
    /// Момент таймлайну, у який об'єкт видно в точці (x, y).
    pub at_sec: f64,
    /// Позиція об'єкта в кадрі, частки 0–1 (0,0 — лівий верхній кут). Візьми з render_preview_frames.
    pub x: f32,
    pub y: f32,
    /// Розмір об'єкта, частка ширини кадру (типово 0.08).
    pub size: Option<f32>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum InterchangeArg {
    /// Final Cut Pro, DaVinci Resolve.
    Fcpxml,
    /// XML Final Cut Pro 7: Premiere Pro, DaVinci Resolve.
    Xml,
    /// EDL CMX3600: одна відеодоріжка, будь-який монтажний стіл.
    Edl,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportInterchangeArg {
    pub format: InterchangeArg,
    /// Повний шлях файлу; типово — поруч із першим медіафайлом, з назвою проєкту.
    pub path: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ChromaArg {
    pub clip_id: String,
    /// false — вимкнути хромакей.
    pub enabled: Option<bool>,
    /// Колір фону: "green", "blue" або hex "#00b140".
    pub color: Option<String>,
    /// 0.01–0.6: наскільки широкий діапазон відтінків фону прибирати (типово 0.18).
    pub similarity: Option<f32>,
    /// 0–0.5: м'якість краю (типово 0.06).
    pub softness: Option<f32>,
    /// Прибрати кольоровий відсвіт фону на краях (типово так).
    pub despill: Option<bool>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum BlendArg {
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

#[derive(Deserialize, JsonSchema)]
pub struct BlendModeArg {
    /// Відеодоріжка, яка накладається на нижні шари.
    pub track_id: String,
    pub mode: BlendArg,
}

#[derive(Deserialize, JsonSchema)]
pub struct StabilizeArg {
    pub clip_id: String,
    /// false — вимкнути стабілізацію.
    pub enabled: Option<bool>,
    /// 0–1: сила згладжування (типово 0.5).
    pub strength: Option<f32>,
    /// Точна двопрохідна стабілізація з аналізом руху (довше, але якісніше). Типово так.
    pub accurate: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportSubsArg {
    /// Текстова доріжка; якщо не задано — усі видимі текстові доріжки.
    pub track_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ImportSubsArg {
    /// Шлях до файлу .srt на комп'ютері користувача.
    pub path: Option<String>,
    /// Або вміст SRT текстом.
    pub srt: Option<String>,
    /// Зсув усіх субтитрів на таймлайні, секунди.
    pub offset_sec: Option<f64>,
    pub position: Option<Position>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ClipArg {
    pub clip_id: String,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum TransitionArg {
    None,
    Dissolve,
    FadeBlack,
    SlideLeft,
    SlideRight,
    Zoom,
    Wipe,
    Blur,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddTransition {
    /// Кліп, ПЕРЕД яким (на його початку) ставиться перехід.
    pub clip_id: String,
    pub kind: TransitionArg,
    /// Тривалість, секунди (типово 0.3–1.0).
    pub duration_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EffectArg {
    /// Значення від -1 до 1 (0 — без змін).
    Color { exposure: Option<f32>, contrast: Option<f32>, saturation: Option<f32>, temperature: Option<f32> },
    Blur { radius: f32 },
    Sharpen { amount: f32 },
    Vignette { amount: f32 },
    /// Плавне наближення (Ken Burns), масштаб 1.0 = без змін.
    Zoom { from: f32, to: f32 },
    BlackAndWhite,
    /// Прибрати всі ефекти з кліпа.
    ClearAll,
}

#[derive(Deserialize, JsonSchema)]
pub struct ApplyEffect {
    pub clip_id: String,
    pub effect: EffectArg,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    Top,
    Center,
    Bottom,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddText {
    pub start_sec: f64,
    pub duration_sec: f64,
    pub text: String,
    pub position: Option<Position>,
    /// Розмір шрифту для 1080p (типово 48; заголовки 72–110).
    pub size: Option<f32>,
    /// Напівпрозора плашка під текстом.
    pub background: Option<bool>,
    /// Текстова доріжка; якщо не задано — перша.
    pub track_id: Option<String>,
    /// Вирівнювання: left/center/right (для нижньої третини — left).
    pub align: Option<AlignArg>,
    /// Анімація появи і зникнення.
    pub animation: Option<TextAnimArg>,
    /// Колір тексту hex, напр. "#ffd60a".
    pub color: Option<String>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum AlignArg {
    Left,
    Center,
    Right,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum TextAnimArg {
    None,
    /// Плавна поява/зникнення.
    Fade,
    /// Виїзд збоку.
    Slide,
    /// Підйом знизу.
    Rise,
}

#[derive(Deserialize, JsonSchema)]
pub struct EditText {
    pub clip_id: String,
    pub text: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct GenerateCaptions {
    pub asset_id: String,
    /// Максимум символів у рядку субтитрів (типово 42).
    pub max_chars: Option<usize>,
    pub position: Option<Position>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RemoveSilences {
    pub track_id: String,
    /// Різати всі доріжки разом, щоб відео, звук і титри лишились синхронними (типово так).
    pub sync: Option<bool>,
    /// Мінімальна тривалість паузи, яку прибираємо (типово 0.6 с).
    pub min_sec: Option<f64>,
    /// Скільки тиші лишити з кожного боку (типово 0.1 с).
    pub padding_sec: Option<f64>,
}

#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum TrackKindArg {
    Video,
    Audio,
    Text,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddTrack {
    pub kind: TrackKindArg,
}

#[derive(Deserialize, JsonSchema)]
pub struct SetFormat {
    /// "16:9", "9:16", "1:1" або "4:5".
    pub aspect: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct AddMarker {
    pub at_sec: f64,
    /// Нотатка для людини (що варто перевірити вручну).
    pub label: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct ProposePlan {
    /// Кроки плану монтажу, коротко, мовою користувача.
    pub steps: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AskUser {
    pub question: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct Finish {
    /// Підсумок для користувача: що зроблено і що варто перевірити.
    pub summary: String,
}

// ---------------------------------------------------------------------------
// Опис інструментів для API.
// ---------------------------------------------------------------------------

fn tool<T: JsonSchema>(name: &str, description: &str) -> Value {
    let mut schema = serde_json::to_value(schema_for!(T)).unwrap();
    if let Some(o) = schema.as_object_mut() {
        o.remove("$schema");
        o.remove("title");
        o.remove("description");
        o.entry("properties").or_insert(json!({}));
    }
    json!({"name": name, "description": description, "input_schema": schema, "eager_input_streaming": true})
}

pub fn definitions() -> Vec<Value> {
    vec![
        tool::<Empty>("get_project_summary", "Короткий стан проєкту: формат, тривалість, доріжки, кількість кліпів, медіа."),
        tool::<GetTimeline>("get_timeline", "Кліпи на таймлайні в діапазоні: id, доріжка, межі на таймлайні, джерело, швидкість, ефекти, переходи, тексти."),
        tool::<Empty>("list_media", "Список імпортованих файлів: id, назва, тривалість, чи є відео/звук, чи готовий аналіз."),
        tool::<AssetArg>("get_media_analysis", "Аналіз файлу: сцени (межі та опис), ділянки тиші, кількість сегментів транскрипту."),
        tool::<GetTranscript>("get_transcript", "Транскрипт мови файлу з таймкодами: фрази або пословно (words=true). Час — у секундах джерела."),
        tool::<ProbeArg>("probe_media", "Технічні дані файлу (ffprobe): кодек, роздільність, частота кадрів і змінна частота, HDR, поворот, бітрейт, звукові доріжки; за бажанням гучність LUFS."),
        tool::<ViewFrames>("view_frames", "Подивитися кадри файлу-джерела у вказані моменти (до 6 зображень)."),
        tool::<PreviewFrames>("render_preview_frames", "Подивитися, як виглядає змонтований таймлайн у вказані моменти (до 6 кадрів). Використовуй для самоперевірки."),
        tool::<AddClip>("add_clip", "Додати фрагмент файлу на відео- або аудіодоріжку."),
        tool::<SplitClip>("split_clip", "Розрізати кліп у точці таймлайну на два."),
        tool::<TrimClip>("trim_clip", "Змінити межі кліпа на таймлайні (обрізати початок/кінець)."),
        tool::<MoveClip>("move_clip", "Перемістити кліп у часі або на іншу доріжку того ж типу."),
        tool::<DeleteClips>("delete_clips", "Видалити кліпи; ripple=true зсуває наступні кліпи, щоб не було дірки."),
        tool::<CutRange>("cut_range", "Вирізати відрізок таймлайну (з розрізанням кліпів на межах). Без track_id — на всіх доріжках одразу."),
        tool::<SetSpeed>("set_speed", "Змінити швидкість кліпа (0.1–10). Тривалість на таймлайні зміниться."),
        tool::<SetVolume>("set_volume", "Гучність кліпа (0–4, 1 = без змін)."),
        tool::<SetFades>("set_audio_fades", "Плавна поява / згасання звуку кліпа (секунди)."),
        tool::<SetFraming>("set_framing", "Кадрування кліпа: вписати чи заповнити кадр, масштаб, зсув. Для 9:16 з горизонтального відео — fill і зсув на об'єкт."),
        tool::<SetTransformArg>("set_transform", "Позиція, масштаб і поворот кліпа в кадрі (картинка в картинці, наближення). Задані поля змінюються, інші лишаються."),
        tool::<SetKeyframes>("set_keyframes", "Анімація параметра ключовими кадрами: рух, наїзд, поворот, поява/зникнення, зміна гучності (напр. приглушити музику під голос). Час ключів — на таймлайні."),
        tool::<SetSpeedCurveArg>("set_speed_curve", "Плавна зміна швидкості всередині кліпа (speed ramp). Вміст той самий, тривалість кліпа змінюється, наступні кліпи доріжки зсуваються."),
        tool::<SetColorGrade>("set_color_grade", "Кольорокорекція кліпа: образ (look), колеса тіней/півтонів/світел, насиченість, крива яскравості, LUT."),
        tool::<SetSecondary>("set_secondary_correction", "Вторинна корекція: змінити лише вибраний колір (кваліфікатор) і/або область кадру (вікно-маска), напр. освітлити обличчя, зробити небо синішим, затемнити краї."),
        tool::<ColorStatsArg>("color_stats", "Виміряти колір готового кадру таймлайну (після корекції): середня яскравість, пересвіти, провали, насиченість, середній RGB. Для самоперевірки й вирівнювання кліпів між собою."),
        tool::<TrackMixArg>("set_track_mix", "Мікшер доріжки: гучність у дБ, панорама, соло, автоприглушення музики під голос (ducking)."),
        tool::<AudioFxArg>("set_audio_effects", "Звукові ефекти кліпа: пресет clean_voice для мови або вручну шумозаглушення, еквалайзер, компресор."),
        tool::<MasterArg>("set_master_audio", "Майстер-звук: нормалізація гучності експорту (LUFS) і обмежувач піків."),
        tool::<FillersArg>("remove_filler_words", "Вирізати слова-паразити й вагання («е-е», «ммм», за бажанням «ну», «типу») за пословним транскриптом, синхронно на всіх доріжках."),
        tool::<AssetArg>("find_retakes", "Знайти повторні дублі: людина почала фразу, збилась і сказала знову. Повертає відрізки джерела, які варто вирізати (лишаємо останню спробу)."),
        tool::<RemoveSourceRanges>("remove_source_ranges", "Монтаж за текстом: вирізати відрізки ДЖЕРЕЛА (з транскрипту) з усіх кліпів цього файлу, зі зсувом, синхронно на всіх доріжках."),
        tool::<ReframeArg>("reframe", "Перевести проєкт в інші пропорції (напр. 9:16 для Reels/TikTok) і в кожному відеокліпі тримати головний об'єкт у кадрі."),
        tool::<CheckArg>("check_timeline", "Самоперевірка монтажу: дірки, накладання, дуже короткі кліпи, текст поза відео, відсутні файли; з render=true — чорні кадри, тиша, застиглий кадр і гучність готового рендера."),
        tool::<InterpToolArg>("set_frame_interpolation", "Плавне сповільнення: домальовувати проміжні кадри (optical_flow — оптичний потік, blend — змішування) для сповільнених кліпів."),
        tool::<BgRemoveArg>("remove_background", "Вирізати фон без зеленого екрана, якщо камера нерухома (штатив): прозорим стає все, що не відрізняється від першого кадру кліпа. Під кліпом має бути інша доріжка."),
        tool::<TrackObjectArg>("track_object", "Трекінг: кліп (текст, стікер, накладка) рухається за об'єктом відео від at_sec до кінця кліпа. Замінює ключі X/Y кліпа."),
        tool::<ExportInterchangeArg>("export_timeline", "Зберегти монтаж для іншої програми: FCPXML (Final Cut, Resolve), XML (Premiere, Resolve) або EDL. Ефекти й колір не переносяться — інструмент скаже, що саме."),
        tool::<ChromaArg>("chroma_key", "Хромакей: прибрати зелений/синій фон кліпа, щоб під ним було видно нижню доріжку."),
        tool::<BlendModeArg>("set_blend_mode", "Режим накладання відеодоріжки на нижні шари (множення, екран, перекриття тощо)."),
        tool::<StabilizeArg>("stabilize", "Стабілізація тремтячого відео. accurate=true робить аналіз руху (кілька секунд на хвилину відео)."),
        tool::<ExportSubsArg>("export_subtitles", "Повернути текстові кліпи як субтитри SRT (людина збереже через меню Файл)."),
        tool::<ImportSubsArg>("import_subtitles", "Імпортувати субтитри SRT на нову текстову доріжку «Субтитри»."),
        tool::<ClipArg>("duplicate_clip", "Зробити копію кліпа одразу після нього (або в кінці доріжки)."),
        tool::<AddTransition>("add_transition", "Поставити перехід на початку кліпа (kind=none прибирає перехід)."),
        tool::<ApplyEffect>("apply_effect", "Додати ефект до кліпа або прибрати всі (clear_all)."),
        tool::<AddText>("add_text", "Додати текст/титр на текстову доріжку."),
        tool::<EditText>("edit_text", "Змінити текст текстового кліпа."),
        tool::<GenerateCaptions>("generate_captions", "Створити субтитри з транскрипту файлу для кліпів цього файлу на першій відеодоріжці (з урахуванням нарізки та швидкості)."),
        tool::<RemoveSilences>("remove_silences", "Прибрати паузи (тишу) з кліпів доріжки за даними аналізу, зі зсувом (типово синхронно на всіх доріжках)."),
        tool::<AddTrack>("add_track", "Додати нову доріжку."),
        tool::<SetFormat>("set_format", "Змінити пропорції кадру проєкту."),
        tool::<AddMarker>("add_marker", "Поставити маркер з нотаткою для людини."),
        tool::<ProposePlan>("propose_plan", "Показати користувачу план монтажу ПЕРЕД змінами. Викликай один раз на початку."),
        tool::<AskUser>("ask_user", "Поставити користувачу коротке питання, якщо без відповіді неможливо продовжити."),
        tool::<Finish>("finish", "Завершити роботу з підсумком. Викликай, коли монтаж готовий і перевірений."),
    ]
}

// ---------------------------------------------------------------------------
// Виконання.
// ---------------------------------------------------------------------------

fn t(s: f64) -> Time {
    Time::from_secs(s)
}

fn r2(t: Time) -> f64 {
    (t.secs() * 100.0).round() / 100.0
}

fn parse<T: DeserializeOwned>(input: &Value) -> Result<T, ToolResult> {
    if let Some(raw) = input.get("__invalid_json") {
        return Err(ToolResult::error(format!("некоректний JSON аргументів: {raw}")));
    }
    serde_json::from_value(input.clone()).map_err(|e| ToolResult::error(format!("неправильні аргументи: {e}")))
}

pub async fn execute(name: &str, input: &Value, ctx: &ToolCtx) -> ToolResult {
    match run(name, input, ctx).await {
        Ok(r) | Err(r) => r,
    }
}

fn edit(ctx: &ToolCtx, cmd: Command) -> Result<ToolResult, ToolResult> {
    let label = cmd.describe();
    let mut ed = ctx.editor.lock().unwrap();
    match ed.apply_merged(cmd, ctx.origin, ctx.merge.as_deref()) {
        Ok(changed) => Ok(ToolResult {
            content: vec![json!({"type":"text","text": format!("OK. {label}. Змінено: {}", changed.join(", "))})],
            is_error: false,
            summary: label,
            changed,
            control: None,
        }),
        Err(e) => Err(ToolResult::error(e.to_string())),
    }
}

/// Кілька команд як послідовність; зупиняється на першій помилці.
fn edit_many(ctx: &ToolCtx, cmds: Vec<Command>, summary: String) -> Result<ToolResult, ToolResult> {
    let mut changed = vec![];
    let mut ed = ctx.editor.lock().unwrap();
    for c in cmds {
        match ed.apply_merged(c, ctx.origin, ctx.merge.as_deref()) {
            Ok(ch) => changed.extend(ch),
            Err(e) => return Err(ToolResult::error(format!("{e} (частину змін уже застосовано: {})", changed.len()))),
        }
    }
    Ok(ToolResult { content: vec![json!({"type":"text","text": format!("OK. {summary}")})], is_error: false, summary, changed, control: None })
}

async fn run(name: &str, input: &Value, ctx: &ToolCtx) -> Result<ToolResult, ToolResult> {
    match name {
        "get_project_summary" => {
            let ed = ctx.editor.lock().unwrap();
            Ok(ToolResult::text("Переглянув стан проєкту", project_summary(&ed.project).to_string()))
        }
        "get_timeline" => {
            let a: GetTimeline = parse(input)?;
            let ed = ctx.editor.lock().unwrap();
            let p = &ed.project;
            let s = t(a.start_sec.unwrap_or(0.0));
            let e = a.end_sec.map(t).unwrap_or(p.duration());
            Ok(ToolResult::text("Переглянув таймлайн", timeline_json(p, s, e).to_string()))
        }
        "list_media" => {
            let ed = ctx.editor.lock().unwrap();
            let v: Vec<Value> = ed
                .project
                .media
                .iter()
                .map(|m| {
                    json!({"id": m.id, "name": m.name, "duration_sec": r2(m.duration), "video": m.has_video, "audio": m.has_audio,
                       "size": format!("{}x{}", m.width, m.height), "scenes": m.analysis.scenes.len(), "transcript_segments": m.analysis.transcript.len()})
                })
                .collect();
            Ok(ToolResult::text("Переглянув медіатеку", Value::Array(v).to_string()))
        }
        "get_media_analysis" => {
            let a: AssetArg = parse(input)?;
            let ed = ctx.editor.lock().unwrap();
            let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
            let scenes: Vec<Value> = m.analysis.scenes.iter().map(|s| json!({"start": r2(s.start), "end": r2(s.end), "description": s.description})).collect();
            let sil: Vec<Value> = m.analysis.silences.iter().map(|(a, b)| json!([r2(*a), r2(*b)])).collect();
            Ok(ToolResult::text(
                format!("Переглянув аналіз «{}»", m.name),
                json!({"asset": m.id, "duration_sec": r2(m.duration), "scenes": scenes, "silences": sil, "transcript_segments": m.analysis.transcript.len()}).to_string(),
            ))
        }
        "get_transcript" => {
            let a: GetTranscript = parse(input)?;
            let ed = ctx.editor.lock().unwrap();
            let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
            if m.analysis.transcript.is_empty() {
                return Err(ToolResult::error("транскрипту немає (розпізнавання мови не налаштоване або в файлі немає мови)"));
            }
            let s = t(a.start_sec.unwrap_or(0.0));
            let e = a.end_sec.map(t).unwrap_or(m.duration);
            if a.words == Some(true) {
                if m.analysis.words.is_empty() {
                    return Err(ToolResult::error("пословного транскрипту немає (файл розпізнано старою версією); використовуй фрази"));
                }
                let ws: Vec<String> = m.analysis.words.iter().filter(|w| w.end > s && w.start < e).map(|w| format!("{:.2}-{:.2} {}", w.start.secs(), w.end.secs(), w.text.trim())).collect();
                return Ok(ToolResult::text(format!("Прочитав слова «{}»", m.name), ws.join("\n")));
            }
            let lines: Vec<String> = m
                .analysis
                .transcript
                .iter()
                .filter(|w| w.end > s && w.start < e)
                .map(|w| format!("[{:.2}-{:.2}] {}", w.start.secs(), w.end.secs(), w.text))
                .collect();
            Ok(ToolResult::text(format!("Прочитав транскрипт «{}»", m.name), lines.join("\n")))
        }
        "view_frames" => {
            let a: ViewFrames = parse(input)?;
            let (path, name, dur) = {
                let ed = ctx.editor.lock().unwrap();
                let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
                if !m.has_video {
                    return Err(ToolResult::error("у файлі немає відео"));
                }
                (PathBuf::from(&m.path), m.name.clone(), m.duration)
            };
            let times: Vec<f64> = a.times_sec.into_iter().take(MAX_FRAMES).map(|s| s.clamp(0.0, (dur.secs() - 0.05).max(0.0))).collect();
            let jobs: Vec<(PathBuf, f64, String)> = times.iter().map(|s| (path.clone(), *s, format!("{s:.2}s"))).collect();
            let content = frames_content(jobs).await?;
            Ok(ToolResult { content, is_error: false, summary: format!("Подивився {} кадр(и) з «{name}»", times.len()), changed: vec![], control: None })
        }
        "render_preview_frames" => {
            let a: PreviewFrames = parse(input)?;
            let (jobs, notes) = {
                let ed = ctx.editor.lock().unwrap();
                let p = &ed.project;
                let mut jobs = vec![];
                let mut notes = vec![];
                for s in a.times_sec.into_iter().take(MAX_FRAMES) {
                    let at = t(s);
                    match frame_source_at(p, at) {
                        // Підпис — час таймлайну, який просив Claude, а не час усередині файлу.
                        Some((path, src)) => jobs.push((path, src.secs(), format!("{s:.2}s (джерело {:.2}s)", src.secs()))),
                        None => notes.push(format!("{s:.2}s: чорний кадр (немає відео)")),
                    }
                    let texts: Vec<String> = p
                        .tracks
                        .iter()
                        .filter(|tr| tr.kind == TrackKind::Text)
                        .flat_map(|tr| tr.clips.iter())
                        .filter(|c| c.start <= at && c.end() > at)
                        .filter_map(|c| match &c.kind {
                            ClipKind::Text { text, .. } => Some(format!("«{text}»")),
                            _ => None,
                        })
                        .collect();
                    if !texts.is_empty() {
                        notes.push(format!("{s:.2}s: поверх кадру текст {}", texts.join(", ")));
                    }
                }
                (jobs, notes)
            };
            let mut content = frames_content(jobs).await?;
            if !notes.is_empty() {
                content.push(json!({"type":"text","text": notes.join("\n")}));
            }
            Ok(ToolResult { content, is_error: false, summary: "Перевірив кадри змонтованого відео".into(), changed: vec![], control: None })
        }
        "add_clip" => {
            let a: AddClip = parse(input)?;
            edit(ctx, Command::AddClip { track: a.track_id, asset: a.asset_id, source_in: t(a.source_start_sec), source_out: t(a.source_end_sec), start: a.timeline_start_sec.map(t) })
        }
        "split_clip" => {
            let a: SplitClip = parse(input)?;
            edit(ctx, Command::SplitClip { clip: a.clip_id, at: t(a.at_sec) })
        }
        "trim_clip" => {
            let a: TrimClip = parse(input)?;
            edit(ctx, Command::TrimClip { clip: a.clip_id, start: a.new_start_sec.map(t), end: a.new_end_sec.map(t) })
        }
        "move_clip" => {
            let a: MoveClip = parse(input)?;
            edit(ctx, Command::MoveClip { clip: a.clip_id, track: a.track_id, start: t(a.start_sec) })
        }
        "delete_clips" => {
            let a: DeleteClips = parse(input)?;
            edit(ctx, Command::DeleteClips { clips: a.clip_ids, ripple: a.ripple })
        }
        "cut_range" => {
            let a: CutRange = parse(input)?;
            edit(ctx, Command::CutRange { track: a.track_id, start: t(a.start_sec), end: t(a.end_sec), ripple: a.ripple })
        }
        "set_speed" => {
            let a: SetSpeed = parse(input)?;
            edit(ctx, Command::SetSpeed { clip: a.clip_id, speed: a.speed })
        }
        "set_volume" => {
            let a: SetVolume = parse(input)?;
            edit(ctx, Command::SetVolume { clip: a.clip_id, volume: a.volume })
        }
        "set_audio_fades" => {
            let a: SetFades = parse(input)?;
            edit(ctx, Command::SetFades { clip: a.clip_id, fade_in: t(a.fade_in_sec.max(0.0)), fade_out: t(a.fade_out_sec.max(0.0)) })
        }
        "set_framing" => {
            let a: SetFraming = parse(input)?;
            let mode = match a.mode {
                FitArg::Fit => FitMode::Fit,
                FitArg::Fill => FitMode::Fill,
            };
            let framing = Framing { mode, zoom: a.zoom.unwrap_or(1.0), pan_x: a.pan_x.unwrap_or(0.0), pan_y: a.pan_y.unwrap_or(0.0) };
            edit(ctx, Command::SetFraming { clip: a.clip_id, framing })
        }
        "set_transform" => {
            let a: SetTransformArg = parse(input)?;
            let c = ctx.editor.lock().unwrap().project.clip(&a.clip_id).cloned().ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            let tr = c.transform;
            let transform = Transform { x: a.x.unwrap_or(tr.x), y: a.y.unwrap_or(tr.y), scale: a.scale.unwrap_or(tr.scale), rotation: a.rotation.unwrap_or(tr.rotation) };
            edit(ctx, Command::SetTransform { clip: a.clip_id, transform })
        }
        "set_keyframes" => {
            let a: SetKeyframes = parse(input)?;
            let start = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.start).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            let param = match a.param {
                ParamArg::X => Param::X,
                ParamArg::Y => Param::Y,
                ParamArg::Scale => Param::Scale,
                ParamArg::Rotation => Param::Rotation,
                ParamArg::Opacity => Param::Opacity,
                ParamArg::Volume => Param::Volume,
            };
            let mut res = edit(ctx, Command::ClearKeys { clip: a.clip_id.clone(), param: Some(param) })?;
            for k in a.keys {
                let ease = match k.ease.unwrap_or_default() {
                    EaseArg::Linear => Ease::Linear,
                    EaseArg::Smooth => Ease::Smooth,
                    EaseArg::Hold => Ease::Hold,
                };
                res = edit(ctx, Command::SetKey { clip: a.clip_id.clone(), param, at: t(k.time_sec) - start, value: k.value, ease: Some(ease) })?;
            }
            Ok(res)
        }
        "set_speed_curve" => {
            let a: SetSpeedCurveArg = parse(input)?;
            let points = match (a.preset, a.points) {
                (Some(SpeedPresetArg::Constant), _) => vec![],
                (Some(pr), _) => {
                    let key = match pr {
                        SpeedPresetArg::Hero => "hero",
                        SpeedPresetArg::Montage => "montage",
                        SpeedPresetArg::Bullet => "bullet",
                        SpeedPresetArg::SlowDown => "slow_down",
                        SpeedPresetArg::SpeedUp => "speed_up",
                        SpeedPresetArg::Constant => unreachable!(),
                    };
                    er_core::keys::speed_preset(key).unwrap_or_default()
                }
                (None, Some(pts)) => pts.iter().map(|p| SpeedPoint { pos: p.pos, speed: p.speed }).collect(),
                (None, None) => return Err(ToolResult::error("потрібен preset або points".to_string())),
            };
            edit(ctx, Command::SetSpeedCurve { clip: a.clip_id, points })
        }
        "set_color_grade" => {
            let a: SetColorGrade = parse(input)?;
            let cur = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.grade.clone()).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            let mut g = if a.reset.unwrap_or(false) { Grade::default() } else { cur };
            if let Some(l) = a.look {
                let key = match l {
                    LookArg::TealOrange => "teal_orange",
                    LookArg::Film => "film",
                    LookArg::Cold => "cold",
                    LookArg::Warm => "warm",
                    LookArg::Noir => "noir",
                };
                let pg = er_core::grade::grade_preset(key).unwrap_or_default();
                g = Grade { lut: g.lut.clone(), secondary: g.secondary, ..pg };
            }
            let wh = |w: WheelArg| Wheel { x: w.x, y: w.y, master: w.master };
            if let Some(w) = a.shadows {
                g.lift = wh(w);
            }
            if let Some(w) = a.midtones {
                g.gamma = wh(w);
            }
            if let Some(w) = a.highlights {
                g.gain = wh(w);
            }
            if let Some(s) = a.saturation {
                g.saturation = s;
            }
            if let Some(c) = a.luma_curve {
                g.curves.master = c;
            }
            if let Some(l) = a.lut_path {
                if !l.is_empty() && !std::path::Path::new(&l).exists() {
                    return Err(ToolResult::error(format!("файл LUT не знайдено: {l}")));
                }
                g.lut = (!l.is_empty()).then_some(l);
            }
            edit(ctx, Command::SetGrade { clip: a.clip_id, grade: g })
        }
        "set_secondary_correction" => {
            let a: SetSecondary = parse(input)?;
            let mut g = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.grade.clone()).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            if a.remove.unwrap_or(false) {
                g.secondary = None;
            } else {
                let mut s = g.secondary.unwrap_or(Secondary { qualifier: None, window: None, hue: 0.0, saturation: 1.0, brightness: 0.0, show_mask: false });
                if let Some(color) = a.color {
                    s.qualifier = Some(Qualifier { color, similarity: a.similarity.unwrap_or(0.25), softness: 0.1 });
                }
                if let Some(w) = a.window {
                    s.window = Some(Window {
                        shape: if w.shape.as_deref() == Some("rect") { WindowShape::Rect } else { WindowShape::Ellipse },
                        cx: w.cx,
                        cy: w.cy,
                        w: w.w,
                        h: w.h,
                        feather: w.feather.unwrap_or(0.3),
                        invert: w.invert.unwrap_or(false),
                    });
                }
                if s.qualifier.is_none() && s.window.is_none() {
                    return Err(ToolResult::error("потрібен color або window"));
                }
                s.hue = a.hue_shift.unwrap_or(s.hue);
                s.saturation = a.saturation.unwrap_or(s.saturation);
                s.brightness = a.brightness.unwrap_or(s.brightness);
                s.show_mask = false;
                g.secondary = Some(s);
            }
            edit(ctx, Command::SetGrade { clip: a.clip_id, grade: g })
        }
        "color_stats" => {
            let a: ColorStatsArg = parse(input)?;
            let p = ctx.editor.lock().unwrap().project.clone();
            let (w, h) = (256u32, ((256.0 * p.settings.height as f64 / p.settings.width as f64) as u32).max(16));
            let times: Vec<f64> = a.times_sec.into_iter().take(6).collect();
            let res = tokio::task::spawn_blocking(move || {
                times.into_iter().map(|s| (s, er_media::export::render_frame(&p, Time::from_secs(s), w, h).map(|f| er_media::export::color_stats(&f)))).collect::<Vec<_>>()
            })
            .await
            .map_err(|e| ToolResult::error(e.to_string()))?;
            let out: Vec<Value> = res
                .into_iter()
                .map(|(s, r)| match r {
                    Ok(st) => json!({"time_sec": s, "stats": st}),
                    Err(e) => json!({"time_sec": s, "error": e.to_string()}),
                })
                .collect();
            Ok(ToolResult { content: vec![json!({"type":"text","text": serde_json::to_string(&out).unwrap()})], is_error: false, summary: "Виміряно колір кадрів".into(), changed: vec![], control: None })
        }
        "set_track_mix" => {
            let a: TrackMixArg = parse(input)?;
            let volume = a.volume_db.map(|d| if d <= -59.9 { 0.0 } else { 10f32.powf(d.clamp(-60.0, 12.0) / 20.0) });
            edit(ctx, Command::SetTrackMix { track: a.track_id, volume, pan: a.pan, solo: a.solo, duck: a.ducking })
        }
        "set_audio_effects" => {
            let a: AudioFxArg = parse(input)?;
            let mut fx = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.audio_fx).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            match a.preset {
                Some(AudioPresetArg::CleanVoice) => {
                    fx = AudioFx {
                        eq: Some(Eq { low_db: -2.0, mid_db: 2.5, mid_hz: 3000.0, high_db: 1.5, low_cut: true }),
                        compressor: Some(Compressor { threshold_db: -22.0, ratio: 3.5, attack_ms: 10.0, release_ms: 180.0, makeup_db: 4.0 }),
                        denoise: Some(0.35),
                    }
                }
                Some(AudioPresetArg::None) => fx = AudioFx::default(),
                None => {}
            }
            if let Some(d) = a.denoise {
                fx.denoise = (d > 0.0).then_some(d);
            }
            if let Some(e) = a.eq {
                fx.eq = Some(Eq { low_db: e.low_db, mid_db: e.mid_db, mid_hz: e.mid_hz.unwrap_or(1500.0), high_db: e.high_db, low_cut: e.low_cut.unwrap_or(false) });
            }
            if let Some(c) = a.compressor {
                fx.compressor = Some(Compressor { threshold_db: c.threshold_db, ratio: c.ratio, makeup_db: c.makeup_db.unwrap_or(0.0), ..Compressor::default() });
            }
            edit(ctx, Command::SetAudioFx { clip: a.clip_id, fx })
        }
        "set_master_audio" => {
            let a: MasterArg = parse(input)?;
            let mut m = ctx.editor.lock().unwrap().project.master;
            if let Some(l) = a.loudness_lufs {
                m.loudness_lufs = (l < 0.0).then_some(l);
            }
            if let Some(l) = a.limiter {
                m.limiter = l;
            }
            edit(ctx, Command::SetMaster { master: m })
        }
        "probe_media" => {
            let a: ProbeArg = parse(input)?;
            let (path, name, has_audio) = {
                let ed = ctx.editor.lock().unwrap();
                let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
                (PathBuf::from(&m.path), m.name.clone(), m.has_audio)
            };
            let want_loud = a.loudness.unwrap_or(false) && has_audio;
            let v = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
                let mut v = er_media::inspect::probe_details(&path)?;
                if want_loud {
                    v["loudness"] = json!(er_media::inspect::loudness(&path, None).ok());
                }
                Ok(v)
            })
            .await
            .map_err(|e| ToolResult::error(e.to_string()))?
            .map_err(|e| ToolResult::error(format!("{e:#}")))?;
            Ok(ToolResult::text(format!("Перевірив файл «{name}»"), v.to_string()))
        }
        "remove_filler_words" => {
            let a: FillersArg = parse(input)?;
            let (found, track) = {
                let ed = ctx.editor.lock().unwrap();
                let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
                if m.analysis.words.is_empty() {
                    return Err(ToolResult::error("немає пословного транскрипту: потрібне розпізнавання мови (whisper) для цього файлу"));
                }
                let track = asset_track(&ed.project, &a.asset_id, a.track_id.as_deref())?;
                (er_core::textedit::fillers(&m.analysis.words, a.extended.unwrap_or(false)), track)
            };
            let list: Vec<String> = found.iter().map(|f| format!("{:.2}-{:.2} «{}»", f.start.secs(), f.end.secs(), f.text)).collect();
            if found.is_empty() {
                return Ok(ToolResult::text("Слів-паразитів не знайдено", "Не знайдено."));
            }
            if a.dry_run == Some(true) {
                return Ok(ToolResult::text(format!("Знайшов {} паразитів", found.len()), format!("Знайдено (секунди джерела):\n{}", list.join("\n"))));
            }
            let ranges: Vec<(Time, Time)> = found.iter().map(|f| (f.start, f.end)).collect();
            let cmds = {
                let ed = ctx.editor.lock().unwrap();
                let tl = er_core::textedit::source_to_timeline(&ed.project, &track, &a.asset_id, &ranges, Time::from_secs(0.02));
                er_core::textedit::cut_commands(&tl, None)
            };
            let n = cmds.len();
            let mut r = edit_many(ctx, cmds, format!("Прибрано {n} слів-паразитів"))?;
            r.content = vec![json!({"type":"text","text": format!("Вирізано {n} фрагментів:\n{}", list.join("\n"))})];
            Ok(r)
        }
        "find_retakes" => {
            let a: AssetArg = parse(input)?;
            let ed = ctx.editor.lock().unwrap();
            let m = ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
            if m.analysis.transcript.is_empty() {
                return Err(ToolResult::error("транскрипту немає"));
            }
            let r = er_core::textedit::retakes(&m.analysis.transcript);
            if r.is_empty() {
                return Ok(ToolResult::text("Повторних дублів не знайдено", "Не знайдено. Перевір транскрипт сам: обірвані фрази, помилки, «ще раз»."));
            }
            let lines: Vec<String> = r.iter().map(|x| format!("вирізати {:.2}-{:.2} «{}» → лишається з {:.2} «{}»", x.bad.start.secs(), x.bad.end.secs(), x.bad.text, x.kept_at.secs(), x.kept_text)).collect();
            Ok(ToolResult::text(format!("Знайшов {} повторних дублів", r.len()), format!("Кандидати (секунди джерела; перевір і виріж через remove_source_ranges):\n{}", lines.join("\n"))))
        }
        "remove_source_ranges" => {
            let a: RemoveSourceRanges = parse(input)?;
            if a.ranges.is_empty() {
                return Err(ToolResult::error("ranges порожній"));
            }
            let ranges: Vec<(Time, Time)> = a.ranges.iter().filter(|r| r.end > r.start).map(|r| (t(r.start), t(r.end))).collect();
            let cmds = {
                let ed = ctx.editor.lock().unwrap();
                ed.project.asset(&a.asset_id).ok_or_else(|| ToolResult::error(format!("немає медіа {}", a.asset_id)))?;
                let track = asset_track(&ed.project, &a.asset_id, a.track_id.as_deref())?;
                let tl = er_core::textedit::source_to_timeline(&ed.project, &track, &a.asset_id, &ranges, t(a.padding_sec.unwrap_or(0.03)));
                er_core::textedit::cut_commands(&tl, if a.sync.unwrap_or(true) { None } else { Some(track.as_str()) })
            };
            if cmds.is_empty() {
                return Err(ToolResult::error("ці відрізки джерела не потрапляють у кліпи на таймлайні"));
            }
            let n = cmds.len();
            edit_many(ctx, cmds, format!("Вирізано {n} відрізків за текстом"))
        }
        "reframe" => {
            let a: ReframeArg = parse(input)?;
            let (w, h) = aspect_size(&a.aspect)?;
            let zoom = a.zoom.unwrap_or(1.0).clamp(1.0, 2.0);
            let auto = a.auto_focus.unwrap_or(true);
            let (settings, jobs) = {
                let ed = ctx.editor.lock().unwrap();
                let p = &ed.project;
                let mut s = p.settings.clone();
                s.width = w;
                s.height = h;
                let mut jobs = vec![];
                for tr in p.tracks.iter().filter(|t| t.kind == TrackKind::Video) {
                    for c in tr.clips.iter().filter(|c| !c.locked) {
                        let ClipKind::Media { asset, source_in } = &c.kind else { continue };
                        let Some(m) = p.asset(asset).filter(|m| m.has_video) else { continue };
                        jobs.push((c.id.clone(), PathBuf::from(&m.path), *source_in, c.source_len(), (m.width, m.height)));
                    }
                }
                (s, jobs)
            };
            let focus = tokio::task::spawn_blocking(move || {
                jobs.into_iter()
                    .map(|(id, path, s, l, src)| {
                        let c = if auto { er_media::inspect::subject_center(&path, s, l, 8).unwrap_or((0.5, 0.5)) } else { (0.5, 0.5) };
                        (id, src, c)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .map_err(|e| ToolResult::error(e.to_string()))?;
            let mut cmds = vec![Command::SetSettings { settings }];
            let mut notes = vec![];
            for (id, src, (cx, cy)) in focus {
                let framing = Framing::focus(src, (w, h), cx, cy, zoom);
                notes.push(format!("{id}: об'єкт ≈ x {:.0}%, y {:.0}% → зсув {:.2}, {:.2}", cx * 100.0, cy * 100.0, framing.pan_x, framing.pan_y));
                cmds.push(Command::SetFraming { clip: id, framing });
            }
            let mut r = edit_many(ctx, cmds, format!("Рефрейм у {}", a.aspect))?;
            r.content = vec![json!({"type":"text","text": format!("Формат {w}x{h}. Кадрування:\n{}\nПеревір render_preview_frames; зсув кліпа можна поправити через set_framing.", notes.join("\n"))})];
            Ok(r)
        }
        "check_timeline" => {
            let a: CheckArg = parse(input)?;
            let p = ctx.editor.lock().unwrap().project.clone();
            let mut v = json!({"duration_sec": r2(p.duration()), "issues": structural_issues(&p)});
            if a.render.unwrap_or(true) && p.duration() > Time::ZERO {
                let rc = tokio::task::spawn_blocking(move || er_media::inspect::render_check(&p)).await.map_err(|e| ToolResult::error(e.to_string()))?;
                match rc {
                    Ok(rc) => v["render"] = json!(rc),
                    Err(e) => v["render_error"] = json!(format!("{e:#}")),
                }
            }
            Ok(ToolResult::text("Перевірив монтаж", v.to_string()))
        }
        "set_frame_interpolation" => {
            let a: InterpToolArg = parse(input)?;
            let mode = match a.mode {
                InterpArg::None => FrameInterp::None,
                InterpArg::Blend => FrameInterp::Blend,
                InterpArg::OpticalFlow => FrameInterp::Flow,
            };
            edit(ctx, Command::SetFrameInterp { clip: a.clip_id, mode })
        }
        "remove_background" => {
            let a: BgRemoveArg = parse(input)?;
            if a.enabled == Some(false) {
                return edit(ctx, Command::SetBgRemove { clip: a.clip_id, bg: None });
            }
            let cur = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.bg_remove).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            let mut b = cur.unwrap_or_default();
            if let Some(v) = a.similarity {
                b.similarity = v;
            }
            if let Some(v) = a.softness {
                b.blend = v;
            }
            edit(ctx, Command::SetBgRemove { clip: a.clip_id, bg: Some(b) })
        }
        "track_object" => {
            let a: TrackObjectArg = parse(input)?;
            let p = ctx.editor.lock().unwrap().project.clone();
            p.clip(&a.clip_id).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            let clip = a.clip_id.clone();
            let (x, y, size) = (a.x.clamp(0.0, 1.0), a.y.clamp(0.0, 1.0), a.size.unwrap_or(0.08).clamp(0.02, 0.5));
            let f = tokio::task::spawn_blocking(move || er_media::track::follow(&p, &clip, t(a.at_sec), (x, y), size))
                .await
                .map_err(|e| ToolResult::error(e.to_string()))?
                .map_err(|e| ToolResult::error(format!("трекінг не вдався: {e:#}")))?;
            let (conf, n) = (f.confidence, f.points);
            let mut r = edit_many(ctx, vec![Command::SetKeys { clip: a.clip_id.clone(), param: Param::X, keys: f.x }, Command::SetKeys { clip: a.clip_id.clone(), param: Param::Y, keys: f.y }], format!("Трекінг {}", a.clip_id))?;
            r.content = vec![json!({"type":"text","text": format!("Готово: {n} ключів руху, об'єкт упевнено знайдено в {:.0}% кадрів.{}", conf * 100.0, if conf < 0.7 { " Об'єкт часто губився — перевір render_preview_frames; можна вказати точку точніше або більший size." } else { "" })})];
            Ok(r)
        }
        "export_timeline" => {
            let a: ExportInterchangeArg = parse(input)?;
            use er_core::interchange::Interchange;
            let f = match a.format {
                InterchangeArg::Fcpxml => Interchange::Fcpxml,
                InterchangeArg::Xml => Interchange::Xmeml,
                InterchangeArg::Edl => Interchange::Edl,
            };
            let (ex, path) = {
                let ed = ctx.editor.lock().unwrap();
                let p = &ed.project;
                let path = match a.path {
                    Some(x) => PathBuf::from(x),
                    None => {
                        let dir = p.media.first().and_then(|m| std::path::Path::new(&m.path).parent().map(|d| d.to_path_buf())).unwrap_or_else(std::env::temp_dir);
                        let safe: String = p.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect();
                        dir.join(format!("{}.{}", if safe.trim().is_empty() { "edit" } else { safe.trim() }, f.ext()))
                    }
                };
                (er_core::interchange::export(p, f), path)
            };
            std::fs::write(&path, &ex.text).map_err(|e| ToolResult::error(format!("не вдалося записати {}: {e}", path.display())))?;
            let note = if ex.warnings.is_empty() { String::new() } else { format!(" Не перенесено: {}.", ex.warnings.join("; ")) };
            Ok(ToolResult::text(format!("Збережено {}", path.display()), format!("Записано {} ({} байт).{note}", path.display(), ex.text.len())))
        }
        "chroma_key" => {
            let a: ChromaArg = parse(input)?;
            let cur = ctx.editor.lock().unwrap().project.clip(&a.clip_id).map(|c| c.chroma).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
            if a.enabled == Some(false) {
                return edit(ctx, Command::SetChromaKey { clip: a.clip_id, key: None });
            }
            let mut k = cur.unwrap_or_default();
            if let Some(c) = a.color.as_deref() {
                k.color = match c.to_lowercase().as_str() {
                    "green" | "зелений" => [0, 177, 64],
                    "blue" | "синій" => [0, 71, 187],
                    hex => parse_hex(hex).ok_or_else(|| ToolResult::error("color: green, blue або #rrggbb"))?,
                };
            }
            if let Some(v) = a.similarity {
                k.similarity = v;
            }
            if let Some(v) = a.softness {
                k.blend = v;
            }
            if let Some(v) = a.despill {
                k.despill = v;
            }
            edit(ctx, Command::SetChromaKey { clip: a.clip_id, key: Some(k.clamped()) })
        }
        "set_blend_mode" => {
            let a: BlendModeArg = parse(input)?;
            let mode = match a.mode {
                BlendArg::Normal => BlendMode::Normal,
                BlendArg::Multiply => BlendMode::Multiply,
                BlendArg::Screen => BlendMode::Screen,
                BlendArg::Overlay => BlendMode::Overlay,
                BlendArg::SoftLight => BlendMode::SoftLight,
                BlendArg::Add => BlendMode::Add,
                BlendArg::Lighten => BlendMode::Lighten,
                BlendArg::Darken => BlendMode::Darken,
                BlendArg::Difference => BlendMode::Difference,
            };
            edit(ctx, Command::SetTrackBlend { track: a.track_id, mode })
        }
        "stabilize" => {
            let a: StabilizeArg = parse(input)?;
            if a.enabled == Some(false) {
                return edit(ctx, Command::SetStabilize { clip: a.clip_id, stabilize: None });
            }
            let (cur, src) = {
                let ed = ctx.editor.lock().unwrap();
                let c = ed.project.clip(&a.clip_id).ok_or_else(|| ToolResult::error(format!("немає кліпа {}", a.clip_id)))?;
                let ClipKind::Media { asset, source_in } = &c.kind else {
                    return Err(ToolResult::error("стабілізація лише для відеокліпів"));
                };
                let path = ed.project.asset(asset).map(|x| x.path.clone()).unwrap_or_default();
                (c.stabilize.clone(), (PathBuf::from(path), *source_in, c.source_len()))
            };
            let mut st = cur.unwrap_or_default();
            if let Some(v) = a.strength {
                st.strength = v.clamp(0.0, 1.0);
            }
            if a.accurate.unwrap_or(true) {
                let (path, start, len) = src;
                let dir = std::env::temp_dir().join("edit-room-stab");
                let trf = dir.join(format!("{}-{}-{}.trf", a.clip_id, start.0, len.0));
                let trf2 = trf.clone();
                let r = tokio::task::spawn_blocking(move || {
                    std::fs::create_dir_all(&dir)?;
                    er_media::analyze::stabilize_analyze(&path, start, len, &trf2)
                })
                .await
                .map_err(|e| ToolResult::error(e.to_string()))?;
                match r {
                    Ok(()) => st.analysis = Some(StabAnalysis { trf: trf.to_string_lossy().into_owned(), start, len }),
                    Err(e) => return Err(ToolResult::error(format!("аналіз руху не вдався: {e:#}; можна accurate=false"))),
                }
            }
            edit(ctx, Command::SetStabilize { clip: a.clip_id, stabilize: Some(st) })
        }
        "export_subtitles" => {
            let a: ExportSubsArg = parse(input)?;
            let srt = er_core::srt::to_srt(&ctx.editor.lock().unwrap().project, a.track_id.as_deref());
            if srt.trim().is_empty() {
                return Err(ToolResult::error("немає текстових кліпів"));
            }
            let n = srt.matches(" --> ").count();
            Ok(ToolResult::text(format!("Субтитри SRT: {n}"), srt))
        }
        "import_subtitles" => {
            let a: ImportSubsArg = parse(input)?;
            let text = match (a.srt, a.path) {
                (Some(s), _) => s,
                (None, Some(p)) => std::fs::read_to_string(&p).map_err(|e| ToolResult::error(format!("не вдалося прочитати {p}: {e}")))?,
                (None, None) => return Err(ToolResult::error("потрібен path або srt")),
            };
            let off = t(a.offset_sec.unwrap_or(0.0));
            let items: Vec<_> = er_core::srt::parse_srt(&text).into_iter().map(|(s, e, x)| ((s + off).max(Time::ZERO), (e + off).max(Time::ZERO), x)).collect();
            if items.is_empty() {
                return Err(ToolResult::error("у SRT немає субтитрів"));
            }
            let track = {
                let mut ed = ctx.editor.lock().unwrap();
                ed.apply_merged(Command::AddTrack { kind: TrackKind::Text, name: Some("Субтитри".into()), index: None }, ctx.origin, ctx.merge.as_deref()).map_err(|e| ToolResult::error(e.to_string()))?.remove(0)
            };
            let style = TextStyle { size: 46.0, y: pos_y(a.position.unwrap_or(Position::Bottom)), background: true, outline: false, ..Default::default() };
            let cmds = er_core::srt::subtitle_commands(&track, &items, &style);
            let n = cmds.len();
            edit_many(ctx, cmds, format!("Імпортовано {n} субтитрів на доріжку {track}"))
        }
        "duplicate_clip" => {
            let a: ClipArg = parse(input)?;
            edit(ctx, Command::DuplicateClip { clip: a.clip_id })
        }
        "add_transition" => {
            let a: AddTransition = parse(input)?;
            let kind = match a.kind {
                TransitionArg::None => None,
                TransitionArg::Dissolve => Some(TransitionKind::Dissolve),
                TransitionArg::FadeBlack => Some(TransitionKind::FadeBlack),
                TransitionArg::SlideLeft => Some(TransitionKind::SlideLeft),
                TransitionArg::SlideRight => Some(TransitionKind::SlideRight),
                TransitionArg::Zoom => Some(TransitionKind::Zoom),
                TransitionArg::Wipe => Some(TransitionKind::Wipe),
                TransitionArg::Blur => Some(TransitionKind::Blur),
            };
            let transition = kind.map(|kind| Transition { kind, duration: t(a.duration_sec.unwrap_or(0.5)) });
            edit(ctx, Command::SetTransition { clip: a.clip_id, transition })
        }
        "apply_effect" => {
            let a: ApplyEffect = parse(input)?;
            let effect = match a.effect {
                EffectArg::ClearAll => return edit(ctx, Command::ClearEffects { clip: a.clip_id }),
                EffectArg::Color { exposure, contrast, saturation, temperature } => Effect::Color {
                    exposure: exposure.unwrap_or(0.0).clamp(-1.0, 1.0),
                    contrast: contrast.unwrap_or(0.0).clamp(-1.0, 1.0),
                    saturation: saturation.unwrap_or(0.0).clamp(-1.0, 1.0),
                    temperature: temperature.unwrap_or(0.0).clamp(-1.0, 1.0),
                },
                EffectArg::Blur { radius } => Effect::Blur { radius: radius.clamp(0.0, 50.0) },
                EffectArg::Sharpen { amount } => Effect::Sharpen { amount: amount.clamp(0.0, 3.0) },
                EffectArg::Vignette { amount } => Effect::Vignette { amount: amount.clamp(0.0, 1.0) },
                EffectArg::Zoom { from, to } => Effect::Zoom { from: from.clamp(1.0, 3.0), to: to.clamp(1.0, 3.0) },
                EffectArg::BlackAndWhite => Effect::BlackAndWhite,
            };
            edit(ctx, Command::AddEffect { clip: a.clip_id, effect })
        }
        "add_text" => {
            let a: AddText = parse(input)?;
            let track = match a.track_id {
                Some(id) => id,
                None => first_track(ctx, TrackKind::Text)?,
            };
            let style = TextStyle {
                size: a.size.unwrap_or(48.0).clamp(12.0, 200.0),
                background: a.background.unwrap_or(false),
                y: pos_y(a.position.unwrap_or(Position::Bottom)),
                align: match a.align {
                    Some(AlignArg::Left) => TextAlign::Left,
                    Some(AlignArg::Right) => TextAlign::Right,
                    _ => TextAlign::Center,
                },
                anim: match a.animation {
                    Some(TextAnimArg::Fade) => TextAnim::Fade,
                    Some(TextAnimArg::Slide) => TextAnim::Slide,
                    Some(TextAnimArg::Rise) => TextAnim::Rise,
                    _ => TextAnim::None,
                },
                color: match a.color.as_deref() {
                    Some(h) => parse_hex(h).map(|c| [c[0], c[1], c[2], 255]).ok_or_else(|| ToolResult::error("color: #rrggbb"))?,
                    None => [255, 255, 255, 255],
                },
                ..Default::default()
            };
            edit(ctx, Command::AddText { track, start: t(a.start_sec), duration: t(a.duration_sec), text: a.text, style: Some(style) })
        }
        "edit_text" => {
            let a: EditText = parse(input)?;
            edit(ctx, Command::EditText { clip: a.clip_id, text: Some(a.text), style: None })
        }
        "generate_captions" => {
            let a: GenerateCaptions = parse(input)?;
            let cmds = {
                let ed = ctx.editor.lock().unwrap();
                captions_commands(&ed.project, &a.asset_id, a.max_chars.unwrap_or(42), pos_y(a.position.unwrap_or(Position::Bottom))).map_err(ToolResult::error)?
            };
            let n = cmds.len();
            if n == 0 {
                return Err(ToolResult::error("немає фрагментів мови в кліпах цього файлу на таймлайні"));
            }
            edit_many(ctx, cmds, format!("Додано {n} субтитрів"))
        }
        "remove_silences" => {
            let a: RemoveSilences = parse(input)?;
            let cmds = {
                let ed = ctx.editor.lock().unwrap();
                silence_cuts(&ed.project, &a.track_id, a.min_sec.unwrap_or(0.6), a.padding_sec.unwrap_or(0.1), a.sync.unwrap_or(true)).map_err(ToolResult::error)?
            };
            let n = cmds.len();
            if n == 0 {
                return Ok(ToolResult::text("Пауз для видалення не знайдено", "Пауз, довших за поріг, у кліпах доріжки немає."));
            }
            edit_many(ctx, cmds, format!("Прибрано {n} пауз"))
        }
        "add_track" => {
            let a: AddTrack = parse(input)?;
            let kind = match a.kind {
                TrackKindArg::Video => TrackKind::Video,
                TrackKindArg::Audio => TrackKind::Audio,
                TrackKindArg::Text => TrackKind::Text,
            };
            edit(ctx, Command::AddTrack { kind, name: None, index: None })
        }
        "set_format" => {
            let a: SetFormat = parse(input)?;
            let (w, h) = aspect_size(&a.aspect)?;
            let mut s = ctx.editor.lock().unwrap().project.settings.clone();
            s.width = w;
            s.height = h;
            edit(ctx, Command::SetSettings { settings: s })
        }
        "add_marker" => {
            let a: AddMarker = parse(input)?;
            edit(ctx, Command::AddMarker { at: t(a.at_sec), label: a.label })
        }
        "propose_plan" => {
            let a: ProposePlan = parse(input)?;
            let mut r = ToolResult::text("Склав план", "План показано користувачу.");
            r.control = Some(Control::Plan(a.steps));
            Ok(r)
        }
        "ask_user" => {
            let a: AskUser = parse(input)?;
            let mut r = ToolResult::text(format!("Питання: {}", a.question), "");
            r.control = Some(Control::Ask(a.question));
            Ok(r)
        }
        "finish" => {
            let a: Finish = parse(input)?;
            let mut r = ToolResult::text("Завершив роботу", "OK");
            r.control = Some(Control::Finish(a.summary));
            Ok(r)
        }
        other => Err(ToolResult::error(format!("невідомий інструмент {other}"))),
    }
}

fn pos_y(p: Position) -> f32 {
    match p {
        Position::Top => 0.12,
        Position::Center => 0.5,
        Position::Bottom => 0.85,
    }
}

fn aspect_size(a: &str) -> Result<(u32, u32), ToolResult> {
    Ok(match a {
        "16:9" => (1920, 1080),
        "9:16" => (1080, 1920),
        "1:1" => (1080, 1080),
        "4:5" => (1080, 1350),
        other => return Err(ToolResult::error(format!("невідомі пропорції {other}; можна 16:9, 9:16, 1:1, 4:5"))),
    })
}

/// Доріжка, за кліпами якої переводимо час джерела в час таймлайну.
fn asset_track(p: &Project, asset: &str, track: Option<&str>) -> Result<String, ToolResult> {
    if let Some(t) = track {
        return p.track(t).map(|t| t.id.clone()).ok_or_else(|| ToolResult::error(format!("немає доріжки {t}")));
    }
    let has = |t: &&Track| t.clips.iter().any(|c| matches!(&c.kind, ClipKind::Media { asset: a, .. } if a == asset));
    p.tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video)
        .find(has)
        .or_else(|| p.tracks.iter().find(has))
        .map(|t| t.id.clone())
        .ok_or_else(|| ToolResult::error("цього файлу немає на таймлайні"))
}

/// Структурні проблеми монтажу без рендера.
pub fn structural_issues(p: &Project) -> Vec<String> {
    let mut out = vec![];
    let total = p.duration();
    // Дірки: моменти, де жодна видима відеодоріжка не має кліпа (чорний кадр).
    let mut spans: Vec<(Time, Time)> = p.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden).flat_map(|t| t.clips.iter().map(|c| (c.start, c.end()))).collect();
    spans.sort_by_key(|s| s.0);
    let video_end = spans.iter().map(|s| s.1).max().unwrap_or(Time::ZERO);
    if spans.is_empty() {
        out.push("немає жодного відеокліпа".into());
    } else {
        let mut at = Time::ZERO;
        for (s, e) in &spans {
            if *s - at > Time::from_secs(0.04) {
                out.push(format!("дірка (чорний кадр): {:.2}-{:.2} с", at.secs(), s.secs()));
            }
            at = at.max(*e);
        }
        if total - at > Time::from_secs(0.04) {
            out.push(format!("після {:.2} с немає відео до кінця ({:.2} с)", at.secs(), total.secs()));
        }
    }
    for tr in &p.tracks {
        for w in tr.clips.windows(2) {
            if w[1].start < w[0].end() - Time::from_secs(0.001) && w[1].transition_in.is_none() {
                out.push(format!("накладання на {}: {} і {}", tr.name, w[0].id, w[1].id));
            }
        }
        for c in &tr.clips {
            if c.duration < Time::from_secs(0.25) {
                out.push(format!("дуже короткий кліп {} ({:.2} с) на {}", c.id, c.duration.secs(), tr.name));
            }
            if let ClipKind::Media { asset, source_in } = &c.kind {
                match p.asset(asset) {
                    Some(m) if !std::path::Path::new(&m.path).exists() => out.push(format!("файл «{}» не знайдено на диску", m.name)),
                    Some(m) if *source_in + c.source_len() > m.duration + Time::from_secs(0.05) => out.push(format!("кліп {} виходить за кінець файлу «{}»", c.id, m.name)),
                    None => out.push(format!("кліп {} посилається на відсутнє медіа", c.id)),
                    _ => {}
                }
            }
            if tr.kind == TrackKind::Text && c.end() > video_end + Time::from_secs(0.05) {
                out.push(format!("текст {} триває після кінця відео", c.id));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn first_track(ctx: &ToolCtx, kind: TrackKind) -> Result<String, ToolResult> {
    let ed = ctx.editor.lock().unwrap();
    ed.project.tracks.iter().find(|t| t.kind == kind).map(|t| t.id.clone()).ok_or_else(|| ToolResult::error("немає доріжки потрібного типу; додай її через add_track"))
}

async fn frames_content(jobs: Vec<(PathBuf, f64, String)>) -> Result<Vec<Value>, ToolResult> {
    let results = tokio::task::spawn_blocking(move || {
        jobs.into_iter().map(|(p, s, label)| (label, er_media::frames::grab_jpeg(&p, Time::from_secs(s), FRAME_WIDTH))).collect::<Vec<_>>()
    })
    .await
    .map_err(|e| ToolResult::error(e.to_string()))?;
    let mut content = vec![];
    for (s, r) in results {
        match r {
            Ok(jpeg) => {
                content.push(json!({"type":"text","text": format!("Кадр {s}:")}));
                content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data": base64::engine::general_purpose::STANDARD.encode(jpeg)}}));
            }
            Err(e) => content.push(json!({"type":"text","text": format!("Кадр {s}: не вдалося отримати ({e})")})),
        }
    }
    Ok(content)
}

/// Який файл і який момент джерела видно на таймлайні в момент `at` (верхня видима відеодоріжка).
pub fn frame_source_at(p: &Project, at: Time) -> Option<(PathBuf, Time)> {
    for tr in p.tracks.iter().rev().filter(|t| t.kind == TrackKind::Video && !t.hidden) {
        if let Some(c) = tr.clips.iter().find(|c| c.start <= at && c.end() > at) {
            if let ClipKind::Media { asset, source_in } = &c.kind {
                let a = p.asset(asset)?;
                if a.has_video {
                    return Some((PathBuf::from(&a.path), *source_in + c.src_at(at - c.start)));
                }
            }
        }
    }
    None
}

pub fn project_summary(p: &Project) -> Value {
    json!({
        "name": p.name,
        "format": format!("{}x{} @ {:.3} fps", p.settings.width, p.settings.height, p.settings.fps()),
        "duration_sec": r2(p.duration()),
        "tracks": p.tracks.iter().map(|t| json!({"id": t.id, "kind": t.kind, "name": t.name, "clips": t.clips.len(), "end_sec": r2(t.end()), "muted": t.muted, "volume_db": ((20.0 * t.volume.max(1e-4).log10()) * 10.0).round() / 10.0, "pan": t.pan, "solo": t.solo, "ducking": t.duck, "blend": t.blend.ffmpeg()})).collect::<Vec<_>>(),
        "master_audio": p.master,
        "media": p.media.iter().map(|m| json!({"id": m.id, "name": m.name, "duration_sec": r2(m.duration)})).collect::<Vec<_>>(),
        "markers": p.markers.iter().map(|m| json!({"at": r2(m.at), "label": m.label})).collect::<Vec<_>>(),
    })
}

pub fn timeline_json(p: &Project, s: Time, e: Time) -> Value {
    let tracks: Vec<Value> = p
        .tracks
        .iter()
        .map(|t| {
            let clips: Vec<Value> = t
                .clips
                .iter()
                .filter(|c| c.end() > s && c.start < e)
                .map(|c| {
                    let mut v = json!({"id": c.id, "start": r2(c.start), "end": r2(c.end())});
                    match &c.kind {
                        ClipKind::Media { asset, source_in } => {
                            v["asset"] = json!(asset);
                            v["source"] = json!([r2(*source_in), r2(*source_in + c.source_len())]);
                        }
                        ClipKind::Text { text, .. } => v["text"] = json!(text),
                    }
                    if (c.speed - 1.0).abs() > 1e-6 {
                        v["speed"] = json!(c.speed);
                    }
                    if !c.speed_curve.is_empty() {
                        v["speed_curve"] = json!(c.speed_curve.iter().map(|p| [p.pos, p.speed]).collect::<Vec<_>>());
                    }
                    if !c.transform.is_default() {
                        v["transform"] = json!(c.transform);
                    }
                    if !c.audio_fx.is_default() {
                        v["audio_fx"] = json!(c.audio_fx);
                    }
                    if !c.grade.is_default() {
                        v["color_grade"] = json!(c.grade);
                    }
                    if let Some(k) = c.chroma {
                        v["chroma_key"] = json!({"color": format!("#{:02x}{:02x}{:02x}", k.color[0], k.color[1], k.color[2]), "similarity": k.similarity, "softness": k.blend});
                    }
                    if !c.interp.is_none() {
                        v["frame_interpolation"] = json!(c.interp);
                    }
                    if c.bg_remove.is_some() {
                        v["background_removed"] = json!(true);
                    }
                    if let Some(st) = &c.stabilize {
                        v["stabilize"] = json!({"strength": st.strength, "accurate": st.analysis.is_some()});
                    }
                    if !c.keys.is_empty() {
                        // Ключі в часі таймлайну.
                        let k: serde_json::Map<String, Value> = c
                            .keys
                            .iter()
                            .map(|(p, ks)| (format!("{p:?}").to_lowercase(), json!(ks.iter().map(|k| [r2(c.start + k.at), k.value as f64]).collect::<Vec<_>>())))
                            .collect();
                        v["keyframes"] = Value::Object(k);
                    }
                    if (c.volume - 1.0).abs() > 1e-6 && matches!(c.kind, ClipKind::Media { .. }) {
                        v["volume"] = json!(c.volume);
                    }
                    if let Some(tr) = c.transition_in {
                        v["transition_in"] = json!({"kind": tr.kind, "sec": r2(tr.duration)});
                    }
                    if !c.effects.is_empty() {
                        v["effects"] = json!(c.effects);
                    }
                    if c.locked {
                        v["locked_by_user"] = json!(true);
                    }
                    if c.origin == EditOrigin::User {
                        v["edited_by"] = json!("user");
                    }
                    v
                })
                .collect();
            json!({"track": t.id, "kind": t.kind, "clips": clips})
        })
        .collect();
    json!({"range": [r2(s), r2(e)], "tracks": tracks})
}

/// Команди CutRange для пауз у кліпах доріжки. Ідемо з кінця, щоб координати не зсувались.
pub fn silence_cuts(p: &Project, track: &str, min_sec: f64, pad: f64, sync: bool) -> Result<Vec<Command>, String> {
    let tr = p.track(track).ok_or(format!("немає доріжки {track}"))?;
    let mut ranges: Vec<(Time, Time)> = vec![];
    for c in &tr.clips {
        if c.locked {
            continue;
        }
        let ClipKind::Media { asset, source_in } = &c.kind else { continue };
        let Some(a) = p.asset(asset) else { continue };
        let src_end = *source_in + c.source_len();
        for (s0, s1) in &a.analysis.silences {
            let s = (*s0 + t(pad)).max(*source_in);
            let e = (*s1 - t(pad)).min(src_end);
            if e - s < t(min_sec - 2.0 * pad).max(t(0.05)) {
                continue;
            }
            // джерело -> таймлайн
            let ts = c.start + (s - *source_in).scale(1.0 / c.speed);
            let te = c.start + (e - *source_in).scale(1.0 / c.speed);
            ranges.push((ts, te));
        }
    }
    ranges.sort_by_key(|r| r.0);
    Ok(er_core::textedit::cut_commands(&ranges, (!sync).then_some(track)))
}

/// Субтитри для кліпів файлу на першій відеодоріжці.
pub fn captions_commands(p: &Project, asset: &str, max_chars: usize, y: f32) -> Result<Vec<Command>, String> {
    let a = p.asset(asset).ok_or(format!("немає медіа {asset}"))?;
    if a.analysis.transcript.is_empty() {
        return Err("транскрипту немає".into());
    }
    let text_track = p.tracks.iter().find(|t| t.kind == TrackKind::Text).ok_or("немає текстової доріжки")?;
    let vtrack = p.tracks.iter().find(|t| t.kind == TrackKind::Video).ok_or("немає відеодоріжки")?;
    let style = TextStyle { y, background: true, ..Default::default() };
    let mut out = vec![];
    for c in &vtrack.clips {
        let ClipKind::Media { asset: ca, source_in } = &c.kind else { continue };
        if ca != asset {
            continue;
        }
        let src_end = *source_in + c.source_len();
        for w in &a.analysis.transcript {
            let s = w.start.max(*source_in);
            let e = w.end.min(src_end);
            if e <= s {
                continue;
            }
            let ts = c.start + (s - *source_in).scale(1.0 / c.speed);
            let te = c.start + (e - *source_in).scale(1.0 / c.speed);
            for (i, chunk) in wrap(&w.text, max_chars).iter().enumerate() {
                let _ = i;
                out.push((ts, te, chunk.clone()));
            }
        }
    }
    // Якщо сегмент розбито на кілька рядків — ділимо час порівну.
    let mut cmds = vec![];
    let mut i = 0;
    while i < out.len() {
        let (s, e, _) = out[i];
        let group: Vec<_> = out[i..].iter().take_while(|x| x.0 == s && x.1 == e).cloned().collect();
        let n = group.len() as i64;
        let step = Time((e - s).0 / n);
        for (k, (_, _, text)) in group.iter().enumerate() {
            let st = s + Time(step.0 * k as i64);
            let en = if k as i64 == n - 1 { e } else { st + step };
            if en > st && !cmds.iter().any(|c: &Command| matches!(c, Command::AddText { start, .. } if *start == st)) {
                cmds.push(Command::AddText { track: text_track.id.clone(), start: st, duration: en - st, text: text.clone(), style: Some(style.clone()) });
            }
        }
        i += group.len();
    }
    // Прибираємо накладання з уже наявними текстами (не чіпаємо роботу людини).
    cmds.retain(|c| match c {
        Command::AddText { start, duration, .. } => !text_track.clips.iter().any(|x| x.start < *start + *duration && x.end() > *start),
        _ => true,
    });
    Ok(cmds)
}

fn wrap(text: &str, max: usize) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    for w in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + w.chars().count() > max {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (ToolCtx, String, String) {
        let mut e = Editor::new(Project::new("t"));
        let mut asset = MediaAsset {
            id: String::new(),
            path: "/nonexistent.mp4".into(),
            name: "a.mp4".into(),
            duration: t(30.0),
            has_video: true,
            has_audio: true,
            width: 1920,
            height: 1080,
            analysis: Default::default(),
        };
        asset.analysis.silences = vec![(t(5.0), t(7.0)), (t(20.0), t(20.3))];
        asset.analysis.transcript = vec![
            Word { start: t(1.0), end: t(4.0), text: "Привіт усім, сьогодні ми змонтуємо відео за допомогою агента".into() },
            Word { start: t(8.0), end: t(9.0), text: "Поїхали".into() },
        ];
        let m = e.apply(Command::ImportMedia { asset }, EditOrigin::User).unwrap()[0].clone();
        let v = e.project.tracks[0].id.clone();
        (ToolCtx { editor: Arc::new(Mutex::new(e)), origin: EditOrigin::Agent { run: 1 }, merge: None }, m, v)
    }

    #[test]
    fn schemas_are_objects() {
        let defs = definitions();
        assert!(defs.len() > 20);
        for d in defs {
            assert_eq!(d["input_schema"]["type"], "object", "{}", d["name"]);
        }
    }

    #[tokio::test]
    async fn edit_tools_and_silences_and_captions() {
        let (ctx, m, v) = setup();
        let r = execute("add_clip", &json!({"track_id": v, "asset_id": m, "source_start_sec": 0.0, "source_end_sec": 10.0}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let r = execute("remove_silences", &json!({"track_id": v}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        {
            let ed = ctx.editor.lock().unwrap();
            // 10 с мінус пауза 5.1–6.9 (1.8 с)
            assert!((ed.project.duration().secs() - 8.2).abs() < 1e-6, "{}", ed.project.duration());
            assert!(ed.project.tracks[0].clips.iter().all(|c| c.origin == EditOrigin::Agent { run: 1 }));
        }
        let r = execute("generate_captions", &json!({"asset_id": m}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let ed = ctx.editor.lock().unwrap();
        let texts = &ed.project.tracks[2].clips;
        assert!(texts.len() >= 3, "{}", texts.len());
        // "Поїхали" у джерелі 8.0–9.0 після вирізання 1.8 с стоїть на 6.2–7.2.
        let last = texts.last().unwrap();
        assert!((last.start.secs() - 6.2).abs() < 1e-6, "{}", last.start);
    }

    #[tokio::test]
    async fn errors_are_reported_not_panics() {
        let (ctx, _m, _v) = setup();
        let r = execute("split_clip", &json!({"clip_id": "c999", "at_sec": 1.0}), &ctx).await;
        assert!(r.is_error);
        let r = execute("split_clip", &json!({"clip": 1}), &ctx).await;
        assert!(r.is_error);
        let r = execute("split_clip", &json!({"__invalid_json": "{"}), &ctx).await;
        assert!(r.is_error);
        let r = execute("finish", &json!({"summary": "Готово"}), &ctx).await;
        assert_eq!(r.control, Some(Control::Finish("Готово".into())));
    }

    #[tokio::test]
    async fn compositing_and_subtitle_tools() {
        let (ctx, m, v) = setup();
        let r = execute("add_clip", &json!({"track_id": v, "asset_id": m, "source_start_sec": 0.0, "source_end_sec": 10.0}), &ctx).await;
        let clip = r.changed[0].clone();
        let r = execute("chroma_key", &json!({"clip_id": clip, "color": "#0047bb", "similarity": 0.3}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let r = execute("set_blend_mode", &json!({"track_id": v, "mode": "screen"}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let r = execute("stabilize", &json!({"clip_id": clip, "strength": 0.8, "accurate": false}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        {
            let ed = ctx.editor.lock().unwrap();
            let c = ed.project.clip(&clip).unwrap();
            assert_eq!(c.chroma.unwrap().color, [0, 0x47, 0xbb]);
            assert_eq!(c.stabilize.as_ref().unwrap().strength, 0.8);
            assert_eq!(ed.project.tracks[0].blend, BlendMode::Screen);
        }
        let srt = "1\n00:00:01,000 --> 00:00:02,500\nПривіт\n\n2\n00:00:03,000 --> 00:00:04,000\nСвіт\n";
        let r = execute("import_subtitles", &json!({"srt": srt, "offset_sec": 1.0}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let r = execute("add_text", &json!({"start_sec": 6.0, "duration_sec": 2.0, "text": "Ім'я", "align": "left", "animation": "slide", "color": "#ffd60a"}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        let r = execute("export_subtitles", &json!({}), &ctx).await;
        let body = r.content[0]["text"].as_str().unwrap();
        assert!(body.contains("00:00:02,000 --> 00:00:03,500") && body.contains("Ім'я"), "{body}");
    }

    #[tokio::test]
    async fn text_based_editing_tools() {
        let (ctx, m, v) = setup();
        {
            let mut ed = ctx.editor.lock().unwrap();
            let w = |s: f64, e: f64, x: &str| Word { start: t(s), end: t(e), text: x.into() };
            let mut a = ed.project.asset(&m).unwrap().clone();
            a.analysis.words = vec![w(1.0, 1.4, " Привіт"), w(1.5, 2.0, " е-е"), w(2.1, 2.5, " всім")];
            a.analysis.transcript = vec![w(10.0, 12.0, "Сьогодні ми почнемо"), w(12.5, 16.0, "Сьогодні ми почнемо з монтажу.")];
            ed.project.media[0] = a;
        }
        execute("add_clip", &json!({"track_id": v, "asset_id": m, "source_start_sec": 0.0, "source_end_sec": 20.0}), &ctx).await;
        // Звук того самого файлу на аудіодоріжці — має різатися синхронно.
        let at = ctx.editor.lock().unwrap().project.tracks[1].id.clone();
        execute("add_clip", &json!({"track_id": at, "asset_id": m, "source_start_sec": 0.0, "source_end_sec": 20.0}), &ctx).await;
        let r = execute("remove_filler_words", &json!({"asset_id": m, "dry_run": true}), &ctx).await;
        assert!(r.content[0]["text"].as_str().unwrap().contains("1.50-2.00"), "{:?}", r.content);
        let r = execute("remove_filler_words", &json!({"asset_id": m}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        {
            let ed = ctx.editor.lock().unwrap();
            let d = 20.0 - 0.54;
            assert!((ed.project.tracks[0].end().secs() - d).abs() < 1e-3, "{}", ed.project.tracks[0].end());
            assert_eq!(ed.project.tracks[0].end(), ed.project.tracks[1].end());
        }
        let r = execute("find_retakes", &json!({"asset_id": m}), &ctx).await;
        assert!(r.content[0]["text"].as_str().unwrap().contains("вирізати 10.00-12.50"), "{:?}", r.content);
        let r = execute("remove_source_ranges", &json!({"asset_id": m, "ranges": [{"start": 10.0, "end": 12.5}], "padding_sec": 0.0}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        {
            let ed = ctx.editor.lock().unwrap();
            assert!((ed.project.tracks[0].end().secs() - (20.0 - 0.54 - 2.5)).abs() < 1e-3, "{}", ed.project.tracks[0].end());
        }
        let r = execute("reframe", &json!({"aspect": "9:16", "auto_focus": false}), &ctx).await;
        assert!(!r.is_error, "{:?}", r.content);
        {
            let ed = ctx.editor.lock().unwrap();
            assert_eq!((ed.project.settings.width, ed.project.settings.height), (1080, 1920));
            assert!(ed.project.tracks[0].clips.iter().all(|c| c.framing.mode == FitMode::Fill));
        }
        let r = execute("check_timeline", &json!({"render": false}), &ctx).await;
        let body = r.content[0]["text"].as_str().unwrap();
        assert!(body.contains("не знайдено на диску"), "{body}");
    }

    #[tokio::test]
    async fn exports_timeline_files() {
        let (ctx, m, v) = setup();
        execute("add_clip", &json!({"track_id": v, "asset_id": m, "source_start_sec": 1.0, "source_end_sec": 5.0}), &ctx).await;
        let dir = std::env::temp_dir().join(format!("er-xch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (f, ext) in [("fcpxml", "fcpxml"), ("xml", "xml"), ("edl", "edl")] {
            let path = dir.join(format!("t.{ext}"));
            let r = execute("export_timeline", &json!({"format": f, "path": path}), &ctx).await;
            assert!(!r.is_error, "{:?}", r.content);
            assert!(std::fs::read_to_string(&path).unwrap().len() > 100);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wraps() {
        assert_eq!(wrap("один два три чотири", 9), vec!["один два", "три", "чотири"]);
    }
}
