//! Вкладка «Транскрипт»: монтаж за текстом. Слова, що є в монтажі, звичайні; вирізані —
//! бліді й закреслені. Клік — перейти до слова, Shift+клік — виділити фразу, Delete — вирізати.

use super::*;
use crate::theme::{self, icon};
use egui::{Color32, CornerRadius, RichText, Sense, Stroke};
use serde_json::json;

impl EditRoomApp {
    pub(super) fn transcript_tab(&mut self, ui: &mut egui::Ui) {
        let Some((asset, track)) = self.transcript_target() else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icon::CHAT_TEXT).size(36.0).color(theme::TEXT_FAINT));
                ui.label(RichText::new("Додай на таймлайн відео з мовою —\nтут з'явиться його текст").color(theme::TEXT_FAINT));
            });
            return;
        };
        let (name, path, words, has_audio) = {
            let p = &self.editor.lock().unwrap().project;
            let Some(m) = p.asset(&asset) else { return };
            // Пословний транскрипт, або фрази, якщо слів немає.
            let w = if m.analysis.words.is_empty() { m.analysis.transcript.clone() } else { m.analysis.words.clone() };
            (m.name.clone(), m.path.clone(), w, m.has_audio)
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(&name).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.transcribing.contains(&asset);
                if busy {
                    ui.spinner();
                } else if has_audio && ui.small_button(format!("{} Розпізнати", icon::MICROPHONE)).on_hover_text("Розпізнати мову заново (whisper), зі словами окремо").clicked() {
                    self.transcribe_asset(&asset, &path);
                }
            });
        });
        if words.is_empty() {
            ui.add_space(8.0);
            let msg = if self.prefs.whisper().is_some() {
                "Транскрипту ще немає. Натисни «Розпізнати»."
            } else {
                "Транскрипту немає: вкажи whisper.cpp і модель у Налаштуваннях, потім натисни «Розпізнати»."
            };
            ui.label(RichText::new(msg).color(theme::TEXT_DIM));
            return;
        }
        ui.label(RichText::new("Клік — перейти. Shift+клік — виділити. Delete — вирізати з монтажу.").small().color(theme::TEXT_FAINT));
        ui.add_space(4.0);

        // Що з джерела є в монтажі, і яке слово звучить під плейхедом.
        let (tl_pos, now_src): (Vec<Option<Time>>, Option<Time>) = {
            let p = &self.editor.lock().unwrap().project;
            let pos = words.iter().map(|w| er_core::textedit::source_point_to_timeline(p, &track, &asset, w.start + (w.end - w.start).scale(0.5))).collect();
            (pos, er_core::textedit::timeline_to_source(p, &track, &asset, self.playhead))
        };
        if self.tr_sel.as_ref().is_some_and(|s| s.0 != asset || s.2 >= words.len()) {
            self.tr_sel = None;
        }
        let sel = self.tr_sel.as_ref().map(|s| (s.1.min(s.2), s.1.max(s.2)));
        let mut click: Option<(usize, bool)> = None;
        let mut del = false;
        egui::ScrollArea::vertical().id_salt("transcript").max_height(ui.available_height() - 40.0).auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 4.0);
                for (i, w) in words.iter().enumerate() {
                    let used = tl_pos[i].is_some();
                    let now = now_src.is_some_and(|t| t >= w.start && t < w.end);
                    let in_sel = sel.is_some_and(|(a, b)| i >= a && i <= b);
                    let mut txt = RichText::new(format!("{} ", w.text.trim()));
                    txt = if !used {
                        txt.color(theme::TEXT_FAINT).strikethrough()
                    } else if now {
                        txt.color(theme::ACCENT)
                    } else {
                        txt.color(theme::TEXT)
                    };
                    let galley_resp = ui.add(egui::Label::new(txt).sense(Sense::click()));
                    if in_sel {
                        ui.painter().rect_filled(galley_resp.rect.expand(1.0), CornerRadius::same(3), theme::ACCENT.gamma_multiply(0.28));
                    }
                    if galley_resp.hovered() {
                        ui.painter().rect_stroke(galley_resp.rect.expand(1.0), CornerRadius::same(3), Stroke::new(1.0, Color32::from_white_alpha(60)), egui::StrokeKind::Outside);
                    }
                    let r = galley_resp.on_hover_text(format!("{:.2}–{:.2} с джерела", w.start.secs(), w.end.secs()));
                    if r.clicked() {
                        // Не тримаємо фокус на слові, інакше гарячі клавіші (Delete, пробіл) не працюють.
                        r.surrender_focus();
                        click = Some((i, ui.input(|i| i.modifiers.shift)));
                    }
                }
            });
        });
        if let Some((i, shift)) = click {
            match (&mut self.tr_sel, shift) {
                (Some(s), true) => s.2 = i,
                _ => self.tr_sel = Some((asset.clone(), i, i)),
            }
            if !shift {
                if let Some(t) = tl_pos[i] {
                    // На початок слова (а не на середину).
                    let p = &self.editor.lock().unwrap().project;
                    let t0 = er_core::textedit::source_point_to_timeline(p, &track, &asset, words[i].start).unwrap_or(t);
                    self.playhead = t0;
                }
                self.preview.invalidate();
            }
        }
        let sel = self.tr_sel.as_ref().map(|s| (s.1.min(s.2), s.1.max(s.2)));
        ui.separator();
        ui.horizontal(|ui| {
            let n = sel.map(|(a, b)| b - a + 1).unwrap_or(0);
            if ui.add_enabled(n > 0, egui::Button::new(format!("{}  Вирізати ({n})", icon::SCISSORS))).on_hover_text("Delete").clicked() {
                del = true;
            }
            if ui.small_button("Паразити").on_hover_text("Прибрати «е-е», «ммм»").clicked() {
                self.run_tool("remove_filler_words", json!({"asset_id": asset}), "Шукаю вагання…");
            }
            if ui.small_button("Дублі").on_hover_text("Знайти повторні дублі").clicked() {
                self.run_tool("find_retakes", json!({"asset_id": asset}), "Шукаю повторні дублі…");
            }
        });
        if std::mem::take(&mut self.tr_del_req) && sel.is_some() {
            del = true;
        }
        if let (true, Some((a, b))) = (del, sel) {
            let (s, e) = (words[a].start.secs(), words[b].end.secs());
            self.tr_sel = None;
            self.run_tool("remove_source_ranges", json!({"asset_id": asset, "track_id": track, "ranges": [{"start": s, "end": e}]}), "Вирізаю…");
        }
    }

    /// Файл для транскрипту: з вибраного кліпа або перший відеокліп.
    fn transcript_target(&self) -> Option<(String, String)> {
        self.tool_target_pub()
    }

    pub(super) fn transcribe_asset(&mut self, asset: &str, path: &str) {
        let Some(cfg) = self.prefs.whisper() else {
            return self.toast("Вкажи whisper.cpp і модель у Налаштуваннях", true);
        };
        self.transcribing.insert(asset.to_string());
        let (editor, tx, ctx) = (self.editor.clone(), self.jobs_tx.clone(), self.egui_ctx.clone());
        let (asset, path) = (asset.to_string(), PathBuf::from(path));
        std::thread::spawn(move || {
            let r = er_media::analyze::transcribe(&path, &cfg);
            let msg = match r {
                Ok((phrases, words)) => {
                    let mut ed = editor.lock().unwrap();
                    let cur = ed.project.asset(&asset).map(|m| m.analysis.clone());
                    if let Some(mut a) = cur {
                        let n = words.len();
                        a.transcript = phrases;
                        a.words = words;
                        let _ = ed.apply(Command::SetAnalysis { asset: asset.clone(), analysis: a }, EditOrigin::User);
                        Job::Info(format!("Розпізнано {n} слів"))
                    } else {
                        Job::Info(String::new())
                    }
                }
                Err(e) => Job::Error(format!("Розпізнавання не вдалося: {e:#}")),
            };
            let _ = tx.send(Job::Transcribed(asset));
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }
}
