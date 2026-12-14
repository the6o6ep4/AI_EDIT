//! Рендер таймлайну через один виклик ffmpeg з `filter_complex`. Той самий граф
//! використовується для експорту файлу, кадрів прев'ю і плавного відтворення.
//!
//! Відео: кожна видима відеодоріжка складається з кліпів і прозорих пропусків,
//! доріжки накладаються одна на одну (верхня в списку — поверх). Кожен кліп — окремий
//! вхід з `-ss`, тож рендер з середини довгого файлу не декодує його з початку.
//! Текст: `drawtext` з вбудованим шрифтом. Звук: усі кліпи, зведення `amix`.

use crate::filters::{self, secs};
use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::{BlendMode, Clip, ClipKind, TextAlign, TextAnim, Command, EditOrigin, Editor, Param, Project, Time, TrackKind, TransitionKind};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;

static FONT: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");

/// Шлях до вбудованого шрифту (пишеться в тимчасову теку один раз).
pub fn font_file() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let p = std::env::temp_dir().join(format!("edit-room-font-{}.ttf", FONT.len()));
        if std::fs::metadata(&p).map(|m| m.len() as usize == FONT.len()).unwrap_or(false) {
            return Some(p);
        }
        std::fs::write(&p, FONT).ok().map(|_| p)
    })
    .clone()
}

/// Екранування шляху для опцій фільтрів (`C:\\x` -> `C\\:/x`).
fn filter_path(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
}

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
    /// Роздільна здатність виходу; `None` — як у проєкті.
    pub size: Option<(u32, u32)>,
    /// Частота кадрів (чисельник, знаменник); `None` — як у проєкті.
    pub fps: Option<(u32, u32)>,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions { codec: Codec::H264, crf: 20, temp_dir: std::env::temp_dir(), size: None, fps: None }
    }
}

/// Тимчасові файли рендера; видаляються разом з планом.
#[derive(Default)]
struct TempFiles(Vec<PathBuf>);

impl Drop for TempFiles {
    fn drop(&mut self) {
        for f in &self.0 {
            let _ = std::fs::remove_file(f);
        }
    }
}

pub struct ExportPlan {
    pub args: Vec<String>,
    pub duration: Time,
    _temp: TempFiles,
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

/// Входи ffmpeg: по одному на кліп, з перемоткою до потрібного місця.
#[derive(Default)]
struct Inputs {
    args: Vec<String>,
    by_clip: HashMap<String, usize>,
    n: usize,
}

impl Inputs {
    fn clip(&mut self, clip: &str, path: &str, from: Time, len: Time) -> usize {
        if let Some(i) = self.by_clip.get(clip) {
            return *i;
        }
        let i = self.n;
        self.n += 1;
        self.args.extend(["-ss".into(), secs(from.max(Time::ZERO)), "-t".into(), secs(len + Time::from_secs(0.5)), "-i".into(), path.to_string()]);
        self.by_clip.insert(clip.to_string(), i);
        i
    }
}

/// Параметри рендера: розмір кадру, частота, тривалість.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// Точна тривалість результату; `None` — до кінця останнього кліпа.
    pub duration: Option<Time>,
}

impl Spec {
    pub fn of(p: &Project) -> Spec {
        Spec { width: p.settings.width, height: p.settings.height, fps_num: p.settings.fps_num, fps_den: p.settings.fps_den, duration: None }
    }
}

struct Graph {
    inputs: Inputs,
    filters: Vec<String>,
    video: String,
    audio: Option<String>,
    duration: Time,
    temp: TempFiles,
}

