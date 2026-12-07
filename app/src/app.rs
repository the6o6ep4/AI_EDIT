//! Головне вікно: меню, медіатека, інспектор, прев'ю, таймлайн, панель агента.

use crate::preview::Preview;
use crate::secrets;
use crate::timeline::{self, TimelineState};
use eframe::egui::{self, Color32, RichText};
use er_agent::{AgentConfig, AgentEvent, AgentHandle, ClaudeClient, RunMode, UserReply};
use er_core::*;
use er_media::analyze::WhisperConfig;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const MODELS: &[(&str, &str)] = &[
    ("claude-opus-5-5", "Opus 5.5 — рекомендовано"),
    ("claude-sonnet-5-5", "Sonnet 5.5 — дешевше, швидше"),
    ("claude-fable-5-2", "Fable 5.2 — найсильніша, дорожча"),
    ("claude-haiku-5-5", "Haiku 5.5 — найдешевша"),
];
const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub model: String,
    pub effort: String,
    pub mode: u8,
    pub budget_usd: f64,
    pub step_delay_ms: u64,
    pub describe_scenes: bool,
    pub follow_agent: bool,
    pub whisper_bin: String,
    pub whisper_model: String,
    pub whisper_lang: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            model: er_agent::DEFAULT_MODEL.into(),
            effort: "high".into(),
            mode: 1,
            budget_usd: 2.0,
            step_delay_ms: 350,
            describe_scenes: true,
            follow_agent: true,
            whisper_bin: String::new(),
            whisper_model: String::new(),
            whisper_lang: "auto".into(),
        }
    }
}

impl Prefs {
    fn run_mode(&self) -> RunMode {
        match self.mode {
            0 => RunMode::Auto,
            2 => RunMode::StepByStep,
            _ => RunMode::ApprovePlan,
        }
    }

    fn whisper(&self) -> Option<WhisperConfig> {
        if !self.whisper_bin.trim().is_empty() && !self.whisper_model.trim().is_empty() {
            Some(WhisperConfig { bin: self.whisper_bin.trim().into(), model: self.whisper_model.trim().into(), language: self.whisper_lang.clone() })
        } else {
            WhisperConfig::from_env()
        }
    }
}

enum Job {
    Info(String),
    Error(String),
    ExportProgress(f32),
    ExportDone(Result<PathBuf, String>),
    KeyChecked(Result<(), String>),
}

#[derive(Clone, Copy, PartialEq)]
enum FeedKind {
    Status,
    Thinking,
    Text,
    Tool,
    Plan,
    Error,
    Done,
}

struct FeedItem {
    kind: FeedKind,
    text: String,
    ok: Option<bool>,
    id: Option<String>,
}

enum Awaiting {
    Plan,
    Step(String),
    Ask(String),
}

#[derive(Default)]
struct AgentUi {
    handle: Option<AgentHandle>,
    task: String,
    feed: Vec<FeedItem>,
    awaiting: Option<Awaiting>,
    feedback: String,
    cost: f64,
    tokens: (u64, u64),
    running: bool,
    paused: bool,
    /// Запуск завершився і чекає рішення "прийняти / відкотити".
    review: Option<u32>,
}

pub struct EditRoomApp {
    editor: Arc<Mutex<Editor>>,
    rt: tokio::runtime::Runtime,
    prefs: Prefs,
    api_key: Option<String>,
    key_input: String,
    key_status: String,
    show_settings: bool,
    show_export: bool,
    export_progress: Option<f32>,
    export_codec_h265: bool,
    export_crf: u8,
    preview: Preview,
    preview_aspect: f32,
    timeline: TimelineState,
    tl_width: f32,
    playhead: Time,
    playing: Option<(Instant, Time)>,
    selected: Option<String>,
    project_path: Option<PathBuf>,
    jobs_tx: Sender<Job>,
    jobs_rx: Receiver<Job>,
    toast: Option<(String, Instant, bool)>,
    agent: AgentUi,
    seen_rev: u64,
    insp_text: (String, String),
}

