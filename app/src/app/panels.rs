//! Панелі головного вікна: верхня панель, бібліотеки зліва, агент і властивості справа,
//! прев'ю з транспортом, панель інструментів таймлайну.

use super::*;
use crate::theme::{icon, icon_button, primary_button, section, tabs, toggle_icon};
use crate::timeline::MediaDrag;
use egui::{Align, Color32, CornerRadius, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};

/// Готові стилі тексту для вкладки «Текст».
fn text_presets() -> Vec<(&'static str, &'static str, TextStyle)> {
    let base = TextStyle::default();
    vec![
        ("Заголовок", "Великий текст по центру", TextStyle { size: 110.0, y: 0.45, ..base.clone() }),
        ("Підзаголовок", "Під заголовком", TextStyle { size: 64.0, y: 0.6, ..base.clone() }),
        ("Субтитри", "Внизу, з обведенням", TextStyle { size: 52.0, y: 0.84, ..base.clone() }),
        ("Плашка", "Текст на темному тлі", TextStyle { size: 46.0, y: 0.82, outline: false, background: true, ..base.clone() }),
        ("Акцент", "Жовтий, крупний", TextStyle { size: 90.0, color: [255, 214, 10, 255], y: 0.5, ..base.clone() }),
        ("Нижня третина", "Ім'я зліва, виїжджає збоку", TextStyle { size: 40.0, y: 0.82, outline: false, background: true, align: TextAlign::Left, anim: TextAnim::Slide, ..base.clone() }),
        ("Нижня третина справа", "Підпис справа, з появою", TextStyle { size: 36.0, y: 0.82, outline: false, background: true, align: TextAlign::Right, anim: TextAnim::Fade, ..base.clone() }),
        ("Титр з підйомом", "Великий, піднімається знизу", TextStyle { size: 96.0, y: 0.5, anim: TextAnim::Rise, ..base }),
    ]
}

/// Готові ефекти для вкладки «Ефекти».
fn effect_presets() -> Vec<(&'static str, &'static str, Effect)> {
    vec![
        (icon::SUN, "Яскравіше", Effect::Color { exposure: 0.3, contrast: 0.1, saturation: 0.1, temperature: 0.0 }),
        (icon::CIRCLE_HALF, "Контраст", Effect::Color { exposure: 0.0, contrast: 0.35, saturation: 0.05, temperature: 0.0 }),
        (icon::DROP, "Насиченість", Effect::Color { exposure: 0.0, contrast: 0.0, saturation: 0.45, temperature: 0.0 }),
        (icon::THERMOMETER, "Тепліше", Effect::Color { exposure: 0.0, contrast: 0.0, saturation: 0.0, temperature: 0.45 }),
        (icon::THERMOMETER, "Холодніше", Effect::Color { exposure: 0.0, contrast: 0.0, saturation: 0.0, temperature: -0.45 }),
        (icon::FILM_SLATE, "Ч/Б", Effect::BlackAndWhite),
        (icon::APERTURE, "Віньєтка", Effect::Vignette { amount: 0.5 }),
        (icon::DROP, "Розмиття", Effect::Blur { radius: 6.0 }),
        (icon::LIGHTNING, "Різкість", Effect::Sharpen { amount: 1.0 }),
        (icon::MAGNIFYING_GLASS_PLUS, "Плавний наїзд", Effect::Zoom { from: 1.0, to: 1.25 }),
    ]
}

const TRANSITIONS: &[(TransitionKind, &str, &str)] = &[
    (TransitionKind::FadeBlack, "З чорного", icon::CIRCLE_HALF),
    (TransitionKind::Dissolve, "Розчинення", icon::DROP),
    (TransitionKind::SlideLeft, "Зсув вліво", icon::CARET_LEFT),
    (TransitionKind::SlideRight, "Зсув вправо", icon::CARET_RIGHT),
    (TransitionKind::Wipe, "Шторка", icon::ARROWS_LEFT_RIGHT),
    (TransitionKind::Zoom, "Наближення", icon::MAGNIFYING_GLASS_PLUS),
    (TransitionKind::Blur, "Розмиття", icon::APERTURE),
];

fn transition_label(k: TransitionKind) -> &'static str {
    TRANSITIONS.iter().find(|t| t.0 == k).map(|t| t.1).unwrap_or("?")
}

fn effect_label(e: &Effect) -> &'static str {
    match e {
        Effect::Color { .. } => "Колір",
        Effect::Blur { .. } => "Розмиття",
        Effect::Sharpen { .. } => "Різкість",
        Effect::Vignette { .. } => "Віньєтка",
        Effect::Zoom { .. } => "Наїзд",
        Effect::BlackAndWhite => "Ч/Б",
    }
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_FAINT));
}

/// Рядок «назва — повзунок» на всю ширину.
pub(super) fn slider_row<N: egui::emath::Numeric>(ui: &mut egui::Ui, label: &str, v: &mut N, range: std::ops::RangeInclusive<N>, suffix: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new(label).color(theme::TEXT_DIM)).truncate());
        ui.spacing_mut().slider_width = (ui.available_width() - 120.0).max(60.0);
        ui.add(egui::Slider::new(v, range).suffix(suffix).max_decimals(2))
    })
    .inner
}

/// Ромбик ключового кадру: заповнений — ключ під плейхедом, контур — параметр анімовано.
fn key_diamond(ui: &mut egui::Ui, state: u8, enabled: bool, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(18.0, 20.0), if enabled { Sense::click() } else { Sense::hover() });
    let c = r.center();
    let s = 5.0;
    let pts = vec![c + Vec2::new(0.0, -s), c + Vec2::new(s, 0.0), c + Vec2::new(0.0, s), c + Vec2::new(-s, 0.0)];
    let col = match state {
        2 => theme::ACCENT,
        1 => theme::ACCENT.gamma_multiply(0.7),
        _ if resp.hovered() => theme::TEXT_DIM,
        _ => theme::TEXT_FAINT,
    };
    let fill = if state == 2 { col } else { Color32::TRANSPARENT };
    ui.painter().add(egui::Shape::convex_polygon(pts, fill, Stroke::new(1.3, col)));
    resp.on_hover_text(tip)
}

/// Що зробити з анімованим параметром після взаємодії з рядком.
enum AnimOut {
    /// Застосувати одразу (окремий крок історії).
    Now(Command),
    /// Повзунок: зміни зливаються в один крок історії.
    Live(Command, String),
}

/// Рядок параметра з ключовими кадрами: ромбик + назва + повзунок.
/// `local` — плейхед у локальному часі кліпа, `mul` — множник для показу (100 для %).
#[allow(clippy::too_many_arguments)]
fn anim_row(ui: &mut egui::Ui, c: &Clip, param: Param, label: &str, local: Time, inside: bool, mul: f32, range: std::ops::RangeInclusive<f32>, suffix: &str) -> Option<AnimOut> {
    let animated = c.is_animated(param);
    let eps = er_core::TICKS_PER_SEC / 100;
    let at_key = c.keys.get(&param).and_then(|k| k.iter().find(|k| (k.at - local).0.abs() <= eps)).copied();
    let mut out = None;
    ui.horizontal(|ui| {
        let state = if at_key.is_some() {
            2
        } else if animated {
            1
        } else {
            0
        };
        let tip = match (at_key.is_some(), inside) {
            (true, _) => "Прибрати ключовий кадр",
            (false, true) => "Додати ключовий кадр під плейхедом",
            (false, false) => "Постав плейхед на кліп, щоб додати ключ",
        };
        if key_diamond(ui, state, inside || at_key.is_some(), tip).clicked() {
            out = Some(match at_key {
                Some(k) => AnimOut::Now(Command::RemoveKey { clip: c.id.clone(), param, at: k.at }),
                None => AnimOut::Now(Command::SetKey { clip: c.id.clone(), param, at: local, value: c.value_at(param, local), ease: None }),
            });
        }
        ui.add_sized([72.0, 20.0], egui::Label::new(RichText::new(label).color(if animated { theme::ACCENT } else { theme::TEXT_DIM })).truncate());
        ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(50.0);
        let orig = c.value_at(param, local) * mul;
        let mut v = orig;
        // Повзунок округлює показ до 2 знаків — це не зміна користувача.
        if ui.add(egui::Slider::new(&mut v, range).suffix(suffix).max_decimals(2)).changed() && (v - orig).abs() > 0.006 {
            let nv = v / mul;
            let key = format!("anim:{}:{param:?}:{}", c.id, if animated { local.0 } else { -1 });
            let cmd = if animated { inside.then(|| Command::SetKey { clip: c.id.clone(), param, at: local, value: nv, ease: None }) } else { Some(static_cmd(c, param, nv)) };
            out = cmd.map(|cmd| AnimOut::Live(cmd, key));
        }
    });
    out
}