/// Відеограф: доріжки з прозорими пропусками, накладені на чорне тло, і текст.
fn video_graph(p: &Project, s: &Spec, total: Time, inputs: &mut Inputs, g: &mut Vec<String>, temp_dir: &Path, temp: &mut TempFiles) -> Result<String> {
    let (w, h) = (s.width & !1, s.height & !1);
    let fps = format!("{}/{}", s.fps_num, s.fps_den);
    let norm = format!("fps={fps},settb=AVTB,format=yuva420p");
    g.push(format!("color=c=black:s={w}x{h}:r={fps}:d={},setsar=1,settb=AVTB,format=yuv420p[base]", secs(total)));
    let mut base = "base".to_string();

    // Знизу догори: остання відеодоріжка в списку — найнижчий шар.
    let tracks: Vec<_> = p.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.hidden).collect();
    for (tn, t) in tracks.iter().rev().enumerate() {
        let mut clips: Vec<_> = t
            .clips
            .iter()
            .filter(|c| c.start < total)
            .filter_map(|c| match &c.kind {
                ClipKind::Media { asset, source_in } => p.asset(asset).filter(|a| a.has_video).map(|a| (c, a, *source_in)),
                _ => None,
            })
            .collect();
        if clips.is_empty() {
            continue;
        }
        clips.sort_by_key(|(c, _, _)| c.start);
        struct Seg {
            label: String,
            dur: Time,
            xfade: Option<(TransitionKind, Time)>,
        }
        let mut segs: Vec<Seg> = vec![];
        let mut cursor = Time::ZERO;
        let gap = |d: Time, label: String, g: &mut Vec<String>| {
            g.push(format!("color=c=black@0.0:s={w}x{h}:r={fps}:d={},setsar=1,{norm}[{label}]", secs(d)));
            Seg { label, dur: d, xfade: None }
        };
        for (c, a, source_in) in clips {
            if c.start > cursor {
                let l = format!("g{tn}_{}", segs.len());
                segs.push(gap(c.start - cursor, l, g));
            }
            let len = c.source_len();
            // Стабілізація: точна (аналіз vidstab покриває кліп) або швидка (deshake).
            let (from, off, stab) = match &c.stabilize {
                Some(st) => {
                    let smooth = 5.0 + st.strength * 45.0;
                    match st.analysis.as_ref().filter(|a| Path::new(&a.trf).exists() && source_in >= a.start && source_in + len <= a.start + a.len + Time::from_secs(0.05)) {
                        Some(a) => (a.start, source_in - a.start, format!("vidstabtransform=input='{}':smoothing={smooth:.0}:optzoom=1:interpol=bilinear,", filter_path(Path::new(&a.trf)))),
                        None => {
                            let r = 16 * (1 + (st.strength * 3.0).round() as u32);
                            (source_in, Time::ZERO, format!("deshake=rx={r}:ry={r}:edge=mirror,"))
                        }
                    }
                }
                None => (source_in, Time::ZERO, String::new()),
            };
            let key = if stab.is_empty() { c.id.clone() } else { format!("{}#stab", c.id) };
            let i = inputs.clip(&key, &a.path, from, len + off);
            let pts = if c.speed_curve.is_empty() {
                format!("(PTS-STARTPTS)/{:.5}", c.speed)
            } else {
                format!("'({})/TB'", filters::speed_curve_pts(c, "(T-STARTT)"))
            };
            let interp = filters::frame_interp(c, w, h, &fps);
            // Для інтерполяції потрібен ще один кадр після кінця кліпа, інакше останній відрізок
            // не домальовується (зайве потім відрізає trim=duration).
            let tail = if interp.is_empty() { Time::ZERO } else { Time::from_secs(0.25) };
            let mut chain = format!(
                "[{i}:v]{stab}trim=start={}:end={},setpts={pts},{}{}",
                secs(off),
                secs(off + len + tail),
                interp,
                filters::clip_look(c, w, h, &fps, &format!("q{tn}_{}_", segs.len()))
            );
            chain += ",format=yuva420p";
            if c.has_transform() {
                let l = format!("tf{tn}_{}", segs.len());
                chain += &transform_filters(c, w, h);
                g.push(format!("{chain}[{l}]"));
                g.push(format!("color=c=black@0.0:s={w}x{h}:r={fps}:d={},format=yuva420p[{l}c]", secs(c.duration + Time::from_secs(0.2))));
                chain = format!(
                    "[{l}c][{l}]overlay=x='(W-w)/2+{}*W':y='(H-h)/2+{}*H':format=auto:eof_action=pass,format=yuva420p",
                    filters::param_expr(c, Param::X, "t"),
                    filters::param_expr(c, Param::Y, "t")
                );
            }
            if c.is_animated(Param::Opacity) {
                // Анімована непрозорість: sendcmd щокадру передає значення у свій colorchannelmixer.
                let name = format!("colorchannelmixer@op{}", unique());
                let file = temp_dir.join(format!("er-cmd-{}-{}.txt", std::process::id(), unique()));
                std::fs::write(&file, format!("0.0-100000.0 [expr] {name} aa '{}';\n", filters::param_expr(c, Param::Opacity, "T")))?;
                chain += &format!(",sendcmd=f='{}',{name}=aa=1", filter_path(&file));
                temp.0.push(file);
            } else if c.opacity < 0.999 {
                chain += &format!(",colorchannelmixer=aa={:.3}", c.opacity.max(0.0));
            }
            let mut xfade = None;
            if let Some(tr) = c.transition_in {
                let prev_adjacent = segs.last().map(|s| !s.label.starts_with('g')).unwrap_or(false);
                match filters::xfade_name(tr.kind) {
                    Some(_) if prev_adjacent => xfade = Some((tr.kind, tr.duration.min(c.duration))),
                    _ => chain += &format!(",fade=t=in:st=0:d={}:alpha=1", secs(tr.duration)),
                }
            }
            chain += &format!(",trim=duration={},{norm}", secs(c.duration));
            let l = format!("v{tn}_{}", segs.len());
            g.push(format!("{chain}[{l}]"));
            segs.push(Seg { label: l, dur: c.duration, xfade });
            cursor = c.end();
        }
        if total > cursor {
            let l = format!("g{tn}_{}", segs.len());
            segs.push(gap(total - cursor, l, g));
        }
        // Склеювання доріжки: concat або xfade з "заморожуванням" останнього кадру попереднього.
        let mut acc = segs[0].label.clone();
        let mut acc_len = segs[0].dur;
        for (n, seg) in segs.iter().enumerate().skip(1) {
            let out = format!("j{tn}_{n}");
            match seg.xfade {
                Some((kind, d)) => {
                    let name = filters::xfade_name(kind).unwrap_or("fade");
                    g.push(format!("[{acc}]tpad=stop_mode=clone:stop_duration={}[p{tn}_{n}]", secs(d)));
                    g.push(format!("[p{tn}_{n}][{}]xfade=transition={name}:duration={}:offset={}[{out}]", seg.label, secs(d), secs(acc_len)));
                }
                None => g.push(format!("[{acc}][{}]concat=n=2:v=1:a=0[{out}]", seg.label)),
            }
            acc = out;
            acc_len = acc_len + seg.dur;
        }
        let out = format!("L{tn}");
        if t.blend == BlendMode::Normal {
            g.push(format!("[{base}][{acc}]overlay=format=auto:eof_action=pass,format=yuv420p[{out}]"));
        } else {
            // Режим накладання в RGB, результат — лише там, де доріжка непрозора.
            g.push(format!("[{base}]split=2[bb{tn}][bo{tn}]"));
            g.push(format!("[{acc}]split=2[ta{tn}][tm{tn}]"));
            g.push(format!("[bb{tn}]format=gbrp[bg{tn}]"));
            g.push(format!("[ta{tn}]format=gbrp[tg{tn}]"));
            g.push(format!("[bg{tn}][tg{tn}]blend=all_mode={}:shortest=1,format=yuv420p[bl{tn}]", t.blend.ffmpeg()));
            g.push(format!("[tm{tn}]alphaextract[am{tn}]"));
            g.push(format!("[bl{tn}][am{tn}]alphamerge[ba{tn}]"));
            g.push(format!("[bo{tn}][ba{tn}]overlay=format=auto:eof_action=pass,format=yuv420p[{out}]"));
        }
        base = out;
    }

    // Текст.
    let font = font_file();
    let mut ti = 0;
    for t in p.tracks.iter().rev().filter(|t| t.kind == TrackKind::Text && !t.hidden) {
        for c in t.clips.iter().filter(|c| c.start < total) {
            let ClipKind::Text { text, style } = &c.kind else { continue };
            let file = temp_dir.join(format!("er-text-{}-{}-{ti}.txt", std::process::id(), unique()));
            std::fs::write(&file, text)?;
            let path = filter_path(&file);
            temp.0.push(file);
            let mut dt = String::from("drawtext=");
            let local = format!("(t-{})", secs(c.start));
            if let Some(f) = &font {
                dt += &format!("fontfile='{}':", filter_path(f));
            }
            let x0 = match style.align {
                TextAlign::Left => format!("w*{:.4}", style.margin),
                TextAlign::Center => "(w-text_w)/2".to_string(),
                TextAlign::Right => format!("w-text_w-w*{:.4}", style.margin),
            };
            // Анімація появи/зникнення: u_in росте 0→1 за 0.35 с від початку, u_out спадає до кінця.
            let ad = (c.duration.secs() / 3.0).clamp(0.01, 0.35);
            let u_in = format!("min(1,max(0,(t-{})/{ad:.3}))", secs(c.start));
            let u_out = format!("min(1,max(0,({}-t)/{ad:.3}))", secs(c.end()));
            let (mut dx, mut dy, mut fade) = (String::new(), String::new(), String::new());
            match style.anim {
                TextAnim::None => {}
                TextAnim::Fade => fade = format!("*{u_in}*{u_out}"),
                TextAnim::Slide => {
                    dx = format!("-(1-{u_in})*(1-{u_in})*0.12*w");
                    fade = format!("*{u_in}*{u_out}");
                }
                TextAnim::Rise => {
                    dy = format!("+(1-{u_in})*(1-{u_in})*0.06*h");
                    fade = format!("*{u_in}*{u_out}");
                }
            }
            dt += &format!(
                "textfile='{path}':fontsize={:.0}:fontcolor={}:line_spacing={:.0}:x='{x0}+{}*w{dx}':y='h*{:.3}-text_h/2+{}*h{dy}':enable='between(t,{},{})'",
                style.size * h as f32 / 1080.0,
                hex(style.color),
                style.size * h as f32 / 1080.0 * 0.15,
                filters::param_expr(c, Param::X, &local),
                style.y,
                filters::param_expr(c, Param::Y, &local),
                secs(c.start),
                secs(c.end())
            );
            if c.is_animated(Param::Opacity) || c.opacity < 0.999 || !fade.is_empty() {
                dt += &format!(":alpha='max(0,min(1,{}{fade}))'", filters::param_expr(c, Param::Opacity, &local));
            }
            if style.outline {
                dt += &format!(":borderw={:.0}:bordercolor=black", (3.0 * h as f32 / 1080.0).max(1.0));
            }
            if style.background {
                dt += &format!(":box=1:boxcolor=black@0.55:boxborderw={:.0}", (14.0 * h as f32 / 1080.0).max(2.0));
            }
            let l = format!("vt{ti}");
            g.push(format!("[{base}]{dt}[{l}]"));
            base = l;
            ti += 1;
        }
    }
    Ok(base)
}

