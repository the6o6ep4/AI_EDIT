//! Меню «Інструменти»: ті самі інструменти, що й в агента (паузи, паразити, дублі, рефрейм,
//! перевірка монтажу, технічні дані), запущені вручну. Кожна дія — один крок скасування.

use super::*;
use crate::theme::{self, icon};
use egui::RichText;
use serde_json::{json, Value};

/// Звіт інструмента у вікні, з необов'язковою дією (напр. «Вирізати всі дублі»).
pub(super) struct Report {
    pub title: String,
    pub lines: Vec<String>,
    pub action: Option<(String, Value, String)>,
}

impl EditRoomApp {
    /// Файл і доріжка для інструментів: з вибраного кліпа або перший відеокліп.
    pub(super) fn tool_target_pub(&self) -> Option<(String, String)> {
        self.tool_target()
    }

    fn tool_target(&self) -> Option<(String, String)> {
        let p = &self.editor.lock().unwrap().project;
        let from = |c: &Clip, ti: usize| match &c.kind {
            ClipKind::Media { asset, .. } => Some((asset.clone(), p.tracks[ti].id.clone())),
            _ => None,
        };
        if let Some((ti, c)) = self.selected.as_ref().and_then(|id| p.find_clip(id)).map(|(ti, ci)| (ti, &p.tracks[ti].clips[ci])) {
            if let Some(r) = from(c, ti) {
                return Some(r);
            }
        }
        // Без виділення — основна (нижня) відеодоріжка: верхні зазвичай накладки.
        p.tracks.iter().enumerate().rev().filter(|(_, t)| t.kind == TrackKind::Video).find_map(|(ti, t)| t.clips.iter().find_map(|c| from(c, ti)))
    }

