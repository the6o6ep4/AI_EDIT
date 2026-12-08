//! Технічна перевірка медіа й готового монтажу: детальний ffprobe, гучність EBU R128,
//! пошук головного об'єкта в кадрі (для рефрейму), перевірка рендера (чорні кадри, тиша).

use crate::{command, ffmpeg_bin, ffprobe_bin};
use anyhow::{bail, Context, Result};
use er_core::{Project, Time};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

/// Детальна технічна інформація про файл у стислому JSON.
pub fn probe_details(path: &Path) -> Result<Value> {
    let out = command(ffprobe_bin())
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .context("не вдалося запустити ffprobe")?;
    if !out.status.success() {
        bail!("ffprobe: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(summarize_probe(&serde_json::from_slice(&out.stdout)?))
}

fn ratio(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/')?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (b > 0.0 && a > 0.0).then(|| a / b)
}

fn num(v: &Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64())
}

pub fn summarize_probe(v: &Value) -> Value {
    let f = &v["format"];
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let mut video = vec![];
    let mut audio = vec![];
    let mut subs = 0;
    for s in &streams {
        match s["codec_type"].as_str() {
            Some("video") if s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0 => {
                let r = s["r_frame_rate"].as_str().and_then(ratio);
                let avg = s["avg_frame_rate"].as_str().and_then(ratio);
                let rotation = s["side_data_list"].as_array().and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64())).or_else(|| num(&s["tags"]["rotate"])).unwrap_or(0.0);
                let transfer = s["color_transfer"].as_str().unwrap_or("");
                let bits = s["bits_per_raw_sample"].as_str().and_then(|b| b.parse::<u32>().ok()).or_else(|| s["pix_fmt"].as_str().map(|p| if p.contains("10") { 10 } else if p.contains("12") { 12 } else { 8 }));
                video.push(json!({
                    "codec": s["codec_name"], "profile": s["profile"],
                    "width": s["width"], "height": s["height"],
                    "display_aspect": s["display_aspect_ratio"], "sample_aspect": s["sample_aspect_ratio"],
                    "fps": r.map(|x| (x * 1000.0).round() / 1000.0), "avg_fps": avg.map(|x| (x * 1000.0).round() / 1000.0),
                    "variable_frame_rate": matches!((r, avg), (Some(a), Some(b)) if (a - b).abs() / a > 0.01),
                    "pix_fmt": s["pix_fmt"], "bit_depth": bits,
                    "color_space": s["color_space"], "color_primaries": s["color_primaries"], "color_transfer": s["color_transfer"], "color_range": s["color_range"],
                    "hdr": matches!(transfer, "smpte2084" | "arib-std-b67"),
                    "rotation": rotation,
                    "bitrate_kbps": num(&s["bit_rate"]).map(|b| (b / 1000.0).round()),
                    "frames": num(&s["nb_frames"]),
                    "interlaced": s["field_order"].as_str().is_some_and(|o| o != "progressive" && o != "unknown"),
                }));
            }
            Some("audio") => audio.push(json!({
                "codec": s["codec_name"], "sample_rate": num(&s["sample_rate"]), "channels": s["channels"], "layout": s["channel_layout"],
                "bitrate_kbps": num(&s["bit_rate"]).map(|b| (b / 1000.0).round()), "language": s["tags"]["language"],
            })),
            Some("subtitle") => subs += 1,
            _ => {}
        }
    }
    json!({
        "container": f["format_name"],
        "duration_sec": num(&f["duration"]).map(|d| (d * 1000.0).round() / 1000.0),
        "size_mb": num(&f["size"]).map(|b| (b / 1048576.0 * 10.0).round() / 10.0),
        "bitrate_kbps": num(&f["bit_rate"]).map(|b| (b / 1000.0).round()),
        "creation_time": f["tags"]["creation_time"],
        "timecode": streams.iter().find_map(|s| s["tags"]["timecode"].as_str()).or(f["tags"]["timecode"].as_str()),
        "video": video, "audio": audio, "subtitle_streams": subs,
    })
}

/// Гучність за EBU R128.
#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Loudness {
    /// Інтегральна гучність, LUFS.
    pub integrated: f32,
    /// Діапазон гучності, LU.
    pub lra: f32,
    /// Справжній пік, dBTP.
    pub true_peak: f32,
}

/// Виміряти гучність файлу (або відрізка `start..start+len`).
pub fn loudness(path: &Path, range: Option<(Time, Time)>) -> Result<Loudness> {
    let mut c = command(ffmpeg_bin());
    c.args(["-hide_banner", "-nostats"]);
    if let Some((s, l)) = range {
        c.args(["-ss", &format!("{:.3}", s.secs()), "-t", &format!("{:.3}", l.secs())]);
    }
    let out = c.arg("-i").arg(path).args(["-vn", "-af", "ebur128=peak=true", "-f", "null", "-"]).output().context("не вдалося запустити ffmpeg")?;
    parse_ebur128(&String::from_utf8_lossy(&out.stderr)).context("ebur128: немає звуку")
}

