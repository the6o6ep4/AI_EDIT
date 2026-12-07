//! Таймлайн: лінійка, доріжки, кліпи, плейхед. Перетягування, обрізання країв, вибір.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use er_core::{ClipKind, EditOrigin, Project, Time, TrackKind};
use std::collections::HashMap;
use std::time::Instant;

pub const HEADER_W: f32 = 110.0;
const RULER_H: f32 = 24.0;
const EDGE: f32 = 6.0;

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Move,
    TrimLeft,
    TrimRight,
}

#[derive(Clone)]
struct Drag {
    clip: String,
    mode: DragMode,
    orig_start: Time,
    orig_end: Time,
    track_idx: usize,
    grab: f32,
}

pub struct TimelineState {
    /// Пікселів на секунду.
    pub zoom: f32,
    pub scroll: f32,
    drag: Option<Drag>,
    /// Підсвічування змінених кліпів (поки агент працює).
    pub flashes: HashMap<String, Instant>,
}

impl Default for TimelineState {
    fn default() -> Self {
        TimelineState { zoom: 60.0, scroll: 0.0, drag: None, flashes: HashMap::new() }
    }
}

pub enum Action {
    Seek(Time),
    Select(Option<String>),
    Move { clip: String, track: Option<String>, start: Time },
    Trim { clip: String, start: Option<Time>, end: Option<Time> },
    ToggleMute(String),
    ToggleHide(String),
}