impl EditRoomApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let prefs: Prefs = cc.storage.and_then(|s| eframe::get_value(s, "prefs")).unwrap_or_default();
        setup_style(&cc.egui_ctx);
        let (jobs_tx, jobs_rx) = channel();
        // Аргумент командного рядка: файл проєкту *.erproj.
        let arg_path = std::env::args().nth(1).map(PathBuf::from).filter(|p| p.extension().map(|e| e == "erproj").unwrap_or(false));
        let project = arg_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| Project::from_json(&s).ok())
            .unwrap_or_else(|| Project::new("Новий проєкт"));
        let aspect = project.settings.width as f32 / project.settings.height as f32;
        let api_key = secrets::load_key();
        EditRoomApp {
            editor: Arc::new(Mutex::new(Editor::new(project))),
            rt: tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio"),
            prefs,
            key_status: api_key.as_ref().map(|k| format!("Ключ збережено: {}", secrets::mask(k))).unwrap_or_else(|| "Ключ не задано".into()),
            api_key,
            key_input: String::new(),
            show_settings: false,
            show_export: false,
            export_progress: None,
            export_codec_h265: false,
            export_crf: 20,
            preview: Preview::new(cc.egui_ctx.clone(), aspect),
            preview_aspect: aspect,
            timeline: TimelineState::default(),
            tl_width: 800.0,
            playhead: Time::ZERO,
            playing: None,
            selected: None,
            project_path: arg_path,
            jobs_tx,
            jobs_rx,
            toast: None,
            agent: AgentUi::default(),
            seen_rev: u64::MAX,
            insp_text: (String::new(), String::new()),
        }
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), Instant::now(), error));
    }

    fn apply(&mut self, cmd: Command) {
        let r = self.editor.lock().unwrap().apply(cmd, EditOrigin::User);
        match r {
            Ok(changed) => self.timeline.flash(&changed),
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    // ------------------------------------------------------------------ файли

    fn import_files(&mut self, files: Vec<PathBuf>, ctx: &egui::Context) {
        for path in files {
            let editor = self.editor.clone();
            let tx = self.jobs_tx.clone();
            let ctx = ctx.clone();
            let whisper = self.prefs.whisper();
            std::thread::spawn(move || {
                let asset = match er_media::probe::probe(&path) {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = tx.send(Job::Error(format!("Не вдалося імпортувати {}: {e:#}", path.display())));
                        ctx.request_repaint();
                        return;
                    }
                };
                let (dur, v, a, name) = (asset.duration, asset.has_video, asset.has_audio, asset.name.clone());
                let id = match editor.lock().unwrap().apply(Command::ImportMedia { asset }, EditOrigin::User) {
                    Ok(ids) => ids[0].clone(),
                    Err(e) => {
                        let _ = tx.send(Job::Error(e.to_string()));
                        return;
                    }
                };
                let _ = tx.send(Job::Info(format!("Імпортовано «{name}», аналізую…")));
                ctx.request_repaint();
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
    }

    fn pick_import(&mut self, ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter("Медіа", &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "png", "jpg", "jpeg"])
            .pick_files()
        {
            self.import_files(files, ctx);
        }
    }

    fn save(&mut self, as_new: bool) {
        let path = match (&self.project_path, as_new) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new().add_filter("Проєкт", &["erproj"]).set_file_name("project.erproj").save_file(),
        };
        let Some(path) = path else { return };
        let json = self.editor.lock().unwrap().project.to_json();
        match json.map_err(|e| e.to_string()).and_then(|j| std::fs::write(&path, j).map_err(|e| e.to_string())) {
            Ok(()) => {
                self.editor.lock().unwrap().dirty = false;
                self.toast(format!("Збережено {}", path.display()), false);
                self.project_path = Some(path);
            }
            Err(e) => self.toast(format!("Не вдалося зберегти: {e}"), true),
        }
    }

    fn open(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Проєкт", &["erproj"]).pick_file() else { return };
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| Project::from_json(&s).map_err(|e| e.to_string())) {
            Ok(p) => {
                *self.editor.lock().unwrap() = Editor::new(p);
                self.project_path = Some(path);
                self.playhead = Time::ZERO;
                self.selected = None;
                self.preview.invalidate();
            }
            Err(e) => self.toast(format!("Не вдалося відкрити: {e}"), true),
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(out) = rfd::FileDialog::new().add_filter("MP4", &["mp4"]).set_file_name("export.mp4").save_file() else { return };
        let project = self.editor.lock().unwrap().project.clone();
        let opts = er_media::export::ExportOptions {
            codec: if self.export_codec_h265 { er_media::export::Codec::H265 } else { er_media::export::Codec::H264 },
            crf: self.export_crf,
            ..Default::default()
        };
        let tx = self.jobs_tx.clone();
        let ctx = ctx.clone();
        self.export_progress = Some(0.0);
        std::thread::spawn(move || {
            let res = er_media::export::plan(&project, &out, &opts).and_then(|plan| {
                er_media::export::run(&plan, |p| {
                    let _ = tx.send(Job::ExportProgress(p));
                    ctx.request_repaint();
                })
            });
            let _ = tx.send(Job::ExportDone(res.map(|_| out).map_err(|e| format!("{e:#}"))));
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------------ агент

    fn start_agent(&mut self) {
        let Some(key) = self.api_key.clone() else {
            self.show_settings = true;
            return;
        };
        let client = match ClaudeClient::new(key) {
            Ok(c) => c,
            Err(e) => return self.toast(e.to_string(), true),
        };
        self.playing = None;
        let cfg = AgentConfig {
            model: self.prefs.model.clone(),
            effort: self.prefs.effort.clone(),
            mode: self.prefs.run_mode(),
            step_delay_ms: self.prefs.step_delay_ms,
            describe_scenes: self.prefs.describe_scenes,
            budget_usd: self.prefs.budget_usd,
            ..Default::default()
        };
        let handle = er_agent::spawn(self.rt.handle(), client, self.editor.clone(), self.agent.task.clone(), cfg);
        self.agent.feed.clear();
        self.agent.feed.push(FeedItem { kind: FeedKind::Status, text: format!("Запуск #{}: {}", handle.run, self.agent.task.trim()), ok: None, id: None });
        self.agent.handle = Some(handle);
        self.agent.running = true;
        self.agent.paused = false;
        self.agent.review = None;
        self.agent.awaiting = None;
        self.agent.cost = 0.0;
    }

    fn reply(&mut self, r: UserReply) {
        if let Some(h) = &self.agent.handle {
            let _ = h.replies.send(r);
        }
        self.agent.awaiting = None;
        self.agent.feedback.clear();
    }

    fn push_delta(&mut self, kind: FeedKind, t: String) {
        match self.agent.feed.last_mut() {
            Some(last) if last.kind == kind => last.text.push_str(&t),
            _ => self.agent.feed.push(FeedItem { kind, text: t, ok: None, id: None }),
        }
    }

    fn poll_agent(&mut self) {
        let mut events = vec![];
        if let Some(h) = &mut self.agent.handle {
            while let Ok(e) = h.events.try_recv() {
                events.push(e);
            }
        }
        for e in events {
            match e {
                AgentEvent::Status(s) => {
                    if let Some(last) = self.agent.feed.last_mut().filter(|l| l.kind == FeedKind::Status) {
                        last.text = s;
                    } else {
                        self.agent.feed.push(FeedItem { kind: FeedKind::Status, text: s, ok: None, id: None });
                    }
                }
                AgentEvent::Thinking(t) => self.push_delta(FeedKind::Thinking, t),
                AgentEvent::Text(t) => self.push_delta(FeedKind::Text, t),
                AgentEvent::ToolStarted { id, name, .. } => {
                    self.agent.feed.retain(|f| f.kind != FeedKind::Status);
                    self.agent.feed.push(FeedItem { kind: FeedKind::Tool, text: format!("{name}…"), ok: None, id: Some(id) })
                }
                AgentEvent::ToolFinished { id, ok, summary, changed } => {
                    if let Some(item) = self.agent.feed.iter_mut().rev().find(|f| f.id.as_deref() == Some(&id)) {
                        item.text = summary;
                        item.ok = Some(ok);
                    }
                    if !changed.is_empty() {
                        self.timeline.flash(&changed);
                        if self.prefs.follow_agent {
                            let p = &self.editor.lock().unwrap().project;
                            if let Some(c) = changed.iter().find_map(|id| p.clip(id)) {
                                self.playhead = c.start;
                                self.timeline.reveal(c.start, self.tl_width);
                            }
                        }
                    }
                }
                AgentEvent::Plan(steps) => {
                    let text = steps.iter().enumerate().map(|(i, s)| format!("{}. {s}", i + 1)).collect::<Vec<_>>().join("\n");
                    self.agent.feed.push(FeedItem { kind: FeedKind::Plan, text, ok: None, id: None });
                    if self.prefs.run_mode() != RunMode::Auto {
                        self.agent.awaiting = Some(Awaiting::Plan);
                    }
                }
                AgentEvent::AwaitApproval { description, .. } => self.agent.awaiting = Some(Awaiting::Step(description)),
                AgentEvent::AskUser(q) => self.agent.awaiting = Some(Awaiting::Ask(q)),
                AgentEvent::Usage { usage, cost_usd } => {
                    self.agent.cost = cost_usd;
                    self.agent.tokens = (usage.input_tokens + usage.cache_read_input_tokens + usage.cache_creation_input_tokens, usage.output_tokens);
                }
                AgentEvent::Finished(s) => {
                    self.agent.feed.retain(|f| f.kind != FeedKind::Status);
                    self.agent.feed.push(FeedItem { kind: FeedKind::Done, text: s, ok: Some(true), id: None });
                    self.end_run();
                }
                AgentEvent::Error(e) => {
                    self.agent.feed.retain(|f| f.kind != FeedKind::Status);
                    self.agent.feed.push(FeedItem { kind: FeedKind::Error, text: e, ok: Some(false), id: None });
                    self.end_run();
                }
                AgentEvent::Stopped => {
                    self.agent.feed.push(FeedItem { kind: FeedKind::Error, text: "Зупинено".into(), ok: Some(false), id: None });
                    self.end_run();
                }
            }
        }
    }

    fn end_run(&mut self) {
        self.agent.running = false;
        self.agent.awaiting = None;
        let ed = self.editor.lock().unwrap();
        self.agent.review = ed.active_run().filter(|r| ed.run_steps(*r) > 0);
        drop(ed);
        if self.agent.review.is_none() {
            self.editor.lock().unwrap().accept_agent_run();
        }
    }

    // ------------------------------------------------------------------ UI

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::{Key, Modifiers};
        let (space, split, del, undo, redo, save, left, right) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::S),
                i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
            )
        });
        if space {
            self.toggle_play();
        }
        if split {
            self.split_at_playhead();
        }
        if del {
            if let Some(id) = self.selected.take() {
                self.apply(Command::DeleteClips { clips: vec![id], ripple: true });
            }
        }
        if redo {
            self.editor.lock().unwrap().redo();
        } else if undo {
            self.editor.lock().unwrap().undo();
        }
        if save {
            self.save(false);
        }
        let frame = {
            let s = &self.editor.lock().unwrap().project.settings;
            Time::from_secs(s.fps_den as f64 / s.fps_num as f64)
        };
        if left {
            self.playhead = (self.playhead - frame).max(Time::ZERO);
        }
        if right {
            self.playhead = self.playhead + frame;
        }
    }

    fn toggle_play(&mut self) {
        self.playing = match self.playing {
            Some(_) => None,
            None => {
                let end = self.editor.lock().unwrap().project.duration();
                if self.playhead >= end {
                    self.playhead = Time::ZERO;
                }
                Some((Instant::now(), self.playhead))
            }
        };
    }

    fn split_at_playhead(&mut self) {
        let target = {
            let p = &self.editor.lock().unwrap().project;
            let at = self.playhead;
            self.selected
                .as_ref()
                .and_then(|id| p.clip(id).filter(|c| c.start < at && c.end() > at).map(|c| c.id.clone()))
                .or_else(|| p.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.start < at && c.end() > at).map(|c| c.id.clone()))
        };
        match target {
            Some(clip) => self.apply(Command::SplitClip { clip, at: self.playhead }),
            None => self.toast("Під плейхедом немає кліпа", true),
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Файл", |ui| {
                if ui.button("Новий проєкт").clicked() {
                    *self.editor.lock().unwrap() = Editor::new(Project::new("Новий проєкт"));
                    self.project_path = None;
                    self.selected = None;
                    self.playhead = Time::ZERO;
                    ui.close();
                }
                if ui.button("Відкрити…").clicked() {
                    self.open();
                    ui.close();
                }
                if ui.button("Зберегти   Ctrl+S").clicked() {
                    self.save(false);
                    ui.close();
                }
                if ui.button("Зберегти як…").clicked() {
                    self.save(true);
                    ui.close();
                }
                ui.separator();
                if ui.button("Імпорт медіа…").clicked() {
                    self.pick_import(&ctx);
                    ui.close();
                }
                if ui.button("Експорт відео…").clicked() {
                    self.show_export = true;
                    ui.close();
                }
            });
            ui.menu_button("Правка", |ui| {
                let (ul, rl) = {
                    let ed = self.editor.lock().unwrap();
                    (ed.undo_label().map(String::from), ed.redo_label().map(String::from))
                };
                if ui.add_enabled(ul.is_some(), egui::Button::new(format!("Скасувати {}", ul.unwrap_or_default()))).clicked() {
                    self.editor.lock().unwrap().undo();
                }
                if ui.add_enabled(rl.is_some(), egui::Button::new(format!("Повторити {}", rl.unwrap_or_default()))).clicked() {
                    self.editor.lock().unwrap().redo();
                }
                ui.separator();
                if ui.button("Розрізати під плейхедом   S").clicked() {
                    self.split_at_playhead();
                    ui.close();
                }
                ui.menu_button("Формат кадру", |ui| {
                    for (label, w, h) in [("16:9 (YouTube)", 1920, 1080), ("9:16 (Reels, TikTok, Shorts)", 1080, 1920), ("1:1", 1080, 1080), ("4:5", 1080, 1350)] {
                        if ui.button(label).clicked() {
                            let mut s = self.editor.lock().unwrap().project.settings.clone();
                            s.width = w;
                            s.height = h;
                            self.apply(Command::SetSettings { settings: s });
                            ui.close();
                        }
                    }
                });
            });
            if ui.button("Налаштування").clicked() {
                self.show_settings = true;
            }
            ui.separator();
            let play_label = if self.playing.is_some() { "Пауза" } else { "Відтворити" };
            if ui.button(play_label).on_hover_text("Пробіл").clicked() {
                self.toggle_play();
            }
            let dur = self.editor.lock().unwrap().project.duration();
            ui.monospace(format!("{} / {}", self.playhead, dur));
            if let Some((msg, at, err)) = &self.toast {
                if at.elapsed().as_secs_f32() < 5.0 {
                    ui.separator();
                    ui.label(RichText::new(msg).color(if *err { Color32::from_rgb(255, 120, 120) } else { Color32::from_rgb(140, 220, 160) }));
                    ctx.request_repaint_after(std::time::Duration::from_millis(500));
                }
            }
        });
    }

    fn media_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Медіа");
            if ui.button("+ Імпорт").clicked() {
                let ctx = ui.ctx().clone();
                self.pick_import(&ctx);
            }
        });
        ui.label(RichText::new("або перетягни файли у вікно").small().weak());
        ui.separator();
        let media = self.editor.lock().unwrap().project.media.clone();
        let mut add: Option<(String, bool)> = None;
        egui::ScrollArea::vertical().id_salt("media").max_height(ui.available_height() * 0.45).show(ui, |ui| {
            for m in &media {
                ui.group(|ui| {
                    ui.label(RichText::new(&m.name).strong());
                    let kind = match (m.has_video, m.has_audio) {
                        (true, true) => "відео + звук",
                        (true, false) => "відео",
                        (false, true) => "аудіо",
                        _ => "?",
                    };
                    ui.label(format!("{} · {} · {}x{}", m.duration, kind, m.width, m.height));
                    let a = &m.analysis;
                    let status = if a.scenes.is_empty() && a.silences.is_empty() && a.transcript.is_empty() {
                        "аналіз…".to_string()
                    } else {
                        let described = a.scenes.iter().filter(|s| s.description.is_some()).count();
                        format!("сцен {} (описано {described}), пауз {}, мова: {} сегм.", a.scenes.len(), a.silences.len(), a.transcript.len())
                    };
                    ui.label(RichText::new(status).small().weak());
                    if ui.small_button("На таймлайн").clicked() {
                        add = Some((m.id.clone(), m.has_video));
                    }
                });
            }
            if media.is_empty() {
                ui.label(RichText::new("Поки порожньо").weak());
            }
        });
        if let Some((asset, video)) = add {
            let (track, dur) = {
                let p = &self.editor.lock().unwrap().project;
                let kind = if video { TrackKind::Video } else { TrackKind::Audio };
                (p.tracks.iter().find(|t| t.kind == kind).map(|t| t.id.clone()), p.asset(&asset).map(|a| a.duration))
            };
            if let (Some(track), Some(dur)) = (track, dur) {
                self.apply(Command::AddClip { track, asset, source_in: Time::ZERO, source_out: dur, start: None });
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Інспектор");
        ui.separator();
        let Some(id) = self.selected.clone() else {
            ui.label(RichText::new("Вибери кліп на таймлайні").weak());
            return;
        };
        let Some(c) = self.editor.lock().unwrap().project.clip(&id).cloned() else {
            self.selected = None;
            return;
        };
        let by = match c.origin {
            EditOrigin::User => "ти".to_string(),
            EditOrigin::Agent { run } => format!("агент (запуск #{run})"),
        };
        ui.label(format!("{} · {}–{} ({})", c.id, c.start, c.end(), c.duration));
        ui.label(RichText::new(format!("Остання зміна: {by}")).small().weak());
        let mut cmds = vec![];
        if let ClipKind::Media { source_in, .. } = &c.kind {
            ui.label(format!("Джерело: {}–{}", source_in, *source_in + c.source_len()));
            ui.horizontal(|ui| {
                ui.label("Швидкість:");
                for s in [0.5, 1.0, 1.5, 2.0, 3.0] {
                    if ui.selectable_label((c.speed - s).abs() < 1e-6, format!("{s}x")).clicked() {
                        cmds.push(Command::SetSpeed { clip: id.clone(), speed: s });
                    }
                }
            });
            let mut vol = c.volume;
            let r = ui.add(egui::Slider::new(&mut vol, 0.0..=2.0).text("Гучність"));
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                cmds.push(Command::SetVolume { clip: id.clone(), volume: vol });
            }
            let mut op = c.opacity;
            let r = ui.add(egui::Slider::new(&mut op, 0.0..=1.0).text("Непрозорість"));
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                cmds.push(Command::SetOpacity { clip: id.clone(), opacity: op });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Перехід:");
                let cur = c.transition_in.map(|t| t.kind);
                if ui.selectable_label(cur.is_none(), "немає").clicked() {
                    cmds.push(Command::SetTransition { clip: id.clone(), transition: None });
                }
                for (k, l) in [(TransitionKind::FadeBlack, "з чорного"), (TransitionKind::Dissolve, "розчинення"), (TransitionKind::Zoom, "наближення")] {
                    if ui.selectable_label(cur == Some(k), l).clicked() {
                        cmds.push(Command::SetTransition { clip: id.clone(), transition: Some(Transition { kind: k, duration: Time::from_secs(0.5).min(c.duration) }) });
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Ефекти:");
                if ui.small_button("Яскравіше").clicked() {
                    cmds.push(Command::AddEffect { clip: id.clone(), effect: Effect::Color { exposure: 0.3, contrast: 0.1, saturation: 0.1, temperature: 0.0 } });
                }
                if ui.small_button("Тепліше").clicked() {
                    cmds.push(Command::AddEffect { clip: id.clone(), effect: Effect::Color { exposure: 0.0, contrast: 0.0, saturation: 0.0, temperature: 0.4 } });
                }
                if ui.small_button("Ч/Б").clicked() {
                    cmds.push(Command::AddEffect { clip: id.clone(), effect: Effect::BlackAndWhite });
                }
                if ui.small_button("Віньєтка").clicked() {
                    cmds.push(Command::AddEffect { clip: id.clone(), effect: Effect::Vignette { amount: 0.5 } });
                }
                if !c.effects.is_empty() && ui.small_button("Прибрати всі").clicked() {
                    cmds.push(Command::ClearEffects { clip: id.clone() });
                }
            });
        }
        if let ClipKind::Text { text, .. } = &c.kind {
            if self.insp_text.0 != id {
                self.insp_text = (id.clone(), text.clone());
            }
            ui.add(egui::TextEdit::multiline(&mut self.insp_text.1).desired_rows(2));
            if self.insp_text.1 != *text && ui.button("Застосувати текст").clicked() {
                cmds.push(Command::EditText { clip: id.clone(), text: Some(self.insp_text.1.clone()), style: None });
            }
        }
        ui.horizontal(|ui| {
            let mut locked = c.locked;
            if ui.checkbox(&mut locked, "Заблокувати від агента").changed() {
                cmds.push(Command::SetClipLocked { clip: id.clone(), locked });
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Розрізати").on_hover_text("S").clicked() {
                cmds.push(Command::SplitClip { clip: id.clone(), at: self.playhead });
            }
            if ui.button("Видалити").on_hover_text("Delete").clicked() {
                cmds.push(Command::DeleteClips { clips: vec![id.clone()], ripple: true });
                self.selected = None;
            }
        });
        for cmd in cmds {
            self.apply(cmd);
        }
    }

    fn agent_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Агент");
            if self.agent.running {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("${:.3}", self.agent.cost)).monospace());
            });
        });
        if self.api_key.is_none() {
            ui.label("Щоб агент працював, додай API-ключ Anthropic.");
            if ui.button("Додати ключ…").clicked() {
                self.show_settings = true;
            }
            ui.separator();
        }

        if !self.agent.running {
            ui.add(egui::TextEdit::multiline(&mut self.agent.task).hint_text("Що змонтувати? Напр.: «Зроби 30-секундний ролик для Reels з найкращих моментів, прибери паузи, додай субтитри»").desired_rows(4).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                ui.label("Режим:");
                ui.selectable_value(&mut self.prefs.mode, 0, "сам").on_hover_text("Агент працює від початку до кінця без зупинок");
                ui.selectable_value(&mut self.prefs.mode, 1, "з планом").on_hover_text("Спершу показує план і чекає твого OK");
                ui.selectable_value(&mut self.prefs.mode, 2, "покроково").on_hover_text("Кожна зміна чекає підтвердження");
            });
            let can = self.api_key.is_some() && !self.agent.task.trim().is_empty() && self.agent.review.is_none();
            if ui.add_enabled(can, egui::Button::new(RichText::new("Запустити агента").strong())).clicked() {
                self.start_agent();
            }
        } else if let Some(h) = &self.agent.handle {
            let ctl = h.control.clone();
            ui.horizontal(|ui| {
                if ui.button(if self.agent.paused { "Продовжити" } else { "Пауза" }).clicked() {
                    self.agent.paused = !self.agent.paused;
                    ctl.paused.store(self.agent.paused, Ordering::Relaxed);
                }
                if ui.button("Стоп").clicked() {
                    ctl.stop.store(true, Ordering::Relaxed);
                }
            });
            let mut d = ctl.step_delay_ms.load(Ordering::Relaxed);
            if ui.add(egui::Slider::new(&mut d, 0..=2000).text("мс між кроками")).changed() {
                ctl.step_delay_ms.store(d, Ordering::Relaxed);
                self.prefs.step_delay_ms = d;
            }
            if self.agent.paused {
                ui.label(RichText::new("Пауза: можеш правити таймлайн, агент побачить зміни.").small());
            }
        }
        ui.checkbox(&mut self.prefs.follow_agent, "Стежити за змінами агента");

        // Картки, що чекають рішення.
        let mut reply = None;
        match &self.agent.awaiting {
            Some(Awaiting::Plan) => {
                ui.group(|ui| {
                    ui.label(RichText::new("Погодити план?").strong());
                    ui.add(egui::TextEdit::singleline(&mut self.agent.feedback).hint_text("Що змінити (необов'язково)"));
                    ui.horizontal(|ui| {
                        if ui.button("Погоджую").clicked() {
                            reply = Some(if self.agent.feedback.trim().is_empty() { UserReply::Approve } else { UserReply::Answer(self.agent.feedback.clone()) });
                        }
                        if ui.button("Переробити").clicked() {
                            reply = Some(UserReply::Reject(Some(self.agent.feedback.clone()).filter(|s| !s.trim().is_empty())));
                        }
                    });
                });
            }
            Some(Awaiting::Step(desc)) => {
                ui.group(|ui| {
                    ui.label(RichText::new("Наступний крок:").strong());
                    ui.label(RichText::new(desc).monospace().small());
                    ui.horizontal(|ui| {
                        if ui.button("Прийняти").clicked() {
                            reply = Some(UserReply::Approve);
                        }
                        if ui.button("Відхилити").clicked() {
                            reply = Some(UserReply::Reject(None));
                        }
                    });
                });
            }
            Some(Awaiting::Ask(q)) => {
                ui.group(|ui| {
                    ui.label(RichText::new(format!("Питання: {q}")).strong());
                    ui.text_edit_singleline(&mut self.agent.feedback);
                    if ui.button("Відповісти").clicked() {
                        reply = Some(UserReply::Answer(self.agent.feedback.clone()));
                    }
                });
            }
            None => {}
        }
        if let Some(r) = reply {
            self.reply(r);
        }

        if let Some(run) = self.agent.review {
            ui.group(|ui| {
                let steps = self.editor.lock().unwrap().run_steps(run);
                ui.label(RichText::new(format!("Агент зробив {steps} змін. Залишити?")).strong());
                ui.horizontal(|ui| {
                    if ui.button("Прийняти все").clicked() {
                        self.editor.lock().unwrap().accept_agent_run();
                        self.agent.review = None;
                    }
                    if ui.button("Відкотити все").clicked() {
                        self.editor.lock().unwrap().revert_agent_run();
                        self.agent.review = None;
                    }
                });
                ui.label(RichText::new("Після цього можна правити вручну; Ctrl+Z скасовує по кроку.").small().weak());
            });
        }

        ui.separator();
        egui::ScrollArea::vertical().id_salt("feed").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            for f in &self.agent.feed {
                match f.kind {
                    FeedKind::Status => {
                        ui.label(RichText::new(&f.text).italics().weak());
                    }
                    FeedKind::Thinking => {
                        egui::CollapsingHeader::new(RichText::new("Міркування").weak()).id_salt(f as *const _ as usize).show(ui, |ui| {
                            ui.label(RichText::new(&f.text).small().weak());
                        });
                    }
                    FeedKind::Text => {
                        ui.label(&f.text);
                    }
                    FeedKind::Tool => {
                        let (icon, col) = match f.ok {
                            None => ("…", Color32::GRAY),
                            Some(true) => ("+", Color32::from_rgb(140, 220, 160)),
                            Some(false) => ("x", Color32::from_rgb(255, 130, 130)),
                        };
                        ui.label(RichText::new(format!("{icon} {}", f.text)).color(col));
                    }
                    FeedKind::Plan => {
                        ui.group(|ui| {
                            ui.label(RichText::new("План").strong());
                            ui.label(&f.text);
                        });
                    }
                    FeedKind::Error => {
                        ui.label(RichText::new(&f.text).color(Color32::from_rgb(255, 130, 130)));
                    }
                    FeedKind::Done => {
                        ui.group(|ui| {
                            ui.label(RichText::new("Готово").strong().color(Color32::from_rgb(140, 220, 160)));
                            ui.label(&f.text);
                        });
                    }
                }
            }
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        egui::Window::new("Налаштування").open(&mut open).default_size([460.0, 520.0]).show(ctx, |ui| {
            ui.heading("API-ключ Anthropic");
            ui.label(&self.key_status);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.key_input).password(true).hint_text("sk-ant-…").desired_width(260.0));
                if ui.button("Зберегти").clicked() && !self.key_input.trim().is_empty() {
                    let key = self.key_input.trim().to_string();
                    self.key_status = match secrets::save_key(&key) {
                        Ok(()) => format!("Збережено в системному сховищі: {}", secrets::mask(&key)),
                        Err(e) => format!("Системне сховище недоступне ({e}). Ключ діє до закриття програми."),
                    };
                    self.api_key = Some(key.clone());
                    self.key_input.clear();
                    let tx = self.jobs_tx.clone();
                    let ctx = ctx.clone();
                    self.rt.spawn(async move {
                        let r = match ClaudeClient::new(key) {
                            Ok(c) => c.verify_key().await.map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        };
                        let _ = tx.send(Job::KeyChecked(r));
                        ctx.request_repaint();
                    });
                }
                if self.api_key.is_some() && ui.button("Видалити").clicked() {
                    secrets::delete_key();
                    self.api_key = None;
                    self.key_status = "Ключ видалено".into();
                }
            });
            ui.label(RichText::new("Ключ зберігається лише в системному сховищі паролів і ніколи не пишеться у файл проєкту чи логи.").small().weak());
            ui.separator();
            ui.heading("Агент");
            egui::ComboBox::from_label("Модель").selected_text(MODELS.iter().find(|m| m.0 == self.prefs.model).map(|m| m.1).unwrap_or(&self.prefs.model)).show_ui(ui, |ui| {
                for (id, label) in MODELS {
                    ui.selectable_value(&mut self.prefs.model, id.to_string(), *label);
                }
            });
            egui::ComboBox::from_label("Глибина міркувань (effort)").selected_text(&self.prefs.effort).show_ui(ui, |ui| {
                for e in EFFORTS {
                    ui.selectable_value(&mut self.prefs.effort, e.to_string(), *e);
                }
            });
            ui.add(egui::DragValue::new(&mut self.prefs.budget_usd).range(0.1..=50.0).speed(0.1).prefix("Ліміт на запуск: $"));
            ui.checkbox(&mut self.prefs.describe_scenes, "Описувати сцени швидкою моделлю (Haiku 5.5) перед монтажем");
            ui.separator();
            ui.heading("Розпізнавання мови (whisper.cpp)");
            ui.label(RichText::new("Потрібне для субтитрів і нарізки по фразах. Вкажи шлях до whisper-cli і моделі ggml.").small());
            ui.horizontal(|ui| {
                ui.label("whisper-cli:");
                ui.text_edit_singleline(&mut self.prefs.whisper_bin);
            });
            ui.horizontal(|ui| {
                ui.label("Модель:");
                ui.text_edit_singleline(&mut self.prefs.whisper_model);
            });
            ui.horizontal(|ui| {
                ui.label("Мова:");
                ui.add(egui::TextEdit::singleline(&mut self.prefs.whisper_lang).desired_width(60.0));
            });
        });
        self.show_settings = open;
    }

    fn export_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_export;
        egui::Window::new("Експорт").open(&mut open).collapsible(false).show(ctx, |ui| {
            let s = self.editor.lock().unwrap().project.settings.clone();
            ui.label(format!("Формат: {}x{}, {:.2} fps", s.width, s.height, s.fps()));
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.export_codec_h265, false, "H.264 (сумісний)");
                ui.selectable_value(&mut self.export_codec_h265, true, "H.265 (менший файл)");
            });
            ui.add(egui::Slider::new(&mut self.export_crf, 14..=32).text("Якість (CRF, менше = краще)"));
            match self.export_progress {
                Some(p) => {
                    ui.add(egui::ProgressBar::new(p).show_percentage());
                }
                None => {
                    if ui.button("Експортувати MP4…").clicked() {
                        self.start_export(ctx);
                    }
                }
            }
        });
        self.show_export = open;
    }

    fn poll_jobs(&mut self) {
        while let Ok(j) = self.jobs_rx.try_recv() {
            match j {
                Job::Info(s) => self.toast(s, false),
                Job::Error(s) => self.toast(s, true),
                Job::ExportProgress(p) => self.export_progress = Some(p),
                Job::ExportDone(r) => {
                    self.export_progress = None;
                    match r {
                        Ok(p) => self.toast(format!("Експортовано: {}", p.display()), false),
                        Err(e) => self.toast(format!("Експорт не вдався: {e}"), true),
                    }
                }
                Job::KeyChecked(r) => match r {
                    Ok(()) => self.key_status = format!("{}: ключ працює", self.key_status),
                    Err(e) => self.key_status = format!("Ключ не пройшов перевірку: {e}"),
                },
            }
        }
    }
}

