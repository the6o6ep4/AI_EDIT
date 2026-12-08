//! Команди редагування. Через них проходить КОЖНА зміна проєкту: кнопки UI,
//! гарячі клавіші та інструменти агента викликають ті самі команди.

use crate::audio::{AudioFx, MasterAudio};
use crate::compose::{BgRemove, BlendMode, ChromaKey, FrameInterp, Stabilize};
use crate::grade::Grade;
use crate::keys::{self, Ease, Key, Keyframes, Param, SpeedPoint, Transform};
use crate::model::*;
use crate::time::Time;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq)]
pub enum EditError {
    #[error("не знайдено: {0}")]
    NotFound(String),
    #[error("неправильний аргумент: {0}")]
    Invalid(String),
    #[error("кліпи перекриваються на доріжці {track}: {a} і {b}")]
    Overlap { track: String, a: String, b: String },
    #[error("кліп {0} заблоковано користувачем")]
    Locked(String),
}

type R<T> = Result<T, EditError>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// `index = None`: відео — над іншими відеодоріжками, текст — нагору, аудіо — вниз.
    AddTrack {
        kind: TrackKind,
        name: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Видалити доріжку разом з кліпами.
    RemoveTrack { track: String },
    RenameTrack { track: String, name: String },
    /// Перемістити доріжку на позицію `index` (0 — нагорі). Верхні відеодоріжки перекривають нижні.
    MoveTrack { track: String, index: usize },
    SetTrackState {
        track: String,
        #[serde(default)]
        muted: Option<bool>,
        #[serde(default)]
        hidden: Option<bool>,
        #[serde(default)]
        locked: Option<bool>,
    },
    /// Обрізання зі зсувом: наступні кліпи доріжки підтягуються, порожнеч не лишається.
    /// `start` — новий початок вмісту (кліп лишається на місці), `end` — новий кінець.
    RippleTrim { clip: String, start: Option<Time>, end: Option<Time> },
    /// Зміщення стику між кліпом і наступним суміжним: обидва змінюються, загальна тривалість та сама.
    RollEdit { clip: String, at: Time },
    /// Прокрутка: інший фрагмент джерела в тих самих межах на таймлайні.
    Slip { clip: String, delta: Time },
    /// Ковзання: кліп рухається між сусідами, сусіди подовжуються/вкорочуються.
    Slide { clip: String, delta: Time },
    /// Зміна швидкості розтягуванням: нові межі кліпа, швидкість перераховується.
    RateStretch { clip: String, start: Option<Time>, end: Option<Time> },
    ImportMedia { asset: MediaAsset },
    SetAnalysis { asset: String, analysis: MediaAnalysis },
    /// `start = None` — додати в кінець доріжки.
    AddClip { track: String, asset: String, source_in: Time, source_out: Time, start: Option<Time> },
    AddText { track: String, start: Time, duration: Time, text: String, style: Option<TextStyle> },
    EditText { clip: String, text: Option<String>, style: Option<TextStyle> },
    SplitClip { clip: String, at: Time },
    /// Нові межі кліпа на таймлайні. Зсув лівого краю зсуває і `source_in`.
    TrimClip { clip: String, start: Option<Time>, end: Option<Time> },
    MoveClip { clip: String, track: Option<String>, start: Time },
    DeleteClips { clips: Vec<String>, ripple: bool },
    /// Вирізає діапазон таймлайну на доріжці (або на всіх, якщо `track = None`).
    CutRange { track: Option<String>, start: Time, end: Time, ripple: bool },
    SetSpeed { clip: String, speed: f64 },
    SetVolume { clip: String, volume: f32 },
    SetOpacity { clip: String, opacity: f32 },
    SetTransition { clip: String, transition: Option<Transition> },
    AddEffect { clip: String, effect: Effect },
    ClearEffects { clip: String },
    /// Замінити параметри ефекту за індексом.
    UpdateEffect { clip: String, index: usize, effect: Effect },
    RemoveEffect { clip: String, index: usize },
    SetClipLocked { clip: String, locked: bool },
    /// Плавна поява / згасання звуку кліпа.
    SetFades { clip: String, fade_in: Time, fade_out: Time },
    SetFraming { clip: String, framing: Framing },
    /// Статична трансформація: зсув (частки кадру), масштаб, поворот у градусах.
    SetTransform { clip: String, transform: Transform },
    /// Додати або замінити ключовий кадр параметра в локальний момент `at` (0 = початок кліпа).
    SetKey {
        clip: String,
        param: Param,
        at: Time,
        value: f32,
        #[serde(default)]
        ease: Option<Ease>,
    },
    RemoveKey { clip: String, param: Param, at: Time },
    /// Замінити всі ключі параметра (напр. рух за трекінгом). Порожній список — прибрати анімацію.
    SetKeys { clip: String, param: Param, keys: Vec<Key> },
    /// Прибрати всі ключі параметра (або всі ключі кліпа, якщо `param = None`).
    ClearKeys {
        clip: String,
        #[serde(default)]
        param: Option<Param>,
    },
    /// Крива швидкості (speed ramp). Вміст кліпа лишається тим самим, тривалість
    /// перераховується, наступні кліпи доріжки зсуваються. Порожній список — стала швидкість.
    SetSpeedCurve { clip: String, points: Vec<SpeedPoint> },
    /// Мікшер доріжки: гучність (1 = 0 дБ, до 4), панорама -1..1, соло, дакінг (0 — вимкнути).
    SetTrackMix {
        track: String,
        #[serde(default)]
        volume: Option<f32>,
        #[serde(default)]
        pan: Option<f32>,
        #[serde(default)]
        solo: Option<bool>,
        #[serde(default)]
        duck: Option<f32>,
    },
    /// Звукові ефекти кліпа (повністю замінюють попередні).
    SetAudioFx { clip: String, fx: AudioFx },
    SetMaster { master: MasterAudio },
    /// Хромакей кліпа (`None` — вимкнути).
    SetChromaKey { clip: String, key: Option<ChromaKey> },
    /// Стабілізація кліпа (`None` — вимкнути).
    SetStabilize { clip: String, stabilize: Option<Stabilize> },
    /// Режим накладання відеодоріжки.
    SetTrackBlend { track: String, mode: BlendMode },
    /// Проміжні кадри при сповільненні.
    SetFrameInterp { clip: String, mode: FrameInterp },
    /// Вирізання нерухомого фону (`None` — вимкнути).
    SetBgRemove { clip: String, bg: Option<BgRemove> },
    /// Кольорокорекція кліпа (повністю замінює попередню).
    SetGrade { clip: String, grade: Grade },
    /// Копія кліпа одразу після нього (або в кінці доріжки, якщо місця немає).
    DuplicateClip { clip: String },
    AddMarker { at: Time, label: String },
    RemoveMarker { marker: String },
    SetSettings { settings: Settings },
}

