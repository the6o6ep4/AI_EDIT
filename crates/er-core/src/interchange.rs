//! Обмін монтажем з іншими програмами: FCPXML 1.10 (Final Cut Pro, DaVinci Resolve),
//! XML Final Cut Pro 7 / xmeml (Premiere Pro, Resolve, Avid через конвертери), EDL CMX3600.
//!
//! Переноситься структура: кліпи з точками входу/виходу, доріжки, стала швидкість, гучність,
//! вимкнені доріжки, тексти (лише FCPXML), маркери. Ефекти, кольорокорекція, ключові кадри
//! й переходи залишаються в цій програмі (переходи стають склейками).

use crate::model::{ClipKind, Project, TrackKind};
use crate::time::{Time, TICKS_PER_SEC};
use std::fmt::Write;

/// Формат обміну.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interchange {
    Fcpxml,
    Xmeml,
    Edl,
}

impl Interchange {
    pub fn ext(self) -> &'static str {
        match self {
            Interchange::Fcpxml => "fcpxml",
            Interchange::Xmeml => "xml",
            Interchange::Edl => "edl",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Interchange::Fcpxml => "FCPXML (Final Cut Pro, DaVinci Resolve)",
            Interchange::Xmeml => "XML (Premiere Pro, DaVinci Resolve)",
            Interchange::Edl => "EDL CMX3600 (будь-який монтажний стіл)",
        }
    }
}

/// Результат експорту: текст файлу і що не перенеслося.
pub struct Exported {
    pub text: String,
    pub warnings: Vec<String>,
}

pub fn export(p: &Project, f: Interchange) -> Exported {
    let mut w = vec![];
    let text = match f {
        Interchange::Fcpxml => fcpxml(p, &mut w),
        Interchange::Xmeml => xmeml(p, &mut w),
        Interchange::Edl => edl(p, &mut w),
    };
    for tr in &p.tracks {
        for c in &tr.clips {
            if c.transition_in.is_some() {
                push_once(&mut w, "переходи перенесено як склейки");
            }
            if !c.speed_curve.is_empty() {
                push_once(&mut w, "криві швидкості перенесено як сталу середню швидкість");
            }
            if !c.effects.is_empty() || !c.grade.is_default() || c.chroma.is_some() || c.stabilize.is_some() {
                push_once(&mut w, "ефекти, колір, хромакей і стабілізація лишаються тут (їх немає у файлі)");
            }
            if !c.keys.is_empty() || !c.transform.is_default() || !c.framing.is_default() {
                push_once(&mut w, "трансформації, кадрування й ключові кадри не переносяться");
            }
        }
    }
    Exported { text, warnings: w }
}

fn push_once(w: &mut Vec<String>, s: &str) {
    if !w.iter().any(|x| x == s) {
        w.push(s.to_string());
    }
}

// ----------------------------------------------------------------- спільне

