//! Інспектор композитингу: хромакей, стабілізація, режим накладання доріжки.

use super::panels::slider_row;
use super::*;
use crate::theme::{self, icon};
use egui::{Color32, RichText};

impl EditRoomApp {
    pub(super) fn compose_section(&mut self, ui: &mut egui::Ui, c: &Clip, cmds: &mut Vec<Command>, live: &mut Vec<(Command, String)>) {
        let id = c.id.clone();
        // ---------------------------------------------------------- хромакей
        let mut on = c.chroma.is_some();
        ui.horizontal(|ui| {
            if ui.checkbox(&mut on, RichText::new("Хромакей").strong()).on_hover_text("Прибрати зелений або синій фон").changed() {
                cmds.push(Command::SetChromaKey { clip: id.clone(), key: on.then(ChromaKey::default) });
            }
        });
        if let Some(k) = c.chroma {
            let mut k2 = k;
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Колір фону").color(theme::TEXT_DIM)));
                let mut col = Color32::from_rgb(k.color[0], k.color[1], k.color[2]);
                if ui.color_edit_button_srgba(&mut col).changed() {
                    k2.color = [col.r(), col.g(), col.b()];
                    changed = true;
                }
                let picking = self.color_pick.as_ref() == Some(&(id.clone(), PickTarget::Chroma));
                if theme::toggle_icon(ui, picking, icon::EYEDROPPER, "Піпетка: клікни по фону в прев'ю").clicked() {
                    self.color_pick = if picking { None } else { Some((id.clone(), PickTarget::Chroma)) };
                }
                if ui.small_button("Зелений").clicked() {
                    cmds.push(Command::SetChromaKey { clip: id.clone(), key: Some(ChromaKey { color: [0, 177, 64], ..k }) });
                }
                if ui.small_button("Синій").clicked() {
                    cmds.push(Command::SetChromaKey { clip: id.clone(), key: Some(ChromaKey { color: [0, 71, 187], ..k }) });
                }
            });
            changed |= slider_row(ui, "Схожість", &mut k2.similarity, 0.01..=0.6, "").on_hover_text("Більше — прибирає ширший діапазон відтінків фону").changed();
            changed |= slider_row(ui, "М'якість", &mut k2.blend, 0.0..=0.5, "").on_hover_text("Плавність краю").changed();
            changed |= ui.checkbox(&mut k2.despill, "Прибрати відсвіт фону на краях").changed();
            if changed {
                live.push((Command::SetChromaKey { clip: id.clone(), key: Some(k2) }, format!("chroma:{id}")));
            }
        }
        ui.add_space(6.0);
        // ------------------------------------------------- вирізання фону
        let mut on = c.bg_remove.is_some();
        if ui.checkbox(&mut on, RichText::new("Вирізати фон").strong()).on_hover_text("Для камери на штативі: усе, що не рухається відносно першого кадру, стає прозорим").changed() {
            cmds.push(Command::SetBgRemove { clip: id.clone(), bg: on.then(BgRemove::default) });
        }
        if let Some(b) = c.bg_remove {
            let mut b2 = b;
            let mut ch = slider_row(ui, "Схожість", &mut b2.similarity, 0.01..=0.5, "").on_hover_text("Наскільки піксель може відрізнятися від фону").changed();
            ch |= slider_row(ui, "М'якість", &mut b2.blend, 0.0..=0.5, "").changed();
            ch |= slider_row(ui, "Поріг сцени", &mut b2.threshold, 0.01..=0.5, "").on_hover_text("Якщо кадр змінився сильніше — фон береться заново").changed();
            if ch {
                live.push((Command::SetBgRemove { clip: id.clone(), bg: Some(b2) }, format!("bgr:{id}")));
            }
            ui.label(RichText::new("Працює, коли камера нерухома і на початку кліпа в кадрі лише фон.").small().color(theme::TEXT_FAINT));
        }
        ui.add_space(6.0);
        // ------------------------------------------------------- стабілізація
        let mut on = c.stabilize.is_some();
        if ui.checkbox(&mut on, RichText::new("Стабілізація").strong()).on_hover_text("Згладити тремтіння камери (з легким збільшенням кадру)").changed() {
            cmds.push(Command::SetStabilize { clip: id.clone(), stabilize: on.then(Stabilize::default) });
        }
        if let Some(st) = &c.stabilize {
            let mut s2 = st.clone();
            if slider_row(ui, "Сила", &mut s2.strength, 0.0..=1.0, "").changed() {
                live.push((Command::SetStabilize { clip: id.clone(), stabilize: Some(s2) }, format!("stab:{id}")));
            }
            let (src_in, len) = match &c.kind {
                ClipKind::Media { source_in, .. } => (*source_in, c.source_len()),
                _ => (Time::ZERO, Time::ZERO),
            };
            let valid = st.analysis.as_ref().is_some_and(|a| std::path::Path::new(&a.trf).exists() && src_in >= a.start && src_in + len <= a.start + a.len + Time::from_secs(0.05));
            ui.horizontal(|ui| {
                if self.stab_running.contains(&id) {
                    ui.spinner();
                    ui.label(RichText::new("Аналізую рух…").color(theme::TEXT_DIM));
                } else {
                    let label = if valid { "Проаналізувати знову" } else { "Точний аналіз" };
                    if ui.button(format!("{}  {label}", icon::CROSSHAIR)).on_hover_text("Двопрохідна стабілізація: спершу аналіз руху всього кліпа, потім точна компенсація").clicked() {
                        self.start_stab_analysis(c);
                    }
                    let (txt, col) = if valid { ("точна", theme::OK) } else { ("швидка", theme::TEXT_FAINT) };
                    ui.label(RichText::new(txt).small().color(col));
                }
            });
        }
        // ------------------------------------------------- накладання доріжки
        let track = {
            let p = &self.editor.lock().unwrap().project;
            p.find_clip(&id).map(|(ti, _)| (p.tracks[ti].id.clone(), p.tracks[ti].blend))
        };
        if let Some((tid, mode)) = track {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Накладання").color(theme::TEXT_DIM)));
                egui::ComboBox::from_id_salt("blend-mode").selected_text(mode.label()).show_ui(ui, |ui| {
                    for m in BlendMode::ALL {
                        if ui.selectable_label(m == mode, m.label()).clicked() {
                            cmds.push(Command::SetTrackBlend { track: tid.clone(), mode: m });
                        }
                    }
                });
            })
            .response
            .on_hover_text("Режим накладання діє на всю доріжку поверх нижніх шарів");
        }
    }

    /// Запустити vidstabdetect у фоні для діапазону джерела кліпа.
    fn start_stab_analysis(&mut self, c: &Clip) {
        let ClipKind::Media { asset, source_in } = &c.kind else {
            return;
        };
        let Some(path) = self.editor.lock().unwrap().project.asset(asset).map(|a| a.path.clone()) else {
            return;
        };
        let (start, len) = (*source_in, c.source_len());
        let dir = match &self.project_path {
            Some(p) => p.with_extension("stab"),
            None => std::env::temp_dir().join("edit-room-stab"),
        };
        let trf = dir.join(format!("{}-{}-{}.trf", c.id, start.0, len.0));
        let tx = self.jobs_tx.clone();
        let clip = c.id.clone();
        self.stab_running.insert(clip.clone());
        std::thread::spawn(move || {
            let r = std::fs::create_dir_all(&dir)
                .map_err(anyhow::Error::from)
                .and_then(|_| er_media::analyze::stabilize_analyze(std::path::Path::new(&path), start, len, &trf))
                .map(|_| StabAnalysis { trf: trf.to_string_lossy().into_owned(), start, len })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Job::StabDone(clip, r));
        });
    }

    /// Трекінг: стежимо за об'єктом під кліпом від плейхеда до кінця кліпа.
    pub(super) fn start_follow(&mut self, clip: &str, pt: (f32, f32)) {
        let p = self.editor.lock().unwrap().project.clone();
        let (tx, ctx, clip, at) = (self.jobs_tx.clone(), self.egui_ctx.clone(), clip.to_string(), self.playhead);
        self.follow_running.insert(clip.clone());
        std::thread::spawn(move || {
            let r = er_media::track::follow(&p, &clip, at, pt, 0.08).map(|f| (f.x, f.y, f.confidence)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Job::FollowDone(clip, r));
            ctx.request_repaint();
        });
    }

    pub(super) fn follow_done(&mut self, clip: String, r: Result<(Vec<Key>, Vec<Key>, f32), String>) {
        self.follow_running.remove(&clip);
        match r {
            Ok((x, y, conf)) => {
                let merge = format!("follow-{clip}-{}", self.editor.lock().unwrap().revision);
                let mut ed = self.editor.lock().unwrap();
                let a = ed.apply_merged(Command::SetKeys { clip: clip.clone(), param: Param::X, keys: x }, EditOrigin::User, Some(&merge));
                let b = ed.apply_merged(Command::SetKeys { clip: clip.clone(), param: Param::Y, keys: y }, EditOrigin::User, Some(&merge));
                drop(ed);
                match (a, b) {
                    (Ok(_), Ok(_)) if conf >= 0.7 => self.toast("Кліп рухається за об'єктом", false),
                    (Ok(_), Ok(_)) => self.toast(format!("Об'єкт часто губився ({:.0}% кадрів знайдено) — перевір рух", conf * 100.0), true),
                    (Err(e), _) | (_, Err(e)) => self.toast(e.to_string(), true),
                }
                self.preview.invalidate();
            }
            Err(e) => self.toast(format!("Трекінг не вдався: {e}"), true),
        }
    }

    pub(super) fn stab_done(&mut self, clip: String, r: Result<StabAnalysis, String>) {
        self.stab_running.remove(&clip);
        match r {
            Ok(a) => {
                let cur = self.editor.lock().unwrap().project.clip(&clip).and_then(|c| c.stabilize.clone());
                let st = Stabilize { analysis: Some(a), ..cur.unwrap_or_default() };
                self.apply(Command::SetStabilize { clip, stabilize: Some(st) });
                self.toast("Аналіз руху готовий, стабілізація точна", false);
            }
            Err(e) => self.toast(format!("Аналіз стабілізації не вдався: {e}"), true),
        }
    }
}
