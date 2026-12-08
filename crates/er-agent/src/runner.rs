//! Цикл агента: запит до Claude -> виклики інструментів -> результати -> наступний запит.
//! Усе, що відбувається, летить подіями в UI, щоб людина бачила роботу наживо.

use crate::client::{ClaudeClient, MessageRequest, StreamEvent, Usage, FAST_MODEL};
use crate::tools::{self, Control, ToolCtx};
use anyhow::Result;
use er_core::{Command, EditOrigin, Editor, Time};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode {
    /// Агент працює сам від початку до кінця.
    Auto,
    /// Чекає підтвердження плану, далі сам.
    ApprovePlan,
    /// Кожна зміна чекає "Прийняти / Відхилити".
    StepByStep,
}

#[derive(Clone, Debug)]
pub struct AgentConfig {
    pub model: String,
    pub effort: String,
    pub mode: RunMode,
    pub max_turns: usize,
    /// Пауза між кроками, щоб людина встигала бачити зміни (мс). Можна міняти під час роботи.
    pub step_delay_ms: u64,
    /// Описати сцени дешевою моделлю перед монтажем.
    pub describe_scenes: bool,
    /// Ліміт витрат на один запуск, $.
    pub budget_usd: f64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        AgentConfig {
            model: crate::client::DEFAULT_MODEL.into(),
            effort: "high".into(),
            mode: RunMode::ApprovePlan,
            max_turns: 80,
            step_delay_ms: 350,
            describe_scenes: true,
            budget_usd: 2.0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum AgentEvent {
    Status(String),
    Thinking(String),
    Text(String),
    ToolStarted { id: String, name: String, input: Value },
    ToolFinished { id: String, ok: bool, summary: String, changed: Vec<String> },
    Plan(Vec<String>),
    AwaitApproval { id: String, description: String },
    AskUser(String),
    Usage { usage: Usage, cost_usd: f64 },
    Finished(String),
    Error(String),
    Stopped,
}

#[derive(Clone, Debug)]
pub enum UserReply {
    Approve,
    Reject(Option<String>),
    Answer(String),
}

#[derive(Default)]
pub struct AgentControl {
    pub paused: AtomicBool,
    pub stop: AtomicBool,
    pub step_delay_ms: AtomicU64,
}

pub struct AgentHandle {
    pub run: u32,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
    pub replies: mpsc::UnboundedSender<UserReply>,
    pub control: Arc<AgentControl>,
}

const READ_ONLY: &[&str] = &[
    "get_project_summary",
    "get_timeline",
    "list_media",
    "get_media_analysis",
    "get_transcript",
    "view_frames",
    "render_preview_frames",
    "propose_plan",
    "ask_user",
    "finish",
];

pub const SYSTEM_PROMPT: &str = r#"You are the editing agent inside a desktop video editor. You edit the user's project ONLY through the provided tools; every tool call is applied to the live timeline that the user is watching, and every change can be undone by the user.

How to work:
1. Start by reading the state: get_project_summary, list_media, get_media_analysis (scene descriptions, silences) and get_transcript when there is speech. Look at frames with view_frames only where descriptions are missing or you need to judge something visual (framing, quality, faces, text on screen).
2. Call propose_plan once with a short plan (3–8 steps) in the user's language before making changes. If the plan is rejected, adapt to the feedback.
3. Edit step by step. Prefer few precise operations over many tiny ones. Keep cuts on sentence boundaries when there is speech, and on scene boundaries otherwise. Times are in seconds on the timeline unless a parameter says "source".
   For talking-head footage: remove_silences, remove_filler_words, find_retakes + remove_source_ranges (text-based editing: cut by source time from the transcript; get_transcript with words=true gives per-word times). These cut all tracks together so sound, picture and captions stay in sync. For vertical formats use reframe (keeps the main subject in frame). Use probe_media when the technical format matters (VFR, HDR, rotation, loudness). For slow motion add set_frame_interpolation (optical_flow). To make a label or sticker follow something in the shot use track_object with the object's position from render_preview_frames; remove_background cuts a person out of a locked-off (tripod) shot without a green screen.
4. Never change clips marked locked_by_user, and avoid redoing parts the user edited by hand (edited_by = user) unless the task asks for it.
5. Before finishing, check your work: check_timeline (gaps, overlaps, black or frozen frames, silence, loudness of the real render) and render_preview_frames at a few key moments (start, transitions, captions). Fix problems you find.
6. Call finish with a short summary in the user's language: what you did, the final duration, and what the user may want to check by hand. Use add_marker for places that need human attention.

If a tool returns an error, read it, adjust and retry; do not repeat the same failing call. Use ask_user only when the task cannot be completed without an answer. Write all user-facing text (plan, questions, summary, markers, captions you invent) in the user's language; the default is Ukrainian."#;

pub fn spawn(rt: &tokio::runtime::Handle, client: ClaudeClient, editor: Arc<Mutex<Editor>>, task: String, cfg: AgentConfig) -> AgentHandle {
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (rep_tx, rep_rx) = mpsc::unbounded_channel();
    let control = Arc::new(AgentControl::default());
    control.step_delay_ms.store(cfg.step_delay_ms, Ordering::Relaxed);
    let run = editor.lock().unwrap().begin_agent_run();
    let ctl = control.clone();
    rt.spawn(async move {
        let mut agent = Agent { client, editor, cfg, events: ev_tx.clone(), replies: rep_rx, control: ctl, run, usage: Usage::default(), cost: 0.0 };
        match agent.run(task).await {
            Ok(()) => {}
            Err(e) if agent.control.stop.load(Ordering::Relaxed) => {
                let _ = e;
                let _ = ev_tx.send(AgentEvent::Stopped);
            }
            Err(e) => {
                let _ = ev_tx.send(AgentEvent::Error(format!("{e:#}")));
            }
        }
    });
    AgentHandle { run, events: ev_rx, replies: rep_tx, control }
}

struct Agent {
    client: ClaudeClient,
    editor: Arc<Mutex<Editor>>,
    cfg: AgentConfig,
    events: mpsc::UnboundedSender<AgentEvent>,
    replies: mpsc::UnboundedReceiver<UserReply>,
    control: Arc<AgentControl>,
    run: u32,
    usage: Usage,
    cost: f64,
}

#[derive(Debug)]
struct Stopped;
impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "зупинено користувачем")
    }
}
impl std::error::Error for Stopped {}

