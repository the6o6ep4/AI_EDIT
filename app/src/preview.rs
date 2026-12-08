//! Прев'ю: кадри рендерить той самий граф ffmpeg, що й експорт (усі доріжки, переходи,
//! ефекти, текст), тож у прев'ю видно рівно те, що потрапить у файл.
//!
//! - Пауза/перемотка: окремий потік рендерить один кадр під плейхедом (лише найсвіжіший запит).
//! - Відтворення: потік рендерить таймлайн шматками по кілька секунд; наступний шматок
//!   запускається заздалегідь, кадри йдуть через буфер, годинник стартує з першим кадром.

use eframe::egui;
use er_core::{Project, Time};
use er_media::frames::Frame;
use std::io::Read;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const FPS: f64 = 30.0;
/// Довжина шматка відтворення.
const CHUNK_SECS: f64 = 6.0;
/// Кадрів у буфері відтворення (~1.5 с).
const BUFFER: usize = 45;

struct ScrubReq {
    seq: u64,
    project: Project,
    at: Time,
}

struct Playback {
    stop: Arc<AtomicBool>,
    rx: Receiver<Frame>,
    from: Time,
    started: Option<Instant>,
    shown: usize,
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub struct Preview {
    ctx: egui::Context,
    pub size: (u32, u32),
    tx: Sender<ScrubReq>,
    latest: Arc<Mutex<Option<(u64, Frame)>>>,
    seq: u64,
    shown_seq: u64,
    last_key: Option<(u64, i64)>,
    play: Option<Playback>,
    pub texture: Option<egui::TextureHandle>,
    /// Останній показаний кадр (для скопів) і його номер.
    pub last_frame: Option<Frame>,
    pub frame_seq: u64,
    pub error: Arc<Mutex<Option<String>>>,
}

impl Preview {
    pub fn new(ctx: egui::Context, aspect: f32) -> Preview {
        let size = size_for(aspect);
        let (tx, rx) = channel();
        let latest = Arc::new(Mutex::new(None));
        let error = Arc::new(Mutex::new(None));
        let (l2, c2, e2) = (latest.clone(), ctx.clone(), error.clone());
        std::thread::Builder::new().name("preview-scrub".into()).spawn(move || scrub_worker(rx, l2, c2, e2, size)).unwrap();
        Preview { ctx, size, tx, latest, seq: 0, shown_seq: 0, last_key: None, play: None, texture: None,
            last_frame: None,
            frame_seq: 0, error }
    }

    /// Кадр під плейхедом на паузі. `rev` — ревізія проєкту (зміни => перерендер).
    pub fn scrub(&mut self, p: &Project, rev: u64, at: Time) {
        let key = (rev, (at.secs() * FPS).round() as i64);
        if self.last_key == Some(key) {
            return;
        }
        self.last_key = Some(key);
        self.seq += 1;
        let _ = self.tx.send(ScrubReq { seq: self.seq, project: p.clone(), at });
    }

    pub fn invalidate(&mut self) {
        self.last_key = None;
    }

    /// Почати відтворення з `from`.
    pub fn play(&mut self, p: &Project, from: Time) {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let (ftx, frx) = sync_channel(BUFFER);
        let (project, size, ctx, s2, err) = (p.clone(), self.size, self.ctx.clone(), stop.clone(), self.error.clone());
        std::thread::Builder::new()
            .name("preview-play".into())
            .spawn(move || {
                if let Err(e) = play_worker(project, from, size, ftx, s2, ctx) {
                    *err.lock().unwrap() = Some(e);
                }
            })
            .unwrap();
        self.play = Some(Playback { stop, rx: frx, from, started: None, shown: 0 });
    }

    pub fn stop(&mut self) {
        self.play = None;
        self.last_key = None;
    }

    /// Чи вже йде відлік (перший кадр отримано). До цього звук тримаємо на паузі.
    pub fn clock_started(&self) -> bool {
        self.play.as_ref().map(|p| p.started.is_some()).unwrap_or(false)
    }

    /// Поточний час відтворення (або `None`, якщо не грає).
    pub fn playback_time(&self) -> Option<Time> {
        let p = self.play.as_ref()?;
        Some(p.from + p.started.map(|s| Time::from_secs(s.elapsed().as_secs_f64())).unwrap_or(Time::ZERO))
    }