impl Command {
    /// Людський опис команди для журналу та стрічки агента.
    pub fn describe(&self) -> String {
        use Command::*;
        match self {
            AddTrack { kind, .. } => format!("Додано доріжку ({kind:?})"),
            RemoveTrack { track } => format!("Видалено доріжку {track}"),
            RenameTrack { track, name } => format!("Доріжка {track} → «{}»", short(name)),
            MoveTrack { track, index } => format!("Доріжка {track} на позицію {index}"),
            SetTrackState { track, .. } => format!("Стан доріжки {track}"),
            RippleTrim { clip, .. } => format!("Обрізано зі зсувом {clip}"),
            RollEdit { clip, at } => format!("Стик після {clip} → {at}"),
            Slip { clip, .. } => format!("Прокрутка вмісту {clip}"),
            Slide { clip, .. } => format!("Ковзання {clip}"),
            RateStretch { clip, .. } => format!("Розтягнуто швидкість {clip}"),
            ImportMedia { asset } => format!("Імпортовано «{}»", asset.name),
            SetAnalysis { asset, .. } => format!("Оновлено аналіз {asset}"),
            AddClip { track, asset, source_in, source_out, .. } => {
                format!("Додано {asset} [{source_in}–{source_out}] на {track}")
            }
            AddText { text, start, .. } => format!("Додано текст «{}» на {start}", short(text)),
            EditText { clip, .. } => format!("Змінено текст {clip}"),
            SplitClip { clip, at } => format!("Розрізано {clip} на {at}"),
            TrimClip { clip, .. } => format!("Обрізано {clip}"),
            MoveClip { clip, start, .. } => format!("Переміщено {clip} на {start}"),
            DeleteClips { clips, ripple } => {
                format!("Видалено {}{}", clips.join(", "), if *ripple { " (зі зсувом)" } else { "" })
            }
            CutRange { start, end, .. } => format!("Вирізано {start}–{end}"),
            SetSpeed { clip, speed } => format!("Швидкість {clip} = {speed}x"),
            SetVolume { clip, volume } => format!("Гучність {clip} = {:.0}%", volume * 100.0),
            SetOpacity { clip, opacity } => format!("Прозорість {clip} = {:.0}%", opacity * 100.0),
            SetTransition { clip, transition } => match transition {
                Some(t) => format!("Перехід {:?} перед {clip}", t.kind),
                None => format!("Прибрано перехід перед {clip}"),
            },
            AddEffect { clip, effect } => format!("Ефект {} на {clip}", effect_name(effect)),
            ClearEffects { clip } => format!("Прибрано ефекти з {clip}"),
            UpdateEffect { clip, effect, .. } => format!("Налаштовано {} на {clip}", effect_name(effect)),
            RemoveEffect { clip, .. } => format!("Прибрано ефект з {clip}"),
            SetClipLocked { clip, locked } => format!("{} {clip}", if *locked { "Заблоковано" } else { "Розблоковано" }),
            SetFades { clip, .. } => format!("Згасання звуку {clip}"),
            SetFraming { clip, framing } => format!("Кадрування {clip} ({:?}, x{:.2})", framing.mode, framing.zoom),
            DuplicateClip { clip } => format!("Дубльовано {clip}"),
            SetTransform { clip, .. } => format!("Трансформація {clip}"),
            SetGrade { clip, .. } => format!("Колір {clip}"),
            SetTrackMix { track, .. } => format!("Мікшер {track}"),
            SetAudioFx { clip, .. } => format!("Звукові ефекти {clip}"),
            SetMaster { .. } => "Майстер-звук".to_string(),
            SetChromaKey { clip, key } => format!("Хромакей {clip}: {}", if key.is_some() { "увімкнено" } else { "вимкнено" }),
            SetStabilize { clip, stabilize } => format!("Стабілізація {clip}: {}", if stabilize.is_some() { "увімкнено" } else { "вимкнено" }),
            SetTrackBlend { track, mode } => format!("Накладання {track}: {}", mode.label()),
            SetFrameInterp { clip, mode } => format!("Проміжні кадри {clip}: {}", mode.label()),
            SetBgRemove { clip, bg } => format!("Вирізання фону {clip}: {}", if bg.is_some() { "увімкнено" } else { "вимкнено" }),
            SetKey { clip, param, at, value, .. } => format!("Ключ «{}» = {value:.2} на {at} у {clip}", param.label()),
            SetKeys { clip, param, keys } => format!("{} ключів «{}» у {clip}", keys.len(), param.label()),
            RemoveKey { clip, param, at } => format!("Прибрано ключ «{}» на {at} у {clip}", param.label()),
            ClearKeys { clip, param } => match param {
                Some(p) => format!("Прибрано анімацію «{}» у {clip}", p.label()),
                None => format!("Прибрано всі анімації {clip}"),
            },
            SetSpeedCurve { clip, points } => {
                if points.is_empty() { format!("Стала швидкість {clip}") } else { format!("Крива швидкості {clip}") }
            }
            AddMarker { at, label } => format!("Маркер «{}» на {at}", short(label)),
            RemoveMarker { marker } => format!("Видалено маркер {marker}"),
            SetSettings { settings } => format!("Формат {}x{}", settings.width, settings.height),
        }
    }

