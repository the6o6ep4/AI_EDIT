//! Локальний аналіз медіа: зміни сцен, тиша, транскрипт (whisper.cpp, якщо встановлено).

use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::{MediaAnalysis, Scene, Time, Word};
use std::path::{Path, PathBuf};

/// Повний локальний аналіз. Транскрипт — лише якщо налаштовано whisper (див. [`WhisperConfig`]).
pub fn analyze(path: &Path, duration: Time, has_video: bool, has_audio: bool, whisper: Option<&WhisperConfig>) -> Result<MediaAnalysis> {
    let mut a = MediaAnalysis::default();
    if has_video {
        a.scenes = scenes_from_cuts(&detect_cuts(path, 0.3)?, duration);
    }
    if has_audio {
        a.silences = detect_silences(path, -35.0, 0.5)?;
        if let Some(w) = whisper {
            let (phrases, words) = transcribe(path, w)?;
            a.transcript = phrases;
            a.words = words;
        }
    }
    Ok(a)
}

/// Моменти різкої зміни кадру (склейки) за фільтром `select=gt(scene,thr)`.
pub fn detect_cuts(path: &Path, threshold: f32) -> Result<Vec<Time>> {
    let out = command(ffmpeg_bin())
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-an", "-vf", &format!("scale=320:-2,select='gt(scene,{threshold})',showinfo"), "-f", "null", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    Ok(parse_showinfo(&String::from_utf8_lossy(&out.stderr)))
}

