//! Експорт проєкту у файл через один виклик ffmpeg з `filter_complex`.
//!
//! Відео: перша видима відеодоріжка, чорні вставки на місці пропусків, кадрування, ефекти,
//! переходи (з чорного — `fade`, решта — `xfade` з останнім кадром попереднього кліпа).
//! Текст: `drawtext`. Звук: усі кліпи з урахуванням швидкості, гучності, згасань, зведення `amix`.
//! Той самий аудіограф використовується для звуку в прев'ю.

use crate::filters::{self, secs};
use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::{ClipKind, Project, Time, TrackKind, TransitionKind};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub codec: Codec,
    /// CRF: менше = якісніше (18–28).
    pub crf: u8,
    /// Тека для тимчасових файлів (тексти для drawtext).
    pub temp_dir: PathBuf,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions { codec: Codec::H264, crf: 20, temp_dir: std::env::temp_dir() }
    }
}

pub struct ExportPlan {
    pub args: Vec<String>,
    pub duration: Time,
    temp_files: Vec<PathBuf>,
}

impl Drop for ExportPlan {
    fn drop(&mut self) {
        for f in &self.temp_files {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// Ланцюжок atempo (кожен фільтр приймає 0.5..2.0).
fn atempo_chain(mut speed: f64) -> String {
    let mut parts = vec![];
    while speed > 2.0 {
        parts.push("atempo=2.0".to_string());
        speed /= 2.0;
    }
    while speed < 0.5 {
        parts.push("atempo=0.5".to_string());
        speed /= 0.5;
    }
    if (speed - 1.0).abs() > 1e-6 {
        parts.push(format!("atempo={speed:.5}"));
    }
    parts.join(",")
}

fn hex(c: [u8; 4]) -> String {
    format!("0x{:02x}{:02x}{:02x}@{:.2}", c[0], c[1], c[2], c[3] as f32 / 255.0)
}

#[derive(Default)]
struct Inputs(Vec<String>);

impl Inputs {
    fn idx(&mut self, path: &str) -> usize {
        if let Some(i) = self.0.iter().position(|x| x == path) {
            i
        } else {
            self.0.push(path.to_string());
            self.0.len() - 1
        }
    }

    fn args(&self) -> Vec<String> {
        self.0.iter().flat_map(|p| ["-i".to_string(), p.clone()]).collect()
    }
}

/// Аудіограф: усі звукові кліпи від моменту `from`. Повертає мітку виходу.
fn audio_graph(p: &Project, from: Time, total: Time, inputs: &mut Inputs, graph: &mut Vec<String>) -> String {
    let vtrack = p.tracks.iter().find(|t| t.kind == TrackKind::Video && !t.hidden).map(|t| t.id.clone());
    let mut asegs = vec![];
    for t in p.tracks.iter().filter(|t| t.kind != TrackKind::Text && !t.muted) {
        if t.kind == TrackKind::Video && vtrack.as_deref() != Some(t.id.as_str()) {
            continue;
        }
        for c in &t.clips {
            let ClipKind::Media { asset, source_in } = &c.kind else { continue };
            let Some(a) = p.asset(asset) else { continue };
            if !a.has_audio || c.volume <= 0.0 || c.end() <= from {
                continue;
            }
            let i = inputs.idx(&a.path);
            let mut chain = format!("[{i}:a]atrim=start={}:end={},asetpts=PTS-STARTPTS", secs(*source_in), secs(*source_in + c.source_len()));
            let tempo = atempo_chain(c.speed);
            if !tempo.is_empty() {
                chain += ",";
                chain += &tempo;
            }
            chain += &format!(",aresample=48000,aformat=channel_layouts=stereo,volume={:.3}", c.volume);
            let fade_in = if c.fade_in > Time::ZERO { c.fade_in } else { c.transition_in.map(|t| t.duration).unwrap_or(Time::ZERO) };
            if fade_in > Time::ZERO {
                chain += &format!(",afade=t=in:st=0:d={}", secs(fade_in));
            }
            if c.fade_out > Time::ZERO {
                chain += &format!(",afade=t=out:st={}:d={}", secs(c.duration - c.fade_out), secs(c.fade_out));
            }
            // Кліп почався раніше за `from` — обрізаємо його початок, інакше затримуємо.
            if c.start < from {
                chain += &format!(",atrim=start={},asetpts=PTS-STARTPTS", secs(from - c.start));
            } else {
                let ms = ((c.start - from).secs() * 1000.0).round() as i64;
                chain += &format!(",adelay={ms}|{ms}");
            }
            let l = format!("a{}", asegs.len());
            graph.push(format!("{chain}[{l}]"));
            asegs.push(l);
        }
    }
    let len = total - from;
    if asegs.is_empty() {
        graph.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={}[aout]", secs(len)));
    } else {
        let ins: String = asegs.iter().map(|l| format!("[{l}]")).collect();
        graph.push(format!("{ins}amix=inputs={}:normalize=0:duration=longest,atrim=duration={}[aout]", asegs.len(), secs(len)));
    }
    "aout".into()
}

struct Seg {
    label: String,
    dur: Time,
    transition: Option<(TransitionKind, Time)>,
}

pub fn plan(p: &Project, out: &Path, opt: &ExportOptions) -> Result<ExportPlan> {
    let s = &p.settings;
    let (w, h) = (s.width, s.height);
    let fps = format!("{}/{}", s.fps_num, s.fps_den);
    let total = p.duration();
    if total <= Time::ZERO {
        bail!("таймлайн порожній");
    }
    let mut inputs = Inputs::default();
    let mut graph: Vec<String> = vec![];
    let mut temp_files = vec![];

    // ---- Відео-сегменти.
    let norm = format!("fps={fps},settb=AVTB,format=yuv420p");
    let mut segs: Vec<Seg> = vec![];
    let black = |d: Time, n: usize, graph: &mut Vec<String>| -> Seg {
        let l = format!("vb{n}");
        graph.push(format!("color=c=black:s={w}x{h}:r={fps}:d={},setsar=1,{norm}[{l}]", secs(d)));
        Seg { label: l, dur: d, transition: None }
    };
    let mut cursor = Time::ZERO;
    if let Some(t) = p.tracks.iter().find(|t| t.kind == TrackKind::Video && !t.hidden) {
        let mut clips: Vec<_> = t.clips.iter().collect();
        clips.sort_by_key(|c| c.start);
        for c in clips {
            let ClipKind::Media { asset, source_in } = &c.kind else { continue };
            let Some(a) = p.asset(asset) else { continue };
            if !a.has_video {
                continue;
            }
            if c.start > cursor {
                let n = segs.len();
                segs.push(black(c.start - cursor, n, &mut graph));
            }
            let i = inputs.idx(&a.path);
            let mut chain = format!(
                "[{i}:v]trim=start={}:end={},setpts=(PTS-STARTPTS)/{:.5},{}",
                secs(*source_in),
                secs(*source_in + c.source_len()),
                c.speed,
                filters::clip_look(&c.framing, &c.effects, w, h)
            );
            if c.opacity < 0.999 {
                chain += &format!(",colorchannelmixer=rr={o:.3}:gg={o:.3}:bb={o:.3}", o = c.opacity);
            }
            let mut transition = None;
            if let Some(tr) = c.transition_in {
                match filters::xfade_name(tr.kind) {
                    Some(_) if !segs.is_empty() => transition = Some((tr.kind, tr.duration.min(c.duration))),
                    _ => chain += &format!(",fade=t=in:st=0:d={}", secs(tr.duration)),
                }
            }
            chain += &format!(",trim=duration={},{norm}", secs(c.duration));
            let l = format!("v{}", segs.len());
            graph.push(format!("{chain}[{l}]"));
            segs.push(Seg { label: l, dur: c.duration, transition });
            cursor = c.end();
        }
    }
    if total > cursor {
        let n = segs.len();
        segs.push(black(total - cursor, n, &mut graph));
    }

    // Склеювання: concat або xfade, де останній кадр попереднього фрагмента "заморожується"
    // на час переходу, щоб загальна тривалість не змінювалась.
    let mut acc = segs[0].label.clone();
    let mut acc_len = segs[0].dur;
    for (n, seg) in segs.iter().enumerate().skip(1) {
        let out = format!("x{n}");
        match seg.transition {
            Some((kind, d)) => {
                let name = filters::xfade_name(kind).unwrap_or("fade");
                graph.push(format!("[{acc}]tpad=stop_mode=clone:stop_duration={}[p{n}]", secs(d)));
                graph.push(format!("[p{n}][{}]xfade=transition={name}:duration={}:offset={}[{out}]", seg.label, secs(d), secs(acc_len)));
            }
            None => graph.push(format!("[{acc}][{}]concat=n=2:v=1:a=0[{out}]", seg.label)),
        }
        acc = out;
        acc_len = acc_len + seg.dur;
    }

    // ---- Текст.
    let mut vlast = acc;
    let mut ti = 0;
    for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Text && !t.hidden) {
        for c in &t.clips {
            let ClipKind::Text { text, style } = &c.kind else { continue };
            let file = opt.temp_dir.join(format!("er-text-{}-{ti}.txt", std::process::id()));
            std::fs::write(&file, text)?;
            let path = file.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'");
            temp_files.push(file);
            let mut dt = format!(
                "drawtext=textfile='{path}':fontsize={:.0}:fontcolor={}:x=(w-text_w)/2:y=h*{:.3}-text_h/2:enable='between(t,{},{})'",
                style.size * h as f32 / 1080.0,
                hex(style.color),
                style.y,
                secs(c.start),
                secs(c.end())
            );
            if style.outline {
                dt += ":borderw=3:bordercolor=black";
            }
            if style.background {
                dt += ":box=1:boxcolor=black@0.55:boxborderw=12";
            }
            let l = format!("vt{ti}");
            graph.push(format!("[{vlast}]{dt}[{l}]"));
            vlast = l;
            ti += 1;
        }
    }

    let alabel = audio_graph(p, Time::ZERO, total, &mut inputs, &mut graph);

    let mut args: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-progress".into(), "pipe:1".into(), "-nostats".into()];
    args.extend(inputs.args());
    args.push("-filter_complex".into());
    args.push(graph.join(";"));
    args.extend(["-map".into(), format!("[{vlast}]"), "-map".into(), format!("[{alabel}]")]);
    let (vc, extra) = match opt.codec {
        Codec::H264 => ("libx264", vec!["-preset", "medium"]),
        Codec::H265 => ("libx265", vec!["-preset", "medium", "-tag:v", "hvc1"]),
    };
    args.extend(["-c:v".into(), vc.into(), "-crf".into(), opt.crf.to_string(), "-pix_fmt".into(), "yuv420p".into()]);
    args.extend(extra.into_iter().map(String::from));
    args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(), "-movflags".into(), "+faststart".into()]);
    args.extend(["-t".into(), secs(total)]);
    args.push(out.to_string_lossy().to_string());
    Ok(ExportPlan { args, duration: total, temp_files })
}