    /// Застосовує команду. Повертає ID змінених/створених об'єктів.
    /// Виконується на копії проєкту (див. `Editor`), тож помилка нічого не ламає.
    pub fn apply(&self, p: &mut Project, origin: EditOrigin) -> R<Vec<String>> {
        use Command::*;
        let changed = match self {
            AddTrack { kind, name, index } => {
                let id = p.new_id("t");
                let prefix = match kind {
                    TrackKind::Video => "Відео",
                    TrackKind::Audio => "Аудіо",
                    TrackKind::Text => "Текст",
                };
                let mut n = p.tracks.iter().filter(|t| t.kind == *kind).count() + 1;
                while p.tracks.iter().any(|t| t.name == format!("{prefix} {n}")) {
                    n += 1;
                }
                let at = index.unwrap_or(match kind {
                    TrackKind::Video => p.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap_or_else(|| p.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap_or(p.tracks.len())),
                    TrackKind::Text => 0,
                    TrackKind::Audio => p.tracks.len(),
                });
                let t = Track::new(id.clone(), *kind, name.clone().unwrap_or(format!("{prefix} {n}")));
                p.tracks.insert(at.min(p.tracks.len()), t);
                vec![id]
            }
            RemoveTrack { track } => {
                let i = p.tracks.iter().position(|t| &t.id == track).ok_or_else(|| nf(track))?;
                if let Some(c) = p.tracks[i].clips.iter().find(|c| c.locked) {
                    return Err(EditError::Locked(c.id.clone()));
                }
                if p.tracks[i].locked {
                    return Err(EditError::Locked(track.clone()));
                }
                p.tracks.remove(i);
                vec![track.clone()]
            }
            RenameTrack { track, name } => {
                if name.trim().is_empty() {
                    return Err(EditError::Invalid("назва не може бути порожньою".into()));
                }
                p.track_mut(track).ok_or_else(|| nf(track))?.name = name.trim().to_string();
                vec![track.clone()]
            }
            MoveTrack { track, index } => {
                let i = p.tracks.iter().position(|t| &t.id == track).ok_or_else(|| nf(track))?;
                let t = p.tracks.remove(i);
                p.tracks.insert((*index).min(p.tracks.len()), t);
                vec![track.clone()]
            }
            SetTrackState { track, muted, hidden, locked } => {
                let t = p.track_mut(track).ok_or_else(|| nf(track))?;
                if let Some(m) = muted {
                    t.muted = *m;
                }
                if let Some(h) = hidden {
                    t.hidden = *h;
                }
                if let Some(l) = locked {
                    t.locked = *l;
                }
                vec![track.clone()]
            }
            RippleTrim { clip, start, end } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                editable(p, clip)?;
                let c = p.tracks[ti].clips[ci].clone();
                let (old_start, old_end) = (c.start, c.end());
                // Скільки знімаємо/додаємо з голови і хвоста.
                let head = start.map(|s| s - old_start).unwrap_or(Time::ZERO);
                let tail = end.map(|e| e - old_end).unwrap_or(Time::ZERO);
                let new_dur = c.duration - head + tail;
                if new_dur <= Time::ZERO {
                    return Err(EditError::Invalid("кліп став би порожнім".into()));
                }
                let shift = tail - head;
                {
                    let cm = &mut p.tracks[ti].clips[ci];
                    cm.reshape(head, new_dur).map_err(EditError::Invalid)?;
                    // Кліп лишається на місці, змінюється лише вміст.
                    cm.start = old_start;
                    cm.origin = origin;
                }
                check_source_bounds(p, clip)?;
                let mut changed = vec![clip.clone()];
                for o in p.tracks[ti].clips.iter_mut().filter(|o| o.id != *clip && o.start >= old_end) {
                    if o.locked {
                        return Err(EditError::Locked(o.id.clone()));
                    }
                    o.start = o.start + shift;
                    changed.push(o.id.clone());
                }
                p.tracks[ti].sort();
                changed
            }
            RollEdit { clip, at } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                editable(p, clip)?;
                let left = p.tracks[ti].clips[ci].clone();
                let cut = left.end();
                let ri = p.tracks[ti].clips.iter().position(|o| o.id != left.id && (o.start - cut).0.abs() <= FRAME_EPS).ok_or_else(|| EditError::Invalid(format!("після {clip} немає суміжного кліпа")))?;
                let right_id = p.tracks[ti].clips[ri].id.clone();
                editable(p, &right_id)?;
                let d = *at - cut;
                if *at <= left.start || *at >= p.tracks[ti].clips[ri].end() {
                    return Err(EditError::Invalid("стик має лишатися всередині обох кліпів".into()));
                }
                p.tracks[ti].clips[ci].reshape(Time::ZERO, left.duration + d).map_err(EditError::Invalid)?;
                p.tracks[ti].clips[ci].origin = origin;
                let r = &mut p.tracks[ti].clips[ri];
                let rd = r.duration - d;
                r.reshape(d, rd).map_err(|e| EditError::Invalid(format!("наступний кліп: {e}")))?;
                r.origin = origin;
                check_source_bounds(p, clip)?;
                check_source_bounds(p, &right_id)?;
                vec![clip.clone(), right_id]
            }
            Slip { clip, delta } => {
                let c = editable(p, clip)?;
                let speed = c.speed;
                match &mut c.kind {
                    ClipKind::Media { source_in, .. } => {
                        let ns = *source_in + delta.scale(speed);
                        if ns < Time::ZERO {
                            return Err(EditError::Invalid("далі початку медіа прокрутити не можна".into()));
                        }
                        *source_in = ns;
                    }
                    _ => return Err(EditError::Invalid("прокрутка лише для медіакліпів".into())),
                }
                c.origin = origin;
                check_source_bounds(p, clip)?;
                vec![clip.clone()]
            }
            Slide { clip, delta } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                editable(p, clip)?;
                let c = p.tracks[ti].clips[ci].clone();
                let d = *delta;
                if c.start + d < Time::ZERO {
                    return Err(EditError::Invalid("кліп не може початися раніше нуля".into()));
                }
                let prev = p.tracks[ti].clips.iter().position(|o| o.id != c.id && (o.end() - c.start).0.abs() <= FRAME_EPS);
                let next = p.tracks[ti].clips.iter().position(|o| o.id != c.id && (o.start - c.end()).0.abs() <= FRAME_EPS);
                let mut changed = vec![clip.clone()];
                if let Some(pi) = prev {
                    let id = p.tracks[ti].clips[pi].id.clone();
                    editable(p, &id)?;
                    let pc = &mut p.tracks[ti].clips[pi];
                    let nd = pc.duration + d;
                    pc.reshape(Time::ZERO, nd).map_err(|e| EditError::Invalid(format!("попередній кліп: {e}")))?;
                    pc.origin = origin;
                    check_source_bounds(p, &id)?;
                    changed.push(id);
                }
                if let Some(ni) = next {
                    let id = p.tracks[ti].clips[ni].id.clone();
                    editable(p, &id)?;
                    let nc = &mut p.tracks[ti].clips[ni];
                    let nd = nc.duration - d;
                    nc.reshape(d, nd).map_err(|e| EditError::Invalid(format!("наступний кліп: {e}")))?;
                    nc.origin = origin;
                    changed.push(id);
                }
                let cm = &mut p.tracks[ti].clips[ci];
                cm.start = cm.start + d;
                cm.origin = origin;
                p.tracks[ti].sort();
                changed
            }
            RateStretch { clip, start, end } => {
                let c = editable(p, clip)?;
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("зміна швидкості лише для медіакліпів".into()));
                }
                let ns = start.unwrap_or(c.start);
                let ne = end.unwrap_or(c.end());
                if ne <= ns || ns < Time::ZERO {
                    return Err(EditError::Invalid("некоректні межі".into()));
                }
                let speed = c.source_len().secs() / (ne - ns).secs();
                if !(0.1..=10.0).contains(&speed) {
                    return Err(EditError::Invalid(format!("швидкість {speed:.2}x поза межами 0.1–10")));
                }
                let new_speed = (speed * 10000.0).round() / 10000.0;
                let ratio = new_speed / c.speed;
                for pt in c.speed_curve.iter_mut() {
                    pt.speed = (pt.speed as f64 * ratio) as f32;
                }
                c.scale_keys((ne - ns).secs() / c.duration.secs());
                c.speed = new_speed;
                c.start = ns;
                c.duration = ne - ns;
                c.origin = origin;
                vec![clip.clone()]
            }
            ImportMedia { asset } => {
                let mut a = asset.clone();
                if a.id.is_empty() || p.asset(&a.id).is_some() {
                    a.id = p.new_id("m");
                }
                let id = a.id.clone();
                p.media.push(a);
                vec![id]
            }
            SetAnalysis { asset, analysis } => {
                p.asset_mut(asset).ok_or_else(|| nf(asset))?.analysis = analysis.clone();
                vec![asset.clone()]
            }
            AddClip { track, asset, source_in, source_out, start } => {
                let a = p.asset(asset).ok_or_else(|| nf(asset))?;
                if *source_in < Time::ZERO || source_out <= source_in || *source_out > a.duration + Time::from_secs(0.001) {
                    return Err(EditError::Invalid(format!(
                        "діапазон {source_in}–{source_out} поза межами медіа (тривалість {})",
                        a.duration
                    )));
                }
                let t = p.track(track).ok_or_else(|| nf(track))?;
                if t.kind == TrackKind::Text {
                    return Err(EditError::Invalid("медіа не можна класти на текстову доріжку".into()));
                }
                let start = start.unwrap_or_else(|| t.end());
                let id = p.new_id("c");
                let clip = Clip {
                    id: id.clone(),
                    kind: ClipKind::Media { asset: asset.clone(), source_in: *source_in },
                    start,
                    duration: *source_out - *source_in,
                    speed: 1.0,
                    volume: 1.0,
                    opacity: 1.0,
                    effects: vec![],
                    transition_in: None,
                    origin,
                    locked: false,
                    fade_in: Time::ZERO,
                    fade_out: Time::ZERO,
                    framing: Framing::default(),
                    transform: Transform::default(),
                    keys: Keyframes::new(),
                    speed_curve: vec![],
                    grade: Grade::default(),
                    audio_fx: AudioFx::default(),
                    chroma: None,
                    stabilize: None,
                    interp: FrameInterp::None,
                    bg_remove: None,
                };
                let t = p.track_mut(track).unwrap();
                t.clips.push(clip);
                t.sort();
                vec![id]
            }
            AddText { track, start, duration, text, style } => {
                let t = p.track(track).ok_or_else(|| nf(track))?;
                if t.kind != TrackKind::Text {
                    return Err(EditError::Invalid("текст можна класти лише на текстову доріжку".into()));
                }
                if *duration <= Time::ZERO {
                    return Err(EditError::Invalid("тривалість має бути більше 0".into()));
                }
                let id = p.new_id("c");
                let clip = Clip {
                    id: id.clone(),
                    kind: ClipKind::Text { text: text.clone(), style: style.clone().unwrap_or_default() },
                    start: *start,
                    duration: *duration,
                    speed: 1.0,
                    volume: 0.0,
                    opacity: 1.0,
                    effects: vec![],
                    transition_in: None,
                    origin,
                    locked: false,
                    fade_in: Time::ZERO,
                    fade_out: Time::ZERO,
                    framing: Framing::default(),
                    transform: Transform::default(),
                    keys: Keyframes::new(),
                    speed_curve: vec![],
                    grade: Grade::default(),
                    audio_fx: AudioFx::default(),
                    chroma: None,
                    stabilize: None,
                    interp: FrameInterp::None,
                    bg_remove: None,
                };
                let t = p.track_mut(track).unwrap();
                t.clips.push(clip);
                t.sort();
                vec![id]
            }
            EditText { clip, text, style } => {
                let c = editable(p, clip)?;
                match &mut c.kind {
                    ClipKind::Text { text: t, style: s } => {
                        if let Some(nt) = text {
                            *t = nt.clone();
                        }
                        if let Some(ns) = style {
                            *s = ns.clone();
                        }
                    }
                    _ => return Err(EditError::Invalid(format!("{clip} не текстовий кліп"))),
                }
                c.origin = origin;
                vec![clip.clone()]
            }
            SplitClip { clip, at } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                track_unlocked(p, ti)?;
                let new_id = p.new_id("c");
                split_at(&mut p.tracks[ti], ci, *at, new_id.clone(), origin)?;
                vec![clip.clone(), new_id]
            }
            TrimClip { clip, start, end } => {
                let c = editable(p, clip)?;
                let new_start = start.unwrap_or(c.start);
                let new_end = end.unwrap_or(c.end());
                if new_end <= new_start {
                    return Err(EditError::Invalid("кінець має бути після початку".into()));
                }
                let shift = new_start - c.start;
                c.reshape(shift, new_end - new_start).map_err(EditError::Invalid)?;
                c.origin = origin;
                check_source_bounds(p, clip)?;
                vec![clip.clone()]
            }
            MoveClip { clip, track, start } => {
                if *start < Time::ZERO {
                    return Err(EditError::Invalid("початок не може бути від'ємним".into()));
                }
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                track_unlocked(p, ti)?;
                if p.tracks[ti].clips[ci].locked {
                    return Err(EditError::Locked(clip.clone()));
                }
                let mut c = p.tracks[ti].clips.remove(ci);
                c.start = *start;
                c.origin = origin;
                let target = match track {
                    Some(t) => p.tracks.iter().position(|x| &x.id == t).ok_or_else(|| nf(t))?,
                    None => ti,
                };
                let is_text = matches!(c.kind, ClipKind::Text { .. });
                track_unlocked(p, target)?;
                if is_text != (p.tracks[target].kind == TrackKind::Text) {
                    return Err(EditError::Invalid("тип кліпа не відповідає типу доріжки".into()));
                }
                p.tracks[target].clips.push(c);
                p.tracks[target].sort();
                vec![clip.clone()]
            }
            DeleteClips { clips, ripple } => {
                for id in clips {
                    let (ti, ci) = p.find_clip(id).ok_or_else(|| nf(id))?;
                    track_unlocked(p, ti)?;
                    let c = &p.tracks[ti].clips[ci];
                    if c.locked {
                        return Err(EditError::Locked(id.clone()));
                    }
                    let (s, d) = (c.start, c.duration);
                    p.tracks[ti].clips.remove(ci);
                    if *ripple {
                        for c in p.tracks[ti].clips.iter_mut().filter(|c| c.start >= s) {
                            c.start = c.start - d;
                        }
                    }
                }
                clips.clone()
            }
            CutRange { track, start, end, ripple } => {
                if end <= start {
                    return Err(EditError::Invalid("кінець має бути після початку".into()));
                }
                let indices: Vec<usize> = match track {
                    Some(t) => vec![p.tracks.iter().position(|x| &x.id == t).ok_or_else(|| nf(t))?],
                    None => (0..p.tracks.len()).collect(),
                };
                let mut changed = vec![];
                for ti in indices {
                    changed.extend(cut_range(p, ti, *start, *end, *ripple, origin)?);
                }
                changed
            }
            SetSpeed { clip, speed } => {
                if !(0.1..=10.0).contains(speed) {
                    return Err(EditError::Invalid("швидкість має бути від 0.1 до 10".into()));
                }
                let c = editable(p, clip)?;
                let src = c.source_len();
                let ratio = speed / c.speed;
                for pt in c.speed_curve.iter_mut() {
                    pt.speed = (pt.speed as f64 * ratio) as f32;
                }
                let new_dur = src.scale(1.0 / speed);
                c.scale_keys(new_dur.secs() / c.duration.secs());
                c.speed = *speed;
                c.duration = new_dur;
                c.origin = origin;
                vec![clip.clone()]
            }
            SetVolume { clip, volume } => {
                if !(0.0..=4.0).contains(volume) {
                    return Err(EditError::Invalid("гучність має бути від 0 до 4".into()));
                }
                let c = editable(p, clip)?;
                c.volume = *volume;
                c.origin = origin;
                vec![clip.clone()]
            }
            SetOpacity { clip, opacity } => {
                let c = editable(p, clip)?;
                c.opacity = opacity.clamp(0.0, 1.0);
                c.origin = origin;
                vec![clip.clone()]
            }
            SetTransition { clip, transition } => {
                let c = editable(p, clip)?;
                if let Some(t) = transition {
                    if t.duration <= Time::ZERO || t.duration > c.duration {
                        return Err(EditError::Invalid("тривалість переходу має бути в межах кліпа".into()));
                    }
                }
                c.transition_in = *transition;
                c.origin = origin;
                vec![clip.clone()]
            }
            AddEffect { clip, effect } => {
                let c = editable(p, clip)?;
                c.effects.push(effect.clone());
                c.origin = origin;
                vec![clip.clone()]
            }
            ClearEffects { clip } => {
                let c = editable(p, clip)?;
                c.effects.clear();
                c.origin = origin;
                vec![clip.clone()]
            }
            UpdateEffect { clip, index, effect } => {
                let c = editable(p, clip)?;
                let slot = c.effects.get_mut(*index).ok_or_else(|| EditError::Invalid(format!("немає ефекту #{index}")))?;
                *slot = effect.clone();
                c.origin = origin;
                vec![clip.clone()]
            }
            RemoveEffect { clip, index } => {
                let c = editable(p, clip)?;
                if *index >= c.effects.len() {
                    return Err(EditError::Invalid(format!("немає ефекту #{index}")));
                }
                c.effects.remove(*index);
                c.origin = origin;
                vec![clip.clone()]
            }
            SetClipLocked { clip, locked } => {
                p.clip_mut(clip).ok_or_else(|| nf(clip))?.locked = *locked;
                vec![clip.clone()]
            }
            SetFades { clip, fade_in, fade_out } => {
                let c = editable(p, clip)?;
                if *fade_in < Time::ZERO || *fade_out < Time::ZERO || *fade_in + *fade_out > c.duration {
                    return Err(EditError::Invalid("згасання довші за кліп".into()));
                }
                c.fade_in = *fade_in;
                c.fade_out = *fade_out;
                c.origin = origin;
                vec![clip.clone()]
            }
            SetFraming { clip, framing } => {
                let c = editable(p, clip)?;
                if !(0.1..=5.0).contains(&framing.zoom) {
                    return Err(EditError::Invalid("масштаб має бути від 0.1 до 5".into()));
                }
                c.framing = Framing { pan_x: framing.pan_x.clamp(-1.0, 1.0), pan_y: framing.pan_y.clamp(-1.0, 1.0), ..*framing };
                c.origin = origin;
                vec![clip.clone()]
            }
            SetTrackMix { track, volume, pan, solo, duck } => {
                let t = p.track_mut(track).ok_or_else(|| nf(track))?;
                if t.kind == TrackKind::Text {
                    return Err(EditError::Invalid("у текстової доріжки немає звуку".into()));
                }
                if let Some(v) = volume {
                    t.volume = v.clamp(0.0, 4.0);
                }
                if let Some(v) = pan {
                    t.pan = v.clamp(-1.0, 1.0);
                }
                if let Some(v) = solo {
                    t.solo = *v;
                }
                if let Some(d) = duck {
                    t.duck = (*d > 0.0).then(|| d.clamp(0.05, 1.0));
                }
                vec![track.clone()]
            }
            SetAudioFx { clip, fx } => {
                let c = editable(p, clip)?;
                if matches!(c.kind, ClipKind::Text { .. }) {
                    return Err(EditError::Invalid("у тексту немає звуку".into()));
                }
                c.audio_fx = fx.clamped();
                c.origin = origin;
                vec![clip.clone()]
            }
            SetChromaKey { clip, key } => {
                let c = editable(p, clip)?;
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("хромакей лише для відео".into()));
                }
                c.chroma = key.map(|k| k.clamped());
                c.origin = origin;
                vec![clip.clone()]
            }
            SetStabilize { clip, stabilize } => {
                let c = editable(p, clip)?;
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("стабілізація лише для відео".into()));
                }
                c.stabilize = stabilize.clone().map(|mut s| {
                    s.strength = s.strength.clamp(0.0, 1.0);
                    s
                });
                c.origin = origin;
                vec![clip.clone()]
            }
            SetFrameInterp { clip, mode } => {
                let c = editable(p, clip)?;
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("проміжні кадри лише для відео".into()));
                }
                c.interp = *mode;
                c.origin = origin;
                vec![clip.clone()]
            }
            SetBgRemove { clip, bg } => {
                let c = editable(p, clip)?;
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("вирізання фону лише для відео".into()));
                }
                c.bg_remove = bg.map(|b| b.clamped());
                c.origin = origin;
                vec![clip.clone()]
            }
            SetTrackBlend { track, mode } => {
                let t = p.track_mut(track).ok_or_else(|| nf(track))?;
                if t.kind != TrackKind::Video {
                    return Err(EditError::Invalid("режим накладання лише для відеодоріжок".into()));
                }
                t.blend = *mode;
                vec![track.clone()]
            }
            SetMaster { master } => {
                let mut m = *master;
                m.loudness_lufs = m.loudness_lufs.map(|l| l.clamp(-40.0, -5.0));
                p.master = m;
                vec![]
            }
            SetGrade { clip, grade } => {
                let c = editable(p, clip)?;
                if matches!(c.kind, ClipKind::Text { .. }) {
                    return Err(EditError::Invalid("кольорокорекція лише для відео".into()));
                }
                c.grade = grade.clamped();
                c.origin = origin;
                vec![clip.clone()]
            }
            SetTransform { clip, transform } => {
                let c = editable(p, clip)?;
                for (param, v) in [(Param::X, transform.x), (Param::Y, transform.y), (Param::Scale, transform.scale), (Param::Rotation, transform.rotation)] {
                    if !v.is_finite() {
                        return Err(EditError::Invalid(format!("{}: некоректне значення", param.label())));
                    }
                    c.set_static(param, v);
                }
                c.origin = origin;
                vec![clip.clone()]
            }
            SetKey { clip, param, at, value, ease } => {
                let c = editable(p, clip)?;
                if !value.is_finite() {
                    return Err(EditError::Invalid("некоректне значення".into()));
                }
                if *param == Param::Volume && matches!(c.kind, ClipKind::Text { .. }) {
                    return Err(EditError::Invalid("у тексту немає звуку".into()));
                }
                let keys = c.keys.entry(*param).or_default();
                let ease = ease.or_else(|| keys::eval_ease(keys, *at)).unwrap_or_default();
                keys::upsert_key(keys, Key { at: *at, value: param.clamp_value(*value), ease });
                c.origin = origin;
                vec![clip.clone()]
            }
            SetKeys { clip, param, keys } => {
                let c = editable(p, clip)?;
                if keys.iter().any(|k| !k.value.is_finite()) {
                    return Err(EditError::Invalid("некоректне значення".into()));
                }
                if *param == Param::Volume && matches!(c.kind, ClipKind::Text { .. }) {
                    return Err(EditError::Invalid("у тексту немає звуку".into()));
                }
                let mut v: Vec<Key> = keys.iter().filter(|k| k.at >= Time::ZERO && k.at <= c.duration).map(|k| Key { value: param.clamp_value(k.value), ..*k }).collect();
                v.sort_by_key(|k| k.at);
                v.dedup_by_key(|k| k.at);
                if v.is_empty() {
                    c.keys.remove(param);
                } else {
                    c.keys.insert(*param, v);
                }
                c.origin = origin;
                vec![clip.clone()]
            }
            RemoveKey { clip, param, at } => {
                let c = editable(p, clip)?;
                let eps = crate::time::TICKS_PER_SEC / 100;
                let keys = c.keys.get_mut(param).ok_or_else(|| EditError::Invalid(format!("у {clip} немає анімації «{}»", param.label())))?;
                let i = keys.iter().position(|k| (k.at - *at).0.abs() <= eps).ok_or_else(|| EditError::Invalid(format!("немає ключа на {at}")))?;
                let removed = keys.remove(i);
                if keys.is_empty() {
                    // Останній ключ: значення лишається як статичне.
                    c.keys.remove(param);
                    c.set_static(*param, removed.value);
                }
                c.origin = origin;
                vec![clip.clone()]
            }
            ClearKeys { clip, param } => {
                let c = editable(p, clip)?;
                match param {
                    Some(pm) => {
                        c.keys.remove(pm);
                    }
                    None => c.keys = Keyframes::new(),
                }
                c.origin = origin;
                vec![clip.clone()]
            }
            SetSpeedCurve { clip, points } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                editable(p, clip)?;
                let c = &mut p.tracks[ti].clips[ci];
                if !matches!(c.kind, ClipKind::Media { .. }) {
                    return Err(EditError::Invalid("крива швидкості лише для медіакліпів".into()));
                }
                let curve = keys::normalize_curve(points);
                if !points.is_empty() && curve.len() < 2 {
                    return Err(EditError::Invalid("потрібно щонайменше дві точки".into()));
                }
                let src = c.source_len();
                let old_end = c.end();
                let avg = if curve.is_empty() { c.speed } else { keys::curve_integral(&curve, 1.0) };
                let new_dur = src.scale(1.0 / avg);
                c.scale_keys(new_dur.secs() / c.duration.secs());
                c.speed_curve = curve;
                c.speed = avg;
                c.duration = new_dur;
                c.origin = origin;
                let shift = c.end() - old_end;
                let mut changed = vec![clip.clone()];
                for o in p.tracks[ti].clips.iter_mut().filter(|o| o.id != *clip && o.start >= old_end) {
                    if o.locked {
                        return Err(EditError::Locked(o.id.clone()));
                    }
                    o.start = o.start + shift;
                    changed.push(o.id.clone());
                }
                changed
            }
            DuplicateClip { clip } => {
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
                let id = p.new_id("c");
                let track = &mut p.tracks[ti];
                let mut copy = track.clips[ci].clone();
                copy.id = id.clone();
                copy.origin = origin;
                copy.locked = false;
                let after = track.clips[ci].end();
                let free = !track.clips.iter().any(|c| c.start < after + copy.duration && c.end() > after);
                copy.start = if free { after } else { track.end() };
                track.clips.push(copy);
                track.sort();
                vec![id]
            }
            AddMarker { at, label } => {
                let id = p.new_id("k");
                p.markers.push(Marker { id: id.clone(), at: *at, label: label.clone(), origin });
                p.markers.sort_by_key(|m| m.at);
                vec![id]
            }
            RemoveMarker { marker } => {
                let i = p.markers.iter().position(|m| &m.id == marker).ok_or_else(|| nf(marker))?;
                p.markers.remove(i);
                vec![marker.clone()]
            }
            SetSettings { settings } => {
                if settings.width == 0 || settings.height == 0 || settings.fps_num == 0 || settings.fps_den == 0 {
                    return Err(EditError::Invalid("нульові параметри формату".into()));
                }
                p.settings = settings.clone();
                vec![]
            }
        };
        validate(p)?;
        Ok(changed)
    }
}