/// Поворот і масштаб кліпа (позиція — в overlay). Поворот робиться на полотні-діагоналі,
/// щоб кути не обрізались, масштаб — щокадрово.
fn transform_filters(c: &Clip, w: u32, h: u32) -> String {
    let mut f = String::new();
    let rotated = c.is_animated(Param::Rotation) || c.transform.rotation.abs() > 0.01;
    let (mut bw, mut bh) = (w, h);
    if rotated {
        let diag = (((w as f64).hypot(h as f64)).ceil() as u32 + 1) & !1;
        f += &format!(",rotate=a='{}*PI/180':ow={diag}:oh={diag}:c=black@0", filters::param_expr(c, Param::Rotation, "t"));
        (bw, bh) = (diag, diag);
    }
    if c.is_animated(Param::Scale) || (c.transform.scale - 1.0).abs() > 0.001 {
        let s = filters::param_expr(c, Param::Scale, "t");
        f += &format!(",scale=w='max(2,trunc({bw}*{s}/2)*2)':h='max(2,trunc({bh}*{s}/2)*2)':eval=frame");
    }
    f
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Аудіограф: усі звукові кліпи. Повертає мітку виходу.
fn audio_graph(p: &Project, total: Time, inputs: &mut Inputs, g: &mut Vec<String>) -> String {
    // Звичайні доріжки і ті, що приглушуються під них (дакінг).
    let mut asegs = vec![];
    let mut ducked: Vec<(String, f32)> = vec![];
    let any_solo = p.tracks.iter().any(|t| t.solo && t.kind != TrackKind::Text);
    for t in p.tracks.iter().filter(|t| t.kind != TrackKind::Text && !t.muted && (!any_solo || t.solo)) {
        if t.kind == TrackKind::Video && t.hidden {
            continue;
        }
        for c in t.clips.iter().filter(|c| c.start < total) {
            let ClipKind::Media { asset, source_in } = &c.kind else { continue };
            let Some(a) = p.asset(asset) else { continue };
            if !a.has_audio || (c.volume <= 0.0 && !c.is_animated(Param::Volume)) {
                continue;
            }
            let len = c.source_len();
            let i = inputs.clip(&c.id, &a.path, *source_in, len);
            let mut chain = if c.speed_curve.is_empty() {
                let mut chain = format!("[{i}:a]atrim=end={},asetpts=PTS-STARTPTS", secs(len));
                let tempo = atempo_chain(c.speed);
                if !tempo.is_empty() {
                    chain += ",";
                    chain += &tempo;
                }
                chain
            } else {
                // Крива швидкості: звук шматками зі сталим темпом кожен.
                let n = ((c.duration.secs() / 0.25).ceil() as usize).clamp(2, 48);
                let k = asegs.len();
                let outs: String = (0..n).map(|j| format!("[as{k}_{j}]")).collect();
                g.push(format!("[{i}:a]aresample=48000,asplit={n}{outs}"));
                let mut parts = String::new();
                for j in 0..n {
                    let ua = c.duration.scale(j as f64 / n as f64);
                    let ub = c.duration.scale((j + 1) as f64 / n as f64);
                    let (sa, sb) = (c.src_at(ua), c.src_at(ub));
                    let tempo = atempo_chain((sb - sa).secs() / (ub - ua).secs().max(1e-6));
                    let tempo = if tempo.is_empty() { String::new() } else { format!(",{tempo}") };
                    g.push(format!("[as{k}_{j}]atrim=start={}:end={},asetpts=PTS-STARTPTS{tempo}[ac{k}_{j}]", secs(sa), secs(sb)));
                    parts += &format!("[ac{k}_{j}]");
                }
                format!("{parts}concat=n={n}:v=0:a=1")
            };
            chain += ",aresample=48000,aformat=sample_rates=48000:channel_layouts=stereo";
            chain += &filters::audio_fx(&c.audio_fx);
            if c.is_animated(Param::Volume) {
                chain += &format!(",volume=volume='max(0,{})':eval=frame", filters::param_expr(c, Param::Volume, "t"));
            } else {
                chain += &format!(",volume={:.3}", c.volume);
            }
            if (t.volume - 1.0).abs() > 1e-3 {
                chain += &format!(",volume={:.3}", t.volume);
            }
            if t.pan.abs() > 1e-3 {
                let (l, r) = ((1.0 - t.pan).min(1.0), (1.0 + t.pan).min(1.0));
                chain += &format!(",pan=stereo|c0={l:.3}*c0|c1={r:.3}*c1");
            }
            let fade_in = if c.fade_in > Time::ZERO { c.fade_in } else { c.transition_in.map(|t| t.duration).unwrap_or(Time::ZERO) };
            if fade_in > Time::ZERO {
                chain += &format!(",afade=t=in:st=0:d={}", secs(fade_in));
            }
            if c.fade_out > Time::ZERO {
                chain += &format!(",afade=t=out:st={}:d={}", secs(c.duration - c.fade_out), secs(c.fade_out));
            }
            let ms = (c.start.secs() * 1000.0).round() as i64;
            if ms > 0 {
                chain += &format!(",adelay={ms}|{ms}");
            }
            let l = format!("a{}", asegs.len() + ducked.len());
            g.push(format!("{chain}[{l}]"));
            match t.duck {
                Some(d) => ducked.push((l, d)),
                None => asegs.push(l),
            }
        }
    }
    let mix = |labels: &[String], out: &str, g: &mut Vec<String>| {
        if labels.is_empty() {
            g.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={}[{out}]", secs(total)));
        } else {
            let ins: String = labels.iter().map(|l| format!("[{l}]")).collect();
            g.push(format!("{ins}amix=inputs={}:normalize=0:duration=longest,apad,atrim=duration={}[{out}]", labels.len(), secs(total)));
        }
    };
    let mut out = "amain".to_string();
    if !ducked.is_empty() && !asegs.is_empty() {
        // Музика тихшає, коли звучить голос: sidechaincompress від зведення решти доріжок.
        mix(&asegs, "avoice", g);
        let labels: Vec<String> = ducked.iter().map(|(l, _)| l.clone()).collect();
        mix(&labels, "aduckin", g);
        let amount = ducked.iter().map(|(_, d)| *d).fold(0.0f32, f32::max);
        g.push("[avoice]asplit=2[avo][asc]".into());
        g.push(format!("[aduckin][asc]sidechaincompress=threshold=0.015:ratio={:.1}:attack=30:release=500:knee=4[aducked]", 2.0 + amount * 18.0));
        g.push("[avo][aducked]amix=inputs=2:normalize=0:duration=longest[amain]".into());
    } else {
        let all: Vec<String> = asegs.iter().cloned().chain(ducked.iter().map(|(l, _)| l.clone())).collect();
        mix(&all, "amain", g);
    }
    if p.master.limiter {
        g.push(format!("[{out}]alimiter=limit=0.891:level=0:attack=5:release=60[alim]"));
        out = "alim".into();
    }
    out
}

fn build(p: &Project, s: &Spec, video: bool, audio: bool, temp_dir: &Path) -> Result<Graph> {
    let total = s.duration.unwrap_or_else(|| p.duration());
    if total <= Time::ZERO {
        bail!("таймлайн порожній");
    }
    let mut inputs = Inputs::default();
    let mut filters = vec![];
    let mut temp = TempFiles::default();
    let v = if video { video_graph(p, s, total, &mut inputs, &mut filters, temp_dir, &mut temp)? } else { String::new() };
    let a = audio.then(|| audio_graph(p, total, &mut inputs, &mut filters));
    Ok(Graph { inputs, filters, video: v, audio: a, duration: total, temp })
}

/// Фрагмент таймлайну `from..to`, зсунутий до нуля (для прев'ю з будь-якого місця).
pub fn slice(p: &Project, from: Time, to: Time) -> Project {
    let mut e = Editor::new(p.clone());
    for t in &mut e.project.tracks {
        t.locked = false;
        for c in &mut t.clips {
            c.locked = false;
        }
    }
    let end = p.duration().max(to) + Time::from_secs(1.0);
    if to < p.duration() {
        let _ = e.apply(Command::CutRange { track: None, start: to, end, ripple: false }, EditOrigin::User);
    }
    if from > Time::ZERO {
        let _ = e.apply(Command::CutRange { track: None, start: Time::ZERO, end: from, ripple: true }, EditOrigin::User);
    }
    e.project
}

pub fn plan(p: &Project, out: &Path, opt: &ExportOptions) -> Result<ExportPlan> {
    let mut s = Spec::of(p);
    if let Some((w, h)) = opt.size {
        s.width = w;
        s.height = h;
    }
    if let Some((n, d)) = opt.fps {
        s.fps_num = n;
        s.fps_den = d;
    }
    let mut g = build(p, &s, true, true, &opt.temp_dir)?;
    if let (Some(lufs), Some(a)) = (p.master.loudness_lufs, g.audio.clone()) {
        // Нормалізація гучності за стандартом EBU R128 (лише при експорті).
        g.filters.push(format!("[{a}]loudnorm=I={lufs:.1}:TP=-1.5:LRA=11,aresample=48000[anorm]"));
        g.audio = Some("anorm".into());
    }
    let mut args: Vec<String> = vec!["-hide_banner".into(), "-y".into(), "-progress".into(), "pipe:1".into(), "-nostats".into()];
    args.extend(g.inputs.args);
    args.extend(["-filter_complex".into(), g.filters.join(";")]);
    args.extend(["-map".into(), format!("[{}]", g.video), "-map".into(), format!("[{}]", g.audio.unwrap())]);
    let (vc, extra) = match opt.codec {
        Codec::H264 => ("libx264", vec!["-preset", "medium"]),
        Codec::H265 => ("libx265", vec!["-preset", "medium", "-tag:v", "hvc1"]),
    };
    args.extend(["-c:v".into(), vc.into(), "-crf".into(), opt.crf.to_string(), "-pix_fmt".into(), "yuv420p".into()]);
    args.extend(extra.into_iter().map(String::from));
    args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(), "-movflags".into(), "+faststart".into()]);
    args.extend(["-t".into(), secs(g.duration)]);
    args.push(out.to_string_lossy().to_string());
    Ok(ExportPlan { args, duration: g.duration, _temp: g.temp })
}