/// Команда, що змінює статичне значення параметра.
fn static_cmd(c: &Clip, param: Param, v: f32) -> Command {
    let mut t = c.transform;
    match param {
        Param::Opacity => return Command::SetOpacity { clip: c.id.clone(), opacity: v.round_to(0.01) },
        Param::Volume => return Command::SetVolume { clip: c.id.clone(), volume: v.round_to(0.01) },
        Param::X => t.x = v.round_to(0.001),
        Param::Y => t.y = v.round_to(0.001),
        Param::Scale => t.scale = v.round_to(0.01),
        Param::Rotation => t.rotation = v.round_to(0.1),
    }
    Command::SetTransform { clip: c.id.clone(), transform: t }
}

/// Редактор кривої швидкості: перетягуй точки, подвійний клік — нова точка, ПКМ — прибрати.
/// Повертає нову криву, якщо її змінено.
fn speed_curve_editor(ui: &mut egui::Ui, c: &Clip) -> Option<Vec<SpeedPoint>> {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 96.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(6), theme::CARD_HI);
    // Вертикаль — логарифм швидкості 0.1..10, 1x посередині.
    let y_of = |s: f32| rect.bottom() - 6.0 - (s.clamp(0.1, 10.0).log10() + 1.0) / 2.0 * (rect.height() - 12.0);
    let s_of = |y: f32| 10f32.powf((rect.bottom() - 6.0 - y) / (rect.height() - 12.0) * 2.0 - 1.0).clamp(0.1, 10.0);
    let x_of = |p: f32| rect.left() + 6.0 + p * (rect.width() - 12.0);
    let p_of = |x: f32| ((x - rect.left() - 6.0) / (rect.width() - 12.0)).clamp(0.0, 1.0);
    for (s, l, a) in [(0.1, "0.1x", egui::Align2::LEFT_BOTTOM), (1.0, "1x", egui::Align2::LEFT_BOTTOM), (10.0, "10x", egui::Align2::LEFT_TOP)] {
        let y = y_of(s);
        painter.hline(rect.x_range(), y, Stroke::new(1.0, theme::BORDER));
        painter.text(Pos2::new(rect.left() + 4.0, y + if s > 5.0 { 1.0 } else { -1.0 }), a, l, egui::FontId::proportional(9.0), theme::TEXT_FAINT);
    }
    let mut curve = if c.speed_curve.is_empty() { vec![SpeedPoint { pos: 0.0, speed: c.speed as f32 }, SpeedPoint { pos: 1.0, speed: c.speed as f32 }] } else { c.speed_curve.clone() };
    let line: Vec<Pos2> = curve.iter().map(|p| Pos2::new(x_of(p.pos), y_of(p.speed))).collect();
    painter.add(egui::Shape::line(line.clone(), Stroke::new(2.0, theme::ACCENT)));
    let drag_id = ui.scope_id().with(("curve-drag", &c.id));
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(drag_id));
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let nearest = pointer.and_then(|pp| line.iter().enumerate().map(|(i, q)| (i, q.distance(pp))).filter(|(_, d)| *d < 10.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i));
    for (i, q) in line.iter().enumerate() {
        let hot = Some(i) == nearest || Some(i) == dragging;
        painter.circle(*q, if hot { 5.5 } else { 4.0 }, theme::ACCENT, Stroke::new(1.0, Color32::WHITE));
    }
    let mut changed = false;
    if resp.drag_started() {
        dragging = nearest;
    }
    if let (Some(i), Some(pp)) = (dragging, resp.interact_pointer_pos()) {
        if resp.dragged() {
            let lo = if i == 0 { 0.0 } else { curve[i - 1].pos + 0.02 };
            let hi = if i + 1 == curve.len() { 1.0 } else { curve[i + 1].pos - 0.02 };
            let pos = if i == 0 || i + 1 == curve.len() { curve[i].pos } else { p_of(pp.x).clamp(lo, hi) };
            let speed = (s_of(pp.y) * 100.0).round() / 100.0;
            if (pos - curve[i].pos).abs() > 1e-4 || (speed - curve[i].speed).abs() > 1e-3 {
                curve[i] = SpeedPoint { pos, speed };
                changed = true;
            }
        }
    }
    if resp.drag_stopped() {
        dragging = None;
    }
    ui.data_mut(|d| d.insert_temp(drag_id, dragging));
    if resp.double_clicked() && nearest.is_none() {
        if let Some(pp) = pointer {
            curve.push(SpeedPoint { pos: p_of(pp.x), speed: s_of(pp.y) });
            curve.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            changed = true;
        }
    }
    if resp.secondary_clicked() {
        if let Some(i) = nearest.filter(|i| *i > 0 && *i + 1 < curve.len()) {
            curve.remove(i);
            changed = true;
        }
    }
    let resp = resp.on_hover_text("Тягни точки. Подвійний клік — нова точка, правий клік — прибрати.");
    if let Some(pp) = resp.hover_pos() {
        painter.text(rect.right_top() + Vec2::new(-6.0, 4.0), egui::Align2::RIGHT_TOP, format!("{:.2}x", s_of(pp.y)), egui::FontId::monospace(10.0), theme::TEXT_DIM);
    }
    changed.then_some(curve)
}

