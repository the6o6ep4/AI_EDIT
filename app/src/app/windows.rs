//! Вікна: налаштування, експорт; обробка фонових завдань.

use super::*;
use egui::RichText;

impl EditRoomApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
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

    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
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

    pub(super) fn poll_jobs(&mut self) {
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