/// Розбір підсумку фільтра ebur128 (беремо останній блок Summary).
pub fn parse_ebur128(stderr: &str) -> Option<Loudness> {
    let sum = &stderr[stderr.rfind("Summary:")?..];
    let val = |key: &str| -> Option<f32> {
        let l = sum.lines().find(|l| l.trim_start().starts_with(key))?;
        l.split(':').nth(1)?.split_whitespace().next()?.parse().ok()
    };
    // "Peak:" є і в sample peak, і в true peak — беремо після "True peak:".
    let tp = sum.find("True peak:").and_then(|i| sum[i..].lines().nth(1)).and_then(|l| l.split(':').nth(1)?.split_whitespace().next()?.parse().ok());
    Some(Loudness { integrated: val("I:")?, lra: val("LRA:").unwrap_or(0.0), true_peak: tp.unwrap_or(0.0) })
}

/// Де в кадрі головний об'єкт: зважений центр контрастних країв і руху на `samples` кадрах.
/// Повертає (x, y) у частках кадру 0..1 — медіану по кадрах.
pub fn subject_center(path: &Path, start: Time, len: Time, samples: u32) -> Result<(f32, f32)> {
    const W: usize = 96;
    const H: usize = 54;
    let fps = samples as f64 / len.secs().max(0.1);
    let mut child = command(ffmpeg_bin())
        .args(["-v", "error", "-ss", &format!("{:.3}", start.secs()), "-t", &format!("{:.3}", len.secs()), "-i"])
        .arg(path)
        .args(["-an", "-vf", &format!("fps={fps:.4},scale={W}:{H},format=gray"), "-f", "rawvideo", "-"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .context("не вдалося запустити ffmpeg")?;
    let mut buf = vec![];
    child.stdout.take().unwrap().read_to_end(&mut buf)?;
    let _ = child.wait();
    let frames: Vec<&[u8]> = buf.chunks_exact(W * H).collect();
    if frames.is_empty() {
        bail!("не вдалося прочитати кадри");
    }
    Ok(center_of(&frames, W, H))
}

pub fn center_of(frames: &[&[u8]], w: usize, h: usize) -> (f32, f32) {
    let (mut xs, mut ys) = (vec![], vec![]);
    for (i, f) in frames.iter().enumerate() {
        let prev = if i > 0 { Some(frames[i - 1]) } else { None };
        let (mut sx, mut sy, mut sw) = (0.0f64, 0.0f64, 0.0f64);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let p = |dx: isize, dy: isize| f[(y as isize + dy) as usize * w + (x as isize + dx) as usize] as f64;
                let g = (p(1, 0) - p(-1, 0)).abs() + (p(0, 1) - p(0, -1)).abs();
                let m = prev.map(|pf| (f[y * w + x] as f64 - pf[y * w + x] as f64).abs()).unwrap_or(0.0);
                // Центр кадру трохи важливіший (оператор зазвичай тримає об'єкт ближче до центру).
                let cx = (x as f64 / w as f64 - 0.5).abs();
                let wgt = (g * g + 4.0 * m * m) * (1.0 - 0.6 * cx);
                sx += wgt * x as f64;
                sy += wgt * y as f64;
                sw += wgt;
            }
        }
        if sw > 0.0 {
            xs.push((sx / sw / w as f64) as f32);
            ys.push((sy / sw / h as f64) as f32);
        }
    }
    if xs.is_empty() {
        return (0.5, 0.5);
    }
    let med = |v: &mut Vec<f32>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    (med(&mut xs), med(&mut ys))
}

/// Результат перевірки готового рендера.
#[derive(Clone, Debug, Serialize)]
pub struct RenderCheck {
    pub duration_sec: f64,
    /// Чорні ділянки (секунди таймлайну).
    pub black: Vec<(f64, f64)>,
    /// Тиша довше 1.5 с.
    pub silence: Vec<(f64, f64)>,
    /// Застиглі кадри довше 1.5 с.
    pub frozen: Vec<(f64, f64)>,
    pub loudness: Option<Loudness>,
}

