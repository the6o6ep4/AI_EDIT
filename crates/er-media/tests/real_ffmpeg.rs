//! Інтеграційний тест зі справжнім ffmpeg. Пропускається, якщо ffmpeg немає.
use er_core::*;
use er_media::*;
use std::path::PathBuf;

fn have_ffmpeg() -> bool {
    std::process::Command::new(ffmpeg_bin()).arg("-version").output().is_ok()
}

fn make_sample(dir: &std::path::Path) -> PathBuf {
    let p = dir.join("sample.mp4");
    // 6 с: 3 с червоного + 3 с синього, тон 440 Гц з тишею посередині.
    let st = std::process::Command::new(ffmpeg_bin())
        .args(["-v", "error", "-y",
            "-f", "lavfi", "-i", "color=c=red:s=320x240:d=3:r=30",
            "-f", "lavfi", "-i", "color=c=blue:s=320x240:d=3:r=30",
            "-f", "lavfi", "-i", "sine=f=440:d=2",
            "-f", "lavfi", "-i", "anullsrc=r=44100:cl=mono:d=2",
            "-f", "lavfi", "-i", "sine=f=440:d=2",
            "-filter_complex", "[0:v][1:v]concat=n=2:v=1:a=0[v];[2:a][3:a][4:a]concat=n=3:v=0:a=1[a]",
            "-map", "[v]", "-map", "[a]", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
        .arg(&p)
        .status()
        .unwrap();
    assert!(st.success());
    p
}

#[test]
fn probe_analyze_export() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg не знайдено, пропускаю");
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_sample(&dir);

    let asset = probe::probe(&src).unwrap();
    assert!((asset.duration.secs() - 6.0).abs() < 0.2, "{}", asset.duration);
    assert!(asset.has_video && asset.has_audio);

    let cuts = analyze::detect_cuts(&src, 0.3).unwrap();
    assert!(cuts.iter().any(|c| (c.secs() - 3.0).abs() < 0.1), "{cuts:?}");
    let sil = analyze::detect_silences(&src, -35.0, 0.5).unwrap();
    assert!(sil.iter().any(|(a, b)| (a.secs() - 2.0).abs() < 0.3 && (b.secs() - 4.0).abs() < 0.3), "{sil:?}");

    let f = frames::grab_frame(&src, Time::from_secs(1.0), 64, 36).unwrap();
    assert_eq!(f.rgba.len(), 64 * 36 * 4);
    let mid = &f.rgba[(18 * 64 + 32) * 4..][..3];
    assert!(mid[0] > 200 && mid[2] < 60, "очікував червоний, {mid:?}");
    assert!(!frames::grab_jpeg(&src, Time::from_secs(4.0), 160).unwrap().is_empty());

    // Монтаж: синій шматок, потім червоний, текст, швидкість 2x.
    let mut e = Editor::new(Project::new("it"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let m = e.apply(Command::ImportMedia { asset }, EditOrigin::User).unwrap()[0].clone();
    let v = e.project.tracks[0].id.clone();
    let t = e.project.tracks[2].id.clone();
    e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::from_secs(3.5), source_out: Time::from_secs(5.5), start: None }, EditOrigin::User).unwrap();
    let c2 = e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::from_secs(0.0), source_out: Time::from_secs(2.0), start: None }, EditOrigin::User).unwrap()[0].clone();
    e.apply(Command::SetSpeed { clip: c2.clone(), speed: 2.0 }, EditOrigin::User).unwrap();
    e.apply(Command::SetTransition { clip: c2, transition: Some(Transition { kind: TransitionKind::FadeBlack, duration: Time::from_secs(0.3) }) }, EditOrigin::User).unwrap();
    e.apply(Command::AddText { track: t, start: Time::ZERO, duration: Time::from_secs(1.0), text: "Тест: «лапки» і 'апостроф'".into(), style: None }, EditOrigin::User).unwrap();
    assert_eq!(e.project.duration(), Time::from_secs(3.0));

    let out = dir.join("out.mp4");
    let plan = export::plan(&e.project, &out, &export::ExportOptions { temp_dir: dir.clone(), ..Default::default() }).unwrap();
    let mut last = 0.0;
    export::run(&plan, |p| last = p).unwrap();
    assert_eq!(last, 1.0);
    let res = probe::probe(&out).unwrap();
    assert!((res.duration.secs() - 3.0).abs() < 0.15, "{}", res.duration);
    let first = frames::grab_frame(&out, Time::from_secs(0.5), 32, 24).unwrap();
    let px = &first.rgba[(12 * 32 + 2) * 4..][..3];
    assert!(px[2] > 150 && px[0] < 80, "очікував синій, {px:?}");

    // Перехід xfade, кадрування Fill і згасання звуку.
    let c3 = e.apply(Command::AddClip { track: v, asset: m, source_in: Time::from_secs(0.5), source_out: Time::from_secs(2.5), start: None }, EditOrigin::User).unwrap()[0].clone();
    e.apply(Command::SetTransition { clip: c3.clone(), transition: Some(Transition { kind: TransitionKind::SlideLeft, duration: Time::from_secs(0.5) }) }, EditOrigin::User).unwrap();
    e.apply(Command::SetFades { clip: c3.clone(), fade_in: Time::from_secs(0.2), fade_out: Time::from_secs(0.5) }, EditOrigin::User).unwrap();
    e.apply(Command::SetFraming { clip: c3, framing: Framing { mode: FitMode::Fill, zoom: 1.5, pan_x: 0.0, pan_y: 0.0 } }, EditOrigin::User).unwrap();
    assert_eq!(e.project.duration(), Time::from_secs(5.0));
    let out2 = dir.join("out2.mp4");
    let plan = export::plan(&e.project, &out2, &export::ExportOptions { temp_dir: dir.clone(), ..Default::default() }).unwrap();
    export::run(&plan, |_| {}).unwrap();
    let res = probe::probe(&out2).unwrap();
    assert!((res.duration.secs() - 5.0).abs() < 0.15, "{}", res.duration);
    let last = frames::grab_frame(&out2, Time::from_secs(4.5), 32, 24).unwrap();
    let px = &last.rgba[(12 * 32 + 16) * 4..][..3];
    assert!(px[0] > 150 && px[2] < 80, "очікував червоний, {px:?}");

    // Звук прев'ю: PCM від 1 с до кінця (4 с * 48000 * 4 байти).
    let args = export::audio_preview_args(&e.project, Time::from_secs(1.0)).unwrap();
    let pcm = std::process::Command::new(ffmpeg_bin()).args(&args).output().unwrap();
    assert!(pcm.status.success(), "{}", String::from_utf8_lossy(&pcm.stderr));
    let secs = pcm.stdout.len() as f64 / (48000.0 * 4.0);
    assert!((secs - 4.0).abs() < 0.1, "{secs}");

    // Друга відеодоріжка поверх: червоний квадрат (масштаб 0.5) у центрі над синім.
    let mut e2 = Editor::new(Project::new("pip"));
    e2.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let m2 = e2.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, EditOrigin::User).unwrap()[0].clone();
    let v1 = e2.project.tracks[0].id.clone();
    let v2 = e2.apply(Command::AddTrack { kind: TrackKind::Video, name: None, index: None }, EditOrigin::User).unwrap()[0].clone();
    e2.apply(Command::AddClip { track: v1, asset: m2.clone(), source_in: Time::from_secs(3.5), source_out: Time::from_secs(5.5), start: None }, EditOrigin::User).unwrap();
    let top = e2.apply(Command::AddClip { track: v2, asset: m2, source_in: Time::from_secs(0.5), source_out: Time::from_secs(1.5), start: Some(Time::from_secs(0.5)) }, EditOrigin::User).unwrap()[0].clone();
    e2.apply(Command::SetFraming { clip: top, framing: Framing { mode: FitMode::Fit, zoom: 0.5, pan_x: 0.0, pan_y: 0.0 } }, EditOrigin::User).unwrap();
    let job = export::preview_video(&e2.project, Time::from_secs(0.8), Time::from_secs(0.5), 160, 120, 30.0).unwrap();
    let out = std::process::Command::new(ffmpeg_bin()).args(&job.args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.stdout.len(), job.frames * 160 * 120 * 4);
    let px = |x: usize, y: usize| out.stdout[(y * 160 + x) * 4..][..3].to_vec();
    assert!(px(80, 60)[0] > 150 && px(80, 60)[2] < 80, "центр має бути червоним: {:?}", px(80, 60));
    assert!(px(5, 5)[2] > 150 && px(5, 5)[0] < 80, "кут має бути синім: {:?}", px(5, 5));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Кадри прев'ю як RGBA.
