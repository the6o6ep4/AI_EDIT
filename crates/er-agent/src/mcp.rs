//! MCP (Model Context Protocol): Claude Desktop / Claude Code керує редактором через підписку.
//!
//! Тут лише протокол (JSON-RPC повідомлення) і список інструментів. Самі виклики виконує
//! вікно Edit Room — сервер `edit-room-mcp` пересилає їх туди через локальний міст.

use serde_json::{json, Value};

pub const SERVER_NAME: &str = "edit-room";

/// Версії протоколу, які розуміє сервер (новіші — першими).
pub const PROTOCOL_VERSIONS: &[&str] = &["2026-07-28", "2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

pub const INSTRUCTIONS: &str = r#"Edit Room is a desktop video editor open on the user's computer. These tools edit the project in that window live: the user watches every change on the timeline and can accept or revert all of your changes with one click, or undo step by step.

How to work:
1. Read the state first: get_editor_state (what the user is looking at: playhead, selected clip; "here" and "this clip" mean these), get_project_summary, list_media, get_media_analysis, get_transcript (speech). If the user names files or a folder, use find_media to list media in a folder and import_media with absolute paths. Analysis (scenes, silences, speech) runs in the background after import; list_media shows when it is ready.
2. Before large changes, tell the user your plan in the chat in a few lines. Then edit step by step with few precise operations. Times are in seconds on the timeline unless a parameter says "source".
   Talking-head footage: remove_silences, remove_filler_words, find_retakes + remove_source_ranges (cut by source time from get_transcript with words=true); these cut all tracks together so sound, picture and captions stay in sync. Vertical formats: reframe. Technical format: probe_media. Look at the footage with view_frames where you need to judge something visual.
3. Never change clips marked locked_by_user, and do not redo parts the user edited by hand (edited_by = user) unless asked.
4. Before you are done: check_timeline (gaps, black or frozen frames, silence, loudness of the real render) and render_preview_frames at key moments; fix what you find. Then call finish with a short summary in the user's language, and save_project. Export a video file with export_video only when the user asks (export_status shows progress).
If a tool answers that the user paused or stopped editing, wait for the user in the chat. If a tool answers that it is still running in the background with a job_id, call wait_for_result with that job_id (repeat while it is still running) instead of calling the tool again. Use set_playhead to show the user a moment you talk about, and undo only to take back your own last steps. Write all user-facing text (summaries, markers, captions you invent) in the user's language; the default is Ukrainian."#;

/// Готові сценарії монтажу (MCP prompts). Claude Code показує їх як слеш-команди `/mcp__edit-room__<name>`.
/// (name, опис, аргументи [(назва, опис, обов'язковий)], шаблон з {аргумент}).
type Prompt = (&'static str, &'static str, &'static [(&'static str, &'static str, bool)], &'static str);

pub const PROMPTS: &[Prompt] = &[
    (
        "reels",
        "Вертикальний ролик 9:16 для Reels / Shorts / TikTok з файлів у папці",
        &[("folder", "Повний шлях до папки з відео", true), ("seconds", "Тривалість, с (типово 30)", false), ("style", "Настрій і темп (напр. динамічно, під музику)", false)],
        "Змонтуй вертикальний ролик 9:16 тривалістю близько {seconds} с з файлів у папці {folder}. Стиль: {style}.\n\
Порядок: find_media → import_media → дочекайся аналізу (list_media) → подивись сцени й ключові кадри (get_media_analysis, view_frames) → коротко напиши план у чаті → set_format 9:16 → збери найкращі моменти (add_clip, cut_range), гачок у перші 2 секунди → reframe → переходи й субтитри, якщо є мова (generate_captions) → check_timeline і render_preview_frames → виправ знайдене → finish і save_project.",
    ),
    (
        "clean_talk",
        "Почистити розмовне відео: паузи, «е-е», повторні дублі, субтитри",
        &[("folder", "Папка з файлами (порожньо — поточний проєкт)", false)],
        "Почисти розмовне відео (папка: {folder}; якщо не вказана — працюй з поточним проєктом).\n\
Порядок: get_editor_state, get_project_summary; за потреби find_media і import_media → дочекайся транскрипту → remove_silences → remove_filler_words → find_retakes і remove_source_ranges для гірших дублів (покажи в чаті, що ріжеш) → generate_captions → set_master_audio з нормалізацією гучності → check_timeline і render_preview_frames → finish і save_project.",
    ),
    (
        "subtitles",
        "Додати субтитри з транскрипту до поточного монтажу",
        &[("style", "Стиль субтитрів (напр. великі по центру, з плашкою)", false)],
        "Додай субтитри до поточного монтажу. Стиль: {style}.\n\
Порядок: get_project_summary, list_media (чи готовий транскрипт) → generate_captions → render_preview_frames у 2–3 моментах, щоб текст не перекривав важливе й читався → виправ розмір і позицію (edit_text) → finish.",
    ),
    (
        "review",
        "Перевірити поточний монтаж і виправити технічні проблеми",
        &[],
        "Перевір поточний монтаж: check_timeline (дірки, накладання, чорні й застиглі кадри, тиша, гучність) і render_preview_frames на стиках і в ключових місцях. Перелічи в чаті, що знайшов, виправ очевидне (не чіпай кліпи locked_by_user і правки користувача), а спірне спитай. Потім finish.",
    ),
];

fn prompt_def(p: &Prompt) -> Value {
    let args: Vec<Value> = p.2.iter().map(|(n, d, r)| json!({"name": n, "description": d, "required": r})).collect();
    json!({"name": p.0, "description": p.1, "arguments": args})
}

/// Текст сценарію з підставленими аргументами; незадані — «на твій розсуд» / типові.
fn prompt_get(id: &Value, params: &Value) -> Value {
    let name = params["name"].as_str().unwrap_or_default();
    let Some(p) = PROMPTS.iter().find(|p| p.0 == name) else {
        return rpc_error(id, -32602, &format!("Unknown prompt: {name}"));
    };
    let mut text = p.3.to_string();
    for (arg, _, required) in p.2 {
        let v = params["arguments"][*arg].as_str().map(str::trim).filter(|s| !s.is_empty());
        if *required && v.is_none() {
            return rpc_error(id, -32602, &format!("Missing argument: {arg}"));
        }
        let fallback = match *arg {
            "seconds" => "30",
            "folder" => "не вказана",
            _ => "на твій розсуд",
        };
        text = text.replace(&format!("{{{arg}}}"), v.unwrap_or(fallback));
    }
    reply(id, json!({"description": p.1, "messages": [{"role": "user", "content": {"type": "text", "text": text}}]}))
}

/// Інструменти рівня програми (файли, проєкт, експорт), яких немає серед інструментів монтажу.
pub fn app_tool_definitions() -> Vec<Value> {
    vec![
        json!({"name":"find_media","description":"Знайти відео, аудіо й зображення в папці на комп'ютері користувача (повні шляхи, розмір, дата).",
            "input_schema":{"type":"object","properties":{"folder":{"type":"string","description":"Повний шлях до папки"},"recursive":{"type":"boolean","description":"Шукати й у вкладених папках (типово false)"}},"required":["folder"]}}),
        json!({"name":"import_media","description":"Імпортувати файли в проєкт за повними шляхами. Повертає id файлів. Аналіз (сцени, тиша, мова) іде у фоні — готовність видно в list_media.",
            "input_schema":{"type":"object","properties":{"paths":{"type":"array","items":{"type":"string"},"description":"Повні шляхи до файлів"}},"required":["paths"]}}),
        json!({"name":"new_project","description":"Почати новий порожній проєкт (поточний має бути збережений, інакше інструмент відмовить; force=true — без збереження).",
            "input_schema":{"type":"object","properties":{"name":{"type":"string"},"force":{"type":"boolean"}}}}),
        json!({"name":"open_project","description":"Відкрити проєкт *.erproj (поточний має бути збережений; force=true — без збереження).",
            "input_schema":{"type":"object","properties":{"path":{"type":"string"},"force":{"type":"boolean"}},"required":["path"]}}),
        json!({"name":"save_project","description":"Зберегти проєкт. Без path — у той самий файл; для нового проєкту path обов'язковий (*.erproj).",
            "input_schema":{"type":"object","properties":{"path":{"type":"string"}}}}),
        json!({"name":"export_video","description":"Почати експорт готового відео у файл MP4 (іде у фоні, прогрес — export_status).",
            "input_schema":{"type":"object","properties":{
                "path":{"type":"string","description":"Повний шлях до .mp4"},
                "height":{"type":"integer","enum":[720,1080,1440,2160],"description":"Висота кадру (типово 1080), ширина — за пропорціями проєкту"},
                "codec":{"type":"string","enum":["h264","h265"]},
                "fps":{"type":"integer","description":"Частота кадрів; без неї — як у проєкті"}},"required":["path"]}}),
        json!({"name":"export_status","description":"Стан експорту відео: сам чекає завершення (до кількох хвилин) і повертає готовий файл або помилку. Не опитуй його в циклі.","input_schema":{"type":"object","properties":{}}}),
        json!({"name":"get_editor_state","description":"Що зараз бачить користувач у вікні Edit Room: позиція плейхеда, виділений кліп (з деталями), чи йде відтворення, файл проєкту, чи є незбережені зміни, що скасує/повторить Ctrl+Z. «Тут», «цей кліп», «з цього місця» в проханнях користувача означають саме це.",
            "input_schema":{"type":"object","properties":{}}}),
        json!({"name":"set_playhead","description":"Перемістити плейхед (і за бажанням виділити кліп), щоб показати користувачеві місце, про яке ти пишеш. Проєкт не змінює.",
            "input_schema":{"type":"object","properties":{"at_sec":{"type":"number","description":"Час на таймлайні, с"},"clip_id":{"type":"string","description":"Кліп, який виділити (без at_sec — плейхед на його початок)"}}}}),
        json!({"name":"undo","description":"Скасувати останні кроки (як Ctrl+Z у вікні). Скасовує й кроки користувача, тож перевір get_editor_state.undo, щоб не зачепити його правки.",
            "input_schema":{"type":"object","properties":{"steps":{"type":"integer","minimum":1,"maximum":50,"description":"Скільки кроків (типово 1)"}}}}),
        json!({"name":"redo","description":"Повторити скасовані кроки (як Ctrl+Shift+Z).",
            "input_schema":{"type":"object","properties":{"steps":{"type":"integer","minimum":1,"maximum":50,"description":"Скільки кроків (типово 1)"}}}}),
    ]
}

/// Інструменти, які виконує сам сервер `edit-room-mcp`, не передаючи у вікно.
pub fn server_tool_definitions() -> Vec<Value> {
    vec![json!({"name":"wait_for_result","description":"Дочекатися результату довгої операції, яка не вклалась у час відповіді й продовжує виконуватись у фоні (інструмент тоді повертає job_id). Чекає до ~45 с; якщо ще не готово — виклич знову.",
        "input_schema":{"type":"object","properties":{"job_id":{"type":"integer"}},"required":["job_id"]}})]
}

/// Усі інструменти для MCP: монтаж + програма. План і питання Claude ставить прямо в чаті.
pub fn all_tools() -> Vec<Value> {
    let mut v: Vec<Value> = crate::tools::definitions().into_iter().filter(|t| !matches!(t["name"].as_str(), Some("propose_plan" | "ask_user"))).collect();
    v.extend(app_tool_definitions());
    v.extend(server_tool_definitions());
    v
}

/// Опис інструмента у форматі MCP.
fn to_mcp_tool(t: &Value) -> Value {
    let mut schema = t["input_schema"].clone();
    if let Some(o) = schema.as_object_mut() {
        o.entry("type").or_insert(json!("object"));
    }
    let name = t["name"].as_str().unwrap_or_default();
    let read_only = READ_ONLY.contains(&name);
    json!({"name": name, "description": t["description"], "inputSchema": schema, "annotations": {"readOnlyHint": read_only, "destructiveHint": false, "openWorldHint": false}})
}

pub const READ_ONLY: &[&str] = &[
    "get_project_summary",
    "get_timeline",
    "list_media",
    "get_media_analysis",
    "get_transcript",
    "probe_media",
    "view_frames",
    "render_preview_frames",
    "color_stats",
    "find_retakes",
    "check_timeline",
    "find_media",
    "export_status",
    "get_editor_state",
    "set_playhead",
    "wait_for_result",
];

/// Вміст результату інструмента (формат Anthropic) → формат MCP.
pub fn to_mcp_content(content: &[Value]) -> Vec<Value> {
    content
        .iter()
        .map(|c| match c["type"].as_str() {
            Some("image") => json!({"type":"image","data": c["source"]["data"], "mimeType": c["source"]["media_type"]}),
            _ => json!({"type":"text","text": c["text"].as_str().unwrap_or_default()}),
        })
        .collect()
}

/// Результат виклику інструмента, який повертає міст.
#[derive(Clone, Debug)]
pub struct CallResult {
    pub content: Vec<Value>,
    pub is_error: bool,
}

impl CallResult {
    pub fn error(msg: impl Into<String>) -> CallResult {
        CallResult { content: vec![json!({"type":"text","text": msg.into()})], is_error: true }
    }
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id": id, "result": result})
}

fn rpc_error(id: &Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id": id, "error": {"code": code, "message": msg}})
}

fn negotiate(requested: Option<&str>) -> &'static str {
    requested.and_then(|r| PROTOCOL_VERSIONS.iter().find(|v| **v == r).copied()).unwrap_or(PROTOCOL_VERSIONS[1])
}