impl EditRoomApp {
    // ------------------------------------------------------------------ верхня панель

    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            // Знак програми.
            let (r, _) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(7), theme::ACCENT);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon::FILM_STRIP, egui::FontId::proportional(16.0), Color32::WHITE);
            ui.label(RichText::new("Edit Room").strong().size(15.0).color(theme::TEXT));
            ui.add_space(8.0);

            {
                ui.menu_button("Файл", |ui| {
                    if ui.button(format!("{}  Новий проєкт", icon::FILE_PLUS)).clicked() {
                        self.new_project();
                        ui.close();
                    }
                    if ui.button(format!("{}  Відкрити…", icon::FOLDER_OPEN)).clicked() {
                        self.open();
                        ui.close();
                    }
                    if ui.button(format!("{}  Зберегти    Ctrl+S", icon::FLOPPY_DISK)).clicked() {
                        self.save(false);
                        ui.close();
                    }
                    if ui.button("      Зберегти як…").clicked() {
                        self.save(true);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(format!("{}  Імпорт медіа…", icon::PLUS)).clicked() {
                        self.pick_import(&ctx);
                        ui.close();
                    }
                    if ui.button(format!("{}  Експорт відео…", icon::EXPORT)).clicked() {
                        self.show_export = true;
                        ui.close();
                    }
                    ui.menu_button(format!("{}  Експорт для інших програм", icon::SHARE_NETWORK), |ui| {
                        for f in [er_core::interchange::Interchange::Fcpxml, er_core::interchange::Interchange::Xmeml, er_core::interchange::Interchange::Edl] {
                            if ui.button(f.label()).clicked() {
                                self.export_interchange(f);
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button(format!("{}  Імпорт субтитрів SRT…", icon::CLOSED_CAPTIONING)).clicked() {
                        self.import_srt();
                        ui.close();
                    }
                    if ui.button(format!("{}  Експорт субтитрів SRT…", icon::CLOSED_CAPTIONING)).on_hover_text("Вибрана текстова доріжка або всі видимі").clicked() {
                        self.export_srt();
                        ui.close();
                    }
                });
                ui.menu_button("Правка", |ui| {
                    if ui.button("Розрізати під плейхедом    S").clicked() {
                        self.split_at_playhead();
                        ui.close();
                    }
                    if ui.button("Дублювати    Ctrl+D").clicked() {
                        self.duplicate_selected();
                        ui.close();
                    }
                    if ui.button("Видалити    Delete").clicked() {
                        self.delete_selected();
                        ui.close();
                    }
                    ui.separator();
                    for (kind, label) in [(TrackKind::Video, "Додати відеодоріжку"), (TrackKind::Audio, "Додати аудіодоріжку"), (TrackKind::Text, "Додати текстову доріжку")]
                    {
                        if ui.button(label).clicked() {
                            self.apply(Command::AddTrack { kind, name: None, index: None });
                            ui.close();
                        }
                    }
                });
                ui.menu_button("Інструменти", |ui| self.tools_menu(ui));
            }

            ui.add_space(8.0);
            let (undo_l, redo_l, dirty, name) = {
                let ed = self.editor.lock().unwrap();
                (ed.undo_label().map(String::from), ed.redo_label().map(String::from), ed.dirty, ed.project.name.clone())
            };
            ui.add_enabled_ui(undo_l.is_some(), |ui| {
                if icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, &format!("Скасувати {} (Ctrl+Z)", undo_l.unwrap_or_default())).clicked() {
                    self.undo();
                }
            });
            ui.add_enabled_ui(redo_l.is_some(), |ui| {
                if icon_button(ui, icon::ARROW_CLOCKWISE, &format!("Повторити {} (Ctrl+Shift+Z)", redo_l.unwrap_or_default())).clicked() {
                    self.redo();
                }
            });

            // Назва проєкту по центру.
            let file = self.project_path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or(name);
            let title = format!("{file}{}", if dirty { "  •" } else { "" });
            let center = ui.max_rect().center().x;
            ui.painter().text(Pos2::new(center, ui.max_rect().center().y), egui::Align2::CENTER_CENTER, title, egui::FontId::proportional(13.0), theme::TEXT_DIM);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, &format!("{}  Експорт", icon::EXPORT)).clicked() {
                    self.show_export = true;
                }
                if icon_button(ui, icon::GEAR, "Налаштування").clicked() {
                    self.show_settings = true;
                }
                if self.agent.running {
                    ui.spinner();
                    ui.label(RichText::new(format!("{} агент працює", icon::ROBOT)).color(theme::AGENT));
                }
                if let Some((msg, at, err)) = &self.toast {
                    if at.elapsed().as_secs_f32() < 5.0 {
                        let col = if *err { theme::ERR } else { theme::OK };
                        egui::Frame::new().fill(theme::CARD).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(10, 4)).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(msg).color(col).small()).truncate());
                        });
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                    }
                }
            });
        });
    }

    // ------------------------------------------------------------------ ліва панель

    pub(super) fn left_panel(&mut self, ui: &mut egui::Ui) {
        tabs(
            ui,
            &mut self.left_tab,
            &[
                (LeftTab::Media, icon::FILM_STRIP, "Медіа"),
                (LeftTab::Text, icon::TEXT_T, "Текст"),
                (LeftTab::Effects, icon::MAGIC_WAND, "Ефекти"),
                (LeftTab::Transitions, icon::ARROWS_LEFT_RIGHT, "Переходи"),
            ],
        );
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("left-scroll").auto_shrink([false, false]).show(ui, |ui| match self.left_tab {
            LeftTab::Media => self.media_tab(ui),
            LeftTab::Text => self.text_tab(ui),
            LeftTab::Effects => self.effects_tab(ui),
            LeftTab::Transitions => self.transitions_tab(ui),
        });
    }

    fn media_tab(&mut self, ui: &mut egui::Ui) {
        if primary_button(ui, &format!("{}  Імпортувати файли", icon::PLUS)).clicked() {
            let ctx = ui.ctx().clone();
            self.pick_import(&ctx);
        }
        hint(ui, "або перетягни файли у вікно. Картку можна тягнути на таймлайн.");
        ui.add_space(6.0);
        let media = self.editor.lock().unwrap().project.media.clone();
        if media.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icon::FILM_STRIP).size(40.0).color(theme::TEXT_FAINT));
                ui.label(RichText::new("Тут з'являться відео, музика й фото").color(theme::TEXT_FAINT));
            });
            return;
        }
        let mut add: Option<String> = None;
        let card_w = ((ui.available_width() - 8.0) / 2.0).floor();
        let card_h = card_w * 9.0 / 16.0;
        for row in media.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for m in row {
                    let payload = MediaDrag { asset: m.id.clone(), has_video: m.has_video, duration: m.duration };
                    let resp = ui
                        .dnd_drag_source(egui::Id::unique(("media-card", &m.id)), payload, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(card_w);
                                let (r, _) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::hover());
                                let painter = ui.painter_at(r);
                                painter.rect_filled(r, CornerRadius::same(8), theme::CARD);
                                if let Some(tex) = self.cache.poster(&m.path) {
                                    painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                                } else {
                                    let g = if m.has_video {
                                        icon::FILM_STRIP
                                    } else if m.has_audio {
                                        icon::WAVEFORM
                                    } else {
                                        icon::IMAGE
                                    };
                                    painter.text(r.center(), egui::Align2::CENTER_CENTER, g, egui::FontId::proportional(28.0), theme::TEXT_FAINT);
                                }
                                // Тривалість.
                                let d = format!("{}", m.duration);
                                let galley = painter.layout_no_wrap(d, egui::FontId::proportional(10.5), Color32::WHITE);
                                let br = Rect::from_min_size(r.right_bottom() - galley.size() - Vec2::new(10.0, 8.0), galley.size() + Vec2::new(6.0, 2.0));
                                painter.rect_filled(br, CornerRadius::same(4), Color32::from_black_alpha(170));
                                painter.galley(br.min + Vec2::new(3.0, 1.0), galley, Color32::WHITE);
                                if !m.has_video && m.has_audio {
                                    painter.text(r.left_top() + Vec2::new(8.0, 6.0), egui::Align2::LEFT_TOP, icon::MUSIC_NOTES, egui::FontId::proportional(14.0), theme::OK);
                                }
                                painter.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, theme::BORDER), egui::StrokeKind::Inside);
                                ui.add(egui::Label::new(RichText::new(&m.name).small().color(theme::TEXT)).truncate());
                                let a = &m.analysis;
                                let status = if a.scenes.is_empty() && a.silences.is_empty() && a.transcript.is_empty() {
                                    "аналіз…".to_string()
                                } else {
                                    format!("{} сцен · {} пауз", a.scenes.len(), a.silences.len())
                                };
                                ui.label(RichText::new(status).size(10.5).color(theme::TEXT_FAINT));
                            });
                        })
                        .response;
                    let resp = resp.on_hover_text("Тягни на таймлайн або двічі клацни, щоб додати в кінець");
                    if resp.double_clicked() {
                        add = Some(m.id.clone());
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(asset) = add {
            self.add_asset(&asset, None, None);
        }
    }

    fn text_tab(&mut self, ui: &mut egui::Ui) {
        hint(ui, "Клацни стиль — текст з'явиться під плейхедом на 3 с.");
        ui.add_space(4.0);
        for (name, desc, style) in text_presets() {
            let resp = egui::Frame::new()
                .fill(theme::CARD)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let col = Color32::from_rgba_unmultiplied(style.color[0], style.color[1], style.color[2], 255);
                    let size = (style.size / 4.0).clamp(14.0, 26.0);
                    let txt = RichText::new(name).size(size).strong().color(col);
                    if style.background {
                        egui::Frame::new().fill(Color32::from_black_alpha(200)).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(6, 2)).show(ui, |ui| ui.label(txt));
                    } else {
                        ui.label(txt);
                    }
                    ui.label(RichText::new(desc).small().color(theme::TEXT_FAINT));
                })
                .response
                .interact(Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                let text = if name.starts_with("Нижня третина") { "Ім'я Прізвище\nПосада".to_string() } else { name.to_string() };
                self.add_text(&text, style, 3.0);
            }
            ui.add_space(4.0);
        }
    }

    fn selected_media_clip(&self) -> Option<Clip> {
        let id = self.selected.as_ref()?;
        let p = &self.editor.lock().unwrap().project;
        p.clip(id).filter(|c| matches!(c.kind, ClipKind::Media { .. })).cloned()
    }

    fn effects_tab(&mut self, ui: &mut egui::Ui) {
        let target = self.selected_media_clip();
        match &target {
            Some(c) => hint(ui, &format!("Клацни ефект — він додасться до кліпа {}. Налаштування — у вкладці «Властивості».", c.id)),
            None => hint(ui, "Спершу вибери відеокліп на таймлайні."),
        }
        ui.add_space(4.0);
        let w = ((ui.available_width() - 8.0) / 2.0).floor();
        let presets = effect_presets();
        for row in presets.chunks(2) {
            ui.horizontal(|ui| {
                for (g, name, effect) in row {
                    let b = egui::Button::new(RichText::new(format!("{g}  {name}"))).min_size(Vec2::new(w, 40.0)).corner_radius(CornerRadius::same(9));
                    if ui.add_enabled(target.is_some(), b).clicked() {
                        if let Some(c) = &target {
                            if self.apply(Command::AddEffect { clip: c.id.clone(), effect: effect.clone() }) {
                                self.right_tab = RightTab::Props;
                            }
                        }
                    }
                }
            });
        }
    }

    fn transitions_tab(&mut self, ui: &mut egui::Ui) {
        let target = self.selected_media_clip();
        match &target {
            Some(c) => hint(ui, &format!("Перехід на початку кліпа {} (від попереднього кліпа).", c.id)),
            None => hint(ui, "Спершу вибери відеокліп на таймлайні."),
        }
        ui.add_space(4.0);
        slider_row(ui, "Тривалість", &mut self.prefs.transition_secs, 0.1..=2.0, " с");
        ui.add_space(4.0);
        let cur = target.as_ref().and_then(|c| c.transition_in.map(|t| t.kind));
        let w = ((ui.available_width() - 8.0) / 2.0).floor();
        let mut set: Option<Option<Transition>> = None;
        for row in TRANSITIONS.chunks(2) {
            ui.horizontal(|ui| {
                for (k, name, g) in row {
                    let on = cur == Some(*k);
                    let b = egui::Button::new(RichText::new(format!("{g}\n{name}")).color(if on { Color32::WHITE } else { theme::TEXT }))
                        .min_size(Vec2::new(w, 58.0))
                        .selected(on)
                        .corner_radius(CornerRadius::same(9));
                    if ui.add_enabled(target.is_some(), b).clicked() {
                        set = Some(Some(Transition { kind: *k, duration: Time::from_secs(self.prefs.transition_secs as f64) }));
                    }
                }
            });
        }
        if cur.is_some() && ui.button(format!("{}  Прибрати перехід", icon::X)).clicked() {
            set = Some(None);
        }
        if let (Some(t), Some(c)) = (set, target) {
            let t = t.map(|mut t| {
                t.duration = t.duration.min(c.duration);
                t
            });
            self.apply(Command::SetTransition { clip: c.id, transition: t });
        }
    }

    // ------------------------------------------------------------------ права панель

    pub(super) fn right_panel(&mut self, ui: &mut egui::Ui) {
        tabs(ui, &mut self.right_tab, &[(RightTab::Agent, icon::SPARKLE, "Агент"), (RightTab::Props, icon::SLIDERS, "Властивості"), (RightTab::Transcript, icon::CHAT_TEXT, "Текст мови")]);
        ui.add_space(6.0);
        match self.right_tab {
            RightTab::Agent => self.agent_panel(ui),
            RightTab::Transcript => self.transcript_tab(ui),
            RightTab::Props => {
                egui::ScrollArea::vertical().id_salt("insp").auto_shrink([false, false]).show(ui, |ui| self.inspector(ui));
            }
        }
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected.clone() else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(icon::SLIDERS).size(36.0).color(theme::TEXT_FAINT));
                ui.label(RichText::new("Вибери кліп на таймлайні,\nщоб змінити його властивості").color(theme::TEXT_FAINT));
            });
            return;
        };
        let (c, asset_name) = {
            let p = &self.editor.lock().unwrap().project;
            let Some(c) = p.clip(&id).cloned() else {
                self.selected = None;
                return;
            };
            let name = match &c.kind {
                ClipKind::Media { asset, .. } => p.asset(asset).map(|a| a.name.clone()).unwrap_or_default(),
                ClipKind::Text { .. } => "Текст".into(),
            };
            (c, name)
        };
        let mut cmds: Vec<Command> = vec![];
        let mut live: Vec<(Command, String)> = vec![];
        let mut anim: Vec<Option<AnimOut>> = vec![];
        // Плейхед у локальному часі кліпа (для ключових кадрів).
        let inside = self.playhead >= c.start && self.playhead < c.end();
        let local = (self.playhead - c.start).max(Time::ZERO).min(c.duration);

        // Шапка.
        ui.horizontal(|ui| {
            ui.label(RichText::new(&asset_name).strong().size(14.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (txt, col) = match c.origin {
                    EditOrigin::User => ("ти".to_string(), theme::TEXT_DIM),
                    EditOrigin::Agent { run } => (format!("{} агент #{run}", icon::ROBOT), theme::AGENT),
                };
                ui.label(RichText::new(txt).small().color(col));
            });
        });
        ui.label(RichText::new(format!("{} – {}   ·   {}", c.start, c.end(), c.duration)).monospace().color(theme::TEXT_DIM));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(format!("{} Розрізати", icon::SCISSORS)).on_hover_text("S — під плейхедом").clicked() {
                cmds.push(Command::SplitClip { clip: id.clone(), at: self.playhead });
            }
            if ui.button(format!("{} Копія", icon::COPY)).on_hover_text("Ctrl+D").clicked() {
                cmds.push(Command::DuplicateClip { clip: id.clone() });
            }
            let (g, tip) = if c.locked { (icon::LOCK, "Заблоковано від агента") } else { (icon::LOCK_OPEN, "Заблокувати від агента") };
            if toggle_icon(ui, c.locked, g, tip).clicked() {
                cmds.push(Command::SetClipLocked { clip: id.clone(), locked: !c.locked });
            }
            if ui.button(RichText::new(icon::TRASH).color(theme::ERR)).on_hover_text("Видалити (Delete)").clicked() {
                cmds.push(Command::DeleteClips { clips: vec![id.clone()], ripple: true });
                self.selected = None;
            }
        });
        ui.add_space(6.0);

        match &c.kind {
            ClipKind::Media { source_in, .. } => {
                section(ui, "ШВИДКІСТЬ", |ui| {
                    let mut sp = c.speed as f32;
                    if slider_row(ui, "Швидкість", &mut sp, 0.25..=4.0, "x").changed() {
                        live.push((Command::SetSpeed { clip: id.clone(), speed: (sp as f64 * 100.0).round() / 100.0 }, format!("speed:{id}")));
                    }
                    ui.horizontal(|ui| {
                        for s in [0.5, 1.0, 1.5, 2.0, 3.0] {
                            if ui.selectable_label((c.speed - s).abs() < 1e-6, format!("{s}x")).clicked() {
                                cmds.push(Command::SetSpeed { clip: id.clone(), speed: s });
                            }
                        }
                    });
                    hint(ui, &format!("Джерело: {} – {}", source_in, *source_in + c.source_len()));
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Крива").color(theme::TEXT_DIM));
                        for (key, name) in SPEED_PRESETS {
                            if ui.small_button(name).clicked() {
                                if let Some(points) = er_core::keys::speed_preset(key) {
                                    cmds.push(Command::SetSpeedCurve { clip: id.clone(), points });
                                }
                            }
                        }
                        if !c.speed_curve.is_empty() && ui.small_button(format!("{} Стала", icon::X)).clicked() {
                            cmds.push(Command::SetSpeedCurve { clip: id.clone(), points: vec![] });
                        }
                    });
                    if let Some(points) = speed_curve_editor(ui, &c) {
                        live.push((Command::SetSpeedCurve { clip: id.clone(), points }, format!("curve:{id}")));
                    }
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Сповільнення").color(theme::TEXT_DIM)));
                        egui::ComboBox::from_id_salt("interp").selected_text(c.interp.label()).show_ui(ui, |ui| {
                            for m in FrameInterp::ALL {
                                if ui.selectable_label(c.interp == m, m.label()).clicked() {
                                    cmds.push(Command::SetFrameInterp { clip: id.clone(), mode: m });
                                }
                            }
                        });
                    })
                    .response
                    .on_hover_text("Як домальовувати кадри, коли кліп сповільнено. Оптичний потік найплавніший, але рендериться довше.");
                });
                ui.add_space(6.0);
                section(ui, "ЗВУК", |ui| {
                    anim.push(anim_row(ui, &c, Param::Volume, "Гучність", local, inside, 100.0, 0.0..=200.0, "%"));
                    let max = (c.duration.secs() as f32 / 2.0).min(5.0);
                    let (mut fi, mut fo) = (c.fade_in.secs() as f32, c.fade_out.secs() as f32);
                    let a = slider_row(ui, "Поява", &mut fi, 0.0..=max, " с").changed();
                    let b = slider_row(ui, "Згасання", &mut fo, 0.0..=max, " с").changed();
                    if a || b {
                        live.push((
                            Command::SetFades { clip: id.clone(), fade_in: Time::from_secs(fi.round_to(0.05) as f64), fade_out: Time::from_secs(fo.round_to(0.05) as f64) },
                            format!("fade:{id}"),
                        ));
                    }
                    ui.add_space(4.0);
                    if let Some(fx) = self.audio_fx_ui(ui, &c) {
                        live.push((Command::SetAudioFx { clip: id.clone(), fx }, format!("afx:{id}")));
                    }
                });
                let is_video = {
                    let p = &self.editor.lock().unwrap().project;
                    p.find_clip(&id).map(|(ti, _)| p.tracks[ti].kind == TrackKind::Video).unwrap_or(false)
                };
                if is_video {
                    ui.add_space(6.0);
                    section(ui, "КАДР", |ui| {
                        let mut f = c.framing;
                        let mut changed = false;
                        ui.horizontal(|ui| {
                            ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Розміщення").color(theme::TEXT_DIM)));
                            changed |= ui.selectable_value(&mut f.mode, FitMode::Fit, "Вписати").on_hover_text("Увесь кадр, з полями").changed();
                            changed |= ui.selectable_value(&mut f.mode, FitMode::Fill, "Заповнити").on_hover_text("Без полів, краї обрізаються").changed();
                        });
                        changed |= slider_row(ui, "Масштаб", &mut f.zoom, 0.5..=3.0, "x").changed();
                        changed |= slider_row(ui, "Зсув X", &mut f.pan_x, -1.0..=1.0, "").changed();
                        changed |= slider_row(ui, "Зсув Y", &mut f.pan_y, -1.0..=1.0, "").changed();
                        if changed {
                            live.push((Command::SetFraming { clip: id.clone(), framing: f }, format!("frame:{id}")));
                        }
                        if !c.framing.is_default() && ui.small_button(format!("{} Скинути кадр", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                            cmds.push(Command::SetFraming { clip: id.clone(), framing: Framing::default() });
                        }
                    });
                }
                if is_video {
                    ui.add_space(6.0);
                    section(ui, "КОЛІР", |ui| {
                        if let Some(g) = self.color_section(ui, &c, &mut cmds) {
                            live.push((Command::SetGrade { clip: id.clone(), grade: g }, format!("grade:{id}")));
                        }
                    });
                }
                if is_video {
                    ui.add_space(6.0);
                    section(ui, "КОМПОЗИТИНГ", |ui| {
                        self.compose_section(ui, &c, &mut cmds, &mut live);
                    });
                }
                if is_video {
                    ui.add_space(6.0);
                    section(ui, "ТРАНСФОРМАЦІЯ І АНІМАЦІЯ", |ui| {
                        self.anim_section(ui, &c, local, inside, true, &mut anim, &mut cmds);
                    });
                }
                ui.add_space(6.0);
                section(ui, "ПЕРЕХІД НА ВХОДІ", |ui| {
                    let cur = c.transition_in;
                    egui::ComboBox::from_id_salt("tr-kind").selected_text(cur.map(|t| transition_label(t.kind)).unwrap_or("Немає")).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
                        if ui.selectable_label(cur.is_none(), "Немає").clicked() {
                            cmds.push(Command::SetTransition { clip: id.clone(), transition: None });
                        }
                        for (k, name, g) in TRANSITIONS {
                            if ui.selectable_label(cur.map(|t| t.kind) == Some(*k), format!("{g}  {name}")).clicked() {
                                let d = cur.map(|t| t.duration).unwrap_or(Time::from_secs(self.prefs.transition_secs as f64)).min(c.duration);
                                cmds.push(Command::SetTransition { clip: id.clone(), transition: Some(Transition { kind: *k, duration: d }) });
                            }
                        }
                    });
                    if let Some(mut t) = cur {
                        let mut d = t.duration.secs() as f32;
                        if slider_row(ui, "Тривалість", &mut d, 0.1..=(c.duration.secs() as f32).min(3.0), " с").changed() {
                            t.duration = Time::from_secs(d.round_to(0.05) as f64);
                            live.push((Command::SetTransition { clip: id.clone(), transition: Some(t) }, format!("tr:{id}")));
                        }
                    }
                });
                if is_video {
                    ui.add_space(6.0);
                    section(ui, "ЕФЕКТИ", |ui| {
                        if c.effects.is_empty() {
                            hint(ui, "Немає. Додай нижче або у вкладці «Ефекти».");
                        }
                        for (i, e) in c.effects.iter().enumerate() {
                            let mut e2 = e.clone();
                            let mut remove = false;
                            egui::Frame::new().fill(theme::CARD_HI).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(effect_label(e)).strong());
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if icon_button(ui, icon::X, "Прибрати ефект").clicked() {
                                            remove = true;
                                        }
                                    });
                                });
                                match &mut e2 {
                                    Effect::Color { exposure, contrast, saturation, temperature } => {
                                        slider_row(ui, "Яскравість", exposure, -1.0..=1.0, "");
                                        slider_row(ui, "Контраст", contrast, -1.0..=1.0, "");
                                        slider_row(ui, "Насиченість", saturation, -1.0..=1.0, "");
                                        slider_row(ui, "Температура", temperature, -1.0..=1.0, "");
                                    }
                                    Effect::Blur { radius } => {
                                        slider_row(ui, "Сила", radius, 0.0..=30.0, "");
                                    }
                                    Effect::Sharpen { amount } => {
                                        slider_row(ui, "Сила", amount, 0.0..=3.0, "");
                                    }
                                    Effect::Vignette { amount } => {
                                        slider_row(ui, "Сила", amount, 0.0..=1.0, "");
                                    }
                                    Effect::Zoom { from, to } => {
                                        slider_row(ui, "Від", from, 1.0..=2.0, "x");
                                        slider_row(ui, "До", to, 1.0..=2.0, "x");
                                    }
                                    Effect::BlackAndWhite => {}
                                }
                            });
                            if remove {
                                cmds.push(Command::RemoveEffect { clip: id.clone(), index: i });
                            } else if e2 != *e {
                                live.push((Command::UpdateEffect { clip: id.clone(), index: i, effect: e2 }, format!("fx:{id}:{i}")));
                            }
                        }
                        ui.menu_button(format!("{}  Додати ефект", icon::PLUS), |ui| {
                            for (g, name, effect) in effect_presets() {
                                if ui.button(format!("{g}  {name}")).clicked() {
                                    cmds.push(Command::AddEffect { clip: id.clone(), effect });
                                    ui.close();
                                }
                            }
                        });
                    });
                }
            }
            ClipKind::Text { text, style } => {
                section(ui, "ТЕКСТ", |ui| {
                    if self.insp_text.0 != id {
                        self.insp_text = (id.clone(), text.clone());
                    }
                    let r = ui.add(egui::TextEdit::multiline(&mut self.insp_text.1).desired_rows(3).desired_width(f32::INFINITY));
                    if r.changed() && !self.insp_text.1.trim().is_empty() {
                        live.push((Command::EditText { clip: id.clone(), text: Some(self.insp_text.1.clone()), style: None }, format!("text:{id}")));
                    }
                });
                ui.add_space(6.0);
                section(ui, "СТИЛЬ", |ui| {
                    let mut s = style.clone();
                    let mut changed = slider_row(ui, "Розмір", &mut s.size, 12.0..=200.0, "").changed();
                    changed |= slider_row(ui, "Позиція", &mut s.y, 0.05..=0.95, "").on_hover_text("0 — верх кадру, 1 — низ").changed();
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Колір").color(theme::TEXT_DIM)));
                        let mut col = Color32::from_rgba_unmultiplied(s.color[0], s.color[1], s.color[2], s.color[3]);
                        if ui.color_edit_button_srgba(&mut col).changed() {
                            s.color = col.to_srgba_unmultiplied();
                            changed = true;
                        }
                        for preset in [[255, 255, 255, 255], [255, 214, 10, 255], [255, 106, 61, 255], [92, 214, 150, 255], [120, 170, 255, 255], [20, 20, 24, 255]] {
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                            ui.painter().rect_filled(r, CornerRadius::same(9), Color32::from_rgb(preset[0], preset[1], preset[2]));
                            if s.color == preset {
                                ui.painter().rect_stroke(r.expand(2.0), CornerRadius::same(11), Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Outside);
                            }
                            if resp.clicked() {
                                s.color = preset;
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut s.outline, "Обведення").changed();
                        changed |= ui.checkbox(&mut s.background, "Плашка").changed();
                        changed |= ui.checkbox(&mut s.highlight_words, "Підсвітка слів").changed();
                    });
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Вирівнювання").color(theme::TEXT_DIM)));
                        for (a, g, tip) in [(TextAlign::Left, icon::TEXT_ALIGN_LEFT, "Зліва"), (TextAlign::Center, icon::TEXT_ALIGN_CENTER, "По центру"), (TextAlign::Right, icon::TEXT_ALIGN_RIGHT, "Справа")] {
                            if toggle_icon(ui, s.align == a, g, tip).clicked() && s.align != a {
                                s.align = a;
                                changed = true;
                            }
                        }
                    });
                    if s.align != TextAlign::Center {
                        changed |= slider_row(ui, "Відступ", &mut s.margin, 0.0..=0.4, "").on_hover_text("Відстань від краю кадру").changed();
                    }
                    ui.horizontal(|ui| {
                        ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Поява").color(theme::TEXT_DIM)));
                        egui::ComboBox::from_id_salt("text-anim").selected_text(s.anim.label()).show_ui(ui, |ui| {
                            for a in TextAnim::ALL {
                                changed |= ui.selectable_value(&mut s.anim, a, a.label()).changed();
                            }
                        });
                    });
                    if changed {
                        live.push((Command::EditText { clip: id.clone(), text: None, style: Some(s) }, format!("style:{id}")));
                    }
                });
                ui.add_space(6.0);
                section(ui, "АНІМАЦІЯ", |ui| {
                    self.anim_section(ui, &c, local, inside, false, &mut anim, &mut cmds);
                });
            }
        }
        for a in anim.into_iter().flatten() {
            match a {
                AnimOut::Now(cmd) => cmds.push(cmd),
                AnimOut::Live(cmd, key) => live.push((cmd, key)),
            }
        }
        for (cmd, key) in live {
            self.apply_live(cmd, &key);
        }
        for cmd in cmds {
            let dup = matches!(cmd, Command::DuplicateClip { .. });
            let r = self.editor.lock().unwrap().apply(cmd, EditOrigin::User);
            match r {
                Ok(ids) => {
                    self.timeline.flash(&ids);
                    if dup {
                        self.selected = ids.first().cloned();
                    }
                }
                Err(e) => self.toast(e.to_string(), true),
            }
        }
    }

    /// Параметри трансформації з ключовими кадрами + навігація між ключами.
    #[allow(clippy::too_many_arguments)]
    fn anim_section(&mut self, ui: &mut egui::Ui, c: &Clip, local: Time, inside: bool, media: bool, anim: &mut Vec<Option<AnimOut>>, cmds: &mut Vec<Command>) {
        anim.push(anim_row(ui, c, Param::X, "Позиція X", local, inside, 100.0, -100.0..=100.0, "%"));
        anim.push(anim_row(ui, c, Param::Y, "Позиція Y", local, inside, 100.0, -100.0..=100.0, "%"));
        if media {
            anim.push(anim_row(ui, c, Param::Scale, "Масштаб", local, inside, 100.0, 5.0..=400.0, "%"));
            anim.push(anim_row(ui, c, Param::Rotation, "Поворот", local, inside, 1.0, -180.0..=180.0, "°"));
        }
        anim.push(anim_row(ui, c, Param::Opacity, "Непрозорість", local, inside, 100.0, 0.0..=100.0, "%"));
        // Ключі кліпа: перехід до попереднього/наступного, тип переходу.
        let mut times: Vec<Time> = c.keys.values().flatten().map(|k| k.at).collect();
        times.sort();
        times.dedup();
        let eps = er_core::TICKS_PER_SEC / 100;
        ui.horizontal(|ui| {
            let prev = times.iter().rev().find(|t| **t < local - Time(eps)).copied();
            let next = times.iter().find(|t| **t > local + Time(eps)).copied();
            if ui.add_enabled(prev.is_some(), egui::Button::new(icon::CARET_LEFT).small()).on_hover_text("Попередній ключ").clicked() {
                self.seek(c.start + prev.unwrap().max(Time::ZERO));
            }
            ui.label(RichText::new(format!("{} ключ.", times.len())).small().color(theme::TEXT_DIM));
            if ui.add_enabled(next.is_some(), egui::Button::new(icon::CARET_RIGHT).small()).on_hover_text("Наступний ключ").clicked() {
                self.seek(c.start + next.unwrap().min(c.duration - Time(1)));
            }
            let here: Vec<(Param, er_core::Key)> = c.keys.iter().filter_map(|(p, ks)| ks.iter().find(|k| (k.at - local).0.abs() <= eps).map(|k| (*p, *k))).collect();
            if let Some((_, k0)) = here.first() {
                egui::ComboBox::from_id_salt("ease")
                    .selected_text(k0.ease.label())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for e in [Ease::Linear, Ease::Smooth, Ease::Hold] {
                            if ui.selectable_label(k0.ease == e, e.label()).clicked() {
                                for (p, k) in &here {
                                    cmds.push(Command::SetKey { clip: c.id.clone(), param: *p, at: k.at, value: k.value, ease: Some(e) });
                                }
                            }
                        }
                    })
                    .response
                    .on_hover_text("Як значення йде від цього ключа до наступного");
            }
            if !c.keys.is_empty() && ui.small_button(format!("{} Усі", icon::TRASH)).on_hover_text("Прибрати всі ключові кадри кліпа").clicked() {
                cmds.push(Command::ClearKeys { clip: c.id.clone(), param: None });
            }
        });
        if media
            && !c.transform.is_default()
            && !c.keys.keys().any(|p| matches!(p, Param::X | Param::Y | Param::Scale | Param::Rotation))
            && ui.small_button(format!("{} Скинути трансформацію", icon::ARROW_COUNTER_CLOCKWISE)).clicked()
        {
            cmds.push(Command::SetTransform { clip: c.id.clone(), transform: Transform::default() });
        }
        ui.horizontal(|ui| {
            let picking = self.color_pick.as_ref() == Some(&(c.id.clone(), PickTarget::Track));
            if self.follow_running.contains(&c.id) {
                ui.spinner();
                ui.label(RichText::new("Стежу за об'єктом…").color(theme::TEXT_DIM));
            } else if theme::toggle_icon(ui, picking, icon::CROSSHAIR_SIMPLE, "").clicked() {
                self.color_pick = if picking { None } else { Some((c.id.clone(), PickTarget::Track)) };
            }
            ui.label(RichText::new(if picking { "Клікни по об'єкту в прев'ю" } else { "Прив'язати до об'єкта" }).color(if picking { theme::ACCENT } else { theme::TEXT_DIM }))
                .on_hover_text("Трекінг: від плейхеда до кінця кліпа він рухатиметься разом з об'єктом під ним (ключі X/Y)");
        });
        hint(ui, "Ромбик — ключовий кадр під плейхедом. Коли ключі є, повзунок змінює значення в поточному моменті.");
    }

    fn agent_panel(&mut self, ui: &mut egui::Ui) {
        if self.api_key.is_none() {
            egui::Frame::new().fill(theme::ACCENT_SOFT).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Підключи Claude").strong());
                ui.label(RichText::new("Встав API-ключ Anthropic, і агент змонтує відео за твоїм описом.").small());
                if ui.button(format!("{}  Додати ключ", icon::GEAR)).clicked() {
                    self.show_settings = true;
                }
            });
            ui.add_space(6.0);
        }

        if !self.agent.running {
            egui::Frame::new().fill(theme::CARD).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(
                    egui::TextEdit::multiline(&mut self.agent.task)
                        .hint_text("Що змонтувати? Напр.: «30-секундний ролик для Reels з найкращих моментів, прибери паузи, додай субтитри»")
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .frame(egui::Frame::NONE),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.selectable_value(&mut self.prefs.mode, 0, "Сам").on_hover_text("Агент працює від початку до кінця без зупинок");
                    ui.selectable_value(&mut self.prefs.mode, 1, "З планом").on_hover_text("Спершу показує план і чекає твого OK");
                    ui.selectable_value(&mut self.prefs.mode, 2, "Покроково").on_hover_text("Кожна зміна чекає підтвердження");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can = self.api_key.is_some() && !self.agent.task.trim().is_empty() && self.agent.review.is_none();
                        ui.add_enabled_ui(can, |ui| {
                            if primary_button(ui, &format!("{}  Запустити", icon::SPARKLE)).clicked() {
                                self.start_agent();
                            }
                        });
                    });
                });
            });
        } else if let Some(h) = &self.agent.handle {
            let ctl = h.control.clone();
            egui::Frame::new().fill(theme::CARD).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(if self.agent.paused { "На паузі" } else { "Агент монтує…" }).strong().color(theme::AGENT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(format!("{} Стоп", icon::STOP)).clicked() {
                            ctl.stop.store(true, Ordering::Relaxed);
                        }
                        let (g, l) = if self.agent.paused { (icon::PLAY, "Далі") } else { (icon::PAUSE, "Пауза") };
                        if ui.button(format!("{g} {l}")).clicked() {
                            self.agent.paused = !self.agent.paused;
                            ctl.paused.store(self.agent.paused, Ordering::Relaxed);
                        }
                    });
                });
                let mut d = ctl.step_delay_ms.load(Ordering::Relaxed);
                if slider_row(ui, "Темп, мс", &mut d, 0..=2000, "").on_hover_text("Пауза між кроками, щоб встигати стежити").changed() {
                    ctl.step_delay_ms.store(d, Ordering::Relaxed);
                    self.prefs.step_delay_ms = d;
                }
                if self.agent.paused {
                    hint(ui, "Можеш правити таймлайн — агент побачить зміни.");
                }
            });
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.prefs.follow_agent, "Стежити за змінами");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("${:.3}", self.agent.cost)).monospace().color(theme::TEXT_DIM))
                    .on_hover_text(format!("Токени: {} вх. / {} вих.", self.agent.tokens.0, self.agent.tokens.1));
            });
        });

        // Картки, що чекають рішення.
        let mut reply = None;
        let card = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::Frame::new().fill(theme::CARD).stroke(Stroke::new(1.0, theme::AGENT)).corner_radius(CornerRadius::same(10)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui)
            });
        };
        match &self.agent.awaiting {
            Some(Awaiting::Plan) => {
                let fb = &mut self.agent.feedback;
                card(ui, &mut |ui| {
                    ui.label(RichText::new("Погодити план?").strong());
                    ui.add(egui::TextEdit::singleline(fb).hint_text("Що змінити (необов'язково)").desired_width(f32::INFINITY));
                    ui.horizontal(|ui| {
                        if primary_button(ui, &format!("{} Погоджую", icon::CHECK)).clicked() {
                            reply = Some(if fb.trim().is_empty() { UserReply::Approve } else { UserReply::Answer(fb.clone()) });
                        }
                        if ui.button("Переробити").clicked() {
                            reply = Some(UserReply::Reject(Some(fb.clone()).filter(|s| !s.trim().is_empty())));
                        }
                    });
                });
            }
            Some(Awaiting::Step(desc)) => {
                let desc = desc.clone();
                card(ui, &mut |ui| {
                    ui.label(RichText::new("Наступний крок").strong());
                    ui.label(RichText::new(&desc).monospace().small());
                    ui.horizontal(|ui| {
                        if primary_button(ui, &format!("{} Прийняти", icon::CHECK)).clicked() {
                            reply = Some(UserReply::Approve);
                        }
                        if ui.button("Відхилити").clicked() {
                            reply = Some(UserReply::Reject(None));
                        }
                    });
                });
            }
            Some(Awaiting::Ask(q)) => {
                let q = q.clone();
                let fb = &mut self.agent.feedback;
                card(ui, &mut |ui| {
                    ui.label(RichText::new(format!("{}  {q}", icon::ROBOT)).strong());
                    ui.add(egui::TextEdit::singleline(fb).desired_width(f32::INFINITY));
                    if primary_button(ui, &format!("{} Відповісти", icon::PAPER_PLANE_TILT)).clicked() {
                        reply = Some(UserReply::Answer(fb.clone()));
                    }
                });
            }
            None => {}
        }
        if let Some(r) = reply {
            self.reply(r);
        }

        if let Some(run) = self.agent.review {
            let steps = self.editor.lock().unwrap().run_steps(run);
            let mut accept = None;
            card(ui, &mut |ui| {
                ui.label(RichText::new(format!("Агент зробив {steps} змін. Залишити?")).strong());
                ui.horizontal(|ui| {
                    if primary_button(ui, &format!("{} Прийняти все", icon::CHECK)).clicked() {
                        accept = Some(true);
                    }
                    if ui.button(format!("{} Відкотити все", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                        accept = Some(false);
                    }
                });
                hint(ui, "Потім можна правити вручну; Ctrl+Z скасовує по кроку.");
            });
            match accept {
                Some(true) => {
                    self.editor.lock().unwrap().accept_agent_run();
                    self.agent.review = None;
                }
                Some(false) => {
                    self.editor.lock().unwrap().revert_agent_run();
                    self.agent.review = None;
                }
                None => {}
            }
        }

        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt("feed").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            if self.agent.feed.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(icon::SPARKLE).size(32.0).color(theme::TEXT_FAINT));
                    ui.label(RichText::new("Тут буде видно, що робить агент:\nміркування, кожну зміну й підсумок").color(theme::TEXT_FAINT));
                });
            }
            for (i, f) in self.agent.feed.iter().enumerate() {
                match f.kind {
                    FeedKind::Status => {
                        ui.label(RichText::new(&f.text).italics().color(theme::TEXT_FAINT));
                    }
                    FeedKind::Thinking => {
                        egui::CollapsingHeader::new(RichText::new(format!("{}  Міркування", icon::BRAIN)).color(theme::TEXT_DIM)).id_salt(("think", i)).show(ui, |ui| {
                            ui.label(RichText::new(&f.text).small().color(theme::TEXT_DIM));
                        });
                    }
                    FeedKind::Text => {
                        ui.label(&f.text);
                    }
                    FeedKind::Tool => {
                        let (g, col) = match f.ok {
                            None => (icon::DOTS_SIX_VERTICAL, theme::TEXT_DIM),
                            Some(true) => (icon::CHECK, theme::OK),
                            Some(false) => (icon::X, theme::ERR),
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(g).color(col));
                            ui.label(RichText::new(&f.text).color(theme::TEXT));
                        });
                    }
                    FeedKind::Plan => {
                        egui::Frame::new().fill(theme::CARD).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("План").strong().color(theme::AGENT));
                            ui.label(&f.text);
                        });
                    }
                    FeedKind::Error => {
                        ui.label(RichText::new(format!("{}  {}", icon::X, f.text)).color(theme::ERR));
                    }
                    FeedKind::Done => {
                        egui::Frame::new().fill(theme::CARD).stroke(Stroke::new(1.0, theme::OK)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(8)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(format!("{}  Готово", icon::CHECK)).strong().color(theme::OK));
                            ui.label(&f.text);
                        });
                    }
                }
            }
        });
    }

    // ------------------------------------------------------------------ прев'ю

    pub(super) fn preview_panel(&mut self, ui: &mut egui::Ui) {
        let transport_h = 46.0;
        let full = ui.available_size() - Vec2::new(0.0, transport_h);
        let scopes_w = if self.prefs.show_scopes { 270.0f32.min(full.x * 0.4) } else { 0.0 };
        let avail = full - Vec2::new(scopes_w, 0.0);
        let (block, block_resp) = ui.allocate_exact_size(full, Sense::click());
        let area = Rect::from_min_size(block.min, avail);
        if scopes_w > 0.0 {
            let sr = Rect::from_min_max(Pos2::new(area.right() + 6.0, block.top() + 4.0), block.max - Vec2::new(4.0, 4.0));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(sr).layout(Layout::top_down(Align::Min)));
            child.spacing_mut().item_spacing.y = 2.0;
            self.scopes.ui(&mut child, self.preview.last_frame.as_ref(), self.preview.frame_seq);
        }
        let aspect = self.preview_aspect;
        let size = if avail.x / avail.y > aspect { Vec2::new(avail.y * aspect, avail.y) } else { Vec2::new(avail.x, avail.x / aspect) };
        let img = Rect::from_center_size(area.center(), size);
        let painter = ui.painter_at(area);
        painter.rect_filled(img.expand(1.0), CornerRadius::same(4), Color32::from_gray(40));
        painter.rect_filled(img, CornerRadius::ZERO, Color32::BLACK);
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        let dur = self.editor.lock().unwrap().project.duration();
        if let Some(tex) = &self.preview.texture {
            painter.image(tex.id(), img, uv, Color32::WHITE);
        }
        // Вікно вторинної корекції вибраного кліпа — контур поверх прев'ю.
        let sel_grade = self.selected.as_ref().and_then(|id| self.editor.lock().unwrap().project.clip(id).map(|c| c.grade.clone()));
        if let Some(wn) = sel_grade.as_ref().and_then(|g| g.secondary).and_then(|s| s.window) {
            let c = Pos2::new(img.left() + wn.cx * img.width(), img.top() + wn.cy * img.height());
            let (rx, ry) = (wn.w * 0.5 * img.width(), wn.h * 0.5 * img.height());
            let pts: Vec<Pos2> = match wn.shape {
                er_core::WindowShape::Ellipse => (0..64).map(|i| i as f32 / 64.0 * std::f32::consts::TAU).map(|a| c + Vec2::new(a.cos() * rx, a.sin() * ry)).collect(),
                er_core::WindowShape::Rect => vec![c + Vec2::new(-rx, -ry), c + Vec2::new(rx, -ry), c + Vec2::new(rx, ry), c + Vec2::new(-rx, ry)],
            };
            painter.add(egui::Shape::closed_line(pts, Stroke::new(1.5, theme::ACCENT.gamma_multiply(0.9))));
        }
        // Піпетка: клік по кадру бере колір для кваліфікатора.
        if let Some((clip, target)) = self.color_pick.clone() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            if let (true, Some(pos), Some(f)) = (block_resp.clicked(), block_resp.interact_pointer_pos(), self.preview.last_frame.as_ref()) {
                if img.contains(pos) {
                    let x = (((pos.x - img.left()) / img.width()) * f.width as f32) as usize;
                    let y = (((pos.y - img.top()) / img.height()) * f.height as f32) as usize;
                    let i = (y.min(f.height as usize - 1) * f.width as usize + x.min(f.width as usize - 1)) * 4;
                    let rgb = [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2]];
                    let cur = self.editor.lock().unwrap().project.clip(&clip).cloned();
                    match (target, cur) {
                        (PickTarget::Qualifier, Some(c)) => {
                            let mut g = c.grade.clone();
                            if let Some(q) = g.secondary.as_mut().and_then(|s| s.qualifier.as_mut()) {
                                q.color = rgb;
                                self.apply(Command::SetGrade { clip: clip.clone(), grade: g });
                            }
                        }
                        (PickTarget::Track, Some(_)) => {
                            let pt = ((pos.x - img.left()) / img.width(), (pos.y - img.top()) / img.height());
                            self.start_follow(&clip, pt);
                        }
                        (PickTarget::Chroma, Some(c)) => {
                            let key = ChromaKey { color: rgb, ..c.chroma.unwrap_or_default() };
                            self.apply(Command::SetChromaKey { clip: clip.clone(), key: Some(key) });
                        }
                        _ => {}
                    }
                    self.color_pick = None;
                }
            }
        }
        if dur == Time::ZERO {
            painter.text(img.center() - Vec2::new(0.0, 14.0), egui::Align2::CENTER_CENTER, icon::FILM_STRIP, egui::FontId::proportional(36.0), theme::TEXT_FAINT);
            painter.text(img.center() + Vec2::new(0.0, 18.0), egui::Align2::CENTER_CENTER, "Імпортуй відео або попроси агента", egui::FontId::proportional(13.0), theme::TEXT_FAINT);
        }

        // Транспорт.
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.set_height(transport_h - 6.0);
            let w = ui.available_width();
            ui.label(RichText::new(format!("{}", self.playhead)).monospace().size(14.0).color(theme::TEXT));
            ui.label(RichText::new(format!("/ {dur}")).monospace().color(theme::TEXT_FAINT));
            let left_used = 150.0;
            ui.add_space(((w - 230.0) / 2.0 - left_used).max(8.0));
            let frame = self.frame_len();
            if icon_button(ui, icon::SKIP_BACK, "На початок (Home)").clicked() {
                self.seek(Time::ZERO);
            }
            if icon_button(ui, icon::CARET_LEFT, "Кадр назад (←)").clicked() {
                self.seek((self.playhead - frame).max(Time::ZERO));
            }
            let playing = self.playing.is_some();
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
            let fill = if resp.hovered() { theme::ACCENT.gamma_multiply(1.15) } else { theme::ACCENT };
            ui.painter().circle_filled(r.center(), 18.0, fill);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, if playing { icon::PAUSE } else { icon::PLAY }, egui::FontId::proportional(18.0), Color32::WHITE);
            if resp.on_hover_text("Відтворити / пауза (Пробіл)").clicked() {
                self.toggle_play();
            }
            if icon_button(ui, icon::CARET_RIGHT, "Кадр вперед (→)").clicked() {
                self.seek(self.playhead + frame);
            }
            if icon_button(ui, icon::SKIP_FORWARD, "У кінець (End)").clicked() {
                self.seek(dur);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let s = self.editor.lock().unwrap().project.settings.clone();
                let cur = match (s.width, s.height) {
                    (1920, 1080) => "16:9",
                    (1080, 1920) => "9:16",
                    (1080, 1080) => "1:1",
                    (1080, 1350) => "4:5",
                    _ => "свій",
                };
                egui::ComboBox::from_id_salt("aspect").selected_text(format!("{}  {cur}", icon::CORNERS_OUT)).width(96.0).show_ui(ui, |ui| {
                    for (label, w, h) in [("16:9  YouTube", 1920, 1080), ("9:16  Reels, TikTok, Shorts", 1080, 1920), ("1:1  Квадрат", 1080, 1080), ("4:5  Стрічка", 1080, 1350)] {
                        if ui.selectable_label(s.width == w && s.height == h, label).clicked() {
                            let mut s2 = s.clone();
                            s2.width = w;
                            s2.height = h;
                            self.apply(Command::SetSettings { settings: s2 });
                        }
                    }
                });
                if crate::theme::toggle_icon(ui, self.show_mixer, icon::SLIDERS_HORIZONTAL, "Мікшер: гучність, панорама, соло, дакінг доріжок").clicked() {
                    self.show_mixer = !self.show_mixer;
                }
                if toggle_icon(ui, self.prefs.show_scopes, icon::CHART_BAR, "Скопи кольору: гістограма, парейд, хвиля, вектороскоп").clicked() {
                    self.prefs.show_scopes = !self.prefs.show_scopes;
                }
                let on = self.prefs.preview_audio;
                let tip = match (&self.audio.error, on) {
                    (Some(e), _) => format!("Звук недоступний: {e}"),
                    (None, true) => "Звук у прев'ю увімкнено".into(),
                    (None, false) => "Звук у прев'ю вимкнено".into(),
                };
                if icon_button(ui, if on && self.audio.available() { icon::SPEAKER_HIGH } else { icon::SPEAKER_X }, &tip).clicked() {
                    self.prefs.preview_audio = !on;
                    self.restart_audio();
                }
            });
        });
    }

    // ------------------------------------------------------------------ таймлайн

    pub(super) fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        // Панель інструментів.
        egui::Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for t in timeline::Tool::ALL {
                    if toggle_icon(ui, self.timeline.tool == t, t.glyph(), t.label()).clicked() {
                        self.timeline.tool = t;
                    }
                }
                ui.separator();
                let has_sel = self.selected.is_some();
                if icon_button(ui, icon::SCISSORS, "Розрізати під плейхедом (S)").clicked() {
                    self.split_at_playhead();
                }
                ui.add_enabled_ui(has_sel, |ui| {
                    if icon_button(ui, icon::COPY, "Дублювати (Ctrl+D)").clicked() {
                        self.duplicate_selected();
                    }
                    if icon_button(ui, icon::TRASH, "Видалити зі зсувом (Delete)").clicked() {
                        self.delete_selected();
                    }
                });
                ui.separator();
                ui.menu_button(RichText::new(icon::PLUS).size(17.0), |ui| {
                    for (kind, g, label) in [(TrackKind::Video, icon::FILM_STRIP, "Відео"), (TrackKind::Audio, icon::MUSIC_NOTES, "Аудіо"), (TrackKind::Text, icon::TEXT_T, "Текст")] {
                        if ui.button(format!("{g}  {label}")).clicked() {
                            self.apply(Command::AddTrack { kind, name: None, index: None });
                            ui.close();
                        }
                    }
                });
                if icon_button(ui, icon::TEXT_T, "Додати текст під плейхедом").clicked() {
                    self.add_text("Текст", TextStyle::default(), 3.0);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if icon_button(ui, icon::CORNERS_OUT, "Показати весь проєкт").clicked() {
                        let d = self.editor.lock().unwrap().project.duration();
                        self.timeline.fit(d, self.tl_width);
                    }
                    if icon_button(ui, icon::MAGNIFYING_GLASS_PLUS, "Наблизити (Ctrl+колесо)").clicked() {
                        self.timeline.zoom_by(1.4);
                    }
                    let mut z = self.timeline.zoom.ln();
                    ui.spacing_mut().slider_width = 110.0;
                    if ui.add(egui::Slider::new(&mut z, 2.0f32.ln()..=800.0f32.ln()).show_value(false)).changed() {
                        let f = z.exp() / self.timeline.zoom;
                        self.timeline.zoom_by(f);
                    }
                    if icon_button(ui, icon::MAGNIFYING_GLASS_MINUS, "Віддалити").clicked() {
                        self.timeline.zoom_by(1.0 / 1.4);
                    }
                    ui.separator();
                    let snap = self.timeline.snap;
                    if toggle_icon(ui, snap, icon::MAGNET, if snap { "Магніт увімкнено: кліпи прилипають до країв і плейхеда" } else { "Магніт вимкнено" }).clicked()
                    {
                        self.timeline.snap = !snap;
                    }
                });
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, theme::BORDER));

        let project = self.editor.lock().unwrap().project.clone();
        let actions = egui::ScrollArea::vertical()
            .id_salt("tl-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| self.timeline.ui(ui, &project, self.playhead, self.selected.as_deref(), &mut self.tl_width, &self.cache))
            .inner;
        for a in actions {
            match a {
                timeline::Action::Seek(t) => self.seek(t),
                timeline::Action::Select(s) => {
                    if s.is_some() && !self.agent.running && self.agent.awaiting.is_none() {
                        self.right_tab = RightTab::Props;
                    }
                    self.selected = s;
                }
                timeline::Action::Move { clip, track, start } => {
                    self.apply(Command::MoveClip { clip, track, start });
                }
                timeline::Action::Trim { clip, start, end } => {
                    self.apply(Command::TrimClip { clip, start, end });
                }
                timeline::Action::TrackBlend { track, mode } => {
                    self.apply(Command::SetTrackBlend { track, mode });
                }
                timeline::Action::TrackState { track, muted, hidden, locked } => {
                    self.apply(Command::SetTrackState { track, muted, hidden, locked });
                }
                timeline::Action::SplitAt { clip, at } => {
                    self.apply(Command::SplitClip { clip, at });
                }
                timeline::Action::Ripple { clip, start, end } => {
                    self.apply(Command::RippleTrim { clip, start, end });
                }
                timeline::Action::Roll { clip, at } => {
                    self.apply(Command::RollEdit { clip, at });
                }
                timeline::Action::Slip { clip, delta } => {
                    self.apply(Command::Slip { clip, delta });
                }
                timeline::Action::Slide { clip, delta } => {
                    self.apply(Command::Slide { clip, delta });
                }
                timeline::Action::Stretch { clip, start, end } => {
                    self.apply(Command::RateStretch { clip, start, end });
                }
                timeline::Action::MoveToNewTrack { clip, start } => {
                    let kind = {
                        let p = &self.editor.lock().unwrap().project;
                        p.find_clip(&clip).map(|(ti, _)| p.tracks[ti].kind)
                    };
                    if let Some(kind) = kind {
                        let r = self.editor.lock().unwrap().apply(Command::AddTrack { kind, name: None, index: None }, EditOrigin::User);
                        if let Some(t) = r.ok().and_then(|v| v.first().cloned()) {
                            if !self.apply(Command::MoveClip { clip, track: Some(t.clone()), start }) {
                                self.editor.lock().unwrap().undo();
                            }
                        }
                    }
                }
                timeline::Action::DropNewTrack { asset, at } => {
                    let video = self.editor.lock().unwrap().project.asset(&asset).map(|a| a.has_video).unwrap_or(false);
                    let kind = if video { TrackKind::Video } else { TrackKind::Audio };
                    let r = self.editor.lock().unwrap().apply(Command::AddTrack { kind, name: None, index: None }, EditOrigin::User);
                    if let Some(t) = r.ok().and_then(|v| v.first().cloned()) {
                        self.add_asset(&asset, Some(t), Some(at));
                    }
                }
                timeline::Action::RenameTrack(t) => {
                    let name = self.editor.lock().unwrap().project.track(&t).map(|t| t.name.clone()).unwrap_or_default();
                    self.rename_track = Some((t, name));
                }
                timeline::Action::MoveTrack { track, index } => {
                    self.apply(Command::MoveTrack { track, index });
                }
                timeline::Action::RemoveTrack(t) => {
                    if self.apply(Command::RemoveTrack { track: t }) {
                        self.toast("Доріжку видалено (Ctrl+Z — повернути)", false);
                    }
                }
                timeline::Action::AddTrack(kind) => {
                    self.apply(Command::AddTrack { kind, name: None, index: None });
                }
                timeline::Action::Drop { asset, track, at } => self.add_asset(&asset, Some(track), Some(at)),
                timeline::Action::Split(clip) => {
                    self.apply(Command::SplitClip { clip, at: self.playhead });
                }
                timeline::Action::Duplicate(clip) => {
                    self.selected = Some(clip);
                    self.duplicate_selected();
                }
                timeline::Action::Delete(clip) => {
                    self.selected = Some(clip);
                    self.delete_selected();
                }
                timeline::Action::Lock(clip, locked) => {
                    self.apply(Command::SetClipLocked { clip, locked });
                }
            }
        }
    }
}

trait RoundTo {
    fn round_to(self, step: f32) -> f32;
}

impl RoundTo for f32 {
    fn round_to(self, step: f32) -> f32 {
        (self / step).round() * step
    }
}
