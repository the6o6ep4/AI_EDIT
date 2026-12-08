//! Монтаж за текстом: пошук слів-паразитів і повторних дублів у транскрипті,
//! перенесення діапазонів джерела на таймлайн.

use crate::command::Command;
use crate::model::{ClipKind, Project, Word};
use crate::time::Time;
use serde::Serialize;

/// Чисті звуки вагання — їх безпечно вирізати завжди.
const HESITATIONS: &[&str] = &["е", "ее", "еее", "ееее", "ем", "емм", "мм", "ммм", "м", "а", "ам", "ааа", "хм", "э", "ээ", "эм", "um", "umm", "uh", "uhh", "uhm", "erm", "er", "ah", "hmm", "mm", "mhm"];

/// Слова-паразити, що іноді є змістовними — лише за явним проханням.
const EXTENDED: &[&str] = &["ну", "типу", "коротше", "значить", "отже", "як би", "так би мовити", "власне", "ось", "от", "ніби", "в принципі", "короче", "как бы", "типа", "вот", "like", "basically", "actually", "literally", "you know", "i mean", "so", "kinda"];

/// Нормалізація слова: нижній регістр, без розділових знаків, дефіси/апострофи прибрано.
pub fn norm(w: &str) -> String {
    w.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Знайдений фрагмент для вирізання (час джерела).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Found {
    pub start: Time,
    pub end: Time,
    pub text: String,
}

/// Слова-паразити за пословним транскриптом. Фрази з кількох слів (напр. «як би») теж шукаються.
pub fn fillers(words: &[Word], extended: bool) -> Vec<Found> {
    let mut out = vec![];
    let n: Vec<String> = words.iter().map(|w| norm(&w.text)).collect();
    let mut i = 0;
    while i < words.len() {
        let mut hit = 0;
        // Вагання «е-е-е» розпізнаються як «е е е» — склеюємо.
        if HESITATIONS.contains(&n[i].replace(' ', "").as_str()) || is_stretched(&n[i]) {
            hit = 1;
        } else if extended {
            for len in [3, 2, 1] {
                if i + len <= n.len() && EXTENDED.contains(&n[i..i + len].join(" ").as_str()) {
                    hit = len;
                    break;
                }
            }
        }
        if hit > 0 {
            let text = words[i..i + hit].iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
            out.push(Found { start: words[i].start, end: words[i + hit - 1].end, text });
            i += hit;
        } else {
            i += 1;
        }
    }
    // Сусідні паразити зливаємо в один діапазон.
    let mut merged: Vec<Found> = vec![];
    for f in out {
        match merged.last_mut() {
            Some(l) if f.start - l.end < Time::from_secs(0.15) => {
                l.end = f.end;
                l.text = format!("{} {}", l.text, f.text);
            }
            _ => merged.push(f),
        }
    }
    merged
}

/// «ееее», «мммм», «аааа» — розтягнуті вагання.
fn is_stretched(w: &str) -> bool {
    let mut cs = w.chars();
    let Some(first) = cs.next() else { return false };
    w.chars().count() >= 2 && "еэмаuhm".contains(first) && w.chars().all(|c| c == first || (first == 'u' && c == 'h') || (first == 'е' && c == 'м'))
}

/// Повторний дубль: людина почала фразу, збилася і сказала її знову.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Retake {
    /// Невдала спроба (джерело), яку пропонуємо вирізати.
    pub bad: Found,
    /// Початок повтору, який залишаємо.
    pub kept_at: Time,
    pub kept_text: String,
}

