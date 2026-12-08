//! Спільне для вікна Edit Room і сервера `edit-room-mcp`: де лежить адреса мосту,
//! формат запитів мосту і підключення сервера до Claude Desktop / Claude Code.

#![allow(dead_code)] // частину функцій використовує лише одна з двох програм

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Адреса локального мосту відкритого вікна. Токен не дає іншим програмам керувати редактором.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BridgeInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeRequest {
    pub token: String,
    pub tool: String,
    pub input: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub content: Vec<Value>,
    pub is_error: bool,
}

pub fn data_dir() -> PathBuf {
    directories::BaseDirs::new().map(|b| b.data_local_dir().join("EditRoom")).unwrap_or_else(|| std::env::temp_dir().join("EditRoom"))
}

pub fn bridge_file() -> PathBuf {
    data_dir().join("mcp-bridge.json")
}

pub fn read_bridge() -> Option<BridgeInfo> {
    serde_json::from_str(&std::fs::read_to_string(bridge_file()).ok()?).ok()
}

/// Шлях до `edit-room-mcp` поруч із поточною програмою.
pub fn mcp_server_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.with_file_name(format!("edit-room-mcp{}", std::env::consts::EXE_SUFFIX));
    p.exists().then_some(p)
}

/// Шлях до вікна `edit-room` поруч із сервером.
pub fn gui_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.with_file_name(format!("edit-room{}", std::env::consts::EXE_SUFFIX));
    p.exists().then_some(p)
}

/// Папки налаштувань Claude Desktop. На Windows, крім звичайної, — версія з Microsoft Store (MSIX),
/// яка читає конфіг з власної віртуалізованої папки.
pub fn claude_desktop_dirs() -> Vec<PathBuf> {
    let Some(b) = directories::BaseDirs::new() else { return vec![] };
    // config_dir: Windows — %APPDATA%, macOS — ~/Library/Application Support, Linux — ~/.config.
    let mut dirs = vec![b.config_dir().join("Claude")];
    if cfg!(windows) {
        if let Ok(rd) = std::fs::read_dir(b.data_local_dir().join("Packages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("Claude_") {
                    dirs.push(e.path().join("LocalCache").join("Roaming").join("Claude"));
                }
            }
        }
    }
    dirs
}

/// Додає (або оновлює) сервер `edit-room` у claude_desktop_config.json, не чіпаючи інших налаштувань.
pub fn install_into_config(config: &Path, server: &Path) -> Result<(), String> {
    let mut v: Value = match std::fs::read_to_string(config) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s).map_err(|e| format!("{} має помилку JSON ({e}), не чіпаю його", config.display()))?,
        _ => json!({}),
    };
    let root = v.as_object_mut().ok_or_else(|| format!("{} — не JSON-об'єкт", config.display()))?;
    let servers = root.entry("mcpServers").or_insert_with(|| json!({}));
    let servers = servers.as_object_mut().ok_or("mcpServers — не об'єкт")?;
    servers.insert("edit-room".into(), json!({"command": server.to_string_lossy(), "args": []}));
    if let Some(dir) = config.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    std::fs::write(config, text).map_err(|e| format!("не вдалося записати {}: {e}", config.display()))
}

/// Підключити до Claude Desktop: пише в усі знайдені копії конфігу (або створює звичайну).
pub fn install_claude_desktop(server: &Path) -> Result<Vec<PathBuf>, String> {
    let dirs = claude_desktop_dirs();
    let mut targets: Vec<PathBuf> = dirs.iter().filter(|d| d.exists()).map(|d| d.join("claude_desktop_config.json")).collect();
    if targets.is_empty() {
        targets.extend(dirs.first().map(|d| d.join("claude_desktop_config.json")));
    }
    if targets.is_empty() {
        return Err("не знайшов папку налаштувань".into());
    }
    for t in &targets {
        install_into_config(t, server)?;
    }
    Ok(targets)
}

/// Команда для Claude Code.
pub fn claude_code_command(server: &Path) -> String {
    format!("claude mcp add --scope user edit-room -- \"{}\"", server.display())
}

/// Підключити до Claude Code через його CLI (якщо `claude` є в PATH).
pub fn install_claude_code(server: &Path) -> Result<(), String> {
    let run = |args: &[&str]| {
        let mut c = std::process::Command::new(if cfg!(windows) { "cmd" } else { "claude" });
        if cfg!(windows) {
            c.args(["/C", "claude"]);
        }
        c.args(args).stdin(std::process::Stdio::null()).output()
    };
    let _ = run(&["mcp", "remove", "--scope", "user", "edit-room"]);
    let s = server.to_string_lossy();
    match run(&["mcp", "add", "--scope", "user", "edit-room", "--", &s]) {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect()),
        Err(_) => Err("Claude Code (команда claude) не знайдено".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_merge_keeps_other_settings() {
        let dir = std::env::temp_dir().join(format!("er-mcp-cfg-{}", std::process::id()));
        let cfg = dir.join("Claude").join("claude_desktop_config.json");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, r#"{"mcpServers":{"other":{"command":"x"}},"theme":"dark"}"#).unwrap();
        install_into_config(&cfg, Path::new("/opt/er/edit-room-mcp")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"]["edit-room"]["command"], "/opt/er/edit-room-mcp");
        // Зіпсований JSON не перезаписуємо.
        std::fs::write(&cfg, "{oops").unwrap();
        assert!(install_into_config(&cfg, Path::new("/x")).is_err());
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "{oops");
        let _ = std::fs::remove_dir_all(dir);
    }
}