    pub(super) fn tools_menu(&mut self, ui: &mut egui::Ui) {
        let target = self.tool_target();
        let busy = self.tool_busy.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            let has = target.is_some();
            let (asset, track) = target.clone().unwrap_or_default();
            if ui.add_enabled(has, egui::Button::new(format!("{}  Прибрати паузи", icon::WAVEFORM))).on_hover_text("За аналізом тиші, синхронно на всіх доріжках").clicked() {
                self.run_tool("remove_silences", json!({"track_id": track}), "Прибираю паузи…");
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new(format!("{}  Прибрати «е-е», «ммм»", icon::CHAT_CIRCLE_DOTS))).on_hover_text("Потрібен транскрипт (whisper)").clicked() {
                self.run_tool("remove_filler_words", json!({"asset_id": asset}), "Шукаю вагання…");
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new("      …і «ну», «типу», «коротше»")).clicked() {
                self.run_tool("remove_filler_words", json!({"asset_id": asset, "extended": true}), "Шукаю слова-паразити…");
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new(format!("{}  Знайти повторні дублі", icon::REPEAT))).clicked() {
                self.run_tool("find_retakes", json!({"asset_id": asset}), "Шукаю повторні дублі…");
                ui.close();
            }
            ui.separator();
            ui.menu_button(format!("{}  Рефрейм з пошуком об'єкта", icon::CROP), |ui| {
                for a in ["9:16", "1:1", "4:5", "16:9"] {
                    if ui.button(a).clicked() {
                        self.run_tool("reframe", json!({"aspect": a}), "Шукаю об'єкт у кліпах…");
                        ui.close();
                    }
                }
            });
            ui.separator();
            if ui.button(format!("{}  Перевірити монтаж", icon::CHECK_CIRCLE)).on_hover_text("Дірки, накладання, чорні й застиглі кадри, тиша, гучність").clicked() {
                self.run_tool("check_timeline", json!({"render": true}), "Рендерю й перевіряю…");
                ui.close();
            }
            if ui.add_enabled(has, egui::Button::new(format!("{}  Технічні дані файлу", icon::INFO))).clicked() {
                self.run_tool("probe_media", json!({"asset_id": asset, "loudness": true}), "Читаю файл…");
                ui.close();
            }
        });
    }

    pub(super) fn run_tool(&mut self, name: &str, input: Value, busy: &str) {
        self.tool_busy = Some(busy.to_string());
        let ctx = er_agent::tools::ToolCtx { editor: self.editor.clone(), origin: EditOrigin::User, merge: Some(format!("tool-{name}-{}", self.editor.lock().unwrap().revision)) };
        let tx = self.jobs_tx.clone();
        let name = name.to_string();
        let repaint = self.egui_ctx.clone();
        self.rt.spawn(async move {
            let r = er_agent::tools::execute(&name, &input, &ctx).await;
            let text = r.content.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
            let _ = tx.send(Job::ToolDone { name, input, ok: !r.is_error, summary: r.summary, text });
            repaint.request_repaint();
        });
    }

    pub(super) fn tool_done(&mut self, name: String, input: Value, ok: bool, summary: String, text: String) {
        self.tool_busy = None;
        self.preview.invalidate();
        if !ok {
            return self.toast(text, true);
        }
        match name.as_str() {
            "check_timeline" => self.report = Some(check_report(&text)),
            "probe_media" => {
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                self.report = Some(Report { title: summary, lines: probe_lines(&v), action: None });
            }
            "find_retakes" => {
                // Рядки «вирізати 10.00-12.50 …» → діапазони для remove_source_ranges.
                let ranges: Vec<Value> = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("вирізати "))
                    .filter_map(|l| {
                        let (a, b) = l.split_whitespace().next()?.split_once('-')?;
                        Some(json!({"start": a.parse::<f64>().ok()?, "end": b.parse::<f64>().ok()?}))
                    })
                    .collect();
                let lines: Vec<String> = text.lines().skip(1).map(String::from).collect();
                let action = (!ranges.is_empty()).then(|| ("remove_source_ranges".to_string(), json!({"asset_id": input["asset_id"], "ranges": ranges}), format!("Вирізати всі ({})", ranges.len())));
                self.report = Some(Report { title: summary, lines: if lines.is_empty() { vec![text] } else { lines }, action });
            }
            _ => self.toast(summary, false),
        }
    }

    pub(super) fn report_window(&mut self, ctx: &egui::Context) {
        if let Some(b) = &self.tool_busy {
            egui::Area::new(egui::Id::unique("tool-busy")).anchor(egui::Align2::CENTER_TOP, [0.0, 60.0]).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(b);
                    });
                });
            });
        }
        let Some(r) = &self.report else { return };
        let mut open = true;
        let mut run = None;
        egui::Window::new(&r.title).open(&mut open).collapsible(false).default_width(460.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                for l in &r.lines {
                    let (g, rest, col) = if let Some(x) = l.strip_prefix('✓') {
                        (icon::CHECK_CIRCLE, x, theme::OK)
                    } else if let Some(x) = l.strip_prefix('⚠') {
                        (icon::WARNING, x, theme::WARN)
                    } else {
                        ("", l.as_str(), theme::TEXT)
                    };
                    ui.horizontal_wrapped(|ui| {
                        if !g.is_empty() {
                            ui.label(RichText::new(g).color(col));
                        }
                        ui.label(RichText::new(rest.trim()).color(col));
                    });
                }
            });
            if let Some((tool, input, label)) = &r.action {
                ui.add_space(6.0);
                if ui.button(label).clicked() {
                    run = Some((tool.clone(), input.clone()));
                }
            }
        });
        if let Some((tool, input)) = run {
            self.report = None;
            self.run_tool(&tool, input, "Вирізаю…");
        } else if !open {
            self.report = None;
        }
    }
}

impl EditRoomApp {
    /// Зберегти монтаж у FCPXML / XML / EDL і показати, що не перенеслося.
    pub(super) fn export_interchange(&mut self, f: er_core::interchange::Interchange) {
        let (ex, name) = {
            let p = &self.editor.lock().unwrap().project;
            (er_core::interchange::export(p, f), p.name.clone())
        };
        let Some(out) = rfd::FileDialog::new().add_filter(f.ext().to_uppercase(), &[f.ext()]).set_file_name(format!("{name}.{}", f.ext())).save_file() else {
            return;
        };
        if let Err(e) = std::fs::write(&out, &ex.text) {
            return self.toast(format!("Не вдалося зберегти: {e}"), true);
        }
        let mut lines = vec![format!("✓ збережено: {}", out.display())];
        lines.extend(ex.warnings.iter().map(|w| format!("⚠ {w}")));
        self.report = Some(Report { title: f.label().to_string(), lines, action: None });
    }
}