impl Agent {
    fn emit(&self, e: AgentEvent) {
        let _ = self.events.send(e);
    }

    async fn checkpoint(&self) -> Result<()> {
        loop {
            if self.control.stop.load(Ordering::Relaxed) {
                return Err(Stopped.into());
            }
            if !self.control.paused.load(Ordering::Relaxed) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn wait_reply(&mut self) -> Result<UserReply> {
        loop {
            if self.control.stop.load(Ordering::Relaxed) {
                return Err(Stopped.into());
            }
            match tokio::time::timeout(Duration::from_millis(200), self.replies.recv()).await {
                Ok(Some(r)) => return Ok(r),
                Ok(None) => return Err(Stopped.into()),
                Err(_) => continue,
            }
        }
    }

    fn account(&mut self, u: &Usage, model: &str) -> Result<()> {
        self.usage.add(u);
        self.cost += u.cost_usd(model);
        self.emit(AgentEvent::Usage { usage: self.usage.clone(), cost_usd: self.cost });
        if self.cost > self.cfg.budget_usd {
            anyhow::bail!("досягнуто ліміт витрат на запуск (${:.2}). Збільш ліміт у налаштуваннях або продовж новим запуском.", self.cfg.budget_usd);
        }
        Ok(())
    }

    async fn run(&mut self, task: String) -> Result<()> {
        if self.cfg.describe_scenes {
            self.emit(AgentEvent::Status("Описую сцени (швидка модель)…".into()));
            if let Err(e) = self.describe_scenes().await {
                if self.control.stop.load(Ordering::Relaxed) {
                    return Err(e);
                }
                self.emit(AgentEvent::Status(format!("Опис сцен пропущено: {e:#}")));
            }
        }

        let context = {
            let ed = self.editor.lock().unwrap();
            let p = &ed.project;
            json!({"project": tools::project_summary(p), "timeline": tools::timeline_json(p, Time::ZERO, p.duration())})
        };
        let mut messages = vec![json!({"role": "user", "content": [
            {"type": "text", "text": format!("Поточний стан проєкту:\n{context}")},
            {"type": "text", "text": format!("Завдання користувача:\n{task}")},
        ]})];
        let tool_defs = tools::definitions();
        let ctx = ToolCtx { editor: self.editor.clone(), origin: EditOrigin::Agent { run: self.run }, merge: None };
        let mut plan_approved = self.cfg.mode == RunMode::Auto;

        for _turn in 0..self.cfg.max_turns {
            self.checkpoint().await?;
            self.emit(AgentEvent::Status("Думаю…".into()));
            let req = MessageRequest {
                model: self.cfg.model.clone(),
                system: SYSTEM_PROMPT.into(),
                messages: messages.clone(),
                tools: tool_defs.clone(),
                max_tokens: 64000,
                effort: self.cfg.effort.clone(),
            };
            let events = self.events.clone();
            let resp = self
                .client
                .stream(&req, |e| {
                    let _ = events.send(match e {
                        StreamEvent::Text(t) => AgentEvent::Text(t),
                        StreamEvent::Thinking(t) => AgentEvent::Thinking(t),
                        StreamEvent::ToolUseStart { name, .. } => AgentEvent::Status(format!("Готую крок: {name}")),
                    });
                })
                .await?;
            let model = self.cfg.model.clone();
            self.account(&resp.usage, &model)?;
            messages.push(json!({"role": "assistant", "content": resp.content.clone()}));

            match resp.stop_reason.as_str() {
                "refusal" => anyhow::bail!("модель відмовилася виконувати запит"),
                "max_tokens" => anyhow::bail!("відповідь моделі обрізано лімітом токенів"),
                _ => {}
            }

            let tool_uses: Vec<Value> = resp.content.iter().filter(|b| b["type"] == "tool_use").cloned().collect();
            if tool_uses.is_empty() {
                let text: String = resp.content.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n");
                self.emit(AgentEvent::Finished(text));
                return Ok(());
            }

            let mut results = vec![];
            let mut finish: Option<String> = None;
            for tu in tool_uses {
                self.checkpoint().await?;
                let id = tu["id"].as_str().unwrap_or("").to_string();
                let name = tu["name"].as_str().unwrap_or("").to_string();
                let input = tu["input"].clone();
                self.emit(AgentEvent::ToolStarted { id: id.clone(), name: name.clone(), input: input.clone() });

                let is_edit = !READ_ONLY.contains(&name.as_str());
                if is_edit && self.cfg.mode == RunMode::StepByStep {
                    self.emit(AgentEvent::AwaitApproval { id: id.clone(), description: describe_call(&name, &input) });
                    if let UserReply::Reject(why) = self.wait_reply().await? {
                        let msg = format!("Користувач відхилив цей крок{}", why.map(|w| format!(": {w}")).unwrap_or_default());
                        self.emit(AgentEvent::ToolFinished { id: id.clone(), ok: false, summary: msg.clone(), changed: vec![] });
                        results.push(json!({"type":"tool_result","tool_use_id": id, "content": msg, "is_error": true}));
                        continue;
                    }
                }

                let r = tools::execute(&name, &input, &ctx).await;
                self.emit(AgentEvent::ToolFinished { id: id.clone(), ok: !r.is_error, summary: r.summary.clone(), changed: r.changed.clone() });
                let mut content = r.content.clone();
                match r.control {
                    Some(Control::Plan(steps)) => {
                        self.emit(AgentEvent::Plan(steps));
                        if !plan_approved {
                            self.emit(AgentEvent::Status("Чекаю підтвердження плану…".into()));
                            match self.wait_reply().await? {
                                UserReply::Reject(why) => {
                                    content = vec![json!({"type":"text","text": format!("Користувач НЕ погодив план. Відгук: {}", why.unwrap_or_else(|| "без коментаря".into()))})];
                                }
                                UserReply::Answer(a) => {
                                    plan_approved = true;
                                    content = vec![json!({"type":"text","text": format!("План погоджено з уточненням: {a}")})];
                                }
                                UserReply::Approve => {
                                    plan_approved = true;
                                    content = vec![json!({"type":"text","text": "План погоджено. Виконуй."})];
                                }
                            }
                        }
                    }
                    Some(Control::Ask(q)) => {
                        self.emit(AgentEvent::AskUser(q));
                        let answer = match self.wait_reply().await? {
                            UserReply::Answer(a) => a,
                            UserReply::Approve => "так".into(),
                            UserReply::Reject(w) => w.unwrap_or_else(|| "ні".into()),
                        };
                        content = vec![json!({"type":"text","text": format!("Відповідь користувача: {answer}")})];
                    }
                    Some(Control::Finish(s)) => finish = Some(s),
                    None => {}
                }
                results.push(json!({"type":"tool_result","tool_use_id": id, "content": content, "is_error": r.is_error}));
                if is_edit {
                    let ms = self.control.step_delay_ms.load(Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
            }
            if let Some(s) = finish {
                self.emit(AgentEvent::Finished(s));
                return Ok(());
            }
            messages.push(json!({"role": "user", "content": results}));
        }
        anyhow::bail!("агент зробив максимальну кількість кроків ({}) і не завершив роботу", self.cfg.max_turns)
    }

    /// Опис сцен швидкою моделлю: середній кадр кожної сцени -> короткий опис.
    async fn describe_scenes(&mut self) -> Result<()> {
        let jobs: Vec<(String, PathBuf, Vec<(usize, Time, Time)>)> = {
            let ed = self.editor.lock().unwrap();
            ed.project
                .media
                .iter()
                .filter(|m| m.has_video && m.analysis.scenes.iter().any(|s| s.description.is_none()))
                .map(|m| {
                    let scenes = m.analysis.scenes.iter().enumerate().filter(|(_, s)| s.description.is_none()).take(40).map(|(i, s)| (i, s.start, s.end)).collect();
                    (m.id.clone(), PathBuf::from(&m.path), scenes)
                })
                .collect()
        };
        for (asset, path, scenes) in jobs {
            self.checkpoint().await?;
            let p2 = path.clone();
            let sc2 = scenes.clone();
            let frames = tokio::task::spawn_blocking(move || {
                sc2.iter().map(|(_, s, e)| er_media::frames::grab_jpeg(&p2, Time((s.0 + e.0) / 2), 384)).collect::<Vec<_>>()
            })
            .await?;
            let mut content = vec![json!({"type":"text","text": "Опиши кожну сцену відео одним коротким реченням українською: хто/що в кадрі, дія, план (загальний/середній/крупний), помітні дефекти (розмито, темно, трясе). Відповідай ТІЛЬКИ JSON-масивом рядків у тому ж порядку, без пояснень."})];
            use base64::Engine;
            for ((i, s, e), f) in scenes.iter().zip(frames) {
                content.push(json!({"type":"text","text": format!("Сцена {} ({:.1}–{:.1} с):", i + 1, s.secs(), e.secs())}));
                if let Ok(jpeg) = f {
                    content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data": base64::engine::general_purpose::STANDARD.encode(jpeg)}}));
                }
            }
            let req = MessageRequest {
                model: FAST_MODEL.into(),
                system: "Ти описуєш кадри відео для монтажера. Пиши стисло.".into(),
                messages: vec![json!({"role":"user","content": content})],
                tools: vec![],
                max_tokens: 8000,
                effort: "low".into(),
            };
            let resp = self.client.stream(&req, |_| {}).await?;
            self.account(&resp.usage, FAST_MODEL)?;
            let text: String = resp.content.iter().filter_map(|b| b["text"].as_str()).collect();
            let descs = parse_string_array(&text);
            let mut ed = self.editor.lock().unwrap();
            if let Some(m) = ed.project.asset(&asset) {
                let mut analysis = m.analysis.clone();
                for ((i, _, _), d) in scenes.iter().zip(descs) {
                    if let Some(s) = analysis.scenes.get_mut(*i) {
                        s.description = Some(d);
                    }
                }
                let _ = ed.apply(Command::SetAnalysis { asset: asset.clone(), analysis }, EditOrigin::Agent { run: self.run });
            }
        }
        Ok(())
    }
}

fn parse_string_array(text: &str) -> Vec<String> {
    let (Some(a), Some(b)) = (text.find('['), text.rfind(']')) else { return vec![] };
    serde_json::from_str::<Vec<String>>(&text[a..=b]).unwrap_or_default()
}

/// Людський опис виклику для картки підтвердження.
pub fn describe_call(name: &str, input: &Value) -> String {
    let compact = input.to_string();
    let short: String = compact.chars().take(160).collect();
    format!("{name} {short}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_descriptions() {
        assert_eq!(parse_string_array("Ось:\n[\"Людина говорить\", \"Пейзаж\"]"), vec!["Людина говорить", "Пейзаж"]);
        assert!(parse_string_array("нічого").is_empty());
    }
}
