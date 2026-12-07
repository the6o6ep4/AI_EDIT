//! Кадри для прев'ю, мініатюр та для агента (JPEG), а також хвиля аудіо.

use crate::{command, ffmpeg_bin};
use anyhow::{bail, Context, Result};
use er_core::Time;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};

/// Кадр у форматі RGBA.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn black(width: u32, height: u32) -> Frame {
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for px in rgba.chunks_mut(4) {
            px[3] = 255;
        }
        Frame { width, height, rgba }
    }
}

fn fit_filter(w: u32, h: u32) -> String {
    format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1")
}

/// Один кадр файлу в момент `at`, вписаний у `w`x`h` (з чорними полями).
pub fn grab_frame(path: &Path, at: Time, w: u32, h: u32) -> Result<Frame> {
    grab_frame_with(path, at, w, h, None)
}

/// Кадр з власним ланцюжком фільтрів `look`, який має дати рівно `w`x`h` (див. `filters::clip_look`).
pub fn grab_frame_with(path: &Path, at: Time, w: u32, h: u32, look: Option<&str>) -> Result<Frame> {
    let vf = look.map(|l| format!("{l},format=rgba")).unwrap_or_else(|| fit_filter(w, h));
    let out = command(ffmpeg_bin())
        .args(["-v", "error", "-ss", &format!("{:.3}", at.secs().max(0.0)), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    let need = (w * h * 4) as usize;
    if out.stdout.len() < need {
        bail!("ffmpeg не повернув кадр: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(Frame { width: w, height: h, rgba: out.stdout[..need].to_vec() })
}

/// Кадр як JPEG (для надсилання моделі). Ширина `max_w`, висота за пропорцією.
pub fn grab_jpeg(path: &Path, at: Time, max_w: u32) -> Result<Vec<u8>> {
    let out = command(ffmpeg_bin())
        .args(["-v", "error", "-ss", &format!("{:.3}", at.secs().max(0.0)), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-vf", &format!("scale='min({max_w},iw)':-2"), "-q:v", "4", "-f", "image2", "-c:v", "mjpeg", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    if out.stdout.is_empty() {
        bail!("ffmpeg не повернув кадр: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

/// Потік кадрів для відтворення: один процес ffmpeg декодує файл з позиції `from`.
pub struct FrameStream {
    child: Child,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl FrameStream {
    pub fn open(path: &Path, from: Time, w: u32, h: u32, fps: f64, speed: f64, look: Option<&str>) -> Result<FrameStream> {
        let vf = format!("setpts=PTS/{speed},fps={fps},{}", look.map(String::from).unwrap_or_else(|| fit_filter(w, h)));
        let child = command(ffmpeg_bin())
            .args(["-v", "error", "-ss", &format!("{:.3}", from.secs().max(0.0)), "-i"])
            .arg(path)
            .args(["-an", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("не вдалося запустити ffmpeg")?;
        Ok(FrameStream { child, width: w, height: h, fps })
    }

    /// Наступний кадр або `None`, якщо файл закінчився.
    pub fn next_frame(&mut self) -> Option<Frame> {
        let mut buf = vec![0u8; (self.width * self.height * 4) as usize];
        let out = self.child.stdout.as_mut()?;
        out.read_exact(&mut buf).ok()?;
        Some(Frame { width: self.width, height: self.height, rgba: buf })
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Мініатюри по всьому файлу: не більше `max` штук, рівномірно. Повертає (момент, кадр).
pub fn thumbnails(path: &Path, duration: Time, w: u32, h: u32, max: usize) -> Result<Vec<(Time, Frame)>> {
    let dur = duration.secs().max(0.1);
    let step = (dur / max.max(1) as f64).max(0.5);
    let out = command(ffmpeg_bin())
        .args(["-v", "error", "-skip_frame", "nokey", "-i"])
        .arg(path)
        .args(["-an", "-vf", &format!("fps=1/{step:.4},{}", fit_filter(w, h)), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    let size = (w * h * 4) as usize;
    let mut res: Vec<(Time, Frame)> = out
        .stdout
        .chunks_exact(size)
        .enumerate()
        .map(|(i, c)| (Time::from_secs(i as f64 * step), Frame { width: w, height: h, rgba: c.to_vec() }))
        .collect();
    if res.is_empty() {
        // Деякі файли (або зображення) не мають ключових кадрів у потрібних місцях.
        res.push((Time::ZERO, grab_frame(path, Time::ZERO, w, h)?));
    }
    Ok(res)
}

/// Пікові значення гучності (0..1), `per_sec` значень на секунду. Для малювання хвилі.
pub fn waveform(path: &Path, per_sec: u32) -> Result<Vec<f32>> {
    let rate = 8000u32;
    let out = command(ffmpeg_bin())
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-vn", "-ac", "1", "-ar", &rate.to_string(), "-f", "s16le", "-"])
        .output()
        .context("не вдалося запустити ffmpeg")?;
    let samples: Vec<i16> = out.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    Ok(peaks(&samples, (rate / per_sec.max(1)) as usize))
}

pub fn peaks(samples: &[i16], bucket: usize) -> Vec<f32> {
    samples
        .chunks(bucket.max(1))
        .map(|c| c.iter().map(|s| (*s as i32).unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn peaks_work() {
        let p = super::peaks(&[0, 16384, -32768, 100], 2);
        assert_eq!(p, vec![0.5, 1.0]);
    }
}
