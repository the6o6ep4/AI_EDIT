//! Імпорт: читаємо тривалість, розмір і наявність доріжок через ffprobe.

use crate::{command, ffprobe_bin};
use anyhow::{bail, Context, Result};
use er_core::{MediaAsset, Time};
use serde_json::Value;
use std::path::Path;

pub fn probe(path: &Path) -> Result<MediaAsset> {
    let out = command(ffprobe_bin())
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .context("не вдалося запустити ffprobe (чи встановлено FFmpeg?)")?;
    if !out.status.success() {
        bail!("ffprobe: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    parse_probe(path, &serde_json::from_slice(&out.stdout)?)
}

pub fn parse_probe(path: &Path, v: &Value) -> Result<MediaAsset> {
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0);
    let has_audio = streams.iter().any(|s| s["codec_type"] == "audio");
    let is_image = video.map(|s| s["codec_name"].as_str().map(|c| ["png", "mjpeg", "webp", "bmp"].contains(&c)).unwrap_or(false)).unwrap_or(false)
        && v["format"]["duration"].as_str().is_none();
    let dur_secs: f64 = v["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| video.and_then(|s| s["duration"].as_str()).and_then(|s| s.parse().ok()))
        .unwrap_or(if is_image { 5.0 } else { 0.0 });
    if dur_secs <= 0.0 {
        bail!("не вдалося визначити тривалість файлу");
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    Ok(MediaAsset {
        id: String::new(),
        path: path.to_string_lossy().to_string(),
        name,
        duration: Time::from_secs(dur_secs),
        has_video: video.is_some(),
        has_audio,
        width: video.and_then(|s| s["width"].as_u64()).unwrap_or(0) as u32,
        height: video.and_then(|s| s["height"].as_u64()).unwrap_or(0) as u32,
        analysis: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let v: Value = serde_json::from_str(
            r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":1280,"height":720,"disposition":{"attached_pic":0}},
                           {"codec_type":"audio","codec_name":"aac"}],
                "format":{"duration":"12.500000"}}"#,
        )
        .unwrap();
        let a = parse_probe(Path::new("/x/clip.mp4"), &v).unwrap();
        assert_eq!(a.name, "clip.mp4");
        assert_eq!(a.duration, Time::from_secs(12.5));
        assert!(a.has_video && a.has_audio);
        assert_eq!((a.width, a.height), (1280, 720));
    }
}
