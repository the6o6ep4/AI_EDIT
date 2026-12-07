//! Кеш мініатюр і звукових хвиль для медіатеки й таймлайну. Рахується у фонових потоках.

use eframe::egui::{self, TextureHandle};
use er_core::{Project, Time};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

pub const THUMB_W: u32 = 160;
pub const THUMB_H: u32 = 90;
/// Значень хвилі на секунду.
pub const WAVE_PER_SEC: u32 = 50;

enum Done {
    Thumbs(String, Vec<(Time, er_media::frames::Frame)>),
    Wave(String, Vec<f32>),
}

pub struct MediaCache {
    thumbs: HashMap<String, Vec<(Time, TextureHandle)>>,
    waves: HashMap<String, Arc<Vec<f32>>>,
    started: HashSet<String>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
}

impl MediaCache {
    pub fn new() -> MediaCache {
        let (tx, rx) = channel();
        MediaCache { thumbs: HashMap::new(), waves: HashMap::new(), started: HashSet::new(), tx, rx }
    }

    /// Запускає обробку нових файлів проєкту і забирає готові результати.
    pub fn update(&mut self, ctx: &egui::Context, p: &Project) {
        for a in &p.media {
            if self.started.insert(a.path.clone()) {
                let (path, dur, video, audio) = (PathBuf::from(&a.path), a.duration, a.has_video, a.has_audio);
                let key = a.path.clone();
                let tx = self.tx.clone();
                let ctx = ctx.clone();
                std::thread::Builder::new()
                    .name("media-cache".into())
                    .spawn(move || {
                        if video {
                            if let Ok(t) = er_media::frames::thumbnails(&path, dur, THUMB_W, THUMB_H, 40) {
                                let _ = tx.send(Done::Thumbs(key.clone(), t));
                                ctx.request_repaint();
                            }
                        }
                        if audio {
                            if let Ok(w) = er_media::frames::waveform(&path, WAVE_PER_SEC) {
                                let _ = tx.send(Done::Wave(key, w));
                                ctx.request_repaint();
                            }
                        }
                    })
                    .ok();
            }
        }
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Thumbs(key, frames) => {
                    let tex = frames
                        .into_iter()
                        .enumerate()
                        .map(|(i, (t, f))| {
                            let img = egui::ColorImage::from_rgba_unmultiplied([f.width as usize, f.height as usize], &f.rgba);
                            (t, ctx.load_texture(format!("thumb-{key}-{i}"), img, egui::TextureOptions::LINEAR))
                        })
                        .collect();
                    self.thumbs.insert(key, tex);
                }
                Done::Wave(key, w) => {
                    self.waves.insert(key, Arc::new(w));
                }
            }
        }
    }

    /// Мініатюра файлу, найближча до моменту `at` у джерелі.
    pub fn thumb_at(&self, path: &str, at: Time) -> Option<&TextureHandle> {
        let v = self.thumbs.get(path)?;
        let i = v.partition_point(|(t, _)| *t <= at).saturating_sub(1);
        v.get(i).map(|(_, t)| t)
    }

    /// Обкладинка: кадр приблизно з першої третини.
    pub fn poster(&self, path: &str) -> Option<&TextureHandle> {
        let v = self.thumbs.get(path)?;
        v.get(v.len() / 3).map(|(_, t)| t)
    }

    pub fn wave(&self, path: &str) -> Option<Arc<Vec<f32>>> {
        self.waves.get(path).cloned()
    }
}
