//! Субтитри SRT: експорт текстових кліпів і імпорт у текстові кліпи.

use crate::command::Command;
use crate::model::{ClipKind, Project, TextStyle, TrackKind};
use crate::time::Time;

fn stamp(t: Time) -> String {
    let ms = (t.secs().max(0.0) * 1000.0).round() as i64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Текстові кліпи доріжки `track` (або всіх видимих текстових доріжок) у форматі SRT.
pub fn to_srt(p: &Project, track: Option<&str>) -> String {
    let mut items: Vec<(Time, Time, String)> = p
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Text && match track {
            Some(id) => t.id == id,
            None => !t.hidden,
        })
        .flat_map(|t| t.clips.iter())
        .filter_map(|c| match &c.kind {
            ClipKind::Text { text, .. } if !text.trim().is_empty() => Some((c.start, c.end(), text.trim().to_string())),
            _ => None,
        })
        .collect();
    items.sort_by_key(|i| i.0);
    let mut out = String::new();
    for (n, (a, b, text)) in items.iter().enumerate() {
        out += &format!("{}\n{} --> {}\n{}\n\n", n + 1, stamp(*a), stamp(*b), text);
    }
    out
}

fn parse_stamp(s: &str) -> Option<Time> {
    let s = s.trim().replace('.', ",");
    let (hms, ms) = s.split_once(',').unwrap_or((&s, "0"));
    let parts: Vec<f64> = hms.split(':').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().ok()?;
    let secs = match parts.as_slice() {
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        [m, s] => m * 60.0 + s,
        _ => return None,
    };
    let frac: f64 = format!("0.{}", ms.trim()).parse().unwrap_or(0.0);
    Some(Time::from_secs(secs + frac))
}

/// Розбір SRT: (початок, кінець, текст).
pub fn parse_srt(s: &str) -> Vec<(Time, Time, String)> {
    let s = s.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out = vec![];
    for block in s.split("\n\n") {
        let mut lines = block.lines().filter(|l| !l.trim().is_empty()).peekable();
        let Some(mut first) = lines.next() else { continue };
        if !first.contains("-->") {
            match lines.next() {
                Some(l) => first = l,
                None => continue,
            }
        }
        let Some((a, b)) = first.split_once("-->") else { continue };
        let (Some(a), Some(b)) = (parse_stamp(a), parse_stamp(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let text: Vec<&str> = lines.collect();
        if b > a && !text.is_empty() {
            // Прибираємо прості теги форматування (<i>, <b>, {\an8}).
            let mut t = text.join("\n");
            for tag in ["<i>", "</i>", "<b>", "</b>", "<u>", "</u>"] {
                t = t.replace(tag, "");
            }
            out.push((a, b, t));
        }
    }
    out
}

/// Команди AddText для субтитрів на доріжці `track`: накладання прибираються
/// (попередній субтитр закінчується, де починається наступний), занадто короткі відкидаються.
pub fn subtitle_commands(track: &str, items: &[(Time, Time, String)], style: &TextStyle) -> Vec<Command> {
    let mut v: Vec<(Time, Time, String)> = items.to_vec();
    v.sort_by_key(|x| x.0);
    let min = Time::from_secs(0.05);
    let mut out = vec![];
    for i in 0..v.len() {
        let (s, mut e, ref text) = v[i];
        if let Some(n) = v.get(i + 1) {
            e = e.min(n.0);
        }
        if e - s >= min {
            out.push(Command::AddText { track: track.to_string(), start: s, duration: e - s, text: text.clone(), style: Some(style.clone()) });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let src = "1\n00:00:01,500 --> 00:00:03,000\nПривіт\nсвіт\n\n2\n00:01:02,250 --> 00:01:04,000\n<i>Друге</i>\n";
        let items = parse_srt(src);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].0, Time::from_secs(1.5));
        assert_eq!(items[1].2, "Друге");
        assert_eq!(stamp(Time::from_secs(62.25)), "00:01:02,250");
        let overlap = vec![(Time::from_secs(0.0), Time::from_secs(2.0), "a".to_string()), (Time::from_secs(1.0), Time::from_secs(3.0), "b".to_string())];
        let cmds = subtitle_commands("t", &overlap, &TextStyle::default());
        assert!(matches!(&cmds[0], Command::AddText { duration, .. } if *duration == Time::from_secs(1.0)));
    }
}