fn server_info() -> Value {
    json!({"name": SERVER_NAME, "title": "Edit Room", "version": env!("CARGO_PKG_VERSION")})
}

/// Що робити з вхідним повідомленням.
pub enum Incoming {
    /// Готова відповідь (або нічого — для сповіщень).
    Reply(Option<Value>),
    /// Виклик інструмента: виконати й відповісти через [`call_reply`].
    /// `progress` — progressToken клієнта (якщо є): на нього шлемо notifications/progress, поки інструмент працює.
    Call { id: Value, name: String, args: Value, progress: Option<Value> },
}

/// Розбір одного JSON-RPC повідомлення від клієнта.
pub fn handle(msg: &Value) -> Incoming {
    let id = msg.get("id").cloned();
    let method = msg["method"].as_str().unwrap_or_default();
    let Some(id) = id else {
        // Сповіщення (initialized, cancelled …) відповіді не потребують.
        return Incoming::Reply(None);
    };
    if msg.get("method").is_none() {
        // Відповідь клієнта на наш запит — ми запитів не шлемо.
        return Incoming::Reply(None);
    }
    let params = &msg["params"];
    let r = match method {
        "initialize" => {
            let v = negotiate(params["protocolVersion"].as_str());
            reply(&id, json!({"protocolVersion": v, "capabilities": {"tools": {"listChanged": false}, "prompts": {"listChanged": false}}, "serverInfo": server_info(), "instructions": INSTRUCTIONS}))
        }
        "server/discover" => reply(
            &id,
            json!({"resultType":"complete","supportedVersions": PROTOCOL_VERSIONS, "capabilities": {"tools": {}, "prompts": {}}, "serverInfo": server_info(), "instructions": INSTRUCTIONS, "ttlMs": 3_600_000, "cacheScope": "private"}),
        ),
        "ping" => reply(&id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = all_tools().iter().map(to_mcp_tool).collect();
            reply(&id, json!({"resultType":"complete","tools": tools, "ttlMs": 3_600_000, "cacheScope": "private"}))
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default().to_string();
            if !all_tools().iter().any(|t| t["name"] == name) {
                rpc_error(&id, -32602, &format!("Unknown tool: {name}"))
            } else {
                let args = params.get("arguments").cloned().filter(|a| a.is_object()).unwrap_or_else(|| json!({}));
                let progress = params["_meta"].get("progressToken").cloned().filter(|t| t.is_string() || t.is_number());
                return Incoming::Call { id, name, args, progress };
            }
        }
        "resources/list" => reply(&id, json!({"resultType":"complete","resources": []})),
        "prompts/list" => reply(&id, json!({"resultType":"complete","prompts": PROMPTS.iter().map(prompt_def).collect::<Vec<_>>()})),
        "prompts/get" => prompt_get(&id, params),
        _ => rpc_error(&id, -32601, &format!("Method not found: {method}")),
    };
    Incoming::Reply(Some(r))
}

