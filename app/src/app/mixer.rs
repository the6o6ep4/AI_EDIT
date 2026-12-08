//! Мікшер: гучність, панорама, соло й дакінг доріжок, майстер з індикатором рівня.

use super::panels::slider_row;
use super::*;
use crate::theme::{self, icon};
use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use er_core::{AudioFx, Compressor, Eq, MasterAudio};

fn db(v: f32) -> f32 {
    if v <= 0.0001 {
        -80.0
    } else {
        20.0 * v.log10()
    }
}

/// Вертикальний індикатор рівня (пік, дБ).
fn meter(ui: &mut egui::Ui, levels: [f32; 2], h: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(18.0, h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(2), Color32::from_rgb(12, 13, 17));
    for (i, l) in levels.iter().enumerate() {
        let col_r = Rect::from_min_size(Pos2::new(r.left() + 2.0 + i as f32 * 7.0, r.top() + 2.0), Vec2::new(6.0, h - 4.0));
        let frac = ((db(*l) + 60.0) / 60.0).clamp(0.0, 1.0);
        let top = col_r.bottom() - frac * col_r.height();
        let col = if db(*l) > -1.0 {
            theme::ERR
        } else if db(*l) > -9.0 {
            theme::WARN
        } else {
            theme::OK
        };
        p.rect_filled(Rect::from_min_max(Pos2::new(col_r.left(), top), col_r.right_bottom()), CornerRadius::ZERO, col);
    }
    for d in [-6.0f32, -12.0, -24.0, -48.0] {
        let y = r.bottom() - 2.0 - (d + 60.0) / 60.0 * (h - 4.0);
        p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], Stroke::new(1.0, Color32::from_black_alpha(140)));
    }
}

