//! Команди редагування. Через них проходить КОЖНА зміна проєкту: кнопки UI,
//! гарячі клавіші та інструменти агента викликають ті самі команди.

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
    AddTrack { kind: TrackKind, name: Option<String> },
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
            AddTrack { kind, name } => {
                let id = p.new_id("t");
                let n = p.tracks.iter().filter(|t| t.kind == *kind).count() + 1;
                let default = match kind {
                    TrackKind::Video => format!("Відео {n}"),
                    TrackKind::Audio => format!("Аудіо {n}"),
                    TrackKind::Text => format!("Текст {n}"),
                };
                p.tracks.push(Track { id: id.clone(), kind: *kind, name: name.clone().unwrap_or(default), clips: vec![], muted: false, hidden: false });
                vec![id]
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
                if let ClipKind::Media { source_in, .. } = &mut c.kind {
                    let ns = *source_in + shift.scale(c.speed);
                    if ns < Time::ZERO {
                        return Err(EditError::Invalid("не можна розтягнути кліп раніше за початок медіа".into()));
                    }
                    *source_in = ns;
                }
                c.start = new_start;
                c.duration = new_end - new_start;
                c.origin = origin;
                check_source_bounds(p, clip)?;
                vec![clip.clone()]
            }
            MoveClip { clip, track, start } => {
                if *start < Time::ZERO {
                    return Err(EditError::Invalid("початок не може бути від'ємним".into()));
                }
                let (ti, ci) = p.find_clip(clip).ok_or_else(|| nf(clip))?;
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
                c.speed = *speed;
                c.duration = src.scale(1.0 / speed);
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

fn editable<'a>(p: &'a mut Project, id: &str) -> R<&'a mut Clip> {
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
    right.start = at;
    right.duration = c.duration - left_len;
    right.transition_in = None;
    right.origin = origin;
    if let ClipKind::Media { source_in, .. } = &mut right.kind {
        *source_in = *source_in + left_len.scale(c.speed);
    }
    c.duration = left_len;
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
