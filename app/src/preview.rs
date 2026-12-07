//! Прев'ю: окремий потік декодує кадри через ffmpeg, UI лише показує останній готовий.

use er_core::{ClipKind, Project, Time, TrackKind, TransitionKind};
use er_media::filters::clip_look;
use er_media::frames::{grab_frame_with, Frame, FrameStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Що показати: файл, момент у джерелі, швидкість, ланцюжок кадрування й ефектів.
#[derive(Clone, PartialEq)]
pub struct Src {
    pub path: PathBuf,
    pub at: Time,
    pub speed: f64,
    pub look: String,
}

struct Req {
    seq: u64,
    source: Option<Src>,
    sequential: bool,
    /// Нерухомий останній кадр попереднього кліпа під час переходу.
    under: Option<Src>,
}

/// Перехід, що зараз видно: вид, прогрес 0..1, чи є кадр "під" (інакше чорний).
#[derive(Clone, Copy)]
pub struct ActiveTransition {
    pub kind: TransitionKind,
    pub progress: f32,
    pub has_under: bool,
}

pub struct Preview {
    tx: Sender<Req>,
    latest: Arc<Mutex<Option<(u64, Frame)>>>,
    latest_under: Arc<Mutex<Option<Frame>>>,
    pub under_texture: Option<eframe::egui::TextureHandle>,
    pub transition: Option<ActiveTransition>,
    /// Непрозорість поточного кліпа.
    pub opacity: f32,
    seq: u64,
    shown: u64,
    pub texture: Option<eframe::egui::TextureHandle>,
    last_key: Option<(Option<(PathBuf, String)>, i64)>,
    pub size: (u32, u32),
}

impl Preview {
    pub fn new(ctx: eframe::egui::Context, aspect: f32) -> Preview {
        let (tx, rx) = channel();
        let latest = Arc::new(Mutex::new(None));
        let (width, height) = size_for(aspect);
        let latest_under = Arc::new(Mutex::new(None));
        let (l2, u2) = (latest.clone(), latest_under.clone());
        std::thread::Builder::new().name("preview".into()).spawn(move || worker(rx, l2, u2, ctx, width, height)).unwrap();
        Preview { tx, latest, latest_under, under_texture: None, transition: None, opacity: 1.0, seq: 0, shown: 0, texture: None, last_key: None, size: (width, height) }
    }

    /// Запитати кадр таймлайну в момент `at`. `playing = true` — послідовне декодування.
    pub fn request(&mut self, p: &Project, at: Time, playing: bool) {
        let (tr, under) = transition_at(p, at, self.size);
        self.transition = tr;
        self.opacity = clip_at(p, at).map(|c| c.opacity).unwrap_or(1.0);
        let source = source_at(p, at, self.size);
        let key = (source.as_ref().map(|s| (s.path.clone(), s.look.clone())), source.as_ref().map(|s| s.at.0 / 1_000_000).unwrap_or(-1));
        if !playing && tr.is_none() && self.last_key.as_ref() == Some(&key) {
            return;
        }
        self.last_key = Some(key);
        self.seq += 1;
        let _ = self.tx.send(Req { seq: self.seq, source, sequential: playing, under });
    }

    /// Примусово оновити кадр (наприклад, після зміни проєкту).
    pub fn invalidate(&mut self) {
        self.last_key = None;
    }

    pub fn update_texture(&mut self, ctx: &eframe::egui::Context) {
        if let Some(f) = self.latest_under.lock().unwrap().take() {
            let img = eframe::egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.rgba);
            match &mut self.under_texture {
                Some(t) => t.set(img, Default::default()),
                None => self.under_texture = Some(ctx.load_texture("preview-under", img, Default::default())),
            }
        }
        let mut guard = self.latest.lock().unwrap();
        if let Some((seq, frame)) = guard.take() {
            if seq >= self.shown {
                self.shown = seq;
                let img = eframe::egui::ColorImage::from_rgba_unmultiplied([frame.width as usize, frame.height as usize], &frame.rgba);
                match &mut self.texture {
                    Some(t) => t.set(img, Default::default()),
                    None => self.texture = Some(ctx.load_texture("preview", img, Default::default())),
                }
            }
        }
    }
}

fn size_for(aspect: f32) -> (u32, u32) {
    if aspect >= 1.0 {
        (640, ((640.0 / aspect) as u32) & !1)
    } else {
        (((640.0 * aspect) as u32) & !1, 640)
    }
}

/// Відеокліп, який видно в момент `at` (верхня видима відеодоріжка).
fn clip_at(p: &Project, at: Time) -> Option<&er_core::Clip> {
    p.tracks
        .iter()
        .rev()
        .filter(|t| t.kind == TrackKind::Video && !t.hidden)
        .find_map(|tr| tr.clips.iter().find(|c| c.start <= at && c.end() > at && matches!(c.kind, ClipKind::Media { .. })))
}

