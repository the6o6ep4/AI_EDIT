//! Таймлайн: лінійка, доріжки, кліпи з мініатюрами й хвилями, плейхед.
//! Перетягування, обрізання країв, магніт (прилипання до країв і плейхеда), drag & drop з медіатеки.

use crate::media_cache::{MediaCache, WAVE_PER_SEC};
use crate::theme::{self, icon};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use er_core::{BlendMode, Clip, ClipKind, EditOrigin, Project, Time, TrackKind};
use std::collections::HashMap;
use std::time::Instant;

pub const HEADER_W: f32 = 132.0;
const RULER_H: f32 = 26.0;
const EDGE: f32 = 7.0;
const SNAP_PX: f32 = 9.0;
/// Зона під доріжками: кинь сюди кліп або файл — створиться нова доріжка.
const NEW_ZONE_H: f32 = 40.0;

/// Вміст, який перетягують з медіатеки.
#[derive(Clone)]
pub struct MediaDrag {
    pub asset: String,
    pub has_video: bool,
    pub duration: Time,
}

/// Інструмент таймлайну.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    /// Виділення: рух кліпів, обрізання країв.
    Select,
    /// Лезо: клік розрізає кліп.
    Razor,
    /// Обрізання зі зсувом наступних кліпів.
    Ripple,
    /// Зміщення стику між двома кліпами.
    Roll,
    /// Прокрутка вмісту в тих самих межах.
    Slip,
    /// Ковзання кліпа між сусідами.
    Slide,
    /// Зміна швидкості розтягуванням.
    Stretch,
}

impl Tool {
    pub const ALL: [Tool; 7] = [Tool::Select, Tool::Razor, Tool::Ripple, Tool::Roll, Tool::Slip, Tool::Slide, Tool::Stretch];

    pub fn glyph(self) -> &'static str {
        match self {
            Tool::Select => icon::CURSOR,
            Tool::Razor => icon::KNIFE,
            Tool::Ripple => icon::ARROW_LINE_LEFT,
            Tool::Roll => icon::ARROWS_HORIZONTAL,
            Tool::Slip => icon::ARROWS_OUT_LINE_HORIZONTAL,
            Tool::Slide => icon::ARROWS_LEFT_RIGHT,
            Tool::Stretch => icon::GAUGE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Виділення (V): рух і обрізання кліпів",
            Tool::Razor => "Лезо (C): клік розрізає кліп",
            Tool::Ripple => "Обрізання зі зсувом (B): тягни край, наступні кліпи підтягнуться",
            Tool::Roll => "Зміщення стику (N): тягни межу між двома кліпами",
            Tool::Slip => "Прокрутка (Y): тягни кліп, щоб змінити фрагмент у тих самих межах",
            Tool::Slide => "Ковзання (U): тягни кліп між сусідами",
            Tool::Stretch => "Розтягування швидкості (R): тягни край, швидкість зміниться",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Move,
    TrimLeft,
    TrimRight,
    Slip,
    Slide,
    /// Стик після `clip`.
    Roll,
}

#[derive(Clone)]
struct Drag {
    clip: String,
    mode: DragMode,
    orig_start: Time,
    orig_end: Time,
    track_idx: usize,
    grab: f32,
    tool: Tool,
}

pub struct TimelineState {
    /// Пікселів на секунду.
    pub zoom: f32,
    pub scroll: f32,
    pub snap: bool,
    pub tool: Tool,
    drag: Option<Drag>,
    /// Підсвічування змінених кліпів (поки агент працює).
    pub flashes: HashMap<String, Instant>,
}

impl Default for TimelineState {
    fn default() -> Self {
        TimelineState { zoom: 60.0, scroll: 0.0, snap: true, tool: Tool::Select, drag: None, flashes: HashMap::new() }
    }
}

pub enum Action {
    Seek(Time),
    Select(Option<String>),
    Move {
        clip: String,
        track: Option<String>,
        start: Time,
    },
    Trim {
        clip: String,
        start: Option<Time>,
        end: Option<Time>,
    },
    Drop {
        asset: String,
        track: String,
        at: Time,
    },
    Split(String),
    Duplicate(String),
    Delete(String),
    Lock(String, bool),
    SplitAt {
        clip: String,
        at: Time,
    },
    Ripple {
        clip: String,
        start: Option<Time>,
        end: Option<Time>,
    },
    Roll {
        clip: String,
        at: Time,
    },
    Slip {
        clip: String,
        delta: Time,
    },
    Slide {
        clip: String,
        delta: Time,
    },
    Stretch {
        clip: String,
        start: Option<Time>,
        end: Option<Time>,
    },
    /// Перенести кліп на нову доріжку (відпущено нижче за всі доріжки).
    MoveToNewTrack {
        clip: String,
        start: Time,
    },
    DropNewTrack {
        asset: String,
        at: Time,
    },
    TrackState {
        track: String,
        muted: Option<bool>,
        hidden: Option<bool>,
        locked: Option<bool>,
    },
    RenameTrack(String),
    MoveTrack {
        track: String,
        index: usize,
    },
    RemoveTrack(String),
    AddTrack(TrackKind),
    TrackBlend {
        track: String,
        mode: BlendMode,
    },
}

fn row_h(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Video => 66.0,
        TrackKind::Audio => 48.0,
        TrackKind::Text => 30.0,
    }
}

impl TimelineState {
    fn x_of(&self, t: Time, left: f32) -> f32 {
        left + t.secs() as f32 * self.zoom - self.scroll
    }