fn nf(id: &str) -> EditError {
    EditError::NotFound(id.to_string())
}

fn short(s: &str) -> String {
    let mut out: String = s.chars().take(30).collect();
    if s.chars().count() > 30 {
        out.push('…');
    }
    out
}

fn effect_name(e: &Effect) -> &'static str {
    match e {
        Effect::Color { .. } => "колір",
        Effect::Blur { .. } => "розмиття",
        Effect::Sharpen { .. } => "різкість",
        Effect::Vignette { .. } => "віньєтка",
        Effect::Zoom { .. } => "наближення",
        Effect::BlackAndWhite => "ч/б",
    }
}

fn track_unlocked(p: &Project, ti: usize) -> R<()> {
    if p.tracks[ti].locked {
        return Err(EditError::Locked(p.tracks[ti].name.clone()));
    }
    Ok(())
}

/// Допуск суміжності кліпів (≈ 1 мс).
const FRAME_EPS: i64 = crate::time::TICKS_PER_SEC / 1000;

fn editable<'a>(p: &'a mut Project, id: &str) -> R<&'a mut Clip> {
    if let Some((ti, _)) = p.find_clip(id) {
        if p.tracks[ti].locked {
            return Err(EditError::Locked(id.to_string()));
        }
    }
    let c = p.clip_mut(id).ok_or_else(|| nf(id))?;
    if c.locked {
        return Err(EditError::Locked(id.to_string()));
    }
    Ok(c)
}