/// Час у кадрах проєкту (округлено до найближчого кадру).
fn frames(t: Time, num: u32, den: u32) -> i64 {
    let n = t.0 as i128 * num as i128;
    let d = TICKS_PER_SEC as i128 * den as i128;
    ((n * 2 + d.signum() * d) / (2 * d)) as i64
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Шлях до файлу як URL `file://`.
pub fn file_url(path: &str, localhost: bool) -> String {
    let p = path.replace('\\', "/");
    let p = if p.starts_with('/') { p } else { format!("/{p}") };
    let mut out = String::from(if localhost { "file://localhost" } else { "file://" });
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Таймкод HH:MM:SS:FF для цілих кадрів/с (не drop-frame).
fn tc(fr: i64, base: i64) -> String {
    let fr = fr.max(0);
    let f = fr % base;
    let s = fr / base;
    format!("{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, f)
}

fn timebase(num: u32, den: u32) -> (i64, bool) {
    let fps = num as f64 / den as f64;
    let ntsc = den == 1001;
    (fps.round().max(1.0) as i64, ntsc)
}

/// Відеодоріжки знизу вгору (у проєкті перша доріжка списку — верхня).
fn video_tracks_bottom_up(p: &Project) -> Vec<&crate::model::Track> {
    p.tracks.iter().filter(|t| t.kind == TrackKind::Video).rev().collect()
}

fn audio_tracks(p: &Project) -> Vec<&crate::model::Track> {
    p.tracks.iter().filter(|t| t.kind == TrackKind::Audio).collect()
}

// ----------------------------------------------------------------- FCPXML

fn fcpxml(p: &Project, warn: &mut Vec<String>) -> String {
    let (num, den) = (p.settings.fps_num.max(1), p.settings.fps_den.max(1));
    // Раціональний час FCPXML, кратний тривалості кадру.
    let rt = |t: Time| -> String {
        let f = frames(t, num, den);
        if f == 0 {
            "0s".into()
        } else {
            format!("{}/{}s", f * den as i64, num)
        }
    };
    let mut x = String::new();
    let _ = writeln!(x, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n  <resources>");
    let _ = writeln!(x, "    <format id=\"r1\" name=\"FFVideoFormatRateUndefined\" frameDuration=\"{den}/{num}s\" width=\"{}\" height=\"{}\" colorSpace=\"1-1-1 (Rec. 709)\"/>", p.settings.width, p.settings.height);
    let used: Vec<&crate::model::MediaAsset> = p.media.iter().filter(|m| p.tracks.iter().any(|t| t.clips.iter().any(|c| matches!(&c.kind, ClipKind::Media { asset, .. } if asset == &m.id)))).collect();
    let rid = |id: &str| format!("a{}", used.iter().position(|m| m.id == id).unwrap_or(0) + 2);
    for m in &used {
        let _ = writeln!(
            x,
            "    <asset id=\"{}\" name=\"{}\" start=\"0s\" duration=\"{}\" hasVideo=\"{}\" hasAudio=\"{}\" format=\"r1\" audioSources=\"1\" audioChannels=\"2\" audioRate=\"48000\">\n      <media-rep kind=\"original-media\" src=\"{}\"/>\n    </asset>",
            rid(&m.id),
            esc(&m.name),
            rt(m.duration),
            m.has_video as u8,
            m.has_audio as u8,
            esc(&file_url(&m.path, false))
        );
    }
    let has_text = p.tracks.iter().any(|t| t.kind == TrackKind::Text && !t.clips.is_empty());
    if has_text {
        x.push_str("    <effect id=\"t1\" name=\"Basic Title\" uid=\".../Titles.localized/Bumper:Opener.localized/Basic Title.localized/Basic Title.moti\"/>\n");
    }
    x.push_str("  </resources>\n");
    let total = p.duration();
    let _ = writeln!(
        x,
        "  <library>\n    <event name=\"Edit Room\">\n      <project name=\"{}\">\n        <sequence format=\"r1\" duration=\"{}\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">\n          <spine>",
        esc(&p.name),
        rt(total)
    );

    // Основна сюжетна лінія — нижня відеодоріжка (з дірками як <gap>), решта приєднуються до неї.
    let vtracks = video_tracks_bottom_up(p);
    let base = vtracks.first().copied();
    struct Parent {
        offset: Time,
        dur: Time,
        /// Локальний час початку елемента (start=…).
        start: Time,
        xml: String,
        children: Vec<(i32, Time, String)>,
    }
    let mut spine: Vec<Parent> = vec![];
    let mut at = Time::ZERO;
    let asset_clip = |c: &crate::model::Clip, lane: Option<i32>, offset: Time, enabled: bool| -> (String, Time) {
        let ClipKind::Media { asset, source_in } = &c.kind else { unreachable!() };
        let m = p.asset(asset);
        let speed = c.speed;
        let lane_s = lane.map(|l| format!(" lane=\"{l}\"")).unwrap_or_default();
        // Для зміненої швидкості локальний час = час джерела / швидкість (timeMap лінійний по всьому файлу).
        let local_start = if (speed - 1.0).abs() > 1e-6 { source_in.scale(1.0 / speed) } else { *source_in };
        let mut s = format!(
            "<asset-clip ref=\"{}\"{lane_s} offset=\"{}\" name=\"{}\" start=\"{}\" duration=\"{}\" format=\"r1\"{}{}",
            rid(asset),
            rt(offset),
            esc(&m.map(|m| m.name.clone()).unwrap_or_default()),
            rt(local_start),
            rt(c.duration),
            if enabled { "" } else { " enabled=\"0\"" },
            ">"
        );
        if (speed - 1.0).abs() > 1e-6 {
            let md = m.map(|m| m.duration).unwrap_or(c.source_len());
            let _ = write!(s, "<timeMap><timept time=\"0s\" value=\"0s\" interp=\"linear\"/><timept time=\"{}\" value=\"{}\" interp=\"linear\"/></timeMap>", rt(md.scale(1.0 / speed)), rt(md));
        }
        let vol = c.volume;
        if (vol - 1.0).abs() > 1e-3 && vol > 0.0 {
            let _ = write!(s, "<adjust-volume amount=\"{:.1}dB\"/>", 20.0 * (vol as f64).log10());
        }
        (s, local_start)
    };
    if let Some(bt) = base {
        for c in &bt.clips {
            if !matches!(c.kind, ClipKind::Media { .. }) {
                continue;
            }
            if c.start > at {
                spine.push(Parent { offset: at, dur: c.start - at, start: Time::ZERO, xml: format!("<gap name=\"Gap\" offset=\"{}\" start=\"0s\" duration=\"{}\">", rt(at), rt(c.start - at)), children: vec![] });
            }
            let (s, ls) = asset_clip(c, None, c.start.max(at), !bt.hidden);
            spine.push(Parent { offset: c.start.max(at), dur: c.duration, start: ls, xml: s, children: vec![] });
            at = at.max(c.end());
        }
    }
    if total > at {
        spine.push(Parent { offset: at, dur: total - at, start: Time::ZERO, xml: format!("<gap name=\"Gap\" offset=\"{}\" start=\"0s\" duration=\"{}\">", rt(at), rt(total - at)), children: vec![] });
    }
    // Приєднані кліпи: верхні відеодоріжки (lane 1, 2…), тексти (над ними), звук (lane -1, -2…).
    let mut attach = |t0: Time, lane: i32, make: &dyn Fn(Time) -> String| {
        let Some(par) = spine.iter_mut().find(|e| t0 >= e.offset && t0 < e.offset + e.dur) else {
            return;
        };
        let local = par.start + (t0 - par.offset);
        par.children.push((lane, local, make(local)));
    };
    let mut lane = 1;
    for tr in vtracks.iter().skip(1) {
        for c in tr.clips.iter().filter(|c| matches!(c.kind, ClipKind::Media { .. })) {
            attach(c.start, lane, &|local| {
                let (mut s, _) = asset_clip(c, Some(lane), local, !tr.hidden);
                s.push_str("</asset-clip>");
                s
            });
        }
        lane += 1;
    }
    let mut ts = 0;
    for tr in p.tracks.iter().filter(|t| t.kind == TrackKind::Text) {
        for c in &tr.clips {
            let ClipKind::Text { text, style } = &c.kind else { continue };
            ts += 1;
            let id = ts;
            let col = style.color;
            attach(c.start, lane, &|local| {
                format!(
                    "<title ref=\"t1\" lane=\"{lane}\" offset=\"{}\" name=\"{}\" start=\"0s\" duration=\"{}\"{}><text><text-style ref=\"ts{id}\">{}</text-style></text><text-style-def id=\"ts{id}\"><text-style font=\"Helvetica\" fontSize=\"{:.0}\" fontColor=\"{:.3} {:.3} {:.3} {:.3}\" alignment=\"center\"/></text-style-def></title>",
                    rt(local),
                    esc(&text.lines().next().unwrap_or("").chars().take(40).collect::<String>()),
                    rt(c.duration),
                    if tr.hidden { " enabled=\"0\"" } else { "" },
                    esc(text),
                    style.size,
                    col[0] as f32 / 255.0,
                    col[1] as f32 / 255.0,
                    col[2] as f32 / 255.0,
                    col[3] as f32 / 255.0
                )
            });
        }
        lane += 1;
    }
    let mut alane = -1;
    for tr in audio_tracks(p) {
        for c in tr.clips.iter().filter(|c| matches!(c.kind, ClipKind::Media { .. })) {
            attach(c.start, alane, &|local| {
                let (mut s, _) = asset_clip(c, Some(alane), local, !tr.muted);
                // Лише звук з цього кліпа.
                s = s.replacen("<asset-clip ", "<asset-clip audioRole=\"dialogue\" srcEnable=\"audio\" ", 1);
                s.push_str("</asset-clip>");
                s
            });
        }
        alane -= 1;
    }
    let lost = p.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.start >= total).count();
    if lost > 0 {
        warn.push(format!("{lost} кліп(ів) за межами тривалості пропущено"));
    }
    // Маркери — на елементі основної лінії.
    for m in &p.markers {
        if let Some(par) = spine.iter_mut().find(|e| m.at >= e.offset && m.at < e.offset + e.dur) {
            let local = par.start + (m.at - par.offset);
            par.children.push((i32::MAX, local, format!("<marker start=\"{}\" duration=\"{}/{}s\" value=\"{}\"/>", rt(local), den, num, esc(&m.label))));
        }
    }
    for e in &mut spine {
        let close = if e.xml.starts_with("<gap") { "</gap>" } else { "</asset-clip>" };
        // За DTD: спершу приєднані елементи, потім маркери.
        e.children.sort_by_key(|c| (c.0 == i32::MAX, c.1, c.0));
        let _ = write!(x, "            {}", e.xml);
        for (_, _, c) in &e.children {
            let _ = write!(x, "\n              {c}");
        }
        let _ = writeln!(x, "\n            {close}");
    }
    x.push_str("          </spine>\n        </sequence>\n      </project>\n    </event>\n  </library>\n</fcpxml>\n");
    x
}

// ----------------------------------------------------------------- xmeml (FCP7 XML)

fn xmeml(p: &Project, warn: &mut Vec<String>) -> String {
    let (num, den) = (p.settings.fps_num.max(1), p.settings.fps_den.max(1));
    let (tb, ntsc) = timebase(num, den);
    let fr = |t: Time| frames(t, num, den);
    let rate = format!("<rate><timebase>{tb}</timebase><ntsc>{}</ntsc></rate>", if ntsc { "TRUE" } else { "FALSE" });
    let mut x = String::new();
    let total = fr(p.duration());
    let _ = writeln!(x, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE xmeml>\n<xmeml version=\"5\">\n  <sequence id=\"sequence-1\">\n    <name>{}</name>\n    <duration>{total}</duration>\n    {rate}", esc(&p.name));
    let _ = writeln!(x, "    <timecode>{rate}<string>01:00:00:00</string><frame>{}</frame><displayformat>NDF</displayformat></timecode>", 3600 * tb);
    let mut files_done: Vec<String> = vec![];
    let mut n = 0;
    let mut clipitem = |c: &crate::model::Clip, audio: bool, enabled: bool| -> String {
        let ClipKind::Media { asset, source_in } = &c.kind else { return String::new() };
        let Some(m) = p.asset(asset) else { return String::new() };
        n += 1;
        let fid = format!("file-{}", p.media.iter().position(|x| x.id == m.id).unwrap_or(0) + 1);
        let file = if files_done.contains(&fid) {
            format!("<file id=\"{fid}\"/>")
        } else {
            files_done.push(fid.clone());
            format!(
                "<file id=\"{fid}\"><name>{}</name><pathurl>{}</pathurl>{rate}<duration>{}</duration><media>{}{}</media></file>",
                esc(&m.name),
                esc(&file_url(&m.path, true)),
                fr(m.duration),
                if m.has_video { format!("<video><samplecharacteristics>{rate}<width>{}</width><height>{}</height></samplecharacteristics></video>", m.width, m.height) } else { String::new() },
                if m.has_audio { "<audio><samplecharacteristics><depth>16</depth><samplerate>48000</samplerate></samplecharacteristics><channelcount>2</channelcount></audio>" } else { "" }
            )
        };
        let speed = c.speed;
        let (sin, sout) = (fr(*source_in), fr(*source_in + c.source_len()));
        let mut s = format!(
            "<clipitem id=\"clipitem-{n}\"><name>{}</name><enabled>{}</enabled><duration>{}</duration>{rate}<start>{}</start><end>{}</end><in>{sin}</in><out>{sout}</out>{file}",
            esc(&m.name),
            if enabled { "TRUE" } else { "FALSE" },
            fr(m.duration),
            fr(c.start),
            fr(c.end())
        );
        if audio {
            s.push_str("<sourcetrack><mediatype>audio</mediatype><trackindex>1</trackindex></sourcetrack>");
        }
        if (speed - 1.0).abs() > 1e-6 {
            let _ = write!(s, "<filter><effect><name>Time Remap</name><effectid>timeremap</effectid><effectcategory>motion</effectcategory><effecttype>motion</effecttype><mediatype>video</mediatype><parameter><parameterid>variablespeed</parameterid><name>variablespeed</name><value>0</value></parameter><parameter><parameterid>speed</parameterid><name>speed</name><valuemin>-100000</valuemin><valuemax>100000</valuemax><value>{:.2}</value></parameter><parameter><parameterid>reverse</parameterid><name>reverse</name><value>FALSE</value></parameter><parameter><parameterid>frameblending</parameterid><name>frameblending</name><value>FALSE</value></parameter></effect></filter>", speed * 100.0);
        }
        if audio && (c.volume - 1.0).abs() > 1e-3 {
            let _ = write!(s, "<filter><effect><name>Audio Levels</name><effectid>audiolevels</effectid><effectcategory>audiolevels</effectcategory><effecttype>audiolevels</effecttype><mediatype>audio</mediatype><parameter><parameterid>level</parameterid><name>Level</name><valuemin>0</valuemin><valuemax>3.98109</valuemax><value>{:.4}</value></parameter></effect></filter>", c.volume.clamp(0.0, 3.98));
        }
        s.push_str("</clipitem>");
        s
    };
    let _ = writeln!(x, "    <media>\n      <video>\n        <format><samplecharacteristics>{rate}<width>{}</width><height>{}</height><pixelaspectratio>square</pixelaspectratio></samplecharacteristics></format>", p.settings.width, p.settings.height);
    for tr in video_tracks_bottom_up(p) {
        x.push_str("        <track>");
        for c in &tr.clips {
            x.push_str(&clipitem(c, false, !tr.hidden));
        }
        let _ = writeln!(x, "<enabled>{}</enabled></track>", if tr.hidden { "FALSE" } else { "TRUE" });
    }
    x.push_str("      </video>\n      <audio>\n");
    for tr in audio_tracks(p) {
        x.push_str("        <track>");
        for c in &tr.clips {
            x.push_str(&clipitem(c, true, !tr.muted));
        }
        let _ = writeln!(x, "<enabled>{}</enabled></track>", if tr.muted { "FALSE" } else { "TRUE" });
    }
    x.push_str("      </audio>\n    </media>\n");
    for m in &p.markers {
        let _ = writeln!(x, "    <marker><name>{}</name><comment></comment><in>{}</in><out>-1</out></marker>", esc(&m.label), fr(m.at));
    }
    x.push_str("  </sequence>\n</xmeml>\n");
    if p.tracks.iter().any(|t| t.kind == TrackKind::Text && !t.clips.is_empty()) {
        warn.push("тексти в XML не переносяться (є у FCPXML; субтитри — через SRT)".into());
    }
    x
}

// ----------------------------------------------------------------- EDL

fn edl(p: &Project, warn: &mut Vec<String>) -> String {
    let (num, den) = (p.settings.fps_num.max(1), p.settings.fps_den.max(1));
    let (tb, _) = timebase(num, den);
    let fr = |t: Time| frames(t, num, den);
    let rec0 = 3600 * tb; // запис з 01:00:00:00
    let mut x = format!("TITLE: {}\nFCM: NON-DROP FRAME\n\n", p.name.replace(['\n', '\r'], " ").chars().take(70).collect::<String>());
    let vt = video_tracks_bottom_up(p);
    if vt.len() > 1 && vt.iter().skip(1).any(|t| !t.clips.is_empty()) {
        warn.push("EDL має лише одну відеодоріжку: експортовано нижню, верхні шари пропущено".into());
    }
    // Події: відео нижньої доріжки + звук першої аудіодоріжки.
    let mut events: Vec<(Time, &crate::model::Clip, &str)> = vec![];
    if let Some(t) = vt.first() {
        events.extend(t.clips.iter().filter(|c| matches!(c.kind, ClipKind::Media { .. })).map(|c| (c.start, c, "V")));
    }
    if let Some(t) = audio_tracks(p).first() {
        events.extend(t.clips.iter().filter(|c| matches!(c.kind, ClipKind::Media { .. })).map(|c| (c.start, c, "AA")));
    }
    events.sort_by_key(|e| (e.0, e.2 != "V"));
    for (i, (_, c, kind)) in events.iter().enumerate() {
        let ClipKind::Media { asset, source_in } = &c.kind else { continue };
        let m = p.asset(asset);
        let name = m.map(|m| m.name.clone()).unwrap_or_default();
        let reel: String = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_uppercase()).unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
        let reel = if reel.is_empty() { "AX".to_string() } else { reel };
        let (sin, sout) = (fr(*source_in), fr(*source_in + c.source_len()));
        let (rin, rout) = (rec0 + fr(c.start), rec0 + fr(c.end()));
        // У CMX3600 джерело для зміненої швидкості — тривалість запису; швидкість — рядком M2.
        let src_out = if (c.speed - 1.0).abs() > 1e-6 { sin + (rout - rin) } else { sout };
        let _ = writeln!(x, "{:03}  {:<8} {:<5} C        {} {} {} {}", i + 1, reel, kind, tc(sin, tb), tc(src_out, tb), tc(rin, tb), tc(rout, tb));
        if (c.speed - 1.0).abs() > 1e-6 {
            let _ = writeln!(x, "M2   {:<8}       {:05.1}                {}", reel, c.speed * tb as f64, tc(sin, tb));
        }
        let _ = writeln!(x, "* FROM CLIP NAME: {name}");
        if let Some(m) = m {
            let _ = writeln!(x, "* SOURCE FILE: {}", m.path);
        }
        x.push('\n');
    }
    for m in &p.markers {
        let _ = writeln!(x, "* LOC: {} RED     {}", tc(rec0 + fr(m.at), tb), m.label.replace('\n', " "));
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Command;
    use crate::editor::Editor;
    use crate::model::{EditOrigin, MediaAsset};

    fn demo() -> Project {
        let mut e = Editor::new(Project::new("Демо & тест"));
        let u = EditOrigin::User;
        let a = MediaAsset { id: String::new(), path: "/home/me/Відео/my clip.mp4".into(), name: "my clip.mp4".into(), duration: Time::from_secs(60.0), has_video: true, has_audio: true, width: 1920, height: 1080, analysis: Default::default() };
        let m = e.apply(Command::ImportMedia { asset: a }, u).unwrap()[0].clone();
        let v = e.project.tracks[0].id.clone();
        let au = e.project.tracks[1].id.clone();
        let tt = e.project.tracks[2].id.clone();
        let t = Time::from_secs;
        e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: t(10.0), source_out: t(14.0), start: Some(t(0.0)) }, u).unwrap();
        let c2 = e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: t(20.0), source_out: t(24.0), start: Some(t(5.0)) }, u).unwrap()[0].clone();
        e.apply(Command::SetSpeed { clip: c2, speed: 2.0 }, u).unwrap();
        e.apply(Command::AddClip { track: au, asset: m, source_in: t(10.0), source_out: t(14.0), start: Some(t(0.0)) }, u).unwrap();
        e.apply(Command::AddText { track: tt, start: t(1.0), duration: t(2.0), text: "Привіт <світ>".into(), style: None }, u).unwrap();
        e.apply(Command::AddMarker { at: t(2.0), label: "тут".into() }, u).unwrap();
        e.project
    }

    #[test]
    #[ignore]
    fn dump_for_validation() {
        let p = demo();
        for f in [Interchange::Fcpxml, Interchange::Xmeml, Interchange::Edl] {
            std::fs::write(format!("/tmp/er-demo.{}", f.ext()), export(&p, f).text).unwrap();
        }
    }

    #[test]
    fn frames_and_urls() {
        assert_eq!(frames(Time::from_secs(1.0), 30000, 1001), 30);
        assert_eq!(frames(Time::from_secs(2.5), 25, 1), 63);
        assert_eq!(tc(108_000 + 45, 30), "01:00:01:15");
        assert_eq!(file_url("C:\\Users\\a b\\x.mp4", true), "file://localhost/C:/Users/a%20b/x.mp4");
    }

    #[test]
    fn exports_three_formats() {
        let p = demo();
        let f = export(&p, Interchange::Fcpxml).text;
        assert!(f.contains("<fcpxml version=\"1.10\">"));
        assert!(f.contains("src=\"file:///home/me/%D0%92"), "{f}");
        assert!(f.contains("<gap name=\"Gap\" offset=\"120/30s\""), "{f}");
        assert!(f.contains("<timeMap>"), "{f}");
        assert!(f.contains("Привіт &lt;світ&gt;"), "{f}");
        assert!(f.contains("lane=\"-1\""), "{f}");
        assert!(f.contains("<marker start=\"360/30s\""), "{f}");
        let x = export(&p, Interchange::Xmeml).text;
        assert!(x.contains("<in>300</in><out>420</out>"), "{x}");
        assert!(x.contains("<start>150</start><end>210</end><in>600</in><out>720</out>"), "{x}");
        assert!(x.contains("<value>200.00</value>"), "{x}");
        assert!(x.contains("<file id=\"file-1\"/>"), "{x}");
        let e = export(&p, Interchange::Edl);
        assert!(e.text.contains("001  MYCLIP   V     C        00:00:10:00 00:00:14:00 01:00:00:00 01:00:04:00"), "{}", e.text);
        assert!(e.text.contains("M2   MYCLIP         060.0"), "{}", e.text);
        assert!(e.text.starts_with("TITLE: Демо & тест"), "{}", e.text);
        assert!(e.text.contains("* LOC: 01:00:02:00"), "{}", e.text);
    }
}