fn row_h(kind: TrackKind) -> f32 {
    match kind {
        TrackKind::Video => 58.0,
        TrackKind::Audio => 44.0,
        TrackKind::Text => 34.0,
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

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Project, playhead: Time, selected: Option<&str>, last_width: &mut f32) -> Vec<Action> {
        let mut actions = vec![];
        let height: f32 = RULER_H + p.tracks.iter().map(|t| row_h(t.kind) + 2.0).sum::<f32>() + 8.0;
        let width = ui.available_width();
        *last_width = width;
        let (rect, bg) = ui.allocate_exact_size(Vec2::new(width, height.max(ui.available_height())), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let left = rect.left() + HEADER_W;
        let fps = (p.settings.fps_num, p.settings.fps_den);

        // Масштаб і прокрутка колесом.
        if bg.hovered() {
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

        painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_gray(24));

        // Лінійка.
        let ruler = Rect::from_min_max(Pos2::new(left, rect.top()), Pos2::new(rect.right(), rect.top() + RULER_H));
        painter.rect_filled(ruler, CornerRadius::ZERO, Color32::from_gray(34));
        let step = nice_step(80.0 / self.zoom);
        let first = (self.scroll / self.zoom / step).floor() * step;
        let mut s = first;
        while self.x_of(Time::from_secs(s as f64), left) < rect.right() {
            let x = self.x_of(Time::from_secs(s as f64), left);
            if x >= left {
                painter.line_segment([Pos2::new(x, ruler.bottom() - 8.0), Pos2::new(x, ruler.bottom())], Stroke::new(1.0, Color32::from_gray(120)));
                painter.text(Pos2::new(x + 3.0, ruler.top() + 3.0), Align2::LEFT_TOP, format!("{}", Time::from_secs(s as f64)), FontId::proportional(11.0), Color32::from_gray(170));
            }
            s += step;
        }
        let ruler_resp = ui.interact(ruler, ui.scope_id().with("ruler"), Sense::click_and_drag());
        if ruler_resp.clicked() || ruler_resp.dragged() {
            if let Some(pos) = ruler_resp.interact_pointer_pos() {
                actions.push(Action::Seek(self.t_of(pos.x, left).snap_to_frame(fps.0, fps.1)));
            }
        }

        // Маркери.
        for m in &p.markers {
            let x = self.x_of(m.at, left);
            if x >= left && x <= rect.right() {
                let col = if matches!(m.origin, EditOrigin::Agent { .. }) { Color32::from_rgb(190, 140, 255) } else { Color32::from_rgb(255, 200, 80) };
                painter.add(egui::Shape::convex_polygon(vec![Pos2::new(x - 5.0, ruler.top()), Pos2::new(x + 5.0, ruler.top()), Pos2::new(x, ruler.top() + 9.0)], col, Stroke::NONE));
                let r = Rect::from_center_size(Pos2::new(x, ruler.top() + 5.0), Vec2::splat(12.0));
                ui.interact(r, ui.scope_id().with(&m.id), Sense::hover()).on_hover_text(&m.label);
            }
        }

        // Доріжки.
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut y = ruler.bottom() + 2.0;
        let mut row_rects = vec![];
        let now = Instant::now();
        let mut clip_hit = false;
        for (ti, tr) in p.tracks.iter().enumerate() {
            let h = row_h(tr.kind);
            let row = Rect::from_min_max(Pos2::new(left, y), Pos2::new(rect.right(), y + h));
            row_rects.push((ti, row));
            painter.rect_filled(row, CornerRadius::ZERO, Color32::from_gray(if ti % 2 == 0 { 30 } else { 28 }));

            // Заголовок доріжки.
            let head = Rect::from_min_max(Pos2::new(rect.left(), y), Pos2::new(left - 2.0, y + h));
            painter.rect_filled(head, CornerRadius::same(3), Color32::from_gray(40));
            painter.text(head.left_top() + Vec2::new(8.0, 6.0), Align2::LEFT_TOP, &tr.name, FontId::proportional(12.0), Color32::from_gray(210));
            let btn = |i: f32| Rect::from_min_size(Pos2::new(head.left() + 8.0 + i * 40.0, head.bottom() - 20.0), Vec2::new(36.0, 16.0));
            let (b1, b2) = (btn(0.0), btn(1.0));
            if tr.kind != TrackKind::Text {
                let r = ui.interact(b1, ui.scope_id().with(("mute", &tr.id)), Sense::click());
                painter.text(b1.center(), Align2::CENTER_CENTER, if tr.muted { "M" } else { "звук" }, FontId::proportional(12.0), Color32::from_gray(200));
                if r.on_hover_text("Вимкнути звук доріжки").clicked() {
                    actions.push(Action::ToggleMute(tr.id.clone()));
                }
            }
            if tr.kind != TrackKind::Audio {
                let r = ui.interact(b2, ui.scope_id().with(("hide", &tr.id)), Sense::click());
                painter.text(b2.center(), Align2::CENTER_CENTER, if tr.hidden { "прих." } else { "видно" }, FontId::proportional(12.0), Color32::from_gray(200));
                if r.on_hover_text("Сховати доріжку").clicked() {
                    actions.push(Action::ToggleHide(tr.id.clone()));
                }
            }

            for c in &tr.clips {
                let (mut x0, mut x1) = (self.x_of(c.start, left), self.x_of(c.end(), left));
                if let Some(d) = &self.drag {
                    if d.clip == c.id {
                        if let Some(pp) = pointer {
                            match d.mode {
                                DragMode::Move => {
                                    let w = x1 - x0;
                                    x0 = (pp.x - d.grab).max(left - self.scroll);
                                    x1 = x0 + w;
                                }
                                DragMode::TrimLeft => x0 = pp.x.min(x1 - 4.0),
                                DragMode::TrimRight => x1 = pp.x.max(x0 + 4.0),
                            }
                        }
                    }
                }
                if x1 < left || x0 > rect.right() {
                    continue;
                }
                let cr = Rect::from_min_max(Pos2::new(x0.max(left), y + 3.0), Pos2::new(x1.min(rect.right()), y + h - 3.0));
                let base = match (&c.kind, tr.kind) {
                    (ClipKind::Text { .. }, _) => Color32::from_rgb(170, 120, 40),
                    (_, TrackKind::Audio) => Color32::from_rgb(40, 120, 90),
                    _ => Color32::from_rgb(45, 95, 160),
                };
                painter.rect_filled(cr, CornerRadius::same(4), base);
                if let Some(tr_in) = c.transition_in {
                    let w = (tr_in.duration.secs() as f32 * self.zoom).min(cr.width());
                    let tri = vec![cr.left_top(), Pos2::new(cr.left() + w, cr.top()), cr.left_bottom()];
                    painter.add(egui::Shape::convex_polygon(tri, Color32::from_white_alpha(50), Stroke::NONE));
                }
                // Рамка: агент — фіолетова, вибраний — біла, спалах — жовта.
                let flash = self.flashes.get(&c.id).map(|t| now.duration_since(*t).as_secs_f32()).filter(|s| *s < 1.6);
                let stroke = if let Some(s) = flash {
                    Stroke::new(3.0, Color32::from_rgba_unmultiplied(255, 220, 60, (255.0 * (1.0 - s / 1.6)) as u8))
                } else if selected == Some(c.id.as_str()) {
                    Stroke::new(2.0, Color32::WHITE)
                } else if matches!(c.origin, EditOrigin::Agent { .. }) {
                    Stroke::new(1.5, Color32::from_rgb(190, 140, 255))
                } else {
                    Stroke::new(1.0, Color32::from_black_alpha(120))
                };
                painter.rect_stroke(cr, CornerRadius::same(4), stroke, StrokeKind::Inside);
                let label = match &c.kind {
                    ClipKind::Media { asset, .. } => {
                        let name = p.asset(asset).map(|a| a.name.as_str()).unwrap_or("?");
                        if (c.speed - 1.0).abs() > 1e-6 { format!("{name} x{:.2}", c.speed) } else { name.to_string() }
                    }
                    ClipKind::Text { text, .. } => text.clone(),
                };
                let mut lbl = label;
                if c.locked {
                    lbl = format!("[замок] {lbl}");
                }
                if !c.effects.is_empty() {
                    lbl = format!("[fx] {lbl}");
                }
                painter.with_clip_rect(cr.shrink(2.0)).text(cr.left_top() + Vec2::new(6.0, 4.0), Align2::LEFT_TOP, lbl, FontId::proportional(11.5), Color32::WHITE);

                let resp = ui.interact(cr, ui.scope_id().with(("clip", &c.id)), Sense::click_and_drag());
                let hover_x = resp.hover_pos().map(|p| p.x);
                let near_l = hover_x.map(|x| x - cr.left() < EDGE).unwrap_or(false);
                let near_r = hover_x.map(|x| cr.right() - x < EDGE).unwrap_or(false);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(if near_l || near_r { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::Grab });
                }
                if resp.clicked() {
                    clip_hit = true;
                    actions.push(Action::Select(Some(c.id.clone())));
                }
                if resp.drag_started() && !c.locked {
                    clip_hit = true;
                    let mode = if near_l { DragMode::TrimLeft } else if near_r { DragMode::TrimRight } else { DragMode::Move };
                    let grab = resp.interact_pointer_pos().map(|p| p.x - x0).unwrap_or(0.0);
                    self.drag = Some(Drag { clip: c.id.clone(), mode, orig_start: c.start, orig_end: c.end(), track_idx: ti, grab });
                    actions.push(Action::Select(Some(c.id.clone())));
                }
            }
            y += h + 2.0;
        }

        // Завершення перетягування -> команда.
        if let Some(d) = self.drag.clone() {
            let released = ui.input(|i| i.pointer.any_released());
            if released {
                self.drag = None;
                if let Some(pp) = pointer {
                    let snap = |t: Time| t.snap_to_frame(fps.0, fps.1);
                    match d.mode {
                        DragMode::Move => {
                            let start = snap(self.t_of(pp.x - d.grab, left));
                            let target = row_rects.iter().find(|(_, r)| r.y_range().contains(pp.y)).map(|(i, _)| *i);
                            let track = target.filter(|i| *i != d.track_idx).map(|i| p.tracks[i].id.clone());
                            if start != d.orig_start || track.is_some() {
                                actions.push(Action::Move { clip: d.clip, track, start });
                            }
                        }
                        DragMode::TrimLeft => {
                            let t = snap(self.t_of(pp.x, left)).min(d.orig_end - Time::from_secs(0.05));
                            actions.push(Action::Trim { clip: d.clip, start: Some(t), end: None });
                        }
                        DragMode::TrimRight => {
                            let t = snap(self.t_of(pp.x, left)).max(d.orig_start + Time::from_secs(0.05));
                            actions.push(Action::Trim { clip: d.clip, start: None, end: Some(t) });
                        }
                    }
                }
            } else {
                ui.ctx().request_repaint();
            }
        }

        // Клік по порожньому місцю: перемотка і зняття виділення.
        if bg.clicked() && !clip_hit {
            if let Some(pos) = bg.interact_pointer_pos() {
                if pos.x > left {
                    actions.push(Action::Seek(self.t_of(pos.x, left).snap_to_frame(fps.0, fps.1)));
                }
            }
            actions.push(Action::Select(None));
        }

        // Плейхед.
        let px = self.x_of(playhead, left);
        if px >= left && px <= rect.right() {
            painter.line_segment([Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())], Stroke::new(2.0, Color32::from_rgb(255, 80, 80)));
        }
        if !self.flashes.is_empty() {
            self.flashes.retain(|_, t| now.duration_since(*t).as_secs_f32() < 1.6);
            ui.ctx().request_repaint();
        }
        actions
    }
}

fn nice_step(min_secs: f32) -> f32 {
    for s in [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0] {
        if s >= min_secs {
            return s;
        }
    }
    1200.0
}
