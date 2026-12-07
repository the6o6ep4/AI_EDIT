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
    let _ = std::fs::remove_dir_all(&dir);
}