/// Відрендерити проєкт у малій роздільності й перевірити: чорні кадри, тиша, застиглий кадр, гучність.
pub fn render_check(p: &Project) -> Result<RenderCheck> {
    let dir = std::env::temp_dir().join(format!("er-check-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let out = dir.join("check.mp4");
    let (w, h) = {
        let (pw, ph) = (p.settings.width.max(2) as f64, p.settings.height.max(2) as f64);
        let s = 320.0 / pw.max(ph);
        (((pw * s / 2.0).round() * 2.0) as u32, ((ph * s / 2.0).round() * 2.0) as u32)
    };
    let mut plan = crate::export::plan(p, &out, &crate::export::ExportOptions { size: Some((w, h)), crf: 30, ..Default::default() })?;
    if let Some(i) = plan.args.iter().position(|a| a == "-preset") {
        plan.args[i + 1] = "veryfast".into();
    }
    crate::export::run(&plan, |_| {})?;
    let o = command(ffmpeg_bin())
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(&out)
        .args(["-vf", "blackdetect=d=0.25:pix_th=0.08,freezedetect=n=0.002:d=1.5", "-af", "silencedetect=n=-50dB:d=1.5,ebur128=peak=true", "-f", "null", "-"])
        .output()?;
    let _ = std::fs::remove_dir_all(&dir);
    let err = String::from_utf8_lossy(&o.stderr);
    Ok(parse_check(&err, plan.duration.secs()))
}

pub fn parse_check(err: &str, duration: f64) -> RenderCheck {
    let field = |l: &str, k: &str| -> Option<f64> { l.split(k).nth(1)?.split_whitespace().next()?.parse().ok() };
    let black = err.lines().filter(|l| l.contains("black_start:")).filter_map(|l| Some((field(l, "black_start:")?, field(l, "black_end:")?))).collect();
    let silence = crate::analyze::parse_silences(err).into_iter().map(|(a, b)| (a.secs(), b.secs())).collect();
    let mut frozen = vec![];
    let mut fs: Option<f64> = None;
    for l in err.lines() {
        if let Some(v) = field(l, "lavfi.freezedetect.freeze_start:") {
            fs = Some(v);
        } else if let Some(v) = field(l, "lavfi.freezedetect.freeze_end:") {
            if let Some(s) = fs.take() {
                frozen.push((s, v));
            }
        }
    }
    if let Some(s) = fs {
        frozen.push((s, duration));
    }
    RenderCheck { duration_sec: duration, black, silence, frozen, loudness: parse_ebur128(err) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ebur128_and_probe() {
        let e = "[Parsed_ebur128_0 @ 0x] Summary:\n\n  Integrated loudness:\n    I:         -18.3 LUFS\n    Threshold: -28.6 LUFS\n\n  Loudness range:\n    LRA:         6.2 LU\n\n  True peak:\n    Peak:       -1.2 dBFS\n";
        let l = parse_ebur128(e).unwrap();
        assert_eq!((l.integrated, l.lra, l.true_peak), (-18.3, 6.2, -1.2));
        let v: Value = serde_json::from_str(r#"{"streams":[{"codec_type":"video","codec_name":"hevc","width":3840,"height":2160,"r_frame_rate":"30000/1001","avg_frame_rate":"29/1","pix_fmt":"yuv420p10le","color_transfer":"arib-std-b67","side_data_list":[{"rotation":-90}],"disposition":{"attached_pic":0}}],"format":{"duration":"10.0","format_name":"mov"}}"#).unwrap();
        let s = summarize_probe(&v);
        assert_eq!(s["video"][0]["hdr"], true);
        assert_eq!(s["video"][0]["variable_frame_rate"], true);
        assert_eq!(s["video"][0]["bit_depth"], 10);
        assert_eq!(s["video"][0]["rotation"], -90.0);
    }

    #[test]
    fn subject_on_the_right() {
        // Яскравий квадрат праворуч на темному тлі.
        let (w, h) = (96, 54);
        let mut f = vec![10u8; w * h];
        for y in 20..34 {
            for x in 70..84 {
                f[y * w + x] = 240;
            }
        }
        let (x, y) = center_of(&[&f, &f], w, h);
        assert!(x > 0.7 && x < 0.85, "{x}");
        assert!((y - 0.5).abs() < 0.1, "{y}");
    }

    #[test]
    fn parses_check() {
        let e = "[blackdetect @ 0x] black_start:0 black_end:0.5 black_duration:0.5\n[silencedetect @ 0x] silence_start: 3\n[silencedetect @ 0x] silence_end: 5 | silence_duration: 2\n[freezedetect @ 0x] lavfi.freezedetect.freeze_start: 6.2\n";
        let c = parse_check(e, 9.0);
        assert_eq!(c.black, vec![(0.0, 0.5)]);
        assert_eq!(c.silence, vec![(3.0, 5.0)]);
        assert_eq!(c.frozen, vec![(6.2, 9.0)]);
    }
}
