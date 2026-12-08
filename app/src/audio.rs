//! Звук прев'ю: ffmpeg зводить таймлайн від позиції відтворення в PCM f32,
//! кільцевий буфер передає семпли в аудіопотік cpal.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use er_core::{Project, Time};
use std::collections::VecDeque;
use std::io::Read;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

type Buf = Arc<Mutex<VecDeque<f32>>>;

pub struct AudioPlayer {
    _stream: Option<cpal::Stream>,
    buf: Buf,
    rate: u32,
    channels: u16,
    generation: Arc<AtomicU64>,
    /// Звук іде лише після відкриття (коли з'явився перший кадр відео).
    gate: Arc<AtomicBool>,
    /// Пікові рівні лівого/правого каналу останнього блоку (біти f32).
    level: Arc<[AtomicU32; 2]>,
    pub error: Option<String>,
}

impl AudioPlayer {
    pub fn new() -> AudioPlayer {
        let buf: Buf = Arc::new(Mutex::new(VecDeque::new()));
        let gate = Arc::new(AtomicBool::new(false));
        let level = Arc::new([AtomicU32::new(0), AtomicU32::new(0)]);
        let mut p = AudioPlayer { _stream: None, buf: buf.clone(), rate: 48000, channels: 2, generation: Arc::new(AtomicU64::new(0)), gate: gate.clone(), level: level.clone(), error: None };
        match open_stream(buf, gate, level) {
            Ok((s, rate, ch)) => {
                p._stream = Some(s);
                p.rate = rate;
                p.channels = ch;
            }
            Err(e) => p.error = Some(e),
        }
        p
    }

    /// Пікові рівні (0..1+) лівого і правого каналу.
    pub fn levels(&self) -> [f32; 2] {
        [f32::from_bits(self.level[0].load(Ordering::Relaxed)), f32::from_bits(self.level[1].load(Ordering::Relaxed))]
    }

    pub fn available(&self) -> bool {
        self._stream.is_some()
    }

    /// Почати відтворення звуку таймлайну з моменту `from`.
    pub fn open_gate(&self) {
        self.gate.store(true, Ordering::SeqCst);
    }

    pub fn play(&mut self, p: &Project, from: Time) {
        self.stop();
        if !self.available() {
            return;
        }
        let Some(mut args) = er_media::export::audio_preview_args(p, from) else {
            return;
        };
        // Формат під пристрій: f32, його частота і кількість каналів.
        for i in 0..args.len().saturating_sub(1) {
            match args[i].as_str() {
                "-f" if args[i + 1] == "s16le" => args[i + 1] = "f32le".into(),
                "-ar" => args[i + 1] = self.rate.to_string(),
                "-ac" => args[i + 1] = self.channels.to_string(),
                _ => {}
            }
        }
        let gen = self.generation.load(Ordering::SeqCst);
        let generation = self.generation.clone();
        let buf = self.buf.clone();
        let cap = (self.rate as usize * self.channels as usize) / 3;
        std::thread::Builder::new()
            .name("audio-decode".into())
            .spawn(move || {
                let Ok(mut child) = er_media::command(er_media::ffmpeg_bin()).args(&args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
                    return;
                };
                let mut out = child.stdout.take().unwrap();
                let mut chunk = vec![0u8; 16 * 1024];
                let mut rest: Vec<u8> = vec![];
                'outer: loop {
                    let n = match out.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    rest.extend_from_slice(&chunk[..n]);
                    let whole = rest.len() / 4 * 4;
                    let samples: Vec<f32> = rest[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                    rest.drain(..whole);
                    loop {
                        if generation.load(Ordering::SeqCst) != gen {
                            break 'outer;
                        }
                        let len = buf.lock().unwrap().len();
                        if len < cap {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    buf.lock().unwrap().extend(samples);
                }
                let _ = child.kill();
                let _ = child.wait();
            })
            .ok();
    }

    pub fn stop(&mut self) {
        self.gate.store(false, Ordering::SeqCst);
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.buf.lock().unwrap().clear();
    }
}

fn open_stream(buf: Buf, gate: Arc<AtomicBool>, level: Arc<[AtomicU32; 2]>) -> Result<(cpal::Stream, u32, u16), String> {
    let host = cpal::default_host();
    let dev = host.default_output_device().ok_or("немає пристрою виводу звуку")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels());
    let s = match cfg.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(&dev, cfg.config(), buf, gate, level),
        cpal::SampleFormat::I16 => build::<i16>(&dev, cfg.config(), buf, gate, level),
        cpal::SampleFormat::U16 => build::<u16>(&dev, cfg.config(), buf, gate, level),
        cpal::SampleFormat::I32 => build::<i32>(&dev, cfg.config(), buf, gate, level),
        f => return Err(format!("непідтримуваний формат звуку {f}")),
    }?;
    s.play().map_err(|e| e.to_string())?;
    Ok((s, rate, ch))
}

fn build<T: SizedSample + FromSample<f32>>(dev: &cpal::Device, cfg: cpal::StreamConfig, buf: Buf, gate: Arc<AtomicBool>, level: Arc<[AtomicU32; 2]>) -> Result<cpal::Stream, String> {
    let ch = cfg.channels.max(1) as usize;
    dev.build_output_stream(
        cfg,
        move |out: &mut [T], _| {
            if !gate.load(Ordering::Relaxed) {
                for s in out.iter_mut() {
                    *s = T::from_sample(0.0f32);
                }
                level[0].store(0, Ordering::Relaxed);
                level[1].store(0, Ordering::Relaxed);
                return;
            }
            let mut b = buf.lock().unwrap();
            let mut peak = [0.0f32; 2];
            for (i, s) in out.iter_mut().enumerate() {
                let v = b.pop_front().unwrap_or(0.0);
                let c = (i % ch).min(1);
                peak[c] = peak[c].max(v.abs());
                *s = T::from_sample(v);
            }
            if ch == 1 {
                peak[1] = peak[0];
            }
            level[0].store(peak[0].to_bits(), Ordering::Relaxed);
            level[1].store(peak[1].to_bits(), Ordering::Relaxed);
        },
        |e| eprintln!("audio: {e}"),
        None,
    )
    .map_err(|e| e.to_string())
}
