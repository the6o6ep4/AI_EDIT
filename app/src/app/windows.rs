//! Вікна: налаштування, експорт; обробка фонових завдань.

use super::*;
use egui::RichText;

impl EditRoomApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_settings;
        egui::Window::new("Налаштування").open(&mut open).default_size([460.0, 520.0]).show(ctx, |ui| {
            ui.heading("Claude");
            self.claude_connect_ui(ui);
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

    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_export;
        egui::Window::new("Експорт").open(&mut open).collapsible(false).show(ctx, |ui| {
            let s = self.editor.lock().unwrap().project.settings.clone();
            ui.horizontal(|ui| {
                ui.label("Якість кадру:");
                for (h, l) in [(720, "720p"), (1080, "1080p Full HD"), (1440, "1440p 2K"), (2160, "2160p 4K")] {
                    ui.selectable_value(&mut self.export_height, h, l);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Кадрів/с:");
                ui.selectable_value(&mut self.export_fps, 0, format!("як у проєкті ({:.0})", s.fps()));
                for f in [24, 25, 30, 50, 60] {
                    ui.selectable_value(&mut self.export_fps, f, f.to_string());
                }
            });
            let (w, h) = super::export_size(&s, self.export_height);
            ui.label(RichText::new(format!("Вихід: {w}x{h}, MP4")).strong());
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
                    if crate::theme::primary_button(ui, "Експортувати MP4…").clicked() {
                        self.export_result = None;
                        self.start_export(ctx);
                    }
                }
            }
            match &self.export_result {
                Some(Ok(p)) => {
                    ui.label(RichText::new(format!("Готово: {p}")).color(crate::theme::OK));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new("Помилка експорту:").color(crate::theme::ERR));
                    egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut e.as_str()).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY));
                    });
                }
                None => {}
            }
        });
        self.show_export = open;
    }

    pub(super) fn poll_jobs(&mut self) {
        while let Ok(j) = self.jobs_rx.try_recv() {
            match j {
                Job::Info(s) if s.is_empty() => {}
                Job::Info(s) => self.toast(s, false),
                Job::Error(s) => self.toast(s, true),
                Job::ExportProgress(p) => self.export_progress = Some(p),
                Job::ExportDone(r) => {
                    self.export_progress = None;
                    match r {
                        Ok(p) => {
                            self.export_result = Some(Ok(p.display().to_string()));
                            self.toast(format!("Експортовано: {}", p.display()), false)
                        }
                        Err(e) => {
                            self.export_result = Some(Err(e.clone()));
                            self.toast("Експорт не вдався, подробиці у вікні експорту", true)
                        }
                    }
                }
                Job::StabDone(clip, r) => self.stab_done(clip, r),
                Job::Transcribed(a) => {
                    self.transcribing.remove(&a);
                }
                Job::FollowDone(clip, r) => self.follow_done(clip, r),
                Job::ToolDone { name, input, ok, summary, text } => self.tool_done(name, input, ok, summary, text),
                Job::Mcp(e) => self.handle_mcp(e),
            }
        }
    }

    /// Підключення Claude Desktop / Claude Code (MCP): Claude працює за підпискою, без API-ключа.
    pub(super) fn claude_connect_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new("Claude монтує через твою підписку: напиши завдання в Claude Desktop або Claude Code, а зміни з'являтимуться тут наживо. Ключі й окрема оплата не потрібні.")
                .small(),
        );
        let server = crate::mcp_link::mcp_server_exe();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(server.is_some(), |ui| {
                if ui.button("Підключити до Claude Desktop").clicked() {
                    if let Some(s) = &server {
                        self.agent.connect_msg = Some(match crate::mcp_link::install_claude_desktop(s) {
                            Ok(_) => ("Готово. Повністю закрий Claude Desktop (і в треї) та відкрий знову — у чаті з'явиться інструмент edit-room.".into(), false),
                            Err(e) => (format!("Не вдалося: {e}"), true),
                        });
                    }
                }
                if ui.button("Підключити до Claude Code").clicked() {
                    if let Some(s) = &server {
                        self.agent.connect_msg = Some(match crate::mcp_link::install_claude_code(s) {
                            Ok(()) => ("Готово. У новій сесії Claude Code інструменти edit-room уже доступні.".into(), false),
                            Err(e) => {
                                let cmd = crate::mcp_link::claude_code_command(s);
                                ui.ctx().copy_text(cmd.clone());
                                (format!("{e}. Команду скопійовано, виконай її в терміналі:\n{cmd}"), true)
                            }
                        });
                    }
                }
            });
        });
        if server.is_none() {
            ui.label(RichText::new("Не знайдено edit-room-mcp поруч із програмою — перевстанови Edit Room.").small().color(theme::ERR));
        }
        if let Some((m, e)) = &self.agent.connect_msg {
            ui.label(RichText::new(m).small().color(if *e { theme::ERR } else { theme::OK }));
        }
        let s = self.mcp.lock().unwrap();
        let status = match (&s.error, s.port, s.last_call) {
            (Some(e), _, _) => format!("Міст не запустився: {e}"),
            (_, Some(_), Some(t)) => format!("Claude на зв'язку (останній виклик {} с тому)", t.elapsed().as_secs()),
            (_, Some(_), None) => "Чекаю на Claude: напиши йому завдання в чаті".into(),
            _ => "Запускаю міст…".into(),
        };
        ui.label(RichText::new(status).small().weak());
    }

    pub(super) fn rename_window(&mut self, ctx: &egui::Context) {
        let Some((id, mut name)) = self.rename_track.take() else {
            return;
        };
        let mut open = true;
        let mut done = None;
        egui::Window::new("Назва доріжки").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            let r = ui.text_edit_singleline(&mut name);
            r.request_focus();
            ui.horizontal(|ui| {
                if ui.button("Зберегти").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    done = Some(true);
                }
                if ui.button("Скасувати").clicked() {
                    done = Some(false);
                }
            });
        });
        match done {
            Some(true) => {
                self.apply(Command::RenameTrack { track: id, name });
            }
            Some(false) => {}
            None if open => self.rename_track = Some((id, name)),
            None => {}
        }
    }
}
