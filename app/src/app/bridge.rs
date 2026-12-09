//! Локальний міст для MCP: сервер `edit-room-mcp` (його запускає Claude Desktop / Claude Code)
//! передає сюди виклики інструментів, а вони виконуються на відкритому проєкті — з підсвічуванням,
//! історією й можливістю відкотити весь запуск.

use super::Job;
use crate::mcp_link::{self, BridgeInfo, BridgeRequest, BridgeResponse};
use eframe::egui;
use er_agent::tools::{self, Control, ToolCtx};
use er_core::*;
use er_media::analyze::WhisperConfig;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub const MEDIA_EXT: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "png", "jpg", "jpeg"];

/// Що вікно показує мосту і що міст повідомляє вікну. Оновлюється щокадру.
#[derive(Default)]
pub struct Shared {
    pub whisper: Option<WhisperConfig>,
    pub project_path: Option<PathBuf>,
    /// Пауза: виклики чекають, поки людина не натисне «Далі».
    pub paused: bool,
    /// Стоп: зміни відхиляються, читати можна.
    pub stopped: bool,
    pub step_delay_ms: u64,
    pub export: Option<ExportState>,
    pub last_call: Option<Instant>,
    pub port: Option<u16>,
    pub error: Option<String>,
    /// Що зараз бачить людина (для get_editor_state).
    pub playhead: f64,
    pub selected: Option<String>,
    pub playing: bool,
}

#[derive(Clone)]
pub struct ExportState {
    pub path: PathBuf,
    pub progress: f32,
    pub result: Option<Result<(), String>>,
}

pub enum McpEvent {
    Started { id: String, name: String },
    Finished { id: String, ok: bool, summary: String, changed: Vec<String> },
    Done(String),
    /// Проєкт замінено (відкрито або створено новий).
    Replaced(Option<PathBuf>),
    Saved(PathBuf),
    /// Показати місце: перемістити плейхед і/або виділити кліп.
    Seek { at: Option<f64>, select: Option<String> },
    /// Claude скасував або повторив кроки.
    History(String),
}

struct State {
    editor: Arc<Mutex<Editor>>,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<Job>,
    ctx: egui::Context,
    token: String,
    seq: AtomicU64,
}

impl State {
    fn emit(&self, e: McpEvent) {
        let _ = self.tx.send(Job::Mcp(e));
        self.ctx.request_repaint();
    }
}

pub fn start(rt: &tokio::runtime::Runtime, editor: Arc<Mutex<Editor>>, shared: Arc<Mutex<Shared>>, tx: Sender<Job>, ctx: egui::Context) {
    let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    rt.spawn(async move {
        let listener = match tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(l) => l,
            Err(e) => {
                shared.lock().unwrap().error = Some(format!("не вдалося відкрити локальний порт: {e}"));
                return;
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let info = BridgeInfo { port, token: token.clone(), pid: std::process::id() };
        let file = mcp_link::bridge_file();
        let written = file.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&file, serde_json::to_string(&info).unwrap_or_default()));
        {
            let mut s = shared.lock().unwrap();
            s.port = Some(port);
            if let Err(e) = written {
                s.error = Some(format!("не вдалося записати {}: {e}", file.display()));
            }
        }
        let st = Arc::new(State { editor, shared, tx, ctx, token, seq: AtomicU64::new(1) });
        loop {
            let Ok((sock, addr)) = listener.accept().await else { continue };
            if !addr.ip().is_loopback() {
                continue;
            }
            let st = st.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut line = String::new();
                if BufReader::new(r).read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let resp = match serde_json::from_str::<BridgeRequest>(&line) {
                    Ok(req) if req.token == st.token => dispatch(&st, &req.tool, req.input).await,
                    Ok(_) => err("невірний токен мосту"),
                    Err(e) => err(format!("некоректний запит: {e}")),
                };
                let mut out = serde_json::to_string(&resp).unwrap_or_default();
                out.push('\n');
                let _ = w.write_all(out.as_bytes()).await;
            });
        }
    });
}

fn err(msg: impl Into<String>) -> BridgeResponse {
    BridgeResponse { content: vec![json!({"type":"text","text": format!("Помилка: {}", msg.into())})], is_error: true }
}

