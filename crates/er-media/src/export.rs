//! Експорт проєкту у файл через один виклик ffmpeg з `filter_complex`.
//!
//! MVP: основна відеодоріжка (перша видима), усі аудіо з кліпів, текст через drawtext,
//! ефекти кольору/розмиття/ч-б, перехід "з чорного". Решта переходів поки рендериться як
//! з'явлення з чорного; GPU-композитор (етап v1) замінить цей шлях.

use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::{ClipKind, Effect, Project, Time, TrackKind};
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

fn f(t: Time) -> String {
    format!("{:.4}", t.secs())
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

fn effect_filter(e: &Effect) -> String {
    match e {
        Effect::Color { exposure, contrast, saturation, temperature } => {
            let mut s = format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}", exposure * 0.3, 1.0 + contrast, 1.0 + saturation);
            if temperature.abs() > 0.01 {
                s += &format!(",colorbalance=rm={t:.3}:bm={nt:.3}", t = temperature * 0.3, nt = -temperature * 0.3);
            }
            s
        }
        Effect::Blur { radius } => format!("gblur=sigma={radius:.2}"),
        Effect::Sharpen { amount } => format!("unsharp=5:5:{amount:.2}"),
        Effect::Vignette { amount } => format!("vignette=angle={:.3}", 0.2 + amount.clamp(0.0, 1.0) * 0.6),
        Effect::Zoom { from, to } => format!("zoompan=z='{from}+({to}-{from})*on/n':d=1:x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)'"),
        Effect::BlackAndWhite => "hue=s=0".into(),
    }
}

fn hex(c: [u8; 4]) -> String {
    format!("0x{:02x}{:02x}{:02x}@{:.2}", c[0], c[1], c[2], c[3] as f32 / 255.0)
}

