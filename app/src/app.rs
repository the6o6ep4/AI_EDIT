//! Головне вікно: стан програми, логіка, розкладка. Панелі — у `panels`, вікна — у `windows`.

mod color_ui;
mod compose_ui;
mod tools_ui;
mod transcript_ui;
mod mixer;
mod panels;
mod windows;

use crate::audio::AudioPlayer;
use crate::media_cache::MediaCache;
use crate::preview::Preview;
use crate::secrets;
use crate::theme;
use crate::timeline::{self, TimelineState};
use eframe::egui;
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
    pub preview_audio: bool,
    pub transition_secs: f32,
    pub show_scopes: bool,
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
            preview_audio: true,
            transition_secs: 0.5,
            show_scopes: false,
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
    /// Точний аналіз тремтіння завершено для кліпа.
    StabDone(String, Result<StabAnalysis, String>),
    /// Інструмент з меню «Інструменти» завершився.
    ToolDone { name: String, input: serde_json::Value, ok: bool, summary: String, text: String },
    /// Розпізнавання мови для файлу завершено (успішно чи ні).
    Transcribed(String),
    /// Трекінг об'єкта для кліпа завершено.
    FollowDone(String, Result<(Vec<Key>, Vec<Key>, f32), String>),
}

/// Що бере піпетка з прев'ю.
#[derive(Clone, Copy, PartialEq)]
enum PickTarget {
    Qualifier,
    Chroma,
    /// Точка об'єкта, за яким має рухатись кліп.
    Track,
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

#[derive(Clone, Copy, PartialEq)]
enum LeftTab {
    Media,
    Text,
    Effects,
    Transitions,
}

#[derive(Clone, Copy, PartialEq)]
enum RightTab {
    Agent,
    Props,
    Transcript,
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
    /// Висота кадру експорту (720/1080/1440/2160), ширина — за пропорціями проєкту.
    export_height: u32,
    export_fps: u32,
    export_result: Option<Result<String, String>>,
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
    left_tab: LeftTab,
    right_tab: RightTab,
    cache: MediaCache,
    audio: AudioPlayer,
    /// Ревізія проєкту, з якою запущено звук (перезапуск після змін).
    audio_rev: u64,
    /// Перейменування доріжки: (id, нова назва).
    rename_track: Option<(String, String)>,
    scopes: crate::scopes::Scopes,
    /// Піпетка: id кліпа і що саме вибираємо кольором з прев'ю.
    color_pick: Option<(String, PickTarget)>,
    /// Кліпи, для яких зараз іде аналіз стабілізації.
    stab_running: std::collections::HashSet<String>,
    show_mixer: bool,
    egui_ctx: egui::Context,
    /// Інструмент, що зараз працює (текст для індикатора).
    tool_busy: Option<String>,
    report: Option<tools_ui::Report>,
    /// Виділення у транскрипті: (файл, перше слово, останнє слово).
    tr_sel: Option<(String, usize, usize)>,
    /// Файли, для яких зараз іде розпізнавання мови.
    transcribing: std::collections::HashSet<String>,
    /// Кліпи, для яких зараз іде трекінг.
    follow_running: std::collections::HashSet<String>,
    /// Delete натиснуто у вкладці транскрипту.
    tr_del_req: bool,
    meter_disp: [f32; 2],
}

impl EditRoomApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let prefs: Prefs = cc.storage.and_then(|s| eframe::get_value(s, "prefs")).unwrap_or_default();
        theme::setup(&cc.egui_ctx);
        let (jobs_tx, jobs_rx) = channel();
        // Аргумент командного рядка: файл проєкту *.erproj.
        let arg_path = std::env::args().nth(1).map(PathBuf::from).filter(|p| p.extension().map(|e| e == "erproj").unwrap_or(false));
        let project = arg_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| Project::from_json(&s).ok()).unwrap_or_else(|| Project::new("Новий проєкт"));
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
            export_height: 1080,
            export_fps: 0,
            export_result: None,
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
            left_tab: LeftTab::Media,
            right_tab: RightTab::Agent,
            cache: MediaCache::new(),
            audio: AudioPlayer::new(),
            audio_rev: 0,
            scopes: crate::scopes::Scopes::new(),
            color_pick: None,
            stab_running: Default::default(),
            show_mixer: false,
            egui_ctx: cc.egui_ctx.clone(),
            tool_busy: None,
            report: None,
            tr_sel: None,
            transcribing: Default::default(),
            follow_running: Default::default(),
            tr_del_req: false,
            meter_disp: [0.0; 2],
            rename_track: None,
        }
    }

    fn toast(&mut self, msg: impl Into<String>, error: bool) {
        self.toast = Some((msg.into(), Instant::now(), error));
    }

    fn apply(&mut self, cmd: Command) -> bool {
        let r = self.editor.lock().unwrap().apply(cmd, EditOrigin::User);
        match r {
            Ok(changed) => {
                self.timeline.flash(&changed);
                true
            }
            Err(e) => {
                self.toast(e.to_string(), true);
                false
            }
        }
    }

    /// Зміна з повзунка: поспіль — один крок undo.
    fn apply_live(&mut self, cmd: Command, key: &str) {
        let r = self.editor.lock().unwrap().apply_merged(cmd, EditOrigin::User, Some(key));
        if let Err(e) = r {
            self.toast(e.to_string(), true);
        }
    }

    fn undo(&mut self) {
        let l = self.editor.lock().unwrap().undo();
        if let Some(l) = l {
            self.toast(format!("Скасовано: {l}"), false);
        }
    }

    fn redo(&mut self) {
        let l = self.editor.lock().unwrap().redo();
        if let Some(l) = l {
            self.toast(format!("Повторено: {l}"), false);
        }
    }

    fn new_project(&mut self) {
        *self.editor.lock().unwrap() = Editor::new(Project::new("Новий проєкт"));
        self.project_path = None;
        self.selected = None;
        self.playhead = Time::ZERO;
        self.stop_playback();
    }

    /// Додати файл на таймлайн: у момент `at` або в кінець доріжки.
    fn add_asset(&mut self, asset: &str, track: Option<String>, at: Option<Time>) {
        let (track, dur) = {
            let p = &self.editor.lock().unwrap().project;
            let Some(a) = p.asset(asset) else { return };
            let kind = if a.has_video { TrackKind::Video } else { TrackKind::Audio };
            (track.or_else(|| p.tracks.iter().find(|t| t.kind == kind).map(|t| t.id.clone())), a.duration)
        };
        let Some(track) = track else {
            return self.toast("Немає відповідної доріжки", true);
        };
        let r = self.editor.lock().unwrap().apply(Command::AddClip { track: track.clone(), asset: asset.into(), source_in: Time::ZERO, source_out: dur, start: at }, EditOrigin::User);
        match r {
            Ok(ids) => {
                self.timeline.flash(&ids);
                self.selected = ids.first().cloned();
            }
            // Місце зайняте: кладемо в кінець доріжки.
            Err(EditError::Overlap { .. }) if at.is_some() => self.add_asset(asset, Some(track), None),
            Err(e) => self.toast(e.to_string(), true),
        }
    }

    /// Текст у позиції плейхеда: на першу текстову доріжку, де є місце, або на нову.
    fn add_text(&mut self, text: &str, style: TextStyle, secs: f64) {
        let dur = Time::from_secs(secs);
        let at = self.playhead;
        let tracks: Vec<String> = self.editor.lock().unwrap().project.tracks.iter().filter(|t| t.kind == TrackKind::Text).map(|t| t.id.clone()).collect();
        for t in tracks {
            let r = self.editor.lock().unwrap().apply(Command::AddText { track: t, start: at, duration: dur, text: text.into(), style: Some(style.clone()) }, EditOrigin::User);
            if let Ok(ids) = r {
                return self.select_new(ids);
            }
        }
        let r = self.editor.lock().unwrap().apply(Command::AddTrack { kind: TrackKind::Text, name: None, index: None }, EditOrigin::User);
        if let Some(t) = r.ok().and_then(|ids| ids.first().cloned()) {
            let r = self.editor.lock().unwrap().apply(Command::AddText { track: t, start: at, duration: dur, text: text.into(), style: Some(style) }, EditOrigin::User);
            match r {
                Ok(ids) => self.select_new(ids),
                Err(e) => self.toast(e.to_string(), true),
            }
        }
    }

    fn select_new(&mut self, ids: Vec<String>) {
        self.timeline.flash(&ids);
        self.selected = ids.first().cloned();
        self.right_tab = RightTab::Props;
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
        if let Some(files) = rfd::FileDialog::new().add_filter("Медіа", &["mp4", "mov", "mkv", "webm", "avi", "m4v", "mp3", "wav", "m4a", "aac", "flac", "ogg", "png", "jpg", "jpeg"]).pick_files()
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
        let Some(path) = rfd::FileDialog::new().add_filter("Проєкт", &["erproj"]).pick_file() else {
            return;
        };
        match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| Project::from_json(&s).map_err(|e| e.to_string())) {
            Ok(p) => {
                *self.editor.lock().unwrap() = Editor::new(p);
                self.project_path = Some(path);
                self.playhead = Time::ZERO;
                self.selected = None;
                self.preview.invalidate();
                self.stop_playback();
            }
            Err(e) => self.toast(format!("Не вдалося відкрити: {e}"), true),
        }
    }

    /// Експорт текстових кліпів (вибраної текстової доріжки або всіх видимих) у SRT.
    fn export_srt(&mut self) {
        let (srt, name) = {
            let p = &self.editor.lock().unwrap().project;
            let track = self.selected.as_ref().and_then(|id| p.find_clip(id)).map(|(ti, _)| &p.tracks[ti]).filter(|t| t.kind == TrackKind::Text).map(|t| t.id.clone());
            (er_core::srt::to_srt(p, track.as_deref()), p.name.clone())
        };
        if srt.trim().is_empty() {
            return self.toast("Немає текстових кліпів для субтитрів", true);
        }
        let Some(out) = rfd::FileDialog::new().add_filter("SRT", &["srt"]).set_file_name(format!("{name}.srt")).save_file() else {
            return;
        };
        match std::fs::write(&out, srt) {
            Ok(()) => self.toast(format!("Субтитри збережено: {}", out.display()), false),
            Err(e) => self.toast(format!("Не вдалося зберегти: {e}"), true),
        }
    }

    /// Імпорт SRT на нову текстову доріжку «Субтитри» одним кроком скасування.
    fn import_srt(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("SRT", &["srt"]).pick_file() else {
            return;
        };
        let items = match std::fs::read_to_string(&path) {
            Ok(s) => er_core::srt::parse_srt(&s),
            Err(e) => return self.toast(format!("Не вдалося прочитати: {e}"), true),
        };
        if items.is_empty() {
            return self.toast("У файлі немає субтитрів", true);
        }
        let merge = format!("srt-import-{}", self.editor.lock().unwrap().revision);
        let style = TextStyle { size: 46.0, y: 0.86, background: true, outline: false, ..Default::default() };
        let mut ed = self.editor.lock().unwrap();
        let r = ed.apply_merged(Command::AddTrack { kind: TrackKind::Text, name: Some("Субтитри".into()), index: None }, EditOrigin::User, Some(&merge));
        let Some(track) = r.ok().and_then(|ids| ids.first().cloned()) else {
            drop(ed);
            return self.toast("Не вдалося створити доріжку", true);
        };
        let mut n = 0;
        for cmd in er_core::srt::subtitle_commands(&track, &items, &style) {
            if ed.apply_merged(cmd, EditOrigin::User, Some(&merge)).is_ok() {
                n += 1;
            }
        }
        drop(ed);
        self.toast(format!("Імпортовано {n} субтитрів"), false);
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let Some(out) = rfd::FileDialog::new().add_filter("MP4", &["mp4"]).set_file_name("export.mp4").save_file() else {
            return;
        };
        let project = self.editor.lock().unwrap().project.clone();
        let opts = er_media::export::ExportOptions {
            codec: if self.export_codec_h265 { er_media::export::Codec::H265 } else { er_media::export::Codec::H264 },
            crf: self.export_crf,
            size: Some(export_size(&project.settings, self.export_height)),
            fps: (self.export_fps > 0).then_some((self.export_fps, 1)),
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
        self.stop_playback();
        self.right_tab = RightTab::Agent;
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
        use crate::timeline::Tool;
        use egui::{Key, Modifiers};
        for (k, t) in [(Key::V, Tool::Select), (Key::C, Tool::Razor), (Key::B, Tool::Ripple), (Key::N, Tool::Roll), (Key::Y, Tool::Slip), (Key::U, Tool::Slide), (Key::R, Tool::Stretch)] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k)) {
                self.timeline.tool = t;
            }
        }
        let (dup, home, end) = ctx.input_mut(|i| (i.consume_key(Modifiers::COMMAND, Key::D), i.consume_key(Modifiers::NONE, Key::Home), i.consume_key(Modifiers::NONE, Key::End)));
        if dup {
            self.duplicate_selected();
        }
        if home {
            self.seek(Time::ZERO);
        }
        if end {
            let d = self.editor.lock().unwrap().project.duration();
            self.seek(d);
        }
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
            // У вкладці транскрипту Delete вирізає виділені слова, а не кліп.
            if self.right_tab == RightTab::Transcript && self.tr_sel.is_some() {
                self.tr_del_req = true;
            } else {
                self.delete_selected();
            }
        }
        if redo {
            self.redo();
        } else if undo {
            self.undo();
        }
        if save {
            self.save(false);
        }
        let frame = self.frame_len();
        if left {
            self.seek((self.playhead - frame).max(Time::ZERO));
        }
        if right {
            self.seek(self.playhead + frame);
        }
    }

    fn frame_len(&self) -> Time {
        let s = &self.editor.lock().unwrap().project.settings;
        Time::from_secs(s.fps_den as f64 / s.fps_num as f64)
    }

    fn duplicate_selected(&mut self) {
        if let Some(id) = self.selected.clone() {
            let r = self.editor.lock().unwrap().apply(Command::DuplicateClip { clip: id }, EditOrigin::User);
            match r {
                Ok(ids) => {
                    self.timeline.flash(&ids);
                    self.selected = ids.first().cloned();
                }
                Err(e) => self.toast(e.to_string(), true),
            }
        }
    }

    fn delete_selected(&mut self) {
        if let Some(id) = self.selected.take() {
            self.apply(Command::DeleteClips { clips: vec![id], ripple: true });
        }
    }

    fn seek(&mut self, t: Time) {
        self.playhead = t;
        if self.playing.is_some() {
            self.start_playback();
        }
    }

    /// (Пере)запуск відтворення з плейхеда: відео і звук стартують разом із першим кадром.
    fn start_playback(&mut self) {
        let (rev, p) = {
            let ed = self.editor.lock().unwrap();
            (ed.revision, ed.project.clone())
        };
        self.audio_rev = rev;
        self.preview.play(&p, self.playhead);
        if self.prefs.preview_audio {
            self.audio.play(&p, self.playhead);
        } else {
            self.audio.stop();
        }
        self.playing = Some((Instant::now(), self.playhead));
    }

    fn restart_audio(&mut self) {
        if self.playing.is_some() {
            self.start_playback();
        }
    }

    fn stop_playback(&mut self) {
        self.playing = None;
        self.preview.stop();
        self.audio.stop();
    }

    fn toggle_play(&mut self) {
        if self.playing.is_some() {
            self.stop_playback();
        } else {
            let end = self.editor.lock().unwrap().project.duration();
            if end == Time::ZERO {
                return;
            }
            if self.playhead >= end {
                self.playhead = Time::ZERO;
            }
            self.start_playback();
        }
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
            Some(clip) => {
                self.apply(Command::SplitClip { clip, at: self.playhead });
            }
            None => self.toast("Під плейхедом немає кліпа", true),
        }
    }
}