fn text(t: impl Into<String>) -> BridgeResponse {
    BridgeResponse { content: vec![json!({"type":"text","text": t.into()})], is_error: false }
}

/// Вихід інструмента: відповідь для Claude + короткий опис для стрічки + змінені кліпи.
struct Out {
    resp: BridgeResponse,
    summary: String,
    changed: Vec<String>,
    done: Option<String>,
}

impl Out {
    fn ok(summary: impl Into<String>, body: impl Into<String>) -> Out {
        Out { resp: text(body), summary: summary.into(), changed: vec![], done: None }
    }

    fn fail(msg: impl Into<String>) -> Out {
        let m = msg.into();
        Out { resp: err(&m), summary: format!("Помилка: {m}"), changed: vec![], done: None }
    }
}

async fn dispatch(st: &Arc<State>, tool: &str, input: Value) -> BridgeResponse {
    let read_only = er_agent::mcp::READ_ONLY.contains(&tool);
    // Пауза: чекаємо до 40 с, поки людина не продовжить (Claude Desktop обриває виклики приблизно на 60 с).
    let t0 = Instant::now();
    loop {
        let (paused, stopped) = {
            let s = st.shared.lock().unwrap();
            (s.paused, s.stopped)
        };
        if stopped && !read_only {
            return err("Користувач зупинив редагування в Edit Room. Не змінюй проєкт, поки він не напише в чаті, що можна продовжувати.");
        }
        if !paused {
            break;
        }
        if t0.elapsed() > Duration::from_secs(40) {
            return err("Користувач поставив редагування на паузу в Edit Room. Нічого не змінюй: напиши в чаті, що чекаєш, і продовжуй, коли він скаже (тоді повтори цей виклик).");
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    st.shared.lock().unwrap().last_call = Some(Instant::now());
    let id = format!("mcp{}", st.seq.fetch_add(1, Ordering::Relaxed));
    st.emit(McpEvent::Started { id: id.clone(), name: tool.to_string() });

    let out = run(st, tool, input, read_only).await;

    let ok = !out.resp.is_error;
    st.emit(McpEvent::Finished { id, ok, summary: out.summary.clone(), changed: out.changed.clone() });
    if let Some(s) = out.done.clone() {
        st.emit(McpEvent::Done(s));
    }
    st.shared.lock().unwrap().last_call = Some(Instant::now());
    if ok && !read_only {
        let d = st.shared.lock().unwrap().step_delay_ms;
        tokio::time::sleep(Duration::from_millis(d.min(3000))).await;
    }
    out.resp
}

/// Зміни Claude йдуть як «запуск агента»: фіолетові, з кнопками «Прийняти все / Відкотити все».
fn agent_origin(st: &State) -> EditOrigin {
    let mut ed = st.editor.lock().unwrap();
    let run = ed.active_run().unwrap_or_else(|| ed.begin_agent_run());
    EditOrigin::Agent { run }
}

async fn run(st: &Arc<State>, tool: &str, input: Value, read_only: bool) -> Out {
    match tool {
        "find_media" => find_media(&input),
        "import_media" => import_media(st, &input).await,
        "new_project" | "open_project" => replace_project(st, tool, &input),
        "save_project" => save_project(st, &input),
        "export_video" => export_video(st, &input),
        "export_status" => export_status(st),
        "get_editor_state" => editor_state(st),
        "set_playhead" => set_playhead(st, &input),
        "undo" | "redo" => history(st, tool, &input),
        _ => {
            let origin = if read_only { EditOrigin::User } else { agent_origin(st) };
            let ctx = ToolCtx { editor: st.editor.clone(), origin, merge: None };
            let r = tools::execute(tool, &input, &ctx).await;
            let done = match &r.control {
                Some(Control::Finish(s)) => Some(s.clone()),
                _ => None,
            };
            Out { resp: BridgeResponse { content: r.content, is_error: r.is_error }, summary: r.summary, changed: r.changed, done }
        }
    }
}

fn find_media(input: &Value) -> Out {
    let Some(folder) = input["folder"].as_str() else { return Out::fail("потрібен folder") };
    let recursive = input["recursive"].as_bool().unwrap_or(false);
    let mut found = vec![];
    fn walk(dir: &Path, depth: usize, recursive: bool, found: &mut Vec<Value>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            if found.len() >= 500 {
                return;
            }
            let p = e.path();
            if p.is_dir() {
                if recursive && depth < 4 {
                    walk(&p, depth + 1, recursive, found);
                }
            } else if p.extension().and_then(|x| x.to_str()).map(|x| MEDIA_EXT.contains(&x.to_lowercase().as_str())).unwrap_or(false) {
                let meta = e.metadata().ok();
                let mb = meta.as_ref().map(|m| m.len() as f64 / 1e6).unwrap_or(0.0);
                let modified = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
                found.push(json!({"path": p.to_string_lossy(), "size_mb": (mb * 10.0).round() / 10.0, "modified_unix": modified}));
            }
        }
    }
    let dir = Path::new(folder);
    if !dir.is_dir() {
        return Out::fail(format!("папки {folder} немає"));
    }
    walk(dir, 0, recursive, &mut found);
    let n = found.len();
    Out::ok(format!("Знайшов {n} медіафайлів у {folder}"), json!({"files": found}).to_string())
}

async fn import_media(st: &Arc<State>, input: &Value) -> Out {
    let paths: Vec<PathBuf> = input["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str()).map(PathBuf::from).collect()).unwrap_or_default();
    if paths.is_empty() {
        return Out::fail("потрібен список paths");
    }
    let mut results = vec![];
    let mut ok = 0;
    let whisper = st.shared.lock().unwrap().whisper.clone();
    for path in paths {
        let p2 = path.clone();
        let asset = match tokio::task::spawn_blocking(move || er_media::probe::probe(&p2)).await {
            Ok(Ok(a)) => a,
            Ok(Err(e)) => {
                results.push(json!({"path": path.to_string_lossy(), "error": format!("{e:#}")}));
                continue;
            }
            Err(e) => {
                results.push(json!({"path": path.to_string_lossy(), "error": e.to_string()}));
                continue;
            }
        };
        let (dur, v, a, name) = (asset.duration, asset.has_video, asset.has_audio, asset.name.clone());
        let origin = agent_origin(st);
        let id = match st.editor.lock().unwrap().apply(Command::ImportMedia { asset }, origin) {
            Ok(ids) => ids[0].clone(),
            Err(e) => {
                results.push(json!({"path": path.to_string_lossy(), "error": e.to_string()}));
                continue;
            }
        };
        ok += 1;
        results.push(json!({"path": path.to_string_lossy(), "asset_id": id, "name": name, "duration_sec": (dur.secs() * 100.0).round() / 100.0, "has_video": v, "has_audio": a}));
        // Аналіз — у фоні, як при звичайному імпорті.
        let editor = st.editor.clone();
        let tx = st.tx.clone();
        let ctx = st.ctx.clone();
        let whisper = whisper.clone();
        std::thread::spawn(move || {
            match er_media::analyze::analyze(&path, dur, v, a, whisper.as_ref()) {
                Ok(analysis) => {
                    let _ = editor.lock().unwrap().apply(Command::SetAnalysis { asset: id, analysis }, EditOrigin::User);
                    let _ = tx.send(Job::Info(format!("Аналіз «{name}» готовий")));
                }
                Err(e) => {
                    let _ = tx.send(Job::Error(format!("Аналіз «{name}» не вдався: {e:#}")));
                }
            }
            ctx.request_repaint();
        });
    }
    let mut out = Out::ok(format!("Імпортовано файлів: {ok}"), json!({"imported": results, "note": "Аналіз іде у фоні; list_media покаже, коли готово."}).to_string());
    if ok == 0 {
        out.resp.is_error = true;
    }
    out
}

fn replace_project(st: &Arc<State>, tool: &str, input: &Value) -> Out {
    let force = input["force"].as_bool().unwrap_or(false);
    if st.editor.lock().unwrap().dirty && !force {
        return Out::fail("у поточному проєкті є незбережені зміни. Збережи його (save_project) або передай force=true, якщо користувач згоден їх втратити.");
    }
    let (project, path) = if tool == "open_project" {
        let Some(p) = input["path"].as_str() else { return Out::fail("потрібен path") };
        let path = PathBuf::from(p);
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| Project::from_json(&s).map_err(|e| e.to_string())) {
            Ok(pr) => (pr, Some(path)),
            Err(e) => return Out::fail(format!("не вдалося відкрити {p}: {e}")),
        }
    } else {
        (Project::new(input["name"].as_str().unwrap_or("Новий проєкт")), None)
    };
    *st.editor.lock().unwrap() = Editor::new(project);
    st.shared.lock().unwrap().project_path = path.clone();
    st.emit(McpEvent::Replaced(path.clone()));
    match path {
        Some(p) => Out::ok(format!("Відкрив проєкт {}", p.display()), "OK"),
        None => Out::ok("Новий проєкт", "OK"),
    }
}

fn save_project(st: &Arc<State>, input: &Value) -> Out {
    let path = match input["path"].as_str() {
        Some(p) => {
            let mut p = PathBuf::from(p);
            if p.extension().map(|e| e != "erproj").unwrap_or(true) {
                p.set_extension("erproj");
            }
            p
        }
        None => match st.shared.lock().unwrap().project_path.clone() {
            Some(p) => p,
            None => return Out::fail("проєкт ще не збережено — передай path (повний шлях до .erproj)"),
        },
    };
    let json = st.editor.lock().unwrap().project.to_json();
    match json.map_err(|e| e.to_string()).and_then(|j| std::fs::write(&path, j).map_err(|e| e.to_string())) {
        Ok(()) => {
            st.editor.lock().unwrap().dirty = false;
            st.shared.lock().unwrap().project_path = Some(path.clone());
            st.emit(McpEvent::Saved(path.clone()));
            Out::ok(format!("Зберіг {}", path.display()), format!("Збережено: {}", path.display()))
        }
        Err(e) => Out::fail(format!("не вдалося зберегти: {e}")),
    }
}

fn export_video(st: &Arc<State>, input: &Value) -> Out {
    let Some(p) = input["path"].as_str() else { return Out::fail("потрібен path") };
    if st.shared.lock().unwrap().export.as_ref().map(|e| e.result.is_none()).unwrap_or(false) {
        return Out::fail("експорт уже йде — дивись export_status");
    }
    let mut out = PathBuf::from(p);
    if out.extension().map(|e| e != "mp4").unwrap_or(true) {
        out.set_extension("mp4");
    }
    let project = st.editor.lock().unwrap().project.clone();
    let height = input["height"].as_u64().map(|h| h as u32).filter(|h| [720, 1080, 1440, 2160].contains(h)).unwrap_or(1080);
    let opts = er_media::export::ExportOptions {
        codec: if input["codec"].as_str() == Some("h265") { er_media::export::Codec::H265 } else { er_media::export::Codec::H264 },
        crf: 20,
        size: Some(super::export_size(&project.settings, height)),
        fps: input["fps"].as_u64().filter(|f| (1..=120).contains(f)).map(|f| (f as u32, 1)),
        ..Default::default()
    };
    st.shared.lock().unwrap().export = Some(ExportState { path: out.clone(), progress: 0.0, result: None });
    let _ = st.tx.send(Job::ExportProgress(0.0));
    let st2 = st.clone();
    std::thread::spawn(move || {
        let res = er_media::export::plan(&project, &out, &opts).and_then(|plan| {
            er_media::export::run(&plan, |p| {
                if let Some(e) = st2.shared.lock().unwrap().export.as_mut() {
                    e.progress = p;
                }
                let _ = st2.tx.send(Job::ExportProgress(p));
                st2.ctx.request_repaint();
            })
        });
        let r = res.map(|_| ()).map_err(|e| format!("{e:#}"));
        if let Some(e) = st2.shared.lock().unwrap().export.as_mut() {
            e.result = Some(r.clone());
        }
        let _ = st2.tx.send(Job::ExportDone(r.map(|_| out)));
        st2.ctx.request_repaint();
    });
    Out::ok(format!("Експорт {height}p почато"), "Експорт почато у фоні. Перевіряй export_status (зазвичай від кількох секунд до кількох хвилин).")
}

fn editor_state(st: &Arc<State>) -> Out {
    let (playhead, selected, playing, path) = {
        let s = st.shared.lock().unwrap();
        (s.playhead, s.selected.clone(), s.playing, s.project_path.clone())
    };
    let ed = st.editor.lock().unwrap();
    let p = &ed.project;
    let r2 = |x: f64| (x * 1000.0).round() / 1000.0;
    // Виділений кліп у тому ж вигляді, що й у get_timeline.
    let clip = selected.as_ref().and_then(|id| p.clip(id).map(|c| (id, c))).and_then(|(id, c)| {
        let tl = tools::timeline_json(p, c.start, c.end());
        let tracks = tl["tracks"].as_array()?.clone();
        tracks.into_iter().find_map(|t| {
            let mut c = t["clips"].as_array()?.iter().find(|c| c["id"] == *id)?.clone();
            c["track"] = t["track"].clone();
            c["track_kind"] = t["kind"].clone();
            Some(c)
        })
    });
    // Кліпи під плейхедом на всіх доріжках.
    let under: Vec<Value> = p
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().filter(|c| c.start.secs() <= playhead && playhead < c.end().secs()).map(move |c| json!({"clip_id": c.id, "track_id": t.id})))
        .collect();
    let v = json!({
        "playhead_sec": r2(playhead),
        "playing": playing,
        "selected_clip": clip,
        "clips_at_playhead": under,
        "project_file": path.map(|p| p.to_string_lossy().to_string()),
        "unsaved_changes": ed.dirty,
        "undo": ed.undo_label(),
        "redo": ed.redo_label(),
        "claude_run_steps": ed.active_run().map(|r| ed.run_steps(r)),
        "duration_sec": r2(p.duration().secs()),
    });
    Out::ok("Стан вікна", v.to_string())
}

