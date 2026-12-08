//! Робота з медіа через FFmpeg (як sidecar-процес `ffmpeg` / `ffprobe`).
//!
//! На етапі MVP використовуємо CLI: це просто зібрати під Windows/macOS/Linux
//! (кладемо бінарники поруч із програмою). Пізніше декодування для прев'ю
//! можна перевести на `ffmpeg-next` без зміни API цього крейта.

pub mod analyze;
pub mod export;
pub mod filters;
pub mod frames;
pub mod inspect;
pub mod probe;
pub mod track;

use std::path::PathBuf;

/// Шлях до `ffmpeg`: змінна `ER_FFMPEG`, або бінарник поруч із програмою, або з PATH.
pub fn ffmpeg_bin() -> PathBuf {
    find_bin("ER_FFMPEG", "ffmpeg")
}

pub fn ffprobe_bin() -> PathBuf {
    find_bin("ER_FFPROBE", "ffprobe")
}

fn find_bin(env: &str, name: &str) -> PathBuf {
    if let Ok(p) = std::env::var(env) {
        return PathBuf::from(p);
    }
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let local = dir.join(&exe);
            if local.exists() {
                return local;
            }
        }
    }
    PathBuf::from(exe)
}

/// Створює `Command` без вікна консолі на Windows.
pub fn command(bin: PathBuf) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(bin);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}
