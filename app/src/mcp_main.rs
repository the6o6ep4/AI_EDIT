//! edit-room-mcp — MCP-сервер (stdio) для Claude Desktop і Claude Code.
//!
//! Claude запускає цю програму сам. Вона відповідає на протокол MCP, а кожен виклик інструмента
//! пересилає у відкрите вікно Edit Room через локальний міст (127.0.0.1 + токен). Якщо вікно
//! закрите — відкриває його. Так усі зміни видно наживо й можна скасувати.
//!
//! `edit-room-mcp --install` — підключити до Claude Desktop і Claude Code.

mod mcp_link;

use er_agent::mcp::{self, CallResult, Incoming};
use mcp_link::{BridgeInfo, BridgeRequest, BridgeResponse};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Out = Arc<Mutex<std::io::Stdout>>;

/// Клієнт — Claude Code (за clientInfo.name з initialize).
static CLAUDE_CODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Скільки чекати відповіді інструмента, перш ніж віддати Claude job_id.
/// Claude Desktop обриває виклики MCP приблизно через 60 с, тож відповідаємо раніше.
/// Claude Code чекає довго (MCP_TOOL_TIMEOUT), тож там тримаємо виклик до 5 хв — без зайвих wait_for_result.
fn reply_limit() -> Duration {
    let default = if CLAUDE_CODE.load(std::sync::atomic::Ordering::Relaxed) { 300.0 } else { 45.0 };
    let secs = std::env::var("EDIT_ROOM_MCP_WAIT_SECS").ok().and_then(|s| s.parse::<f64>().ok()).filter(|s| *s > 0.0).unwrap_or(default);
    Duration::from_secs_f64(secs)
}

fn is_claude_code(m: &Value) -> bool {
    m["method"] == "initialize" && m["params"]["clientInfo"]["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains("claude-code"))
}

/// Довгі виклики, що не вклались у час відповіді: виконуються далі, результат забирає wait_for_result.
#[derive(Default)]
struct Jobs {
    next: u64,
    pending: HashMap<u64, (String, Receiver<CallResult>)>,
}

fn main() {
    if std::env::args().any(|a| a == "--install") {
        install();
        return;
    }
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let launch = Arc::new(Mutex::new(None::<Instant>));
    let jobs = Arc::new(Mutex::new(Jobs { next: 1, ..Default::default() }));
    let in_flight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let log = std::env::var_os("EDIT_ROOM_MCP_LOG").is_some();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if log {
            eprintln!("edit-room-mcp <= {}", line.chars().take(500).collect::<String>());
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                send(&out, &serde_json::json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("Parse error: {e}")}}));
                continue;
            }
        };
        // Пакет запитів (старі версії протоколу) — по одному.
        let msgs = if let Value::Array(a) = msg { a } else { vec![msg] };
        for m in msgs {
            if is_claude_code(&m) {
                CLAUDE_CODE.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            match mcp::handle(&m) {
                Incoming::Reply(Some(r)) => send(&out, &r),
                Incoming::Reply(None) => {}
                Incoming::Call { id, name, args, progress } => {
                    let out = out.clone();
                    let launch = launch.clone();
                    let jobs = jobs.clone();
                    let in_flight = in_flight.clone();
                    in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    std::thread::spawn(move || {
                        let r = if name == "wait_for_result" {
                            wait_for_result(&args, &jobs, &out, progress.as_ref())
                        } else {
                            let (tx, rx) = mpsc::channel();
                            let n2 = name.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(if n2 == "export_status" { export_status_wait(args, &launch) } else { call(&n2, args, &launch) });
                            });
                            match wait(&rx, &out, progress.as_ref(), &name) {
                                Some(r) => r,
                                None => {
                                    let mut j = jobs.lock().unwrap();
                                    let job = j.next;
                                    j.next += 1;
                                    j.pending.insert(job, (name.clone(), rx));
                                    still_running(job, &name)
                                }
                            }
                        };
                        send(&out, &mcp::call_reply(&id, &r));
                        in_flight.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    });
                }
            }
        }
    }
    // Клієнт закрив вхід: даємо відповісти викликам, що вже йдуть.
    let t0 = Instant::now();
    while in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0 && t0.elapsed() < reply_limit() + Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Чекає результат до [`reply_limit`], поки що шле прогрес (якщо клієнт дав progressToken).
/// None — не встигли, виклик триває далі.
fn wait(rx: &Receiver<CallResult>, out: &Out, progress: Option<&Value>, name: &str) -> Option<CallResult> {
    let t0 = Instant::now();
    let limit = reply_limit();
    let mut tick = 0u64;
    loop {
        let left = limit.saturating_sub(t0.elapsed());
        if left.is_zero() {
            return None;
        }
        match rx.recv_timeout(left.min(Duration::from_secs(5))) {
            Ok(r) => return Some(r),
            Err(RecvTimeoutError::Disconnected) => return Some(CallResult::error("Виклик обірвався всередині edit-room-mcp. Повтори.")),
            Err(RecvTimeoutError::Timeout) => {
                if let Some(tok) = progress {
                    tick += 1;
                    send(out, &mcp::progress_notification(tok, tick, &format!("Edit Room виконує {name}…")));
                }
            }
        }
    }
}