/// Відео для прев'ю: кадри RGBA `w`x`h` фрагмента `from..from+len` у stdout.
/// Повертає аргументи ffmpeg, кількість кадрів і тимчасові файли (тримати до кінця процесу).
pub struct PreviewJob {
    pub args: Vec<String>,
    pub frames: usize,
    _temp: TempFiles,
}

pub fn preview_video(p: &Project, from: Time, len: Time, w: u32, h: u32, fps: f64) -> Result<PreviewJob> {
    let sl = slice(p, from, from + len);
    let spec = Spec { width: w, height: h, fps_num: (fps * 1000.0).round() as u32, fps_den: 1000, duration: Some(len) };
    let g = build(&sl, &spec, true, false, &std::env::temp_dir())?;
    let frames = ((len.secs() * fps).round() as usize).max(1);
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(g.inputs.args);
    args.extend(["-filter_complex".into(), g.filters.join(";"), "-map".into(), format!("[{}]", g.video)]);
    args.extend(["-frames:v".into(), frames.to_string(), "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "rgba".into(), "-".into()]);
    Ok(PreviewJob { args, frames, _temp: g.temp })
}

/// Аргументи ffmpeg для звуку прев'ю: зведення від моменту `from`, PCM s16le 48 кГц стерео в stdout.
pub fn audio_preview_args(p: &Project, from: Time) -> Option<Vec<String>> {
    let total = p.duration();
    if from >= total {
        return None;
    }
    let sl = slice(p, from, total);
    let spec = Spec { duration: Some(total - from), ..Spec::of(p) };
    let g = build(&sl, &spec, false, true, &std::env::temp_dir()).ok()?;
    let mut args: Vec<String> = vec!["-v".into(), "error".into()];
    args.extend(g.inputs.args);
    args.extend(["-filter_complex".into(), g.filters.join(";"), "-map".into(), format!("[{}]", g.audio.unwrap())]);
    args.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-"].map(String::from));
    Some(args)
}

pub fn run(plan: &ExportPlan, mut progress: impl FnMut(f32)) -> Result<()> {
    let mut child = command(ffmpeg_bin())
        .args(&plan.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("не вдалося запустити ffmpeg")?;
    let stderr = child.stderr.take().unwrap();
    // Лише рядки з помилками (до 8) і останній рядок: статистика x264 у хвості ховала причину
    // і марно витрачала токени Claude.
    let err_thread = std::thread::spawn(move || {
        let (mut errs, mut last) = (Vec::<String>::new(), String::new());
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            let low = l.to_ascii_lowercase();
            if errs.len() < 8 && (low.contains("error") || low.contains("invalid") || low.contains("cannot") || low.contains("no such")) {
                errs.push(l.clone());
            }
            last = l;
        }
        if !errs.contains(&last) {
            errs.push(last);
        }
        errs.join("\n")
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

    fn graph(args: &[String]) -> &String {
        &args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1]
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
        e.apply(Command::SetFades { clip: c2.clone(), fade_in: Time::ZERO, fade_out: Time::from_secs(1.0) }, EditOrigin::User).unwrap();
        e.apply(Command::AddEffect { clip: c2, effect: Effect::Zoom { from: 1.0, to: 1.1 } }, EditOrigin::User).unwrap();
        let plan = plan(&e.project, Path::new("/tmp/out.mp4"), &ExportOptions { size: Some((1280, 720)), ..Default::default() }).unwrap();
        let g = graph(&plan.args);
        assert!(plan.args.windows(2).any(|w| w[0] == "-ss" && w[1] == "2.0000"), "{:?}", plan.args);
        assert!(g.contains("color=c=black:s=1280x720:r=30/1:d=5.0000"), "{g}");
        assert!(g.contains("trim=start=0.0000:end=4.0000,setpts=(PTS-STARTPTS)/2.00000"), "{g}");
        assert!(g.contains("xfade=transition=slideleft:duration=0.5000:offset=3.0000"), "{g}");
        assert!(g.contains("afade=t=out:st=1.0000:d=1.0000"), "{g}");
        assert!(g.contains("atempo=2.0"), "{g}");
        assert!(g.contains("adelay=1000|1000"), "{g}");
        assert!(g.contains("drawtext=fontfile="), "{g}");
        assert!(g.contains("overlay=format=auto"), "{g}");
        // Наїзд: спершу частота проєкту, інакше zoompan множить кадри (десятки ГБ пам'яті).
        assert!(g.contains("fps=30/1,zoompan=") && g.contains(":fps=30/1"), "{g}");
        assert_eq!(plan.duration, Time::from_secs(5.0));
    }

    #[test]
    fn slice_and_preview() {
        let (mut e, m) = project();
        let v = e.project.tracks[0].id.clone();
        e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::ZERO, source_out: Time::from_secs(4.0), start: None }, EditOrigin::User).unwrap();
        e.apply(Command::AddClip { track: v, asset: m, source_in: Time::ZERO, source_out: Time::from_secs(4.0), start: None }, EditOrigin::User).unwrap();
        let s = slice(&e.project, Time::from_secs(3.0), Time::from_secs(5.0));
        assert_eq!(s.duration(), Time::from_secs(2.0));
        let job = preview_video(&e.project, Time::from_secs(3.0), Time::from_secs(2.0), 320, 180, 30.0).unwrap();
        assert_eq!(job.frames, 60);
        assert!(job.args.windows(2).any(|w| w[0] == "-ss" && w[1] == "3.0000"), "{:?}", job.args);
        let args = audio_preview_args(&e.project, Time::from_secs(2.0)).unwrap();
        assert!(graph(&args).contains("atrim=duration=6.0000[amain]"), "{}", graph(&args));
        assert!(audio_preview_args(&e.project, Time::from_secs(9.0)).is_none());
    }

    #[test]
    fn atempo() {
        assert_eq!(atempo_chain(1.0), "");
        assert_eq!(atempo_chain(4.0), "atempo=2.0,atempo=2.00000");
        assert_eq!(atempo_chain(0.25), "atempo=0.5,atempo=0.50000");
    }
}

/// Один кадр таймлайну (з усіма ефектами й корекцією) як RGBA.
pub fn render_frame(p: &Project, at: Time, w: u32, h: u32) -> Result<crate::frames::Frame> {
    let job = preview_video(p, at, Time::from_secs(1.0 / 30.0), w & !1, h & !1, 30.0)?;
    let out = command(ffmpeg_bin()).args(&job.args).output().context("ffmpeg")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(""));
    }
    let need = (w & !1) as usize * (h & !1) as usize * 4;
    if out.stdout.len() < need {
        bail!("порожній кадр");
    }
    Ok(crate::frames::Frame { width: w & !1, height: h & !1, rgba: out.stdout[..need].to_vec() })
}