    /// Оновити текстуру: кадр відтворення за годинником або кадр перемотки.
    pub fn update_texture(&mut self) {
        let mut frame = None;
        if let Some(p) = &mut self.play {
            if let Some(st) = p.started {
                let target = (st.elapsed().as_secs_f64() * FPS) as usize + 1;
                while p.shown < target {
                    match p.rx.try_recv() {
                        Ok(f) => {
                            p.shown += 1;
                            frame = Some(f);
                        }
                        Err(_) => break,
                    }
                }
            } else if let Ok(f) = p.rx.try_recv() {
                p.started = Some(Instant::now());
                p.shown = 1;
                frame = Some(f);
            }
        } else {
            let mut g = self.latest.lock().unwrap();
            if let Some((seq, f)) = g.take() {
                if seq >= self.shown_seq {
                    self.shown_seq = seq;
                    frame = Some(f);
                }
            }
        }
        if let Some(f) = frame {
            let img = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.rgba);
            match &mut self.texture {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.texture = Some(self.ctx.load_texture("preview", img, egui::TextureOptions::LINEAR)),
            }
            self.last_frame = Some(f);
            self.frame_seq += 1;
        }
    }
}

/// Розмір кадру прев'ю: довша сторона 854 px.
fn size_for(aspect: f32) -> (u32, u32) {
    if aspect >= 1.0 {
        (854, ((854.0 / aspect) as u32).max(2) & !1)
    } else {
        (((854.0 * aspect) as u32).max(2) & !1, 854)
    }
}

fn spawn_job(p: &Project, from: Time, len: Time, (w, h): (u32, u32)) -> Result<(Child, usize, er_media::export::PreviewJob), String> {
    let job = er_media::export::preview_video(p, from, len, w, h, FPS).map_err(|e| format!("{e:#}"))?;
    let child = er_media::command(er_media::ffmpeg_bin())
        .args(&job.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("не вдалося запустити ffmpeg: {e}"))?;
    let n = job.frames;
    Ok((child, n, job))
}

fn read_frame(out: &mut impl Read, w: u32, h: u32) -> Option<Frame> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    out.read_exact(&mut buf).ok()?;
    Some(Frame { width: w, height: h, rgba: buf })
}

fn stderr_tail(child: &mut Child) -> String {
    let mut s = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut s);
    }
    s.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn scrub_worker(rx: Receiver<ScrubReq>, latest: Arc<Mutex<Option<(u64, Frame)>>>, ctx: egui::Context, err: Arc<Mutex<Option<String>>>, (w, h): (u32, u32)) {
    while let Ok(mut req) = rx.recv() {
        while let Ok(r) = rx.try_recv() {
            req = r;
        }
        let frame = if req.project.duration() <= req.at {
            Some(Frame::black(w, h))
        } else {
            match spawn_job(&req.project, req.at, Time::from_secs(1.0 / FPS), (w, h)) {
                Ok((mut child, _, _job)) => {
                    let f = child.stdout.as_mut().and_then(|o| read_frame(o, w, h));
                    if f.is_none() {
                        *err.lock().unwrap() = Some(stderr_tail(&mut child));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    f
                }
                Err(e) => {
                    *err.lock().unwrap() = Some(e);
                    None
                }
            }
        };
        if let Some(f) = frame {
            *latest.lock().unwrap() = Some((req.seq, f));
            ctx.request_repaint();
        }
    }
}

fn play_worker(p: Project, from: Time, (w, h): (u32, u32), tx: std::sync::mpsc::SyncSender<Frame>, stop: Arc<AtomicBool>, ctx: egui::Context) -> Result<(), String> {
    let end = p.duration();
    let chunk = Time::from_secs(CHUNK_SECS);
    let mut at = from;
    let start_chunk = |at: Time| -> Result<Option<(Child, usize, er_media::export::PreviewJob)>, String> {
        if at >= end {
            return Ok(None);
        }
        let len = chunk.min(end - at);
        spawn_job(&p, at, len, (w, h)).map(Some)
    };
    let mut current = start_chunk(at)?;
    while let Some((mut child, frames, job)) = current.take() {
        // Наступний шматок запускаємо одразу: поки читаємо цей, він уже готується.
        let next_at = at + chunk;
        let next = start_chunk(next_at);
        let mut out = child.stdout.take().unwrap();
        let mut got = 0;
        while got < frames {
            if stop.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                if let Ok(Some((mut c, _, _))) = next {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                return Ok(());
            }
            match read_frame(&mut out, w, h) {
                Some(f) => {
                    got += 1;
                    if tx.send(f).is_err() {
                        let _ = child.kill();
                        break;
                    }
                    ctx.request_repaint();
                }
                None => {
                    let e = stderr_tail(&mut child);
                    let _ = child.wait();
                    if got == 0 && !e.is_empty() {
                        return Err(e);
                    }
                    // Шматок вийшов коротшим — доповнюємо чорними кадрами, щоб не збити годинник.
                    while got < frames {
                        got += 1;
                        if tx.send(Frame::black(w, h)).is_err() {
                            break;
                        }
                    }
                    break;
                }
            }
        }
        let _ = child.wait();
        drop(job);
        at = next_at;
        current = next?;
    }
    Ok(())
}