fn render(p: &Project, from: f64, len: f64, w: usize, h: usize) -> Vec<Vec<u8>> {
    let job = export::preview_video(p, Time::from_secs(from), Time::from_secs(len), w as u32, h as u32, 30.0).unwrap();
    let out = std::process::Command::new(ffmpeg_bin()).args(&job.args).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    out.stdout.chunks(w * h * 4).map(|c| c.to_vec()).collect()
}

#[test]
fn keyframes_render() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-kf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_sample(&dir);
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("kf"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let m = e.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, u).unwrap()[0].clone();
    let v1 = e.project.tracks[0].id.clone();
    let v2 = e.apply(Command::AddTrack { kind: TrackKind::Video, name: None, index: None }, u).unwrap()[0].clone();
    let base = e.apply(Command::AddClip { track: v1, asset: m.clone(), source_in: t(3.0), source_out: t(6.0), start: None }, u).unwrap()[0].clone();
    let top = e.apply(Command::AddClip { track: v2, asset: m, source_in: t(0.0), source_out: t(2.0), start: Some(t(0.0)) }, u).unwrap()[0].clone();
    // Червоний квадрат 0.3 кадру їде зліва направо, повернутий на 45°, з 1.5 с згасає.
    e.apply(Command::SetTransform { clip: top.clone(), transform: Transform { x: 0.0, y: 0.0, scale: 0.3, rotation: 45.0 } }, u).unwrap();
    e.apply(Command::SetKey { clip: top.clone(), param: Param::X, at: t(0.0), value: -0.3, ease: None }, u).unwrap();
    e.apply(Command::SetKey { clip: top.clone(), param: Param::X, at: t(1.0), value: 0.3, ease: None }, u).unwrap();
    e.apply(Command::SetKey { clip: top.clone(), param: Param::Opacity, at: t(1.5), value: 1.0, ease: None }, u).unwrap();
    e.apply(Command::SetKey { clip: top.clone(), param: Param::Opacity, at: t(1.9), value: 0.0, ease: None }, u).unwrap();
    let (w, h) = (160usize, 120usize);
    let px = |f: &Vec<u8>, x: usize, y: usize| f[(y * w + x) * 4..][..3].to_vec();
    let red = |p: Vec<u8>| p[0] > 150 && p[2] < 90;
    let blue = |p: Vec<u8>| p[2] > 150 && p[0] < 90;
    let f0 = &render(&e.project, 0.0, 0.1, w, h)[0];
    assert!(red(px(f0, 32, 60)), "на 0 с квадрат зліва: {:?}", px(f0, 32, 60));
    assert!(blue(px(f0, 128, 60)), "справа — тло: {:?}", px(f0, 128, 60));
    let f1 = &render(&e.project, 1.2, 0.1, w, h)[0];
    assert!(red(px(f1, 128, 60)) && blue(px(f1, 32, 60)), "на 1.2 с квадрат справа");
    // Поворот: діагональ ромба тягнеться вертикально далі, ніж сторона квадрата.
    assert!(red(px(f1, 128, 60 - 22)), "поворот 45°: {:?}", px(f1, 128, 38));
    let f2 = &render(&e.project, 1.95, 0.03, w, h)[0];
    assert!(blue(px(f2, 128, 60)), "після 1.9 с квадрат зник: {:?}", px(f2, 128, 60));

    // Крива швидкості на тлі: 3 с вмісту при 1x→3x займають 1.5 с.
    e.apply(Command::SetSpeedCurve { clip: base.clone(), points: vec![SpeedPoint { pos: 0.0, speed: 1.0 }, SpeedPoint { pos: 1.0, speed: 3.0 }] }, u).unwrap();
    assert_eq!(e.project.clip(&base).unwrap().duration, t(1.5));
    let frames = render(&e.project, 0.0, 1.4, w, h);
    assert!(blue(px(frames.last().unwrap(), 150, 10)));
    // Звук: крива + анімована гучність — PCM потрібної довжини (2 с, бо top триває до 2 с).
    e.apply(Command::SetKey { clip: base.clone(), param: Param::Volume, at: t(0.0), value: 0.0, ease: None }, u).unwrap();
    e.apply(Command::SetKey { clip: base, param: Param::Volume, at: t(1.0), value: 1.0, ease: None }, u).unwrap();
    let args = export::audio_preview_args(&e.project, Time::ZERO).unwrap();
    let pcm = std::process::Command::new(ffmpeg_bin()).args(&args).output().unwrap();
    assert!(pcm.status.success(), "{}", String::from_utf8_lossy(&pcm.stderr));
    let secs = pcm.stdout.len() as f64 / (48000.0 * 4.0);
    assert!((secs - 2.0).abs() < 0.1, "{secs}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn color_grade_render() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-grade-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_sample(&dir);
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("grade"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let m = e.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, u).unwrap()[0].clone();
    let v1 = e.project.tracks[0].id.clone();
    // 0..1 с червоний, 1..2 с синій.
    let a = e.apply(Command::AddClip { track: v1.clone(), asset: m.clone(), source_in: t(0.0), source_out: t(1.0), start: None }, u).unwrap()[0].clone();
    let b = e.apply(Command::AddClip { track: v1, asset: m, source_in: t(3.0), source_out: t(4.0), start: None }, u).unwrap()[0].clone();
    let (w, h) = (160usize, 120usize);
    let px = |f: &Vec<u8>, x: usize, y: usize| f[(y * w + x) * 4..][..3].to_vec();

    // Колеса + криві + насиченість: gain у мінус — темніше.
    let mut g = Grade::default();
    g.gain.master = -0.5;
    g.curves.master = vec![[0.0, 0.0], [0.5, 0.45], [1.0, 1.0]];
    g.saturation = 1.2;
    e.apply(Command::SetGrade { clip: a.clone(), grade: g }, u).unwrap();
    let f = &render(&e.project, 0.5, 0.05, w, h)[0];
    assert!(px(f, 80, 60)[0] < 170 && px(f, 80, 60)[0] > 60, "червоний темніший: {:?}", px(f, 80, 60));

    // Кваліфікатор червоного + поворот відтінку: червоне стає зеленуватим, синій кліп не змінюється.
    let mut g = Grade::default();
    g.secondary = Some(Secondary { qualifier: Some(Qualifier { color: [255, 0, 0], similarity: 0.3, softness: 0.05 }), window: None, hue: 120.0, saturation: 1.0, brightness: 0.0, show_mask: false });
    e.apply(Command::SetGrade { clip: a.clone(), grade: g.clone() }, u).unwrap();
    e.apply(Command::SetGrade { clip: b.clone(), grade: g }, u).unwrap();
    let f = &render(&e.project, 0.5, 0.05, w, h)[0];
    assert!(px(f, 80, 60)[1] > 120 && px(f, 80, 60)[0] < 120, "червоний → зелений: {:?}", px(f, 80, 60));
    let f = &render(&e.project, 1.5, 0.05, w, h)[0];
    assert!(px(f, 80, 60)[2] > 150 && px(f, 80, 60)[1] < 90, "синій лишився синім: {:?}", px(f, 80, 60));

    // Вікно: яскравість лише в центрі.
    let mut g = Grade::default();
    g.secondary = Some(Secondary { qualifier: None, window: Some(Window { feather: 0.05, ..Window::default() }), hue: 0.0, saturation: 1.0, brightness: 1.0, show_mask: false });
    e.apply(Command::SetGrade { clip: b.clone(), grade: g }, u).unwrap();
    let frames = render(&e.project, 1.2, 0.3, w, h);
    assert_eq!(frames.len(), 9);
    let f = frames.last().unwrap();
    let (c, k) = (px(f, 80, 60), px(f, 5, 5));
    assert!(c[0] as i32 + c[1] as i32 > k[0] as i32 + k[1] as i32 + 100, "центр світліший: {c:?} vs {k:?}");
    // Статистика кадру для агента: синій кліп з освітленим центром.
    let st = export::color_stats(&export::render_frame(&e.project, t(1.5), 160, 120).unwrap());
    assert!(st.mean_rgb[2] > st.mean_rgb[0] && st.mean_luma > 0.05, "{st:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Амплітуда частоти `hz` у PCM s16le стерео 48 кГц (лівий канал), у вікні секунд.
fn tone_level(pcm: &[u8], hz: f64, from: f64, to: f64) -> f64 {
    let s: Vec<f64> = pcm.chunks_exact(4).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0).collect();
    let (a, b) = ((from * 48000.0) as usize, ((to * 48000.0) as usize).min(s.len()));
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in s[a..b].iter().enumerate() {
        let ph = 2.0 * std::f64::consts::PI * hz * i as f64 / 48000.0;
        re += v * ph.cos();
        im += v * ph.sin();
    }
    2.0 * (re * re + im * im).sqrt() / (b - a) as f64
}

#[test]
fn audio_mix_ducking_fx() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-mix-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let voice = make_sample(&dir); // 440 Гц: 0–2 с звук, 2–4 тиша, 4–6 звук
    let music = dir.join("music.wav");
    assert!(std::process::Command::new(ffmpeg_bin()).args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=220:d=6"]).arg(&music).status().unwrap().success());
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("mix"));
    let mv = e.apply(Command::ImportMedia { asset: probe::probe(&voice).unwrap() }, u).unwrap()[0].clone();
    let mm = e.apply(Command::ImportMedia { asset: probe::probe(&music).unwrap() }, u).unwrap()[0].clone();
    let a1 = e.project.tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap().id.clone();
    let a2 = e.apply(Command::AddTrack { kind: TrackKind::Audio, name: Some("Музика".into()), index: None }, u).unwrap()[0].clone();
    let vc = e.apply(Command::AddClip { track: a1.clone(), asset: mv, source_in: t(0.0), source_out: t(6.0), start: Some(t(0.0)) }, u).unwrap()[0].clone();
    e.apply(Command::AddClip { track: a2.clone(), asset: mm, source_in: t(0.0), source_out: t(6.0), start: Some(t(0.0)) }, u).unwrap();
    let pcm = |e: &Editor| {
        let args = export::audio_preview_args(&e.project, Time::ZERO).unwrap();
        let out = std::process::Command::new(ffmpeg_bin()).args(&args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    };
    let base = pcm(&e);
    let m_talk0 = tone_level(&base, 220.0, 0.5, 1.5);
    // Дакінг: музика тихшає, поки звучить голос, і повертається в паузі.
    e.apply(Command::SetTrackMix { track: a2.clone(), volume: None, pan: None, solo: None, duck: Some(0.8) }, u).unwrap();
    let d = pcm(&e);
    let (m_talk, m_pause) = (tone_level(&d, 220.0, 0.5, 1.5), tone_level(&d, 220.0, 2.7, 3.7));
    assert!(m_talk < m_talk0 * 0.6, "під голосом музика тихша: {m_talk} vs {m_talk0}");
    assert!(m_pause > m_talk * 1.5, "у паузі музика повертається: {m_pause} vs {m_talk}");
    // Соло голосу: музики немає зовсім. Панорама вліво: правий канал тихий.
    e.apply(Command::SetTrackMix { track: a1.clone(), volume: None, pan: Some(-1.0), solo: Some(true), duck: None }, u).unwrap();
    let s = pcm(&e);
    assert!(tone_level(&s, 220.0, 0.5, 1.5) < 0.005);
    let right: Vec<u8> = s.chunks_exact(4).flat_map(|b| [b[2], b[3], b[2], b[3]]).collect();
    assert!(tone_level(&right, 440.0, 0.5, 1.5) < 0.01 && tone_level(&s, 440.0, 0.5, 1.5) > 0.05);
    // Ефекти кліпа (EQ, компресор, шумозаглушення) і нормалізація при експорті — ffmpeg приймає граф.
    let fx = AudioFx { eq: Some(Eq { low_db: 3.0, mid_db: -2.0, mid_hz: 1000.0, high_db: 2.0, low_cut: true }), compressor: Some(Compressor::default()), denoise: Some(0.5) };
    e.apply(Command::SetAudioFx { clip: vc, fx }, u).unwrap();
    e.apply(Command::SetMaster { master: MasterAudio { limiter: true, loudness_lufs: Some(-14.0) } }, u).unwrap();
    assert!(tone_level(&pcm(&e), 440.0, 0.5, 1.5) > 0.03);
    let out = dir.join("out.mp4");
    let plan = export::plan(&e.project, &out, &export::ExportOptions { size: Some((160, 120)), ..Default::default() }).unwrap();
    export::run(&plan, |_| {}).unwrap();
    assert!(probe::probe(&out).unwrap().has_audio);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compositing_render() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-comp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_sample(&dir); // 0–3 с червоний, 3–6 синій
    // Зелений екран з білим квадратом у центрі.
    let green = dir.join("green.mp4");
    assert!(std::process::Command::new(ffmpeg_bin())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0x00b140:s=320x240:d=3:r=30", "-vf", "drawbox=x=120:y=80:w=80:h=80:c=white:t=fill", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&green)
        .status()
        .unwrap()
        .success());
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("comp"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let ms = e.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, u).unwrap()[0].clone();
    let mg = e.apply(Command::ImportMedia { asset: probe::probe(&green).unwrap() }, u).unwrap()[0].clone();
    let v1 = e.project.tracks[0].id.clone();
    let v2 = e.apply(Command::AddTrack { kind: TrackKind::Video, name: None, index: None }, u).unwrap()[0].clone();
    let base = e.apply(Command::AddClip { track: v1, asset: ms.clone(), source_in: t(3.2), source_out: t(5.2), start: Some(t(0.0)) }, u).unwrap()[0].clone();
    let top = e.apply(Command::AddClip { track: v2.clone(), asset: mg, source_in: t(0.0), source_out: t(2.0), start: Some(t(0.0)) }, u).unwrap()[0].clone();
    let (w, h) = (160usize, 120usize);
    let px = |f: &Vec<u8>, x: usize, y: usize| f[(y * w + x) * 4..][..3].to_vec();

    // Хромакей: зелене зникає (видно синє тло), білий квадрат лишається.
    e.apply(Command::SetChromaKey { clip: top.clone(), key: Some(ChromaKey::default()) }, u).unwrap();
    let f = &render(&e.project, 0.5, 0.05, w, h)[0];
    assert!(px(f, 10, 10)[2] > 150 && px(f, 10, 10)[1] < 100, "фон став синім: {:?}", px(f, 10, 10));
    assert!(px(f, 80, 60).iter().all(|v| *v > 200), "квадрат білий: {:?}", px(f, 80, 60));

    // Множення: білий × синій = синій; без ключа зелений × синій ≈ чорний.
    e.apply(Command::SetChromaKey { clip: top.clone(), key: None }, u).unwrap();
    e.apply(Command::SetTrackBlend { track: v2.clone(), mode: BlendMode::Multiply }, u).unwrap();
    let f = &render(&e.project, 0.5, 0.05, w, h)[0];
    assert!(px(f, 80, 60)[2] > 150 && px(f, 80, 60)[0] < 80, "білий×синій = синій: {:?}", px(f, 80, 60));
    assert!(px(f, 10, 10).iter().all(|v| *v < 90), "зелений×синій темний: {:?}", px(f, 10, 10));

    e.apply(Command::SetTrackState { track: v2, muted: None, hidden: Some(true), locked: None }, u).unwrap();
    // Стабілізація: швидка (deshake), потім точна з аналізом vidstab — граф приймається.
    e.apply(Command::SetStabilize { clip: base.clone(), stabilize: Some(Stabilize::default()) }, u).unwrap();
    assert_eq!(render(&e.project, 0.5, 0.2, w, h).len(), 6);
    let trf = dir.join("stab.trf");
    analyze::stabilize_analyze(&src, t(3.2), t(2.0), &trf).unwrap();
    let analysis = StabAnalysis { trf: trf.to_string_lossy().to_string(), start: t(3.2), len: t(2.0) };
    e.apply(Command::SetStabilize { clip: base.clone(), stabilize: Some(Stabilize { strength: 0.5, analysis: Some(analysis) }) }, u).unwrap();
    let f = &render(&e.project, 1.0, 0.1, w, h)[0];
    assert!(px(f, 10, 60)[2] > 120, "стабілізоване синє тло: {:?}", px(f, 10, 60));

    // Текст з анімацією і вирівнюванням: граф приймається, на 0 с текст ще прозорий.
    let tt = e.project.tracks.iter().find(|t| t.kind == TrackKind::Text).unwrap().id.clone();
    let style = TextStyle { align: TextAlign::Left, anim: TextAnim::Slide, size: 60.0, background: true, ..Default::default() };
    e.apply(Command::AddText { track: tt, start: t(0.0), duration: t(2.0), text: "Нижня третина".into(), style: Some(style) }, u).unwrap();
    assert_eq!(render(&e.project, 0.0, 0.5, w, h).len(), 15);

    // SRT.
    let srt = er_core::srt::to_srt(&e.project, None);
    assert!(srt.starts_with("1\n00:00:00,000 --> 00:00:02,000\nНижня третина"), "{srt}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inspect_and_render_check() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-insp-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = make_sample(&dir); // 6 с, тиша 2–4 с
    let d = inspect::probe_details(&src).unwrap();
    assert_eq!(d["video"][0]["codec"], "h264");
    assert_eq!(d["video"][0]["fps"], 30.0);
    assert_eq!(d["audio"][0]["codec"], "aac");
    let l = inspect::loudness(&src, None).unwrap();
    assert!(l.integrated < -5.0 && l.integrated > -40.0, "{l:?}");

    // Об'єкт праворуч: білий квадрат на сірому тлі.
    let obj = dir.join("obj.mp4");
    assert!(std::process::Command::new(ffmpeg_bin())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=gray:s=640x360:d=2:r=25", "-vf", "drawbox=x=480:y=150:w=60:h=60:c=white:t=fill", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&obj)
        .status()
        .unwrap()
        .success());
    let (cx, cy) = inspect::subject_center(&obj, Time::ZERO, Time::from_secs(2.0), 6).unwrap();
    assert!(cx > 0.7 && cx < 0.9, "{cx}");
    assert!((cy - 0.5).abs() < 0.15, "{cy}");

    // Перевірка рендера: дірка 1 с на початку (чорне), тиша посередині джерела.
    let u = EditOrigin::User;
    let mut e = Editor::new(Project::new("chk"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let m = e.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, u).unwrap()[0].clone();
    let v = e.project.tracks[0].id.clone();
    e.apply(Command::AddClip { track: v, asset: m, source_in: Time::ZERO, source_out: Time::from_secs(6.0), start: Some(Time::from_secs(1.0)) }, u).unwrap();
    let rc = inspect::render_check(&e.project).unwrap();
    assert!(rc.black.iter().any(|(a, b)| *a < 0.1 && (b - 1.0).abs() < 0.2), "{rc:?}");
    assert!(rc.silence.iter().any(|(a, b)| (a - 3.0).abs() < 0.4 && (b - 5.0).abs() < 0.4), "{rc:?}");
    assert!(rc.loudness.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn optical_flow_and_background_removal() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-ai-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Сірий нерухомий фон, білий квадрат їде праворуч (10 кадр/с — помітно ривками).
    let mov = dir.join("mov.mp4");
    assert!(std::process::Command::new(ffmpeg_bin())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=gray:s=320x240:d=3:r=10", "-f", "lavfi", "-i", "color=c=white:s=40x40:d=3:r=10",
            "-filter_complex", "[0][1]overlay=x='20+t*60':y=100", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "1"])
        .arg(&mov)
        .status()
        .unwrap()
        .success());
    let src = make_sample(&dir); // червоне тло
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("ai"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 30, fps_den: 1 };
    let ms = e.apply(Command::ImportMedia { asset: probe::probe(&src).unwrap() }, u).unwrap()[0].clone();
    let mm = e.apply(Command::ImportMedia { asset: probe::probe(&mov).unwrap() }, u).unwrap()[0].clone();
    let v1 = e.project.tracks[0].id.clone();
    let v2 = e.apply(Command::AddTrack { kind: TrackKind::Video, name: None, index: None }, u).unwrap()[0].clone();
    e.apply(Command::AddClip { track: v1, asset: ms, source_in: t(0.0), source_out: t(2.5), start: Some(t(0.0)) }, u).unwrap();
    let top = e.apply(Command::AddClip { track: v2, asset: mm, source_in: t(0.5), source_out: t(1.5), start: Some(t(0.0)) }, u).unwrap()[0].clone();
    e.apply(Command::SetSpeed { clip: top.clone(), speed: 0.5 }, u).unwrap();
    let (w, h) = (160usize, 120usize);
    // Скільки різних кадрів за 1 с (30 кадрів прев'ю): без інтерполяції ~5 (10 fps × 0.5), з потоком — майже всі.
    let distinct = |frames: &[Vec<u8>]| frames.windows(2).filter(|p| p[0].iter().zip(&p[1]).map(|(a, b)| (*a as i32 - *b as i32).abs()).sum::<i32>() > 300).count();
    let plain = distinct(&render(&e.project, 0.2, 1.0, w, h));
    e.apply(Command::SetFrameInterp { clip: top.clone(), mode: FrameInterp::Flow }, u).unwrap();
    let flow = distinct(&render(&e.project, 0.2, 1.0, w, h));
    assert!(plain <= 7 && flow >= 20, "без інтерполяції {plain}, з потоком {flow}");
    e.apply(Command::SetFrameInterp { clip: top.clone(), mode: FrameInterp::Blend }, u).unwrap();
    let blend = distinct(&render(&e.project, 0.2, 1.0, w, h));
    assert!(blend >= 15, "змішування {blend}");

    // Вирізання фону: сірий фон стає прозорим (видно червоне тло), квадрат лишається.
    e.apply(Command::SetFrameInterp { clip: top.clone(), mode: FrameInterp::None }, u).unwrap();
    e.apply(Command::SetBgRemove { clip: top.clone(), bg: Some(BgRemove::default()) }, u).unwrap();
    let f = &render(&e.project, 1.0, 0.05, w, h)[0];
    let px = |x: usize, y: usize| f[(y * w + x) * 4..][..3].to_vec();
    assert!(px(150, 10)[0] > 180 && px(150, 10)[1] < 80, "фон прозорий: {:?}", px(150, 10));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn follow_object_with_text() {
    if !have_ffmpeg() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("er-trk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Білий квадрат 40x40 їде праворуч 60 пікс/с по текстурованому тлі 320x240.
    let mov = dir.join("mov.mp4");
    assert!(std::process::Command::new(ffmpeg_bin())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=320x240:d=3:r=25,hue=s=0.3,lutyuv=y=val*0.5", "-f", "lavfi", "-i", "color=c=white:s=40x40:d=3:r=25",
            "-filter_complex", "[0][1]overlay=x='40+t*60':y=100", "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&mov)
        .status()
        .unwrap()
        .success());
    let u = EditOrigin::User;
    let t = Time::from_secs;
    let mut e = Editor::new(Project::new("trk"));
    e.project.settings = Settings { width: 320, height: 240, fps_num: 25, fps_den: 1 };
    let m = e.apply(Command::ImportMedia { asset: probe::probe(&mov).unwrap() }, u).unwrap()[0].clone();
    let v = e.project.tracks[0].id.clone();
    let tt = e.project.tracks[2].id.clone();
    e.apply(Command::AddClip { track: v, asset: m, source_in: t(0.0), source_out: t(3.0), start: Some(t(0.0)) }, u).unwrap();
    let txt = e.apply(Command::AddText { track: tt, start: t(0.0), duration: t(2.0), text: "Мітка".into(), style: None }, u).unwrap()[0].clone();
    // Центр квадрата на 0 с: (60, 120) з 320x240.
    let f = track::follow(&e.project, &txt, t(0.0), (60.0 / 320.0, 120.0 / 240.0), 0.12).unwrap();
    assert!(f.confidence > 0.8, "{}", f.confidence);
    let last = f.x.last().unwrap();
    // За ~2 с квадрат зсунувся на ~120 пікс = 0.375 ширини.
    assert!((last.value - 0.375 * last.at.secs() as f32 / 2.0).abs() < 0.03, "{:?}", f.x);
    assert!(f.y.iter().all(|k| k.value.abs() < 0.03), "{:?}", f.y);
    e.apply(Command::SetKeys { clip: txt.clone(), param: Param::X, keys: f.x }, u).unwrap();
    assert!(e.project.clip(&txt).unwrap().is_animated(Param::X));
    let _ = std::fs::remove_dir_all(&dir);
}