    fn t_of(&self, x: f32, left: f32) -> Time {
        Time::from_secs(((x - left + self.scroll) / self.zoom).max(0.0) as f64)
    }

    pub fn flash(&mut self, ids: &[String]) {
        let now = Instant::now();
        for id in ids {
            self.flashes.insert(id.clone(), now);
        }
    }

    /// Прокрутити так, щоб момент `t` було видно.
    pub fn reveal(&mut self, t: Time, width: f32) {
        let x = t.secs() as f32 * self.zoom;
        let view = (width - HEADER_W).max(100.0);
        if x < self.scroll || x > self.scroll + view - 40.0 {
            self.scroll = (x - view * 0.3).max(0.0);
        }
    }

    /// Масштаб так, щоб увесь проєкт вліз у ширину.
    pub fn fit(&mut self, duration: Time, width: f32) {
        let view = (width - HEADER_W - 40.0).max(100.0);
        self.zoom = (view / duration.secs().max(1.0) as f32).clamp(2.0, 800.0);
        self.scroll = 0.0;
    }

    pub fn zoom_by(&mut self, factor: f32) {
        let center = self.scroll / self.zoom;
        self.zoom = (self.zoom * factor).clamp(2.0, 800.0);
        self.scroll = (center * self.zoom).max(0.0);
    }