/// Статистика кольору кадру для самоперевірки агентом.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ColorStats {
    /// Середня яскравість 0..1.
    pub mean_luma: f32,
    /// Частка пікселів з пересвітом (> 0.98) і провалом у чорне (< 0.02).
    pub clipped_highlights: f32,
    pub crushed_shadows: f32,
    /// Середня насиченість 0..1.
    pub mean_saturation: f32,
    /// Середні R, G, B 0..1 (різниця між ними — кольоровий відтінок кадру).
    pub mean_rgb: [f32; 3],
    /// Перцентилі яскравості 5% і 95% (динамічний діапазон).
    pub luma_p5: f32,
    pub luma_p95: f32,
}

pub fn color_stats(f: &crate::frames::Frame) -> ColorStats {
    let mut lumas = vec![];
    let (mut sat, mut rgb, mut hi, mut lo) = (0.0f64, [0.0f64; 3], 0usize, 0usize);
    for px in f.rgba.chunks_exact(4) {
        let (r, g, b) = (px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        sat += if mx > 0.0 { ((mx - mn) / mx) as f64 } else { 0.0 };
        rgb[0] += r as f64;
        rgb[1] += g as f64;
        rgb[2] += b as f64;
        hi += (l > 0.98) as usize;
        lo += (l < 0.02) as usize;
        lumas.push(l);
    }
    let n = lumas.len().max(1) as f64;
    lumas.sort_by(|a, b| a.total_cmp(b));
    let pct = |q: f64| lumas.get(((lumas.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(0.0);
    let r3 = |v: f64| ((v * 1000.0).round() / 1000.0) as f32;
    ColorStats {
        mean_luma: r3(lumas.iter().map(|v| *v as f64).sum::<f64>() / n),
        clipped_highlights: r3(hi as f64 / n),
        crushed_shadows: r3(lo as f64 / n),
        mean_saturation: r3(sat / n),
        mean_rgb: [r3(rgb[0] / n), r3(rgb[1] / n), r3(rgb[2] / n)],
        luma_p5: r3(pct(0.05) as f64),
        luma_p95: r3(pct(0.95) as f64),
    }
}