fn check_report(text: &str) -> Report {
    let v: Value = serde_json::from_str(text).unwrap_or_default();
    let mut lines = vec![];
    for i in v["issues"].as_array().into_iter().flatten() {
        lines.push(format!("⚠ {}", i.as_str().unwrap_or("")));
    }
    let span = |a: &Value| a.as_array().map(|p| format!("{:.1}–{:.1} с", p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0))).unwrap_or_default();
    let r = &v["render"];
    for (k, name) in [("black", "чорний кадр"), ("frozen", "застиглий кадр"), ("silence", "тиша")] {
        for s in r[k].as_array().into_iter().flatten() {
            lines.push(format!("⚠ {name}: {}", span(s)));
        }
    }
    if let Some(l) = r["loudness"].as_object() {
        let i = l["integrated"].as_f64().unwrap_or(0.0);
        let tp = l["true_peak"].as_f64().unwrap_or(0.0);
        let mark = if (-16.5..=-12.5).contains(&i) && tp <= -0.9 { '✓' } else { '⚠' };
        lines.push(format!("{mark} гучність {i:.1} LUFS, пік {tp:.1} dBTP (для соцмереж ціль −14 LUFS, пік не вище −1)"));
    }
    if let Some(e) = v["render_error"].as_str() {
        lines.push(format!("⚠ рендер не вдався: {e}"));
    }
    if !lines.iter().any(|l| l.starts_with('⚠')) {
        lines.insert(0, "✓ проблем не знайдено".into());
    }
    lines.insert(0, format!("Тривалість {:.1} с", v["duration_sec"].as_f64().unwrap_or(0.0)));
    Report { title: "Перевірка монтажу".into(), lines, action: None }
}

fn probe_lines(v: &Value) -> Vec<String> {
    let mut out = vec![];
    let s = |x: &Value| match x {
        Value::Null => "—".to_string(),
        Value::String(s) => s.clone(),
        o => o.to_string(),
    };
    out.push(format!("Контейнер {}, {} с, {} МБ, {} кбіт/с", s(&v["container"]), s(&v["duration_sec"]), s(&v["size_mb"]), s(&v["bitrate_kbps"])));
    for x in v["video"].as_array().into_iter().flatten() {
        out.push(format!("Відео: {} {}x{}, {} кадр/с, {}, {} біт", s(&x["codec"]), s(&x["width"]), s(&x["height"]), s(&x["fps"]), s(&x["pix_fmt"]), s(&x["bit_depth"])));
        if x["variable_frame_rate"] == true {
            out.push(format!("⚠ змінна частота кадрів (середня {})", s(&x["avg_fps"])));
        }
        if x["hdr"] == true {
            out.push(format!("⚠ HDR ({}) — кольори можуть відрізнятись", s(&x["color_transfer"])));
        }
        if x["rotation"].as_f64().unwrap_or(0.0) != 0.0 {
            out.push(format!("Поворот {}°", s(&x["rotation"])));
        }
        if x["interlaced"] == true {
            out.push("⚠ черезрядкове відео".into());
        }
    }
    for x in v["audio"].as_array().into_iter().flatten() {
        out.push(format!("Звук: {} {} Гц, {} канал(и)", s(&x["codec"]), s(&x["sample_rate"]), s(&x["channels"])));
    }
    if let Some(l) = v["loudness"].as_object() {
        out.push(format!("Гучність {:.1} LUFS, діапазон {:.1} LU, пік {:.1} dBTP", l["integrated"].as_f64().unwrap_or(0.0), l["lra"].as_f64().unwrap_or(0.0), l["true_peak"].as_f64().unwrap_or(0.0)));
    }
    out
}