/// Сповіщення про прогрес довгого виклику (клієнт може продовжити таймаут).
pub fn progress_notification(token: &Value, progress: u64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken": token, "progress": progress, "message": message}})
}

pub fn call_reply(id: &Value, r: &CallResult) -> Value {
    reply(id, json!({"resultType":"complete","content": to_mcp_content(&r.content), "isError": r.is_error}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rep(m: Value) -> Value {
        match handle(&m) {
            Incoming::Reply(Some(v)) => v,
            _ => panic!("no reply"),
        }
    }

    #[test]
    fn handshake_and_tools() {
        let r = rep(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert!(r["result"]["capabilities"]["tools"].is_object());
        let r = rep(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert!(matches!(handle(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})), Incoming::Reply(None)));

        let r = rep(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        let tools = r["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        for n in ["get_timeline", "import_media", "export_video", "finish", "cut_range"] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(!names.contains(&"propose_plan"));
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        }

        match handle(&json!({"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"get_timeline","arguments":{"from_sec":1}}})) {
            Incoming::Call { id, name, args, progress } => {
                assert_eq!(id, "x");
                assert!(progress.is_none());
                assert_eq!(name, "get_timeline");
                assert_eq!(args["from_sec"], 1);
            }
            _ => panic!(),
        }
        match handle(&json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"wait_for_result","arguments":{"job_id":1},"_meta":{"progressToken":"p1"}}})) {
            Incoming::Call { progress, .. } => assert_eq!(progress, Some(json!("p1"))),
            _ => panic!(),
        }
        for n in ["get_editor_state", "set_playhead", "undo", "redo", "wait_for_result"] {
            assert!(names.contains(&n), "{n}");
        }
        // Назви, які приймає Claude: ^[a-zA-Z0-9_-]{1,64}$, без повторів.
        let mut seen = std::collections::HashSet::new();
        for n in &names {
            assert!(!n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{n}");
            assert!(seen.insert(*n), "duplicate {n}");
        }
        let r = rep(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope"}}));
        assert_eq!(r["error"]["code"], -32602);
        let r = rep(json!({"jsonrpc":"2.0","id":4,"method":"bogus"}));
        assert_eq!(r["error"]["code"], -32601);
    }

    #[test]
    fn prompts_list_and_get() {
        let r = rep(json!({"jsonrpc":"2.0","id":1,"method":"prompts/list"}));
        let names: Vec<&str> = r["result"]["prompts"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["reels", "clean_talk", "subtitles", "review"]);
        let r = rep(json!({"jsonrpc":"2.0","id":2,"method":"prompts/get","params":{"name":"reels","arguments":{"folder":"D:\\Відео"}}}));
        let text = r["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("D:\\Відео") && text.contains("близько 30 с") && !text.contains('{'), "{text}");
        let r = rep(json!({"jsonrpc":"2.0","id":3,"method":"prompts/get","params":{"name":"reels","arguments":{}}}));
        assert_eq!(r["error"]["code"], -32602);
        let r = rep(json!({"jsonrpc":"2.0","id":4,"method":"prompts/get","params":{"name":"nope"}}));
        assert_eq!(r["error"]["code"], -32602);
        // Усі інструменти, згадані в сценаріях, існують.
        let tools: Vec<String> = all_tools().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for p in PROMPTS {
            for w in p.3.split(|c: char| !(c.is_ascii_lowercase() || c == '_')).filter(|w| w.contains('_')) {
                assert!(tools.iter().any(|t| t == w) || w == "locked_by_user", "{} згадує невідомий {w}", p.0);
            }
        }
    }

    #[test]
    fn image_content_is_converted() {
        let c = to_mcp_content(&[json!({"type":"text","text":"a"}), json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":"AAA"}})]);
        assert_eq!(c[1], json!({"type":"image","data":"AAA","mimeType":"image/jpeg"}));
        let r = call_reply(&json!(5), &CallResult { content: vec![json!({"type":"text","text":"ok"})], is_error: false });
        assert_eq!(r["result"]["isError"], false);
    }
}