fn check_source_bounds(p: &Project, clip: &str) -> R<()> {
    let c = p.clip(clip).ok_or_else(|| nf(clip))?;
    if let ClipKind::Media { asset, source_in } = &c.kind {
        let a = p.asset(asset).ok_or_else(|| nf(asset))?;
        if *source_in + c.source_len() > a.duration + Time::from_secs(0.001) {
            return Err(EditError::Invalid(format!("кліп {clip} виходить за кінець медіа ({})", a.duration)));
        }
    }
    Ok(())
}

fn split_at(track: &mut Track, ci: usize, at: Time, new_id: String, origin: EditOrigin) -> R<()> {
    let c = &mut track.clips[ci];
    if c.locked {
        return Err(EditError::Locked(c.id.clone()));
    }
    if at <= c.start || at >= c.end() {
        return Err(EditError::Invalid(format!("точка {at} не всередині кліпа {} ({}–{})", c.id, c.start, c.end())));
    }
    let left_len = at - c.start;
    let mut right = c.clone();
    right.id = new_id;
    right.reshape(left_len, c.duration - left_len).map_err(EditError::Invalid)?;
    right.transition_in = None;
    right.origin = origin;
    c.reshape(Time::ZERO, left_len).map_err(EditError::Invalid)?;
    c.origin = origin;
    track.clips.insert(ci + 1, right);
    Ok(())
}