pub fn parse_showinfo(stderr: &str) -> Vec<Time> {
    stderr
        .lines()
        .filter(|l| l.contains("Parsed_showinfo"))
        .filter_map(|l| l.split("pts_time:").nth(1))
        .filter_map(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(Time::from_secs)
        .collect()
}

pub fn scenes_from_cuts(cuts: &[Time], duration: Time) -> Vec<Scene> {
    let mut bounds = vec![Time::ZERO];
    // Ігноруємо "сцени" коротші за 0.5 с.
    for c in cuts {
        if *c - *bounds.last().unwrap() >= Time::from_secs(0.5) && duration - *c >= Time::from_secs(0.5) {
            bounds.push(*c);
        }
    }
    bounds.push(duration);
    bounds.windows(2).map(|w| Scene { start: w[0], end: w[1], description: None }).collect()
}

/// Ділянки тиші (рівень нижче `noise_db` довше за `min_secs`).
pub fn detect_silences(path: &Path, noise_db: f32, min_secs: f32) -> Result<Vec<(Time, Time)>> {
    let out = command(ffmpeg_bin())
        .args(["-hide_banner", "-i"])
        .arg(path)
        .args(["-vn", "-af", &format!("silencedetect=noise={noise_db}dB:d={min_secs}"), "-f", "null", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    Ok(parse_silences(&String::from_utf8_lossy(&out.stderr)))
}

pub fn parse_silences(stderr: &str) -> Vec<(Time, Time)> {
    let mut res = vec![];
    let mut start: Option<f64> = None;
    for l in stderr.lines() {
        if let Some(s) = l.split("silence_start: ").nth(1) {
            start = s.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(s) = l.split("silence_end: ").nth(1) {
            if let (Some(a), Some(b)) = (start.take(), s.split_whitespace().next().and_then(|v| v.parse::<f64>().ok())) {
                res.push((Time::from_secs(a.max(0.0)), Time::from_secs(b)));
            }
        }
    }
    res
}

/// Налаштування локального розпізнавання мови через whisper.cpp (`whisper-cli`).
#[derive(Clone, Debug)]
pub struct WhisperConfig {
    pub bin: PathBuf,
    pub model: PathBuf,
    /// Код мови (`uk`, `en`) або `auto`.
    pub language: String,
}

impl WhisperConfig {
    /// З змінних `ER_WHISPER_BIN` і `ER_WHISPER_MODEL`, якщо обидві задані.
    pub fn from_env() -> Option<WhisperConfig> {
        let bin = std::env::var("ER_WHISPER_BIN").ok()?;
        let model = std::env::var("ER_WHISPER_MODEL").ok()?;
        Some(WhisperConfig { bin: bin.into(), model: model.into(), language: std::env::var("ER_WHISPER_LANG").unwrap_or_else(|_| "auto".into()) })
    }
}

/// Транскрипт: (фрази, окремі слова) з таймкодами. Whisper запускається з пословними
/// таймкодами (`-ml 1 -sow`), фрази збираються зі слів.
pub fn transcribe(path: &Path, cfg: &WhisperConfig) -> Result<(Vec<Word>, Vec<Word>)> {
    let dir = std::env::temp_dir().join(format!("er-whisper-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let wav = dir.join("audio.wav");
    let st = command(ffmpeg_bin())
        .args(["-v", "error", "-y", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le"])
        .arg(&wav)
        .status()?;
    if !st.success() {
        bail!("не вдалося витягти аудіо для розпізнавання");
    }
    let base = dir.join("out");
    let st = command(cfg.bin.clone())
        .arg("-m")
        .arg(&cfg.model)
        .args(["-l", &cfg.language, "-ml", "1", "-sow", "-oj", "-of"])
        .arg(&base)
        .arg("-f")
        .arg(&wav)
        .output()
        .context("не вдалося запустити whisper")?;
    if !st.status.success() {
        bail!("whisper: {}", String::from_utf8_lossy(&st.stderr).trim());
    }
    let json = String::from_utf8_lossy(&std::fs::read(base.with_extension("json"))?).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    let words = parse_whisper_json(&json)?;
    Ok((group_phrases(&words), words))
}

/// Зібрати слова у фрази: межа — кінець речення (.?!…), пауза понад 0.7 с або 14 слів.
pub fn group_phrases(words: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    let mut cur: Option<(Word, usize)> = None;
    for w in words {
        let mut added = false;
        if let Some((c, n)) = cur.as_mut() {
            if w.start - c.end > Time::from_secs(0.7) || *n >= 14 {
                out.push(cur.take().unwrap().0);
            } else {
                c.text = format!("{} {}", c.text, w.text.trim());
                c.end = w.end;
                *n += 1;
                added = true;
            }
        }
        if !added {
            cur = Some((Word { start: w.start, end: w.end, text: w.text.trim().to_string() }, 1));
        }
        if let Some((c, _)) = &cur {
            if c.text.ends_with(['.', '?', '!', '…']) {
                out.push(cur.take().unwrap().0);
            }
        }
    }
    if let Some((c, _)) = cur {
        out.push(c);
    }
    out
}

pub fn parse_whisper_json(s: &str) -> Result<Vec<Word>> {
    let v: serde_json::Value = serde_json::from_str(s)?;
    Ok(v["transcription"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|seg| {
                    let from = seg["offsets"]["from"].as_f64()?;
                    let to = seg["offsets"]["to"].as_f64()?;
                    let text = seg["text"].as_str()?.trim().to_string();
                    (!text.is_empty()).then(|| Word { start: Time::from_secs(from / 1000.0), end: Time::from_secs(to / 1000.0), text })
                })
                .collect()
        })
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        let si = "[Parsed_showinfo_2 @ 0x1] n:   0 pts:  12 pts_time:4.004   duration\n[Parsed_showinfo_2 @ 0x1] n:   1 pts:  13 pts_time:9.5 x";
        assert_eq!(parse_showinfo(si), vec![Time::from_secs(4.004), Time::from_secs(9.5)]);
        let sd = "[silencedetect @ 0x] silence_start: 1.5\n[silencedetect @ 0x] silence_end: 2.75 | silence_duration: 1.25";
        assert_eq!(parse_silences(sd), vec![(Time::from_secs(1.5), Time::from_secs(2.75))]);
        let sc = scenes_from_cuts(&[Time::from_secs(0.2), Time::from_secs(4.0)], Time::from_secs(10.0));
        assert_eq!(sc.len(), 2);
        let w = parse_whisper_json(r#"{"transcription":[{"offsets":{"from":0,"to":1500},"text":" Привіт"}]}"#).unwrap();
        assert_eq!(w[0].text, "Привіт");
        assert_eq!(w[0].end, Time::from_secs(1.5));
        let ws = |s: f64, e: f64, t: &str| Word { start: Time::from_secs(s), end: Time::from_secs(e), text: t.into() };
        let ph = group_phrases(&[ws(0.0, 0.4, " Привіт"), ws(0.4, 0.9, " всім."), ws(1.0, 1.3, " Це"), ws(1.3, 1.6, " тест"), ws(3.0, 3.5, " Далі")]);
        assert_eq!(ph.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["Привіт всім.", "Це тест", "Далі"]);
        assert_eq!(ph[1].end, Time::from_secs(1.6));
    }
}

/// Аналіз тремтіння камери (vidstabdetect) для діапазону джерела; результат — файл `trf`.
pub fn stabilize_analyze(path: &Path, start: Time, len: Time, trf: &Path) -> anyhow::Result<()> {
    let esc = trf.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'");
    let out = crate::command(crate::ffmpeg_bin())
        .args(["-v", "error", "-y", "-ss", &format!("{:.4}", start.secs()), "-t", &format!("{:.4}", len.secs() + 0.5), "-i"])
        .arg(path)
        .args(["-an", "-vf", &format!("vidstabdetect=shakiness=6:accuracy=12:result='{esc}'"), "-f", "null", "-"])
        .output()?;
    if !out.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("vidstabdetect"));
    }
    Ok(())
}
