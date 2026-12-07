//! Прев'ю: окремий потік декодує кадри через ffmpeg, UI лише показує останній готовий.

use er_core::{ClipKind, Project, Time, TrackKind};
use er_media::frames::{grab_frame, Frame, FrameStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

struct Req {
    seq: u64,
    source: Option<(PathBuf, Time, f64)>,
    sequential: bool,
}

pub struct Preview {
    tx: Sender<Req>,
    latest: Arc<Mutex<Option<(u64, Frame)>>>,
    seq: u64,
    shown: u64,
    pub texture: Option<eframe::egui::TextureHandle>,
    last_key: Option<(Option<PathBuf>, i64)>,
}

impl Preview {
    pub fn new(ctx: eframe::egui::Context, aspect: f32) -> Preview {
        let (tx, rx) = channel();
        let latest = Arc::new(Mutex::new(None));
        let (width, height) = size_for(aspect);
        let l2 = latest.clone();
        std::thread::Builder::new().name("preview".into()).spawn(move || worker(rx, l2, ctx, width, height)).unwrap();
        Preview { tx, latest, seq: 0, shown: 0, texture: None, last_key: None }
    }

    /// Запитати кадр таймлайну в момент `at`. `playing = true` — послідовне декодування.
    pub fn request(&mut self, p: &Project, at: Time, playing: bool) {
        let source = source_at(p, at);
        let key = (source.as_ref().map(|s| s.0.clone()), source.as_ref().map(|s| s.1 .0 / 1_000_000).unwrap_or(-1));
        if !playing && self.last_key.as_ref() == Some(&key) {
            return;
        }
        self.last_key = Some(key);
        self.seq += 1;
        let _ = self.tx.send(Req { seq: self.seq, source, sequential: playing });
    }

    /// Примусово оновити кадр (наприклад, після зміни проєкту).
    pub fn invalidate(&mut self) {
        self.last_key = None;
    }

    pub fn update_texture(&mut self, ctx: &eframe::egui::Context) {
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

/// Який файл/момент видно в кадрі (верхня видима відеодоріжка).
pub fn source_at(p: &Project, at: Time) -> Option<(PathBuf, Time, f64)> {
    for tr in p.tracks.iter().rev().filter(|t| t.kind == TrackKind::Video && !t.hidden) {
        if let Some(c) = tr.clips.iter().find(|c| c.start <= at && c.end() > at) {
            if let ClipKind::Media { asset, source_in } = &c.kind {
                let a = p.asset(asset)?;
                if a.has_video {
                    return Some((PathBuf::from(&a.path), *source_in + (at - c.start).scale(c.speed), c.speed));
                }
            }
        }
    }
    None
}

fn worker(rx: Receiver<Req>, latest: Arc<Mutex<Option<(u64, Frame)>>>, ctx: eframe::egui::Context, w: u32, h: u32) {
    let fps = 30.0;
    // Поточний потік: (файл, швидкість, позиція джерела наступного кадру).
    let mut stream: Option<(PathBuf, f64, Time, FrameStream)> = None;
    while let Ok(mut req) = rx.recv() {
        // Беремо лише найсвіжіший запит.
        while let Ok(r) = rx.try_recv() {
            req = r;
        }
        let frame = match req.source {
            None => {
                stream = None;
                Some(Frame::black(w, h))
            }
            Some((path, src, speed)) => {
                if req.sequential {
                    let reuse = matches!(&stream, Some((p, s, pos, _)) if *p == path && (*s - speed).abs() < 1e-6 && src >= *pos - Time::from_secs(0.05) && src - *pos < Time::from_secs(1.0));
                    if !reuse {
                        stream = FrameStream::open(&path, src, w, h, fps, speed).ok().map(|s| (path.clone(), speed, src, s));
                    }
                    let mut out = None;
                    if let Some((_, sp, pos, s)) = &mut stream {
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
                    grab_frame(&path, src, w, h).ok()
                }
            }
        };
        if let Some(f) = frame {
            *latest.lock().unwrap() = Some((req.seq, f));
            ctx.request_repaint();
        }
    }
}