/// Аргументи ffmpeg для звуку прев'ю: зведення від моменту `from`, PCM s16le 48 кГц стерео в stdout.
pub fn audio_preview_args(p: &Project, from: Time) -> Option<Vec<String>> {
    let total = p.duration();
    if from >= total {
        return None;
    }
    let mut inputs = Inputs::default();
    let mut graph = vec![];
    let out = audio_graph(p, from, total, &mut inputs, &mut graph);
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(inputs.args());
    args.extend(["-filter_complex".into(), graph.join(";"), "-map".into(), format!("[{out}]")]);
    args.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-"].map(String::from));
    Some(args)
}

/// Запускає експорт; `progress` отримує частку 0..1. Блокує потік.
pub fn run(plan: &ExportPlan, mut progress: impl FnMut(f32)) -> Result<()> {
    let mut child = command(ffmpeg_bin())
        .args(&plan.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("не вдалося запустити ffmpeg")?;
    let stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut tail: Vec<String> = vec![];
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            tail.push(l);
            if tail.len() > 20 {
                tail.remove(0);
            }
        }
        tail.join("\n")
    });
    let total = plan.duration.secs().max(0.001);
    for line in BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
            progress(((us / 1e6) / total).clamp(0.0, 1.0) as f32);
        }
    }
    let st = child.wait()?;
    let tail = err_thread.join().unwrap_or_default();
    if !st.success() {
        bail!("ffmpeg завершився з помилкою:\n{tail}");
    }
    progress(1.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use er_core::*;

    fn project() -> (Editor, String) {
        let mut e = Editor::new(Project::new("t"));
        let asset = MediaAsset {
            id: String::new(),
            path: "/v/a.mp4".into(),
            name: "a.mp4".into(),
            duration: Time::from_secs(20.0),
            has_video: true,
            has_audio: true,
            width: 1280,
            height: 720,
            analysis: Default::default(),
        };
        let m = e.apply(Command::ImportMedia { asset }, EditOrigin::User).unwrap()[0].clone();
        (e, m)
    }

    #[test]
    fn builds_filter_graph() {
        let (mut e, m) = project();
        let v = e.project.tracks[0].id.clone();
        let tt = e.project.tracks[2].id.clone();
        let c = e
            .apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::from_secs(2.0), source_out: Time::from_secs(6.0), start: Some(Time::from_secs(1.0)) }, EditOrigin::User)
            .unwrap()[0]
            .clone();
        e.apply(Command::SetSpeed { clip: c, speed: 2.0 }, EditOrigin::User).unwrap();
        e.apply(Command::AddText { track: tt, start: Time::ZERO, duration: Time::from_secs(2.0), text: "Привіт".into(), style: None }, EditOrigin::User).unwrap();
        let c2 = e
            .apply(Command::AddClip { track: v, asset: m, source_in: Time::from_secs(8.0), source_out: Time::from_secs(10.0), start: None }, EditOrigin::User)
            .unwrap()[0]
            .clone();
        e.apply(Command::SetTransition { clip: c2.clone(), transition: Some(Transition { kind: TransitionKind::SlideLeft, duration: Time::from_secs(0.5) }) }, EditOrigin::User).unwrap();
        e.apply(Command::SetFades { clip: c2, fade_in: Time::ZERO, fade_out: Time::from_secs(1.0) }, EditOrigin::User).unwrap();
        let plan = plan(&e.project, Path::new("/tmp/out.mp4"), &ExportOptions::default()).unwrap();
        let g = plan.args.iter().position(|a| a == "-filter_complex").map(|i| &plan.args[i + 1]).unwrap();
        assert!(g.contains("color=c=black:s=1920x1080:r=30/1:d=1.0000"), "{g}");
        assert!(g.contains("trim=start=2.0000:end=6.0000,setpts=(PTS-STARTPTS)/2.00000"), "{g}");
        assert!(g.contains("xfade=transition=slideleft:duration=0.5000:offset=3.0000"), "{g}");
        assert!(g.contains("afade=t=out:st=1.0000:d=1.0000"), "{g}");
        assert!(g.contains("atempo=2.0"), "{g}");
        assert!(g.contains("adelay=1000|1000"), "{g}");
        assert!(g.contains("drawtext=textfile="), "{g}");
        assert_eq!(plan.duration, Time::from_secs(5.0));
    }

    #[test]
    fn audio_preview_from_offset() {
        let (mut e, m) = project();
        let v = e.project.tracks[0].id.clone();
        e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::ZERO, source_out: Time::from_secs(4.0), start: None }, EditOrigin::User).unwrap();
        e.apply(Command::AddClip { track: v, asset: m, source_in: Time::ZERO, source_out: Time::from_secs(4.0), start: None }, EditOrigin::User).unwrap();
        let args = audio_preview_args(&e.project, Time::from_secs(2.0)).unwrap();
        let g = &args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
        assert!(g.contains("atrim=start=2.0000,asetpts"), "{g}");
        assert!(g.contains("adelay=2000|2000"), "{g}");
        assert!(g.contains("atrim=duration=6.0000[aout]"), "{g}");
        assert!(audio_preview_args(&e.project, Time::from_secs(9.0)).is_none());
    }

    #[test]
    fn atempo() {
        assert_eq!(atempo_chain(1.0), "");
        assert_eq!(atempo_chain(4.0), "atempo=2.0,atempo=2.00000");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.50000");
    }
}