fn cut_range(p: &mut Project, ti: usize, start: Time, end: Time, ripple: bool, origin: EditOrigin) -> R<Vec<String>> {
    let mut changed = vec![];
    // Розрізаємо кліпи, що перетинають межі.
    for edge in [start, end] {
        if let Some(ci) = p.tracks[ti].clips.iter().position(|c| c.start < edge && c.end() > edge) {
            let id = p.new_id("c");
            split_at(&mut p.tracks[ti], ci, edge, id.clone(), origin)?;
            changed.push(id);
        }
    }
    let track = &mut p.tracks[ti];
    if let Some(c) = track.clips.iter().find(|c| c.start >= start && c.end() <= end && c.locked) {
        return Err(EditError::Locked(c.id.clone()));
    }
    track.clips.retain(|c| {
        let inside = c.start >= start && c.end() <= end;
        if inside {
            changed.push(c.id.clone());
        }
        !inside
    });
    if ripple {
        let d = end - start;
        for c in track.clips.iter_mut().filter(|c| c.start >= end) {
            c.start = c.start - d;
            changed.push(c.id.clone());
        }
    }
    Ok(changed)
}

/// Інваріанти проєкту: кліпи на одній доріжці не перекриваються, час невід'ємний.
pub fn validate(p: &Project) -> R<()> {
    for t in &p.tracks {
        let mut clips: Vec<&Clip> = t.clips.iter().collect();
        clips.sort_by_key(|c| c.start);
        for c in &clips {
            if c.start < Time::ZERO || c.duration <= Time::ZERO {
                return Err(EditError::Invalid(format!("кліп {} має некоректний час", c.id)));
            }
        }
        for w in clips.windows(2) {
            if w[0].end() > w[1].start {
                return Err(EditError::Overlap { track: t.id.clone(), a: w[0].id.clone(), b: w[1].id.clone() });
            }
        }
    }
    Ok(())
}