impl EditRoomApp {
    pub(super) fn mixer_window(&mut self, ctx: &egui::Context) {
        if !self.show_mixer {
            return;
        }
        let mut open = true;
        // Рівні з плавним спадом.
        let lv = self.audio.levels();
        let dt = ctx.input(|i| i.unstable_dt).min(0.1);
        for (d, l) in self.meter_disp.iter_mut().zip(lv) {
            *d = l.max(*d * (1.0 - dt * 3.0));
        }
        if self.playing.is_some() {
            ctx.request_repaint();
        }
        let (tracks, master) = {
            let p = &self.editor.lock().unwrap().project;
            (p.tracks.iter().filter(|t| t.kind != TrackKind::Text).cloned().collect::<Vec<_>>(), p.master)
        };
        let mut cmds: Vec<(Command, Option<String>)> = vec![];
        egui::Window::new(format!("{}  Мікшер", icon::SLIDERS_HORIZONTAL)).open(&mut open).resizable(false).collapsible(false).default_pos([380.0, 300.0]).show(ctx, |ui| {
            ui.horizontal(|ui| {
                for t in &tracks {
                    egui::Frame::new().fill(theme::CARD).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                        ui.set_width(92.0);
                        ui.vertical_centered(|ui| {
                            let g = if t.kind == TrackKind::Video { icon::FILM_STRIP } else { icon::MUSIC_NOTE };
                            ui.add(egui::Label::new(RichText::new(format!("{g} {}", t.name)).small().strong()).truncate());
                            let mut d = db(t.volume).max(-60.0);
                            ui.spacing_mut().slider_width = 150.0;
                            if ui.add(egui::Slider::new(&mut d, -60.0..=12.0).vertical().suffix(" дБ").max_decimals(1)).on_hover_text("Гучність доріжки").changed() {
                                let v = if d <= -59.9 { 0.0 } else { 10f32.powf(d / 20.0) };
                                cmds.push((
                                    Command::SetTrackMix { track: t.id.clone(), volume: Some((v * 1000.0).round() / 1000.0), pan: None, solo: None, duck: None },
                                    Some(format!("tvol:{}", t.id)),
                                ));
                            }
                            ui.spacing_mut().slider_width = 80.0;
                            let mut pan = t.pan;
                            if ui.add(egui::Slider::new(&mut pan, -1.0..=1.0).show_value(false)).on_hover_text(format!("Панорама {:+.2} (подвійний клік — центр)", t.pan)).double_clicked()
                            {
                                cmds.push((Command::SetTrackMix { track: t.id.clone(), volume: None, pan: Some(0.0), solo: None, duck: None }, None));
                            } else if (pan - t.pan).abs() > 1e-4 {
                                cmds.push((
                                    Command::SetTrackMix { track: t.id.clone(), volume: None, pan: Some((pan * 100.0).round() / 100.0), solo: None, duck: None },
                                    Some(format!("tpan:{}", t.id)),
                                ));
                            }
                            ui.label(
                                RichText::new(if t.pan.abs() < 0.01 {
                                    "C".to_string()
                                } else if t.pan < 0.0 {
                                    format!("L{:.0}", -t.pan * 100.0)
                                } else {
                                    format!("R{:.0}", t.pan * 100.0)
                                })
                                .small()
                                .color(theme::TEXT_FAINT),
                            );
                            ui.horizontal(|ui| {
                                if crate::theme::toggle_icon(ui, t.muted, "M", "Вимкнути звук доріжки").clicked() {
                                    cmds.push((Command::SetTrackState { track: t.id.clone(), muted: Some(!t.muted), hidden: None, locked: None }, None));
                                }
                                if crate::theme::toggle_icon(ui, t.solo, "S", "Соло: чути лише доріжки з соло").clicked() {
                                    cmds.push((Command::SetTrackMix { track: t.id.clone(), volume: None, pan: None, solo: Some(!t.solo), duck: None }, None));
                                }
                                if crate::theme::toggle_icon(ui, t.duck.is_some(), icon::ARROW_FAT_DOWN, "Дакінг: доріжка тихшає, коли звучать інші (музика під голосом)").clicked()
                                {
                                    cmds.push((Command::SetTrackMix { track: t.id.clone(), volume: None, pan: None, solo: None, duck: Some(if t.duck.is_some() { 0.0 } else { 0.6 }) }, None));
                                }
                            });
                            if let Some(mut d) = t.duck {
                                ui.spacing_mut().slider_width = 70.0;
                                if ui.add(egui::Slider::new(&mut d, 0.05..=1.0).show_value(false)).on_hover_text(format!("Сила дакінгу {:.0}%", d * 100.0)).changed() {
                                    cmds.push((Command::SetTrackMix { track: t.id.clone(), volume: None, pan: None, solo: None, duck: Some(d) }, Some(format!("tduck:{}", t.id))));
                                }
                            }
                        });
                    });
                }
                // Майстер.
                egui::Frame::new().fill(theme::CARD_HI).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                    ui.set_width(150.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Майстер").small().strong());
                        ui.horizontal(|ui| {
                            meter(ui, self.meter_disp, 150.0);
                            ui.vertical(|ui| {
                                let pk = db(self.meter_disp[0].max(self.meter_disp[1]));
                                ui.label(RichText::new(if pk < -79.0 { "-∞".to_string() } else { format!("{pk:.1} дБ") }).monospace().small());
                                let mut m = master;
                                if ui.checkbox(&mut m.limiter, "Лімітер").on_hover_text("Не дає звуку перевищити -1 дБ").changed() {
                                    cmds.push((Command::SetMaster { master: m }, None));
                                }
                                ui.label(RichText::new("Гучність експорту").small().color(theme::TEXT_DIM));
                                let label = |l: Option<f32>| match l {
                                    None => "Як є".to_string(),
                                    Some(v) => format!("{v:.0} LUFS"),
                                };
                                egui::ComboBox::from_id_salt("lufs").selected_text(label(master.loudness_lufs)).width(110.0).show_ui(ui, |ui| {
                                    for (v, tip) in [(None, "без нормалізації"), (Some(-14.0), "YouTube, соцмережі"), (Some(-16.0), "подкасти"), (Some(-23.0), "ТБ (EBU R128)")]
                                    {
                                        if ui.selectable_label(master.loudness_lufs == v, format!("{}  {tip}", label(v))).clicked() {
                                            cmds.push((Command::SetMaster { master: MasterAudio { loudness_lufs: v, ..master } }, None));
                                        }
                                    }
                                });
                            });
                        });
                    });
                });
            });
        });
        if !open {
            self.show_mixer = false;
        }
        for (cmd, key) in cmds {
            match key {
                Some(k) => self.apply_live(cmd, &k),
                None => {
                    self.apply(cmd);
                }
            }
        }
    }

    /// Звукові ефекти кліпа в інспекторі. Повертає нові ефекти, якщо змінено.
    pub(super) fn audio_fx_ui(&mut self, ui: &mut egui::Ui, c: &Clip) -> Option<AudioFx> {
        let mut fx = c.audio_fx;
        let mut changed = false;
        ui.horizontal(|ui| {
            if ui.small_button(format!("{} Чистий голос", icon::MICROPHONE)).on_hover_text("Зріз гулу, шумозаглушення, розбірливість, компресор").clicked()
            {
                fx = AudioFx {
                    eq: Some(Eq { low_db: -2.0, mid_db: 2.5, mid_hz: 3000.0, high_db: 1.5, low_cut: true }),
                    compressor: Some(Compressor { threshold_db: -22.0, ratio: 3.5, attack_ms: 10.0, release_ms: 180.0, makeup_db: 4.0 }),
                    denoise: Some(0.35),
                };
                changed = true;
            }
            if !fx.is_default() && ui.small_button(format!("{} Без ефектів", icon::X)).clicked() {
                fx = AudioFx::default();
                changed = true;
            }
        });
        let mut dn = fx.denoise.is_some();
        if ui.checkbox(&mut dn, "Шумозаглушення").changed() {
            fx.denoise = dn.then_some(0.4);
            changed = true;
        }
        if let Some(d) = &mut fx.denoise {
            changed |= slider_row(ui, "Сила", d, 0.0..=1.0, "").changed();
        }
        let mut eq_on = fx.eq.is_some();
        if ui.checkbox(&mut eq_on, "Еквалайзер").changed() {
            fx.eq = eq_on.then(Eq::default);
            changed = true;
        }
        if let Some(e) = &mut fx.eq {
            changed |= ui.checkbox(&mut e.low_cut, "Зрізати гул (< 80 Гц)").changed();
            changed |= slider_row(ui, "Низькі", &mut e.low_db, -15.0..=15.0, " дБ").changed();
            changed |= slider_row(ui, "Середні", &mut e.mid_db, -15.0..=15.0, " дБ").changed();
            changed |= slider_row(ui, "Частота", &mut e.mid_hz, 200.0..=8000.0, " Гц").changed();
            changed |= slider_row(ui, "Високі", &mut e.high_db, -15.0..=15.0, " дБ").changed();
        }
        let mut comp_on = fx.compressor.is_some();
        if ui.checkbox(&mut comp_on, "Компресор").changed() {
            fx.compressor = comp_on.then(Compressor::default);
            changed = true;
        }
        if let Some(cm) = &mut fx.compressor {
            changed |= slider_row(ui, "Поріг", &mut cm.threshold_db, -60.0..=0.0, " дБ").changed();
            changed |= slider_row(ui, "Ступінь", &mut cm.ratio, 1.0..=20.0, ":1").changed();
            changed |= slider_row(ui, "Атака", &mut cm.attack_ms, 0.1..=200.0, " мс").changed();
            changed |= slider_row(ui, "Відновлення", &mut cm.release_ms, 10.0..=2000.0, " мс").changed();
            changed |= slider_row(ui, "Підсилення", &mut cm.makeup_db, 0.0..=18.0, " дБ").changed();
        }
        changed.then_some(fx)
    }
}