fn set_playhead(st: &Arc<State>, input: &Value) -> Out {
    let select = input["clip_id"].as_str().map(str::to_string);
    let mut at = input["at_sec"].as_f64().filter(|t| t.is_finite() && *t >= 0.0);
    {
        let ed = st.editor.lock().unwrap();
        if let Some(id) = &select {
            let Some(c) = ed.project.clip(id) else { return Out::fail(format!("кліпа {id} немає")) };
            at = at.or(Some(c.start.secs()));
        }
        at = at.map(|t| t.min(ed.project.duration().secs()));
    }
    let Some(t) = at else { return Out::fail("потрібен at_sec або clip_id") };
    {
        // Одразу, щоб наступний get_editor_state уже бачив нове місце.
        let mut s = st.shared.lock().unwrap();
        s.playhead = t;
        if select.is_some() {
            s.selected = select.clone();
        }
    }
    st.emit(McpEvent::Seek { at, select });
    Out::ok(format!("Плейхед → {t:.2} с"), "OK")
}

fn history(st: &Arc<State>, tool: &str, input: &Value) -> Out {
    let steps = input["steps"].as_u64().unwrap_or(1).clamp(1, 50);
    let mut done = vec![];
    {
        let mut ed = st.editor.lock().unwrap();
        for _ in 0..steps {
            let l = if tool == "undo" { ed.undo() } else { ed.redo() };
            match l {
                Some(l) => done.push(l),
                None => break,
            }
        }
    }
    if done.is_empty() {
        return Out::fail(if tool == "undo" { "немає що скасовувати" } else { "немає що повторювати" });
    }
    let verb = if tool == "undo" { "Скасовано" } else { "Повторено" };
    let msg = format!("{verb}: {}", done.join("; "));
    st.emit(McpEvent::History(msg.clone()));
    Out::ok(msg.clone(), msg)
}

fn export_status(st: &Arc<State>) -> Out {
    match st.shared.lock().unwrap().export.clone() {
        None => Out::ok("Стан експорту", "Експорт ще не запускали."),
        Some(e) => match e.result {
            None => Out::ok("Стан експорту", format!("Іде експорт у {}: {:.0}%", e.path.display(), e.progress * 100.0)),
            Some(Ok(())) => Out::ok("Стан експорту", format!("Готово: {}", e.path.display())),
            Some(Err(er)) => Out::ok("Стан експорту", format!("Експорт не вдався: {er}")),
        },
    }
}