/// Розмір кадру експорту: «висота» — коротша сторона (1080p для 9:16 = 1080x1920).
fn export_size(s: &Settings, short: u32) -> (u32, u32) {
    let (w, h) = (s.width as f64, s.height as f64);
    let k = short as f64 / w.min(h);
    let even = |x: f64| ((x.round() as u32) / 2 * 2).max(2);
    (even(w * k), even(h * k))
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
        let (duration, rev) = {
            let ed = self.editor.lock().unwrap();
            (ed.project.duration(), ed.revision)
        };
        if let Some((t0, _)) = self.playing {
            if let Some(t) = self.preview.playback_time() {
                self.playhead = t;
            }
            if self.preview.clock_started() {
                self.audio.open_gate();
            }
            if self.playhead >= duration {
                self.playhead = duration;
                self.stop_playback();
            } else if rev != self.audio_rev && t0.elapsed().as_millis() > 400 {
                // Проєкт змінився під час відтворення (напр., агент) — перезапуск з поточного місця.
                self.start_playback();
            }
            ctx.request_repaint();
        }

        // Прев'ю, мініатюри, хвилі.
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
            if self.playing.is_none() {
                self.preview.scrub(&ed.project, ed.revision, self.playhead);
            }
            self.cache.update(&ctx, &ed.project);
        }
        self.preview.update_texture();
        let perr = self.preview.error.lock().unwrap().take();
        if let Some(e) = perr {
            self.toast(format!("Прев'ю: {e}"), true);
        }

        egui::Panel::top("topbar").frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::symmetric(12, 8))).show(ui, |ui| self.top_bar(ui));
        egui::Panel::left("left")
            .resizable(true)
            .default_size(300.0)
            .size_range(240.0..=480.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::same(10)))
            .show(ui, |ui| self.left_panel(ui));
        egui::Panel::right("right")
            .resizable(true)
            .default_size(370.0)
            .size_range(300.0..=560.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::same(10)))
            .show(ui, |ui| self.right_panel(ui));
        egui::Panel::bottom("timeline")
            .resizable(true)
            .default_size(300.0)
            .size_range(180.0..=640.0)
            .frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin::symmetric(0, 0)))
            .show(ui, |ui| self.timeline_panel(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG).inner_margin(egui::Margin::same(12))).show(ui, |ui| self.preview_panel(ui));

        self.settings_window(&ctx);
        self.export_window(&ctx);
        self.mixer_window(&ctx);
        self.report_window(&ctx);
        self.rename_window(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "prefs", &self.prefs);
    }
}