impl eframe::App for EditRoomApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_jobs();
        self.poll_agent();
        self.shortcuts(&ctx);

        // Перетягування файлів у вікно.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() {
            self.import_files(dropped, &ctx);
        }

        // Відтворення.
        let duration = self.editor.lock().unwrap().project.duration();
        if let Some((t0, from)) = self.playing {
            self.playhead = from + Time::from_secs(t0.elapsed().as_secs_f64());
            if self.playhead >= duration {
                self.playhead = duration;
                self.playing = None;
            }
            ctx.request_repaint();
        }

        // Прев'ю: оновлюємо при зміні проєкту/плейхеда.
        {
            let ed = self.editor.lock().unwrap();
            let aspect = ed.project.settings.width as f32 / ed.project.settings.height as f32;
            if (aspect - self.preview_aspect).abs() > 1e-3 {
                self.preview_aspect = aspect;
                self.preview = Preview::new(ctx.clone(), aspect);
            }
            if ed.revision != self.seen_rev {
                self.seen_rev = ed.revision;
                self.preview.invalidate();
            }
            self.preview.request(&ed.project, self.playhead, self.playing.is_some());
        }
        self.preview.update_texture(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
        egui::Panel::left("left").resizable(true).default_size(280.0).show(ui, |ui| {
            self.media_panel(ui);
            ui.separator();
            egui::ScrollArea::vertical().id_salt("insp").show(ui, |ui| self.inspector(ui));
        });
        egui::Panel::right("agent").resizable(true).default_size(380.0).show(ui, |ui| self.agent_panel(ui));
        egui::Panel::bottom("timeline").resizable(true).default_size(260.0).show(ui, |ui| {
            let ed = self.editor.lock().unwrap();
            let project = ed.project.clone();
            drop(ed);
            let actions = self.timeline.ui(ui, &project, self.playhead, self.selected.as_deref(), &mut self.tl_width);
            for a in actions {
                match a {
                    timeline::Action::Seek(t) => {
                        self.playhead = t;
                        if self.playing.is_some() {
                            self.playing = Some((Instant::now(), t));
                        }
                    }
                    timeline::Action::Select(s) => self.selected = s,
                    timeline::Action::Move { clip, track, start } => self.apply(Command::MoveClip { clip, track, start }),
                    timeline::Action::Trim { clip, start, end } => self.apply(Command::TrimClip { clip, start, end }),
                    timeline::Action::ToggleMute(t) => {
                        let mut ed = self.editor.lock().unwrap();
                        if let Some(tr) = ed.project.track_mut(&t) {
                            tr.muted = !tr.muted;
                        }
                        ed.revision += 1;
                    }
                    timeline::Action::ToggleHide(t) => {
                        let mut ed = self.editor.lock().unwrap();
                        if let Some(tr) = ed.project.track_mut(&t) {
                            tr.hidden = !tr.hidden;
                        }
                        ed.revision += 1;
                    }
                }
            }
        });
        egui::CentralPanel::default_margins().show(ui, |ui| {
            let avail = ui.available_size();
            if let Some(tex) = &self.preview.texture {
                let size = tex.resolution_vec2();
                let scale = (avail.x / size.x).min(avail.y / size.y);
                let resp = ui.centered_and_justified(|ui| ui.add(egui::Image::new((tex.id(), size * scale)))).inner;
                // Текстові кліпи поверх кадру (наближено до експорту).
                let img = egui::Rect::from_center_size(resp.rect.center(), size * scale);
                let ed = self.editor.lock().unwrap();
                let ph = ed.project.settings.height as f32;
                for tr in ed.project.tracks.iter().filter(|t| t.kind == TrackKind::Text && !t.hidden) {
                    for c in tr.clips.iter().filter(|c| c.start <= self.playhead && c.end() > self.playhead) {
                        if let ClipKind::Text { text, style } = &c.kind {
                            let font = egui::FontId::proportional((style.size * img.height() / ph).max(6.0));
                            let pos = egui::pos2(img.center().x, img.top() + img.height() * style.y);
                            let col = Color32::from_rgba_unmultiplied(style.color[0], style.color[1], style.color[2], style.color[3]);
                            let painter = ui.painter_at(img);
                            let galley = painter.layout_no_wrap(text.clone(), font.clone(), col);
                            let r = egui::Align2::CENTER_CENTER.anchor_size(pos, galley.size());
                            if style.background {
                                painter.rect_filled(r.expand(6.0), egui::CornerRadius::same(4), Color32::from_black_alpha(140));
                            }
                            if style.outline {
                                for d in [egui::vec2(-1.5, 0.0), egui::vec2(1.5, 0.0), egui::vec2(0.0, -1.5), egui::vec2(0.0, 1.5)] {
                                    painter.text(pos + d, egui::Align2::CENTER_CENTER, text, font.clone(), Color32::BLACK);
                                }
                            }
                            painter.galley(r.min, galley, col);
                        }
                    }
                }
            } else {
                ui.centered_and_justified(|ui| ui.label(RichText::new("Імпортуй відео, щоб почати").weak()));
            }
        });

        self.settings_window(&ctx);
        self.export_window(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "prefs", &self.prefs);
    }
}

fn setup_style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
}