/// Перехід у момент `at` і кадр попереднього кліпа під ним (як в експорті: останній кадр заморожено).
fn transition_at(p: &Project, at: Time, size: (u32, u32)) -> (Option<ActiveTransition>, Option<Src>) {
    let Some(tr) = p.tracks.iter().find(|t| t.kind == TrackKind::Video && !t.hidden) else { return (None, None) };
    let Some(c) = tr.clips.iter().find(|c| c.start <= at && c.end() > at) else { return (None, None) };
    let Some(t) = c.transition_in else { return (None, None) };
    if t.duration <= Time::ZERO || at - c.start >= t.duration {
        return (None, None);
    }
    let progress = ((at - c.start).secs() / t.duration.secs()) as f32;
    let frame = Time::from_secs(p.settings.fps_den as f64 / p.settings.fps_num as f64);
    let prev = tr.clips.iter().filter(|o| o.id != c.id && o.end() <= c.start).max_by_key(|o| o.end());
    let under = match (er_media::filters::xfade_name(t.kind), prev) {
        (Some(_), Some(prev)) if c.start - prev.end() < frame => source_at(p, prev.end() - frame, size),
        _ => None,
    };
    let kind = if er_media::filters::xfade_name(t.kind).is_some() && prev.is_none() { TransitionKind::FadeBlack } else { t.kind };
    (Some(ActiveTransition { kind, progress, has_under: under.is_some() }), under)
}

/// Який файл/момент видно в кадрі (верхня видима відеодоріжка).
pub fn source_at(p: &Project, at: Time, (w, h): (u32, u32)) -> Option<Src> {
    for tr in p.tracks.iter().rev().filter(|t| t.kind == TrackKind::Video && !t.hidden) {
        if let Some(c) = tr.clips.iter().find(|c| c.start <= at && c.end() > at) {
            if let ClipKind::Media { asset, source_in } = &c.kind {
                let a = p.asset(asset)?;
                if a.has_video {
                    return Some(Src {
                        path: PathBuf::from(&a.path),
                        at: *source_in + (at - c.start).scale(c.speed),
                        speed: c.speed,
                        look: clip_look(&c.framing, &c.effects, w, h),
                    });
                }
            }
        }
    }
    None
}

fn worker(rx: Receiver<Req>, latest: Arc<Mutex<Option<(u64, Frame)>>>, latest_under: Arc<Mutex<Option<Frame>>>, ctx: eframe::egui::Context, w: u32, h: u32) {
    let fps = 30.0;
    let mut last_under: Option<Src> = None;
    // Поточний потік: (файл, швидкість, позиція джерела наступного кадру).
    let mut stream: Option<(PathBuf, String, f64, Time, FrameStream)> = None;
    while let Ok(mut req) = rx.recv() {
        // Беремо лише найсвіжіший запит.
        while let Ok(r) = rx.try_recv() {
            req = r;
        }
        if req.under.is_some() && req.under != last_under {
            let u = req.under.clone().unwrap();
            if let Ok(f) = grab_frame_with(&u.path, u.at, w, h, Some(&u.look)) {
                *latest_under.lock().unwrap() = Some(f);
            }
            last_under = req.under.clone();
        }
        let frame = match req.source {
            None => {
                stream = None;
                Some(Frame::black(w, h))
            }
            Some(Src { path, at: src, speed, look }) => {
                if req.sequential {
                    let reuse = matches!(&stream, Some((p, l, s, pos, _)) if *p == path && *l == look && (*s - speed).abs() < 1e-6 && src >= *pos - Time::from_secs(0.05) && src - *pos < Time::from_secs(1.0));
                    if !reuse {
                        stream = FrameStream::open(&path, src, w, h, fps, speed, Some(&look)).ok().map(|s| (path.clone(), look.clone(), speed, src, s));
                    }
                    let mut out = None;
                    if let Some((_, _, sp, pos, s)) = &mut stream {
                        let step = Time::from_secs(*sp / fps);
                        loop {
                            match s.next_frame() {
                                Some(f) => {
                                    *pos = *pos + step;
                                    out = Some(f);
                                    if *pos > src {
                                        break;
                                    }
                                }
                                None => break,
                            }
                        }
                    }
                    out
                } else {
                    stream = None;
                    grab_frame_with(&path, src, w, h, Some(&look)).ok()
                }
            }
        };
        if let Some(f) = frame {
            *latest.lock().unwrap() = Some((req.seq, f));
            ctx.request_repaint();
        }
    }
}