    /// Найближча точка прилипання в межах порогу (у пікселях).
    fn snap_to(&self, t: Time, targets: &[Time]) -> Option<Time> {
        if !self.snap {
            return None;
        }
        targets.iter().map(|x| (*x, ((x.secs() - t.secs()) as f32 * self.zoom).abs())).filter(|(_, d)| *d < SNAP_PX).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(x, _)| x)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Project, playhead: Time, selected: Option<&str>, last_width: &mut f32, cache: &MediaCache) -> Vec<Action> {
        let mut actions = vec![];
        let height: f32 = RULER_H + p.tracks.iter().map(|t| row_h(t.kind) + 4.0).sum::<f32>() + 10.0 + NEW_ZONE_H;
        let width = ui.available_width();
        *last_width = width;
        let (rect, bg) = ui.allocate_exact_size(Vec2::new(width, height.max(ui.available_height())), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let left = rect.left() + HEADER_W;
        let fps = (p.settings.fps_num, p.settings.fps_den);
        let frame_snap = |t: Time| t.snap_to_frame(fps.0, fps.1);

        // Масштаб і прокрутка колесом.
        if bg.contains_pointer() {
            let (scroll, zoom_delta, modifiers) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers));
            if modifiers.ctrl || zoom_delta != 1.0 {
                let anchor = ui.input(|i| i.pointer.hover_pos()).map(|p| p.x).unwrap_or(left);
                let t = self.t_of(anchor, left);
                let factor = if zoom_delta != 1.0 { zoom_delta } else { (1.0 + scroll.y * 0.002).clamp(0.5, 2.0) };
                self.zoom = (self.zoom * factor).clamp(2.0, 800.0);
                self.scroll = (t.secs() as f32 * self.zoom - (anchor - left)).max(0.0);
            } else {
                self.scroll = (self.scroll - scroll.x - scroll.y).max(0.0);
            }
        }

        painter.rect_filled(rect, CornerRadius::ZERO, theme::BG);

        // Лінійка.
        let ruler = Rect::from_min_max(Pos2::new(left, rect.top()), Pos2::new(rect.right(), rect.top() + RULER_H));
        painter.rect_filled(ruler, CornerRadius::ZERO, theme::PANEL);
        let step = nice_step(90.0 / self.zoom);
        let minor = step / 5.0;
        let first = (self.scroll / self.zoom / minor).floor() * minor;
        let mut s = first;
        let mut n = (first / minor).round() as i64;
        while self.x_of(Time::from_secs(s as f64), left) < rect.right() {
            let x = self.x_of(Time::from_secs(s as f64), left);
            if x >= left {
                let major = n % 5 == 0;
                let h = if major { 10.0 } else { 4.0 };
                painter.line_segment([Pos2::new(x, ruler.bottom() - h), Pos2::new(x, ruler.bottom())], Stroke::new(1.0, if major { theme::TEXT_FAINT } else { theme::BORDER }));
                if major {
                    painter.text(Pos2::new(x + 4.0, ruler.top() + 4.0), Align2::LEFT_TOP, ruler_label(s), FontId::proportional(10.5), theme::TEXT_DIM);
                }
            }
            s += minor;
            n += 1;
        }
        let ruler_resp = ui.interact(ruler, ui.scope_id().with("ruler"), Sense::click_and_drag());
        if ruler_resp.clicked() || ruler_resp.dragged() {
            if let Some(pos) = ruler_resp.interact_pointer_pos() {
                actions.push(Action::Seek(frame_snap(self.t_of(pos.x, left))));
            }
        }
        if ruler_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Маркери.
        for m in &p.markers {
            let x = self.x_of(m.at, left);
            if x >= left && x <= rect.right() {
                let col = if matches!(m.origin, EditOrigin::Agent { .. }) { theme::AGENT } else { theme::WARN };
                painter.add(Shape::convex_polygon(vec![Pos2::new(x - 5.0, ruler.top()), Pos2::new(x + 5.0, ruler.top()), Pos2::new(x, ruler.top() + 9.0)], col, Stroke::NONE));
                let r = Rect::from_center_size(Pos2::new(x, ruler.top() + 5.0), Vec2::splat(12.0));
                ui.interact(r, ui.scope_id().with(&m.id), Sense::hover()).on_hover_text(&m.label);
            }
        }

        // Точки прилипання: краї всіх кліпів, плейхед, початок.
        let dragging = self.drag.as_ref().map(|d| d.clip.clone());
        let mut targets: Vec<Time> = vec![Time::ZERO, playhead];
        for t in &p.tracks {
            for c in &t.clips {
                if Some(&c.id) != dragging.as_ref() {
                    targets.push(c.start);
                    targets.push(c.end());
                }
            }
        }
        let mut snap_line: Option<Time> = None;

        // Доріжки.
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut y = ruler.bottom() + 4.0;
        let mut row_rects = vec![];
        let now = Instant::now();
        let mut clip_hit = false;
        for (ti, tr) in p.tracks.iter().enumerate() {
            let h = row_h(tr.kind);
            let row = Rect::from_min_max(Pos2::new(left, y), Pos2::new(rect.right(), y + h));
            row_rects.push((ti, row));
            painter.rect_filled(row, CornerRadius::ZERO, Color32::from_rgb(18, 19, 24));

            // Заголовок доріжки.
            let head = Rect::from_min_max(Pos2::new(rect.left() + 4.0, y), Pos2::new(left - 4.0, y + h));
            painter.rect_filled(head, CornerRadius::same(6), theme::CARD);
            let (glyph, accent) = match tr.kind {
                TrackKind::Video => (icon::FILM_STRIP, theme::CLIP_VIDEO),
                TrackKind::Audio => (icon::MUSIC_NOTES, theme::CLIP_AUDIO),
                TrackKind::Text => (icon::TEXT_T, theme::CLIP_TEXT),
            };
            painter.rect_filled(Rect::from_min_size(head.left_top(), Vec2::new(3.0, h)), CornerRadius::same(2), accent);
            let name_pos = if h > 40.0 { head.left_top() + Vec2::new(10.0, 7.0) } else { Pos2::new(head.left() + 10.0, head.center().y - 7.0) };
            painter.text(name_pos, Align2::LEFT_TOP, format!("{glyph}  {}", tr.name), FontId::proportional(12.0), theme::TEXT);
            // Меню доріжки (правий клік по заголовку).
            let head_resp = ui.interact(head, ui.scope_id().with(("head", &tr.id)), Sense::click());
            if head_resp.double_clicked() {
                actions.push(Action::RenameTrack(tr.id.clone()));
            }
            let n_tracks = p.tracks.len();
            head_resp.on_hover_text("Правий клік — меню доріжки, подвійний — перейменувати").context_menu(|ui| {
                if ui.button(format!("{}  Перейменувати", icon::PENCIL_SIMPLE)).clicked() {
                    actions.push(Action::RenameTrack(tr.id.clone()));
                    ui.close();
                }
                if ui.add_enabled(ti > 0, egui::Button::new(format!("{}  Вище", icon::CARET_UP))).clicked() {
                    actions.push(Action::MoveTrack { track: tr.id.clone(), index: ti - 1 });
                    ui.close();
                }
                if ui.add_enabled(ti + 1 < n_tracks, egui::Button::new(format!("{}  Нижче", icon::CARET_DOWN))).clicked() {
                    actions.push(Action::MoveTrack { track: tr.id.clone(), index: ti + 1 });
                    ui.close();
                }
                let (g, l) = if tr.locked { (icon::LOCK_OPEN, "Розблокувати") } else { (icon::LOCK, "Заблокувати") };
                if ui.button(format!("{g}  {l}")).clicked() {
                    actions.push(Action::TrackState { track: tr.id.clone(), muted: None, hidden: None, locked: Some(!tr.locked) });
                    ui.close();
                }
                if tr.kind == TrackKind::Video {
                    ui.menu_button(format!("{}  Накладання: {}", icon::STACK, tr.blend.label()), |ui| {
                        for m in BlendMode::ALL {
                            if ui.selectable_label(tr.blend == m, m.label()).clicked() {
                                actions.push(Action::TrackBlend { track: tr.id.clone(), mode: m });
                                ui.close();
                            }
                        }
                    });
                }
                ui.separator();
                for (kind, g, l) in
                    [(TrackKind::Video, icon::FILM_STRIP, "Нова відеодоріжка"), (TrackKind::Audio, icon::MUSIC_NOTES, "Нова аудіодоріжка"), (TrackKind::Text, icon::TEXT_T, "Нова текстова доріжка")]
                {
                    if ui.button(format!("{g}  {l}")).clicked() {
                        actions.push(Action::AddTrack(kind));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(egui::RichText::new(format!("{}  Видалити доріжку", icon::TRASH)).color(theme::ERR)).clicked() {
                    actions.push(Action::RemoveTrack(tr.id.clone()));
                    ui.close();
                }
            });
            if tr.locked {
                painter.rect_filled(row, CornerRadius::ZERO, Color32::from_black_alpha(60));
            }
            let mut bx = head.right() - 24.0;
            let by = if h > 40.0 { head.bottom() - 24.0 } else { head.center().y - 10.0 };
            {
                let b = Rect::from_min_size(Pos2::new(bx, by), Vec2::splat(20.0));
                let r = ui.interact(b, ui.scope_id().with(("lock", &tr.id)), Sense::click());
                let col = if r.hovered() {
                    Color32::WHITE
                } else if tr.locked {
                    theme::ACCENT
                } else {
                    theme::TEXT_FAINT
                };
                painter.text(b.center(), Align2::CENTER_CENTER, if tr.locked { icon::LOCK } else { icon::LOCK_OPEN }, FontId::proportional(14.0), col);
                if r.on_hover_text(if tr.locked { "Розблокувати доріжку" } else { "Заблокувати доріжку від змін" }).clicked() {
                    actions.push(Action::TrackState { track: tr.id.clone(), muted: None, hidden: None, locked: Some(!tr.locked) });
                }
                bx -= 24.0;
            }
            if tr.kind != TrackKind::Audio {
                let b = Rect::from_min_size(Pos2::new(bx, by), Vec2::splat(20.0));
                let r = ui.interact(b, ui.scope_id().with(("hide", &tr.id)), Sense::click());
                let col = if r.hovered() {
                    Color32::WHITE
                } else if tr.hidden {
                    theme::ACCENT
                } else {
                    theme::TEXT_DIM
                };
                painter.text(b.center(), Align2::CENTER_CENTER, if tr.hidden { icon::EYE_SLASH } else { icon::EYE }, FontId::proportional(15.0), col);
                if r.on_hover_text(if tr.hidden { "Показати доріжку" } else { "Сховати доріжку" }).clicked() {
                    actions.push(Action::TrackState { track: tr.id.clone(), muted: None, hidden: Some(!tr.hidden), locked: None });
                }
                bx -= 24.0;
            }
            if tr.kind != TrackKind::Text {
                let b = Rect::from_min_size(Pos2::new(bx, by), Vec2::splat(20.0));
                let r = ui.interact(b, ui.scope_id().with(("mute", &tr.id)), Sense::click());
                let col = if r.hovered() {
                    Color32::WHITE
                } else if tr.muted {
                    theme::ACCENT
                } else {
                    theme::TEXT_DIM
                };
                painter.text(b.center(), Align2::CENTER_CENTER, if tr.muted { icon::SPEAKER_X } else { icon::SPEAKER_HIGH }, FontId::proportional(15.0), col);
                if r.on_hover_text(if tr.muted { "Увімкнути звук" } else { "Вимкнути звук доріжки" }).clicked() {
                    actions.push(Action::TrackState { track: tr.id.clone(), muted: Some(!tr.muted), hidden: None, locked: None });
                }
            }

            for c in &tr.clips {
                let (mut x0, mut x1) = (self.x_of(c.start, left), self.x_of(c.end(), left));
                if let Some(d) = &self.drag {
                    if d.clip == c.id {
                        if let Some(pp) = pointer {
                            let (start, end) = self.drag_result(d, pp.x, left, &targets, &mut snap_line);
                            x0 = self.x_of(start, left);
                            x1 = self.x_of(end, left);
                        }
                    }
                }
                if x1 < left || x0 > rect.right() {
                    continue;
                }
                let full = Rect::from_min_max(Pos2::new(x0, y + 2.0), Pos2::new(x1, y + h - 2.0));
                let cr = full.intersect(Rect::from_min_max(Pos2::new(left, y), Pos2::new(rect.right(), y + h)));
                let ghost = self.drag.as_ref().map(|d| d.clip == c.id).unwrap_or(false);
                self.paint_clip(&painter.with_clip_rect(cr), p, c, tr.kind, full, cache);
                if ghost {
                    painter.rect_filled(cr, CornerRadius::same(6), Color32::from_white_alpha(18));
                    if let (Some(d), Some(pp)) = (&self.drag, pointer) {
                        if d.mode == DragMode::Slip {
                            let dx = (pp.x - left + self.scroll - d.grab) / self.zoom - d.orig_start.secs() as f32;
                            painter.text(cr.center(), Align2::CENTER_CENTER, format!("вміст {:+.2} с", -dx), FontId::proportional(13.0), Color32::WHITE);
                        }
                    }
                }

                // Рамка: спалах — жовта, вибраний — акцент, агент — фіолетова.
                let flash = self.flashes.get(&c.id).map(|t| now.duration_since(*t).as_secs_f32()).filter(|s| *s < 1.6);
                let stroke = if let Some(s) = flash {
                    Stroke::new(3.0, Color32::from_rgba_unmultiplied(255, 220, 60, (255.0 * (1.0 - s / 1.6)) as u8))
                } else if selected == Some(c.id.as_str()) {
                    Stroke::new(2.0, Color32::WHITE)
                } else if matches!(c.origin, EditOrigin::Agent { .. }) {
                    Stroke::new(1.5, theme::AGENT)
                } else {
                    Stroke::new(1.0, Color32::from_black_alpha(160))
                };
                painter.rect_stroke(cr, CornerRadius::same(6), stroke, StrokeKind::Inside);
                if selected == Some(c.id.as_str()) {
                    // Ручки обрізання.
                    for hx in [cr.left() + 3.0, cr.right() - 3.0] {
                        painter.line_segment([Pos2::new(hx, cr.center().y - 8.0), Pos2::new(hx, cr.center().y + 8.0)], Stroke::new(3.0, Color32::WHITE));
                    }
                }

                let resp = ui.interact(cr, ui.scope_id().with(("clip", &c.id)), Sense::click_and_drag());
                let hover_x = resp.hover_pos().map(|p| p.x);
                let near_l = hover_x.map(|x| x - cr.left() < EDGE).unwrap_or(false);
                let near_r = hover_x.map(|x| cr.right() - x < EDGE).unwrap_or(false);
                let locked = c.locked || tr.locked;
                let tool = self.tool;
                let edge = near_l || near_r;
                if resp.hovered() && self.drag.is_none() {
                    ui.ctx().set_cursor_icon(match tool {
                        _ if locked => egui::CursorIcon::NotAllowed,
                        Tool::Razor => egui::CursorIcon::Crosshair,
                        Tool::Select if edge => egui::CursorIcon::ResizeHorizontal,
                        Tool::Ripple | Tool::Stretch if edge => egui::CursorIcon::ResizeHorizontal,
                        Tool::Roll if edge => egui::CursorIcon::ResizeColumn,
                        Tool::Slip | Tool::Slide => egui::CursorIcon::ResizeHorizontal,
                        _ => egui::CursorIcon::Grab,
                    });
                }
                // Лезо: лінія розрізу під курсором.
                if tool == Tool::Razor {
                    if let Some(hx) = hover_x {
                        let mut t = frame_snap(self.t_of(hx, left));
                        if let Some(s) = self.snap_to(t, &targets) {
                            t = s;
                        }
                        let x = self.x_of(t, left);
                        painter.line_segment([Pos2::new(x, cr.top() - 2.0), Pos2::new(x, cr.bottom() + 2.0)], Stroke::new(2.0, theme::ACCENT));
                        if resp.clicked() && !locked && t > c.start && t < c.end() {
                            clip_hit = true;
                            actions.push(Action::SplitAt { clip: c.id.clone(), at: t });
                        }
                    }
                } else if resp.clicked() {
                    clip_hit = true;
                    actions.push(Action::Select(Some(c.id.clone())));
                }
                if resp.drag_started() && !locked && tool != Tool::Razor {
                    clip_hit = true;
                    // Місце натискання (а не поточне: поки спрацює поріг перетягування, курсор уже зсунувся).
                    let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
                    let grab = origin.map(|p| p.x - x0).unwrap_or(0.0);
                    let near_l = origin.map(|p| p.x - cr.left() < EDGE).unwrap_or(near_l);
                    let near_r = origin.map(|p| cr.right() - p.x < EDGE).unwrap_or(near_r);
                    let mut target = c.clone();
                    let mode = match tool {
                        Tool::Select | Tool::Ripple | Tool::Stretch => {
                            if near_l {
                                Some(DragMode::TrimLeft)
                            } else if near_r {
                                Some(DragMode::TrimRight)
                            } else {
                                Some(DragMode::Move)
                            }
                        }
                        Tool::Slip => Some(DragMode::Slip),
                        Tool::Slide => Some(DragMode::Slide),
                        Tool::Roll => {
                            // Стик ліворуч від кліпа належить попередньому суміжному.
                            if near_l {
                                tr.clips.iter().find(|o| o.id != c.id && (o.end() - c.start).0.abs() < 1_000_000).map(|o| {
                                    target = o.clone();
                                    DragMode::Roll
                                })
                            } else if near_r {
                                Some(DragMode::Roll)
                            } else {
                                Some(DragMode::Move)
                            }
                        }
                        Tool::Razor => None,
                    };
                    if let Some(mode) = mode {
                        self.drag = Some(Drag { clip: target.id.clone(), mode, orig_start: target.start, orig_end: target.end(), track_idx: ti, grab, tool });
                    }
                    actions.push(Action::Select(Some(c.id.clone())));
                }
                let id = c.id.clone();
                let locked = c.locked;
                let at_playhead = playhead > c.start && playhead < c.end();
                resp.context_menu(|ui| {
                    actions.push(Action::Select(Some(id.clone())));
                    if ui.add_enabled(at_playhead, egui::Button::new(format!("{}  Розрізати під плейхедом", icon::SCISSORS))).clicked() {
                        actions.push(Action::Split(id.clone()));
                        ui.close();
                    }
                    if ui.button(format!("{}  Дублювати", icon::COPY)).clicked() {
                        actions.push(Action::Duplicate(id.clone()));
                        ui.close();
                    }
                    let (g, l) = if locked { (icon::LOCK_OPEN, "Розблокувати") } else { (icon::LOCK, "Заблокувати від агента") };
                    if ui.button(format!("{g}  {l}")).clicked() {
                        actions.push(Action::Lock(id.clone(), !locked));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(egui::RichText::new(format!("{}  Видалити", icon::TRASH)).color(theme::ERR)).clicked() {
                        actions.push(Action::Delete(id.clone()));
                        ui.close();
                    }
                });
            }
            y += h + 4.0;
        }

        // Зона нової доріжки.
        let new_zone = Rect::from_min_max(Pos2::new(left, y), Pos2::new(rect.right(), y + NEW_ZONE_H - 6.0));
        let dragging_something = self.drag.as_ref().map(|d| d.mode == DragMode::Move).unwrap_or(false) || bg.dnd_hover_payload::<MediaDrag>().is_some();
        if dragging_something {
            let hot = pointer.map(|pp| pp.y > new_zone.top()).unwrap_or(false);
            painter.rect_stroke(new_zone, CornerRadius::same(6), Stroke::new(1.0, if hot { theme::ACCENT } else { theme::BORDER }), StrokeKind::Inside);
            painter.text(
                new_zone.center(),
                Align2::CENTER_CENTER,
                format!("{}  Відпусти тут — буде нова доріжка", icon::PLUS),
                FontId::proportional(12.0),
                if hot { theme::ACCENT } else { theme::TEXT_FAINT },
            );
        }

        // Завершення перетягування -> команда.
        if let Some(d) = self.drag.clone() {
            let released = ui.input(|i| i.pointer.any_released());
            if released {
                self.drag = None;
                if let Some(pp) = pointer {
                    let mut sl = None;
                    let (start, end) = self.drag_result(&d, pp.x, left, &targets, &mut sl);
                    let dx = Time::from_secs(((pp.x - left + self.scroll - d.grab) / self.zoom) as f64) - d.orig_start;
                    match (d.mode, d.tool) {
                        (DragMode::Move, _) => {
                            let below = row_rects.last().map(|(_, r)| pp.y > r.bottom() + 4.0).unwrap_or(false);
                            let target = row_rects.iter().find(|(_, r)| r.y_range().contains(pp.y)).map(|(i, _)| *i);
                            let track = target.filter(|i| *i != d.track_idx && p.tracks[*i].kind == p.tracks[d.track_idx].kind).map(|i| p.tracks[i].id.clone());
                            if below {
                                actions.push(Action::MoveToNewTrack { clip: d.clip, start });
                            } else if start != d.orig_start || track.is_some() {
                                actions.push(Action::Move { clip: d.clip, track, start });
                            }
                        }
                        (DragMode::TrimLeft, tool) if start != d.orig_start => actions.push(match tool {
                            Tool::Ripple => Action::Ripple { clip: d.clip, start: Some(start), end: None },
                            Tool::Stretch => Action::Stretch { clip: d.clip, start: Some(start), end: None },
                            _ => Action::Trim { clip: d.clip, start: Some(start), end: None },
                        }),
                        (DragMode::TrimRight, tool) if end != d.orig_end => actions.push(match tool {
                            Tool::Ripple => Action::Ripple { clip: d.clip, start: None, end: Some(end) },
                            Tool::Stretch => Action::Stretch { clip: d.clip, start: None, end: Some(end) },
                            _ => Action::Trim { clip: d.clip, start: None, end: Some(end) },
                        }),
                        (DragMode::Roll, _) if end != d.orig_end => actions.push(Action::Roll { clip: d.clip, at: end }),
                        (DragMode::Slip, _) if dx != Time::ZERO => actions.push(Action::Slip { clip: d.clip, delta: Time::ZERO - dx }),
                        (DragMode::Slide, _) if start != d.orig_start => actions.push(Action::Slide { clip: d.clip, delta: start - d.orig_start }),
                        _ => {}
                    }
                }
            } else {
                ui.ctx().request_repaint();
            }
        }

        // Перетягування файлу з медіатеки.
        if let Some(m) = bg.dnd_hover_payload::<MediaDrag>() {
            if let Some(pp) = ui.input(|i| i.pointer.hover_pos()).filter(|pp| pp.y > new_zone.top()) {
                let mut at = frame_snap(self.t_of(pp.x, left));
                if let Some(s) = self.snap_to(at, &targets) {
                    at = s;
                }
                let x0 = self.x_of(at, left);
                let ghost = Rect::from_min_max(Pos2::new(x0, new_zone.top() + 2.0), Pos2::new(x0 + m.duration.secs() as f32 * self.zoom, new_zone.bottom() - 2.0));
                painter.rect_filled(ghost, CornerRadius::same(6), theme::ACCENT.gamma_multiply(0.35));
                if let Some(rel) = bg.dnd_release_payload::<MediaDrag>() {
                    actions.push(Action::DropNewTrack { asset: rel.asset.clone(), at });
                }
            } else if let Some(pp) = ui.input(|i| i.pointer.hover_pos()) {
                let want = if m.has_video { TrackKind::Video } else { TrackKind::Audio };
                let row = row_rects.iter().find(|(i, r)| r.y_range().contains(pp.y) && p.tracks[*i].kind == want).or_else(|| row_rects.iter().find(|(i, _)| p.tracks[*i].kind == want));
                if let Some((i, r)) = row {
                    let mut at = frame_snap(self.t_of(pp.x, left));
                    if let Some(s) = self.snap_to(at, &targets) {
                        at = s;
                        snap_line = Some(s);
                    }
                    let x0 = self.x_of(at, left);
                    let ghost = Rect::from_min_max(Pos2::new(x0, r.top() + 2.0), Pos2::new(x0 + m.duration.secs() as f32 * self.zoom, r.bottom() - 2.0));
                    painter.rect_filled(ghost, CornerRadius::same(6), theme::ACCENT.gamma_multiply(0.35));
                    painter.rect_stroke(ghost, CornerRadius::same(6), Stroke::new(1.5, theme::ACCENT), StrokeKind::Inside);
                    if let Some(rel) = bg.dnd_release_payload::<MediaDrag>() {
                        actions.push(Action::Drop { asset: rel.asset.clone(), track: p.tracks[*i].id.clone(), at });
                    }
                }
            }
        }

        // Клік по порожньому місцю: перемотка і зняття виділення.
        if bg.clicked() && !clip_hit {
            if let Some(pos) = bg.interact_pointer_pos() {
                if pos.x > left {
                    actions.push(Action::Seek(frame_snap(self.t_of(pos.x, left))));
                }
            }
            actions.push(Action::Select(None));
        }

        // Лінія прилипання.
        if let Some(t) = snap_line {
            let x = self.x_of(t, left);
            painter.line_segment([Pos2::new(x, ruler.bottom()), Pos2::new(x, rect.bottom())], Stroke::new(1.0, theme::WARN));
        }

        // Плейхед.
        let px = self.x_of(playhead, left);
        if px >= left && px <= rect.right() {
            painter.line_segment([Pos2::new(px, ruler.top()), Pos2::new(px, rect.bottom())], Stroke::new(1.5, theme::ACCENT));
            let head = vec![
                Pos2::new(px - 6.0, ruler.top()),
                Pos2::new(px + 6.0, ruler.top()),
                Pos2::new(px + 6.0, ruler.top() + 8.0),
                Pos2::new(px, ruler.top() + 14.0),
                Pos2::new(px - 6.0, ruler.top() + 8.0),
            ];
            painter.add(Shape::convex_polygon(head, theme::ACCENT, Stroke::NONE));
        }
        if !self.flashes.is_empty() {
            self.flashes.retain(|_, t| now.duration_since(*t).as_secs_f32() < 1.6);
            ui.ctx().request_repaint();
        }
        actions
    }

    /// Нові межі кліпа під час перетягування, з урахуванням кадрів і магніту.
    fn drag_result(&self, d: &Drag, px: f32, left: f32, targets: &[Time], snap_line: &mut Option<Time>) -> (Time, Time) {
        let len = d.orig_end - d.orig_start;
        let min = Time::from_secs(0.05);
        match d.mode {
            DragMode::Slip => (d.orig_start, d.orig_end),
            DragMode::Roll => {
                let mut t = self.t_of(px, left);
                if let Some(s) = self.snap_to(t, targets) {
                    t = s;
                    *snap_line = Some(s);
                }
                (d.orig_start, t.max(d.orig_start + min))
            }
            DragMode::Move | DragMode::Slide => {
                let mut start = self.t_of(px - d.grab, left);
                // Прилипання або початком, або кінцем — що ближче.
                let by_start = self.snap_to(start, targets).map(|s| (s, s, (s - start).secs().abs()));
                let by_end = self.snap_to(start + len, targets).map(|s| (s - len, s, (s - (start + len)).secs().abs()));
                let best = match (by_start, by_end) {
                    (Some(a), Some(b)) => Some(if a.2 <= b.2 { a } else { b }),
                    (a, b) => a.or(b),
                };
                if let Some((st, line, _)) = best {
                    start = st.max(Time::ZERO);
                    *snap_line = Some(line);
                }
                (start, start + len)
            }
            DragMode::TrimLeft => {
                let mut t = self.t_of(px, left);
                if let Some(s) = self.snap_to(t, targets) {
                    t = s;
                    *snap_line = Some(s);
                }
                (t.min(d.orig_end - min), d.orig_end)
            }
            DragMode::TrimRight => {
                let mut t = self.t_of(px, left);
                if let Some(s) = self.snap_to(t, targets) {
                    t = s;
                    *snap_line = Some(s);
                }
                (d.orig_start, t.max(d.orig_start + min))
            }
        }
    }

    fn paint_clip(&self, painter: &egui::Painter, p: &Project, c: &Clip, kind: TrackKind, r: Rect, cache: &MediaCache) {
        let rad = CornerRadius::same(6);
        let base = match (&c.kind, kind) {
            (ClipKind::Text { .. }, _) => theme::CLIP_TEXT,
            (_, TrackKind::Audio) => theme::CLIP_AUDIO,
            _ => theme::CLIP_VIDEO,
        };
        painter.rect_filled(r, rad, base);
        let asset = match &c.kind {
            ClipKind::Media { asset, .. } => p.asset(asset),
            _ => None,
        };
        let source_in = match &c.kind {
            ClipKind::Media { source_in, .. } => *source_in,
            _ => Time::ZERO,
        };
        let clip_view = painter.clip_rect();

        // Мініатюри: плитки по ширині кліпа.
        let mut wave_rect = r.shrink2(Vec2::new(1.0, 3.0));
        if let (Some(a), TrackKind::Video) = (asset, kind) {
            if a.has_video {
                let th = r.height() - if a.has_audio { 18.0 } else { 2.0 };
                let strip = Rect::from_min_size(r.left_top() + Vec2::new(0.0, 1.0), Vec2::new(r.width(), th));
                let tile_w = (th * 16.0 / 9.0).max(8.0);
                let mut x = strip.left();
                while x < strip.right() {
                    if x + tile_w >= clip_view.left() && x <= clip_view.right() {
                        let t_clip = Time::from_secs(((x - r.left()) / self.zoom) as f64);
                        let src = source_in + c.src_at(t_clip);
                        if let Some(tex) = cache.thumb_at(&a.path, src) {
                            let tile = Rect::from_min_size(Pos2::new(x, strip.top()), Vec2::new(tile_w, th));
                            painter.with_clip_rect(strip.intersect(clip_view)).image(tex.id(), tile, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_white_alpha(230));
                        }
                    }
                    x += tile_w;
                }
                wave_rect = Rect::from_min_max(Pos2::new(r.left(), strip.bottom()), r.right_bottom() - Vec2::new(0.0, 1.0));
            }
        }

        // Хвиля звуку.
        if let Some(a) = asset.filter(|a| a.has_audio) {
            if let Some(w) = cache.wave(&a.path) {
                let mid = wave_rect.center().y;
                let amp = wave_rect.height() * 0.48;
                let vol_anim = c.is_animated(er_core::Param::Volume);
                let col = if kind == TrackKind::Audio { Color32::from_rgb(150, 240, 210) } else { Color32::from_rgb(170, 200, 255) };
                let x_from = wave_rect.left().max(clip_view.left());
                let x_to = wave_rect.right().min(clip_view.right());
                let mut x = x_from;
                while x < x_to {
                    let t_clip = ((x - r.left()) / self.zoom) as f64;
                    let tc = Time::from_secs(t_clip);
                    let src = (source_in + c.src_at(tc)).secs();
                    let src2 = (source_in + c.src_at(Time::from_secs(t_clip + 2.0 / self.zoom as f64))).secs();
                    let i0 = (src * WAVE_PER_SEC as f64) as usize;
                    let i1 = ((src2 * WAVE_PER_SEC as f64) as usize).max(i0 + 1);
                    let vol = if vol_anim { c.value_at(er_core::Param::Volume, tc) } else { c.volume };
                    let v = w.get(i0..i1.min(w.len())).map(|s| s.iter().cloned().fold(0.0f32, f32::max)).unwrap_or(0.0);
                    // Згасання.
                    let mut g = vol.clamp(0.0, 1.5);
                    if c.fade_in > Time::ZERO && tc < c.fade_in {
                        g *= (tc.secs() / c.fade_in.secs()) as f32;
                    }
                    if c.fade_out > Time::ZERO && tc > c.duration - c.fade_out {
                        g *= ((c.duration - tc).secs() / c.fade_out.secs()) as f32;
                    }
                    let hgt = (v.sqrt() * amp * g.clamp(0.0, 1.5)).max(0.5);
                    painter.line_segment([Pos2::new(x, mid - hgt), Pos2::new(x, mid + hgt)], Stroke::new(1.0, col.gamma_multiply(0.85)));
                    x += 2.0;
                }
            }
        }

        // Згасання: затемнені трикутники.
        for (len, at_start) in [(c.fade_in, true), (c.fade_out, false)] {
            if len > Time::ZERO {
                let w = (len.secs() as f32 * self.zoom).min(r.width());
                let tri = if at_start { vec![r.left_top(), Pos2::new(r.left() + w, r.top()), r.left_bottom()] } else { vec![Pos2::new(r.right() - w, r.top()), r.right_top(), r.right_bottom()] };
                painter.add(Shape::convex_polygon(tri, Color32::from_black_alpha(90), Stroke::new(1.0, Color32::from_white_alpha(60))));
            }
        }
        // Перехід на вході.
        if let Some(tr) = c.transition_in {
            let w = (tr.duration.secs() as f32 * self.zoom).min(r.width());
            let tr_rect = Rect::from_min_size(r.left_top(), Vec2::new(w, r.height()));
            painter.rect_filled(tr_rect, CornerRadius::same(6), theme::ACCENT.gamma_multiply(0.35));
            if w > 16.0 {
                painter.text(tr_rect.center(), Align2::CENTER_CENTER, icon::ARROWS_LEFT_RIGHT, FontId::proportional(13.0), Color32::WHITE);
            }
        }

        // Ключові кадри: ромбики внизу кліпа.
        if !c.keys.is_empty() {
            let y = r.bottom() - 6.0;
            let mut seen: Vec<Time> = vec![];
            for k in c.keys.values().flatten() {
                if k.at < Time::ZERO || k.at > c.duration || seen.iter().any(|t| (*t - k.at).0.abs() < er_core::TICKS_PER_SEC / 100) {
                    continue;
                }
                seen.push(k.at);
                let x = r.left() + k.at.secs() as f32 * self.zoom;
                if x < clip_view.left() || x > clip_view.right() {
                    continue;
                }
                let d = 4.0;
                let pts = vec![Pos2::new(x, y - d), Pos2::new(x + d, y), Pos2::new(x, y + d), Pos2::new(x - d, y)];
                painter.add(Shape::convex_polygon(pts, theme::ACCENT, Stroke::new(1.0, Color32::from_black_alpha(160))));
            }
        }

        // Підпис у темній «пігулці».
        let mut label = match &c.kind {
            ClipKind::Media { .. } => asset.map(|a| a.name.clone()).unwrap_or_else(|| "?".into()),
            ClipKind::Text { text, .. } => format!("{}  {}", icon::TEXT_T, text.replace('\n', " ")),
        };
        if !c.speed_curve.is_empty() {
            label = format!("{} крива  {label}", icon::CHART_LINE);
        } else if (c.speed - 1.0).abs() > 1e-6 {
            label = format!("{}{:.2}x  {label}", icon::GAUGE, c.speed);
        }
        if !c.effects.is_empty() {
            label = format!("{} {label}", icon::MAGIC_WAND);
        }
        if c.locked {
            label = format!("{} {label}", icon::LOCK);
        }
        if r.width() > 24.0 {
            let font = FontId::proportional(11.0);
            let galley = painter.layout_no_wrap(label, font, Color32::WHITE);
            let pos = Pos2::new(r.left().max(clip_view.left()) + 5.0, r.top() + 3.0);
            let bgr = Rect::from_min_size(pos, galley.size() + Vec2::new(8.0, 2.0)).intersect(r.shrink(2.0));
            if kind != TrackKind::Text {
                painter.rect_filled(bgr, CornerRadius::same(4), Color32::from_black_alpha(150));
            }
            painter.with_clip_rect(r.shrink(2.0).intersect(clip_view)).galley(pos + Vec2::new(4.0, 1.0), galley, Color32::WHITE);
        }
    }
}

fn ruler_label(s: f32) -> String {
    let total = s.max(0.0);
    let m = (total / 60.0).floor();
    let sec = total - m * 60.0;
    if (sec - sec.round()).abs() < 1e-3 {
        format!("{m:.0}:{:02.0}", sec)
    } else {
        format!("{m:.0}:{:04.1}", sec)
    }
}

fn nice_step(min_secs: f32) -> f32 {
    for s in [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0] {
        if s >= min_secs {
            return s;
        }
    }
    1200.0
}