fn still_running(job: u64, name: &str) -> CallResult {
    let text = serde_json::json!({
        "status": "running",
        "job_id": job,
        "tool": name,
        "note": "Операція ще виконується в Edit Room. Не викликай інструмент повторно: виклич wait_for_result з цим job_id."
    });
    CallResult { content: vec![serde_json::json!({"type":"text","text": text.to_string()})], is_error: false }
}

fn wait_for_result(args: &Value, jobs: &Mutex<Jobs>, out: &Out, progress: Option<&Value>) -> CallResult {
    let Some(job) = args["job_id"].as_u64() else { return CallResult::error("потрібен job_id") };
    let Some((name, rx)) = jobs.lock().unwrap().pending.remove(&job) else {
        return CallResult::error(format!("Немає операції з job_id {job}: результат уже отримано або її не було."));
    };
    match wait(&rx, out, progress, &name) {
        Some(r) => r,
        None => {
            jobs.lock().unwrap().pending.insert(job, (name.clone(), rx));
            still_running(job, &name)
        }
    }
}

fn send(out: &Out, v: &Value) {
    let mut o = out.lock().unwrap();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

fn connect() -> Option<(BridgeInfo, TcpStream)> {
    let info = mcp_link::read_bridge()?;
    let s = TcpStream::connect_timeout(&([127, 0, 0, 1], info.port).into(), Duration::from_millis(800)).ok()?;
    Some((info, s))
}

/// З'єднання з вікном; якщо вікно не відкрите — відкриває його і чекає до 60 с.
fn connect_or_launch(launch: &Mutex<Option<Instant>>) -> Result<(BridgeInfo, TcpStream), String> {
    if let Some(c) = connect() {
        return Ok(c);
    }
    {
        let mut l = launch.lock().unwrap();
        let recently = l.map(|t| t.elapsed() < Duration::from_secs(60)).unwrap_or(false);
        if !recently {
            let gui = mcp_link::gui_exe().ok_or("Edit Room не знайдено поруч із edit-room-mcp. Відкрий Edit Room вручну.")?;
            spawn_detached(&gui).map_err(|e| format!("Не вдалося відкрити Edit Room: {e}"))?;
            eprintln!("edit-room-mcp: відкриваю Edit Room");
            *l = Some(Instant::now());
        }
    }
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(c) = connect() {
            return Ok(c);
        }
    }
    Err("Edit Room не відповідає. Відкрий програму Edit Room і повтори.".into())
}

/// Вікно не має закриватись разом із Claude, тож запускаємо його окремо від нашого процесу.
fn spawn_detached(gui: &std::path::Path) -> std::io::Result<()> {
    let cmd = || {
        let mut c = std::process::Command::new(gui);
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        c
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        if cmd().creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB).spawn().is_ok() {
            return Ok(());
        }
        cmd().creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().map(|_| ())
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            return cmd().process_group(0).spawn().map(|_| ());
        }
        #[allow(unreachable_code)]
        cmd().spawn().map(|_| ())
    }
}

fn call(name: &str, args: Value, launch: &Mutex<Option<Instant>>) -> CallResult {
    let (info, mut s) = match connect_or_launch(launch) {
        Ok(c) => c,
        Err(e) => return CallResult::error(e),
    };
    let req = BridgeRequest { token: info.token, tool: name.to_string(), input: args };
    let mut line = serde_json::to_string(&req).unwrap_or_default();
    line.push('\n');
    if let Err(e) = s.write_all(line.as_bytes()) {
        return CallResult::error(format!("Зв'язок з Edit Room перервано: {e}"));
    }
    let mut resp = String::new();
    match BufReader::new(s).read_line(&mut resp) {
        Ok(n) if n > 0 => match serde_json::from_str::<BridgeResponse>(&resp) {
            Ok(r) => CallResult { content: r.content, is_error: r.is_error },
            Err(e) => CallResult::error(format!("Незрозуміла відповідь Edit Room: {e}")),
        },
        _ => CallResult::error("Edit Room закрився, не відповівши. Відкрий програму і повтори."),
    }
}

/// export_status чекає кінця експорту тут, а не опитуванням з боку Claude: кожне опитування — окремий
/// хід моделі й токени підписки. Довше за reply_limit не тримаємо — тоді Claude отримає job_id.
fn export_status_wait(args: Value, launch: &Mutex<Option<Instant>>) -> CallResult {
    let t0 = Instant::now();
    loop {
        let r = call("export_status", args.clone(), launch);
        let running = !r.is_error && r.content.iter().any(|c| c["text"].as_str().is_some_and(|t| t.starts_with("Іде експорт")));
        if !running || t0.elapsed() + Duration::from_secs(4) > reply_limit() {
            return r;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn install() {
    let Ok(me) = std::env::current_exe() else {
        eprintln!("Не можу визначити шлях до edit-room-mcp");
        std::process::exit(1);
    };
    match mcp_link::install_claude_desktop(&me) {
        Ok(files) => {
            for f in files {
                println!("Claude Desktop: додано в {}", f.display());
            }
            println!("Перезапусти Claude Desktop (повністю закрий і відкрий знову).");
        }
        Err(e) => println!("Claude Desktop: {e}"),
    }
    match mcp_link::install_claude_code(&me) {
        Ok(()) => println!("Claude Code: підключено (edit-room)."),
        Err(e) => println!("Claude Code: {e}. Вручну: {}", mcp_link::claude_code_command(&me)),
    }
}