/// Пошук повторних дублів у сегментах транскрипту: сегмент, початок якого (перші 2–4 слова)
/// повторюється в одному з 3 наступних сегментів протягом 30 с, вважаємо невдалою спробою.
pub fn retakes(segments: &[Word]) -> Vec<Retake> {
    let toks: Vec<Vec<String>> = segments.iter().map(|s| norm(&s.text).split_whitespace().map(String::from).collect()).collect();
    let mut out: Vec<Retake> = vec![];
    for i in 0..segments.len() {
        let a = &toks[i];
        if a.len() < 2 {
            continue;
        }
        for j in i + 1..(i + 4).min(segments.len()) {
            if segments[j].start - segments[i].end > Time::from_secs(30.0) {
                break;
            }
            let b = &toks[j];
            let k = a.len().min(b.len()).min(4);
            if k >= 2 && a[..k] == b[..k] {
                // Усе від початку невдалої спроби до початку повтору.
                out.push(Retake { bad: Found { start: segments[i].start, end: segments[j].start, text: segments[i..j].iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ") }, kept_at: segments[j].start, kept_text: segments[j].text.trim().to_string() });
                break;
            }
        }
    }
    // Ланцюжки повторів: лишаємо найширші непересічні діапазони.
    out.dedup_by(|b, a| b.bad.start < a.bad.end);
    out
}

/// Перенести діапазони джерела `asset` на таймлайн за кліпами доріжки `track`
/// (лише незаблоковані кліпи). Повертає відсортовані непересічні діапазони таймлайну.
pub fn source_to_timeline(p: &Project, track: &str, asset: &str, ranges: &[(Time, Time)], pad: Time) -> Vec<(Time, Time)> {
    let Some(tr) = p.track(track) else { return vec![] };
    let mut out = vec![];
    for c in &tr.clips {
        if c.locked {
            continue;
        }
        let ClipKind::Media { asset: ca, source_in } = &c.kind else { continue };
        if ca != asset {
            continue;
        }
        let src_end = *source_in + c.source_len();
        for (s0, s1) in ranges {
            let s = (*s0 - pad).max(*source_in);
            let e = (*s1 + pad).min(src_end);
            if e - s < Time::from_secs(0.04) {
                continue;
            }
            let ts = c.start + (s - *source_in).scale(1.0 / c.speed);
            let te = c.start + (e - *source_in).scale(1.0 / c.speed);
            out.push((ts, te));
        }
    }
    out.sort_by_key(|r| r.0);
    let mut merged: Vec<(Time, Time)> = vec![];
    for r in out {
        match merged.last_mut() {
            Some(l) if r.0 <= l.1 => l.1 = l.1.max(r.1),
            _ => merged.push(r),
        }
    }
    merged
}

/// Де на таймлайні звучить момент `t` джерела `asset` (перший кліп доріжки `track`, що його містить).
pub fn source_point_to_timeline(p: &Project, track: &str, asset: &str, t: Time) -> Option<Time> {
    let tr = p.track(track)?;
    tr.clips.iter().find_map(|c| match &c.kind {
        ClipKind::Media { asset: a, source_in } if a == asset && t >= *source_in && t < *source_in + c.source_len() => Some(c.start + (t - *source_in).scale(1.0 / c.speed)),
        _ => None,
    })
}

/// Момент джерела, що звучить на таймлайні в `at` (кліп доріжки `track` з файлом `asset`).
pub fn timeline_to_source(p: &Project, track: &str, asset: &str, at: Time) -> Option<Time> {
    let tr = p.track(track)?;
    tr.clips.iter().find_map(|c| match &c.kind {
        ClipKind::Media { asset: a, source_in } if a == asset && at >= c.start && at < c.end() => Some(*source_in + (at - c.start).scale(c.speed)),
        _ => None,
    })
}

/// Команди вирізання діапазонів таймлайну зі зсувом, з кінця до початку.
/// `track = None` — на всіх доріжках одразу (відео і звук лишаються синхронними).
pub fn cut_commands(ranges: &[(Time, Time)], track: Option<&str>) -> Vec<Command> {
    ranges.iter().rev().map(|(s, e)| Command::CutRange { track: track.map(String::from), start: *s, end: *e, ripple: true }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: f64, e: f64, t: &str) -> Word {
        Word { start: Time::from_secs(s), end: Time::from_secs(e), text: t.into() }
    }

    #[test]
    fn finds_fillers() {
        let words = vec![w(0.0, 0.3, " Привіт,"), w(0.4, 0.7, " е-е"), w(0.75, 1.0, " ну"), w(1.1, 1.5, " як"), w(1.5, 1.8, " би"), w(1.9, 2.3, " друзі"), w(2.4, 2.8, " Ммм.")];
        let f = fillers(&words, false);
        assert_eq!(f.len(), 2, "{f:?}");
        assert_eq!(f[0].start, Time::from_secs(0.4));
        let f = fillers(&words, true);
        // «е-е», «ну» і фраза «як би» йдуть впритул — один діапазон; «Ммм» окремо.
        assert_eq!(f.len(), 2, "{f:?}");
        assert_eq!(f[0].end, Time::from_secs(1.8));
        assert_eq!(f[0].text, "е-е ну як би");
    }

    #[test]
    fn finds_retakes() {
        let segs = vec![w(0.0, 2.0, "Сьогодні ми поговоримо про"), w(2.5, 3.0, "ой"), w(3.2, 6.0, "Сьогодні ми поговоримо про монтаж."), w(6.5, 8.0, "Почнемо.")];
        let r = retakes(&segs);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].bad.start, Time::ZERO);
        assert_eq!(r[0].bad.end, Time::from_secs(3.2));
    }
}