pub fn plan(p: &Project, out: &Path, opt: &ExportOptions) -> Result<ExportPlan> {
    let s = &p.settings;
    let (w, h) = (s.width, s.height);
    let fps = format!("{}/{}", s.fps_num, s.fps_den);
    let total = p.duration();
    if total <= Time::ZERO {
        bail!("таймлайн порожній");
    }

    let mut inputs: Vec<String> = vec![]; // шляхи медіа
    let input_idx = |path: &str, inputs: &mut Vec<String>| -> usize {
        if let Some(i) = inputs.iter().position(|x| x == path) {
            i
        } else {
            inputs.push(path.to_string());
            inputs.len() - 1
        }
    };

    let mut graph: Vec<String> = vec![];
    let mut temp_files = vec![];

    // ---- Відео: перша видима відеодоріжка, з чорними вставками на місці пропусків.
    let mut vsegs: Vec<String> = vec![];
    let vtrack = p.tracks.iter().find(|t| t.kind == TrackKind::Video && !t.hidden);
    let mut cursor = Time::ZERO;
    let mut n = 0;
    let push_black = |d: Time, graph: &mut Vec<String>, vsegs: &mut Vec<String>, n: &mut usize| {
        let l = format!("vb{n}");
        graph.push(format!("color=c=black:s={w}x{h}:r={fps}:d={}[{l}]", f(d)));
        vsegs.push(l);
        *n += 1;
    };
    if let Some(t) = vtrack {
        let mut clips: Vec<_> = t.clips.iter().collect();
        clips.sort_by_key(|c| c.start);
        for c in clips {
            let ClipKind::Media { asset, source_in } = &c.kind else { continue };
            let Some(a) = p.asset(asset) else { continue };
            if !a.has_video {
                continue;
            }
            if c.start > cursor {
                push_black(c.start - cursor, &mut graph, &mut vsegs, &mut n);
            }
            let i = input_idx(&a.path, &mut inputs);
            let mut chain = format!(
                "[{i}:v]trim=start={}:end={},setpts=(PTS-STARTPTS)/{:.5},fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p",
                f(*source_in),
                f(*source_in + c.source_len()),
                c.speed
            );
            for e in &c.effects {
                chain += ",";
                chain += &effect_filter(e);
            }
            if let Some(tr) = c.transition_in {
                chain += &format!(",fade=t=in:st=0:d={}", f(tr.duration));
            }
            let l = format!("v{n}");
            graph.push(format!("{chain}[{l}]"));
            vsegs.push(l);
            n += 1;
            cursor = c.end();
        }
    }
    if total > cursor {
        push_black(total - cursor, &mut graph, &mut vsegs, &mut n);
    }
    let concat_in: String = vsegs.iter().map(|l| format!("[{l}]")).collect();
    graph.push(format!("{concat_in}concat=n={}:v=1:a=0[vbase]", vsegs.len()));

    // ---- Текст.
    let mut vlast = "vbase".to_string();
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
                f(c.start),
                f(c.end())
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

    // ---- Аудіо: звук з відеокліпів і аудіодоріжок, зведення amix.
    let mut asegs = vec![];
    for t in p.tracks.iter().filter(|t| t.kind != TrackKind::Text && !t.muted) {
        if t.kind == TrackKind::Video && vtrack.map(|v| v.id != t.id).unwrap_or(true) {
            continue;
        }
        for c in &t.clips {
            let ClipKind::Media { asset, source_in } = &c.kind else { continue };
            let Some(a) = p.asset(asset) else { continue };
            if !a.has_audio || c.volume <= 0.0 {
                continue;
            }
            let i = input_idx(&a.path, &mut inputs);
            let ms = (c.start.secs() * 1000.0).round() as i64;
            let mut chain = format!("[{i}:a]atrim=start={}:end={},asetpts=PTS-STARTPTS", f(*source_in), f(*source_in + c.source_len()));
            let tempo = atempo_chain(c.speed);
            if !tempo.is_empty() {
                chain += ",";
                chain += &tempo;
            }
            chain += &format!(",aresample=48000,volume={:.3}", c.volume);
            if let Some(tr) = c.transition_in {
                chain += &format!(",afade=t=in:st=0:d={}", f(tr.duration));
            }
            chain += &format!(",adelay={ms}|{ms}");
            let l = format!("a{}", asegs.len());
            graph.push(format!("{chain}[{l}]"));
            asegs.push(l);
        }
    }
    let alabel = if asegs.is_empty() {
        graph.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={}[aout]", f(total)));
        "aout".to_string()
    } else {
        let ins: String = asegs.iter().map(|l| format!("[{l}]")).collect();
        graph.push(format!("{ins}amix=inputs={}:normalize=0:duration=longest,atrim=duration={}[aout]", asegs.len(), f(total)));
        "aout".to_string()
    };

    let mut args: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-progress".into(), "pipe:1".into(), "-nostats".into()];
    for i in &inputs {
        args.push("-i".into());
        args.push(i.clone());
    }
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
    args.extend(["-t".into(), f(total)]);
    args.push(out.to_string_lossy().to_string());
    Ok(ExportPlan { args, duration: total, temp_files })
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

    #[test]
    fn builds_filter_graph() {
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
        let v = e.project.tracks[0].id.clone();
        let tt = e.project.tracks[2].id.clone();
        let c = e
            .apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::from_secs(2.0), source_out: Time::from_secs(6.0), start: Some(Time::from_secs(1.0)) }, EditOrigin::User)
            .unwrap()[0]
            .clone();
        e.apply(Command::SetSpeed { clip: c, speed: 2.0 }, EditOrigin::User).unwrap();
        e.apply(Command::AddText { track: tt, start: Time::ZERO, duration: Time::from_secs(2.0), text: "Привіт".into(), style: None }, EditOrigin::User).unwrap();
        let plan = plan(&e.project, Path::new("/tmp/out.mp4"), &ExportOptions::default()).unwrap();
        let g = plan.args.iter().position(|a| a == "-filter_complex").map(|i| &plan.args[i + 1]).unwrap();
        assert!(g.contains("color=c=black:s=1920x1080:r=30/1:d=1.0000[vb0]"), "{g}");
        assert!(g.contains("trim=start=2.0000:end=6.0000,setpts=(PTS-STARTPTS)/2.00000"), "{g}");
        assert!(g.contains("atempo=2.0"), "{g}");
        assert!(g.contains("adelay=1000|1000"), "{g}");
        assert!(g.contains("drawtext=textfile="), "{g}");
        assert_eq!(plan.duration, Time::from_secs(3.0));
    }

    #[test]
    fn atempo() {
        assert_eq!(atempo_chain(1.0), "");
        assert_eq!(atempo_chain(4.0), "atempo=2.0,atempo=2.00000");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.50000");
    }
}
