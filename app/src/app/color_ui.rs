//! Віджети кольорокорекції: колеса, криві, вторинна корекція.

use super::panels::slider_row;
use super::*;
use crate::theme::{self, icon};
use egui::{Color32, CornerRadius, Pos2, RichText, Sense, Stroke, Vec2};
use er_core::{Curves, Grade, Qualifier, Secondary, Wheel, Window, WindowShape};

/// Колесо: тягни точку — відтінок, повзунок під ним — яскравість. Подвійний клік скидає.
fn color_wheel(ui: &mut egui::Ui, w: &mut Wheel, label: &str, size: f32) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        ui.set_width(size);
        ui.label(RichText::new(label).small().color(theme::TEXT_DIM));
        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
        let c = rect.center();
        let rad = size * 0.5 - 3.0;
        let painter = ui.painter_at(rect.expand(2.0));
        // Круг з відтінками: віяло трикутників з кольором по краю і сірим центром.
        let mut mesh = egui::Mesh::default();
        let grey = Color32::from_gray(70);
        mesh.colored_vertex(c, grey);
        let n = 48;
        for i in 0..=n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let hc = Wheel::hue_color(a);
            let col = Color32::from_rgb((hc[0] * 200.0) as u8, (hc[1] * 200.0) as u8, (hc[2] * 200.0) as u8);
            mesh.colored_vertex(c + Vec2::new(a.cos(), -a.sin()) * rad, col);
            if i > 0 {
                mesh.add_triangle(0, i as u32, i as u32 + 1);
            }
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.circle_stroke(c, rad, Stroke::new(1.0, Color32::from_black_alpha(120)));
        painter.line_segment([c - Vec2::X * 4.0, c + Vec2::X * 4.0], Stroke::new(1.0, Color32::from_white_alpha(80)));
        painter.line_segment([c - Vec2::Y * 4.0, c + Vec2::Y * 4.0], Stroke::new(1.0, Color32::from_white_alpha(80)));
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
            // Точне керування: зсув у 2 рази менший за рух миші.
            let v = (p - c) / rad;
            let mut nx = v.x * 0.5;
            let mut ny = -v.y * 0.5;
            let r = (nx * nx + ny * ny).sqrt();
            if r > 1.0 {
                nx /= r;
                ny /= r;
            }
            w.x = (nx * 1000.0).round() / 1000.0;
            w.y = (ny * 1000.0).round() / 1000.0;
            changed = true;
        }
        if resp.double_clicked() {
            w.x = 0.0;
            w.y = 0.0;
            changed = true;
        }
        let mut v = Vec2::new(w.x, -w.y) * 2.0;
        if v.length() > 1.0 {
            v = v.normalized();
        }
        let puck = c + v * rad;
        painter.circle(puck, 5.0, Color32::from_white_alpha(40), Stroke::new(1.5, Color32::WHITE));
        resp.on_hover_text("Тягни, щоб зсунути відтінок. Подвійний клік — скинути.");
        ui.spacing_mut().slider_width = size - 6.0;
        changed |= ui.add(egui::Slider::new(&mut w.master, -1.0..=1.0).show_value(false)).on_hover_text(format!("Яскравість {:.2}", w.master)).changed();
        ui.label(RichText::new(format!("{:+.2}", w.master)).small().monospace().color(theme::TEXT_FAINT));
    });
    changed
}

/// Натуральний кубічний сплайн через точки (так рахує і фільтр `curves`).
fn spline(pts: &[[f32; 2]], x: f32) -> f32 {
    let n = pts.len();
    if n == 0 {
        return x;
    }
    if n == 1 {
        return pts[0][1];
    }
    if x <= pts[0][0] {
        return pts[0][1];
    }
    if x >= pts[n - 1][0] {
        return pts[n - 1][1];
    }
    let xs: Vec<f64> = pts.iter().map(|p| p[0] as f64).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p[1] as f64).collect();
    let mut m = vec![0.0f64; n];
    if n > 2 {
        let h: Vec<f64> = (0..n - 1).map(|i| (xs[i + 1] - xs[i]).max(1e-6)).collect();
        let mut a = vec![0.0; n];
        let mut b = vec![1.0; n];
        let mut cc = vec![0.0; n];
        let mut d = vec![0.0; n];
        for i in 1..n - 1 {
            a[i] = h[i - 1];
            b[i] = 2.0 * (h[i - 1] + h[i]);
            cc[i] = h[i];
            d[i] = 6.0 * ((ys[i + 1] - ys[i]) / h[i] - (ys[i] - ys[i - 1]) / h[i - 1]);
        }
        for i in 1..n {
            let w = a[i] / b[i - 1];
            b[i] -= w * cc[i - 1];
            d[i] -= w * d[i - 1];
        }
        m[n - 1] = d[n - 1] / b[n - 1];
        for i in (0..n - 1).rev() {
            m[i] = (d[i] - cc[i] * m[i + 1]) / b[i];
        }
    }
    let xf = x as f64;
    let i = (0..n - 1).find(|&i| xf <= xs[i + 1]).unwrap_or(n - 2);
    let h = (xs[i + 1] - xs[i]).max(1e-6);
    let t = (xf - xs[i]) / h;
    let y = (1.0 - t) * ys[i] + t * ys[i + 1] + h * h / 6.0 * (((1.0 - t).powi(3) - (1.0 - t)) * m[i] + (t.powi(3) - t) * m[i + 1]);
    y.clamp(0.0, 1.0) as f32
}

/// Редактор кривої одного каналу.
fn curve_editor(ui: &mut egui::Ui, pts: &mut Vec<[f32; 2]>, col: Color32, id: &str) -> bool {
    if pts.len() < 2 {
        *pts = vec![[0.0, 0.0], [1.0, 1.0]];
    }
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, w.min(180.0)), Sense::click_and_drag());
    let inner = rect.shrink(6.0);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(12, 13, 17));
    for k in 1..4 {
        let f = k as f32 / 4.0;
        let g = Stroke::new(1.0, Color32::from_white_alpha(18));
        painter.line_segment([Pos2::new(inner.left() + f * inner.width(), inner.top()), Pos2::new(inner.left() + f * inner.width(), inner.bottom())], g);
        painter.line_segment([Pos2::new(inner.left(), inner.top() + f * inner.height()), Pos2::new(inner.right(), inner.top() + f * inner.height())], g);
    }
    painter.line_segment([inner.left_bottom(), inner.right_top()], Stroke::new(1.0, Color32::from_white_alpha(30)));
    let to_s = |p: [f32; 2]| Pos2::new(inner.left() + p[0] * inner.width(), inner.bottom() - p[1] * inner.height());
    let from_s = |s: Pos2| [((s.x - inner.left()) / inner.width()).clamp(0.0, 1.0), ((inner.bottom() - s.y) / inner.height()).clamp(0.0, 1.0)];
    let line: Vec<Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|x| to_s([x, spline(pts, x)])).collect();
    painter.add(egui::Shape::line(line, Stroke::new(2.0, col)));
    let drag_id = ui.scope_id().with(("curve", id));
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(drag_id)).flatten();
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let nearest = pointer.and_then(|pp| pts.iter().enumerate().map(|(i, q)| (i, to_s(*q).distance(pp))).filter(|(_, d)| *d < 10.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i));
    let mut changed = false;
    if resp.drag_started() {
        dragging = nearest;
        if dragging.is_none() {
            // Тягнути з порожнього місця — нова точка.
            if let Some(pp) = pointer {
                let np = from_s(pp);
                pts.push(np);
                pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
                dragging = pts.iter().position(|q| *q == np);
                changed = true;
            }
        }
    }
    if let (Some(i), Some(pp)) = (dragging, resp.interact_pointer_pos()) {
        if resp.dragged() && i < pts.len() {
            let mut np = from_s(pp);
            let lo = if i == 0 { 0.0 } else { pts[i - 1][0] + 0.01 };
            let hi = if i + 1 == pts.len() { 1.0 } else { pts[i + 1][0] - 0.01 };
            np[0] = np[0].clamp(lo, hi);
            if np != pts[i] {
                pts[i] = [(np[0] * 1000.0).round() / 1000.0, (np[1] * 1000.0).round() / 1000.0];
                changed = true;
            }
        }
    }
    if resp.drag_stopped() {
        dragging = None;
    }
    ui.data_mut(|d| d.insert_temp(drag_id, dragging));
    if resp.secondary_clicked() {
        if let Some(i) = nearest.filter(|_| pts.len() > 2) {
            pts.remove(i);
            changed = true;
        }
    }
    for (i, q) in pts.iter().enumerate() {
        let hot = Some(i) == nearest || Some(i) == dragging;
        painter.circle(to_s(*q), if hot { 5.0 } else { 3.5 }, col, Stroke::new(1.0, Color32::WHITE));
    }
    resp.on_hover_text("Тягни криву або точки. Правий клік — прибрати точку.");
    changed
}

impl EditRoomApp {
    /// Секція «Колір» для відеокліпа. Повертає нову корекцію, якщо її змінено.
    pub(super) fn color_section(&mut self, ui: &mut egui::Ui, c: &Clip, cmds: &mut Vec<Command>) -> Option<Grade> {
        let mut g = c.grade.clone();
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Образ").color(theme::TEXT_DIM));
            for (key, name) in GRADE_PRESETS {
                if ui.small_button(name).clicked() {
                    if let Some(pg) = er_core::grade::grade_preset(key) {
                        g = Grade { lut: g.lut.clone(), secondary: g.secondary, ..pg };
                        changed = true;
                    }
                }
            }
        });
        ui.add_space(4.0);
        let size = ((ui.available_width() - 16.0) / 3.0).clamp(60.0, 110.0);
        ui.horizontal(|ui| {
            changed |= color_wheel(ui, &mut g.lift, "Тіні", size);
            changed |= color_wheel(ui, &mut g.gamma, "Півтони", size);
            changed |= color_wheel(ui, &mut g.gain, "Світла", size);
        });
        ui.horizontal(|ui| {
            ui.add_sized([86.0, 20.0], egui::Label::new(RichText::new("Насиченість").color(theme::TEXT_DIM)));
            ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(60.0);
            changed |= ui.add(egui::Slider::new(&mut g.saturation, 0.0..=2.0).max_decimals(2)).changed();
        });
        ui.add_space(6.0);
        // Криві.
        let ch_id = ui.scope_id().with("curve-ch");
        let mut ch: u8 = ui.data(|d| d.get_temp(ch_id)).unwrap_or(0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Криві").color(theme::TEXT_DIM));
            for (i, (n, col)) in [("Y", Color32::WHITE), ("R", Color32::from_rgb(255, 90, 90)), ("G", Color32::from_rgb(90, 220, 120)), ("B", Color32::from_rgb(100, 150, 255))].iter().enumerate() {
                if ui.selectable_label(ch == i as u8, RichText::new(*n).color(*col).strong()).clicked() {
                    ch = i as u8;
                }
            }
            if !g.curves.is_default() && ui.small_button(format!("{} Скинути", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                g.curves = Curves::default();
                changed = true;
            }
        });
        ui.data_mut(|d| d.insert_temp(ch_id, ch));
        let (pts, col) = match ch {
            1 => (&mut g.curves.r, Color32::from_rgb(255, 90, 90)),
            2 => (&mut g.curves.g, Color32::from_rgb(90, 220, 120)),
            3 => (&mut g.curves.b, Color32::from_rgb(100, 150, 255)),
            _ => (&mut g.curves.master, Color32::WHITE),
        };
        let before = pts.clone();
        if curve_editor(ui, pts, col, &format!("{}-{ch}", c.id)) {
            changed = true;
        } else if before.is_empty() && er_core::grade::is_identity(pts) {
            pts.clear();
        }
        ui.add_space(6.0);
        // LUT.
        ui.horizontal(|ui| {
            ui.label(RichText::new("LUT").color(theme::TEXT_DIM));
            match &g.lut {
                Some(p) => {
                    let name = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    ui.label(RichText::new(name).small()).on_hover_text(p);
                    if ui.small_button(icon::X).on_hover_text("Прибрати LUT").clicked() {
                        g.lut = None;
                        changed = true;
                    }
                }
                None => {
                    if ui.small_button(format!("{} Завантажити .cube", icon::FOLDER_OPEN)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("LUT", &["cube", "CUBE"]).pick_file() {
                            g.lut = Some(f.to_string_lossy().to_string());
                            changed = true;
                        }
                    }
                }
            }
        });
        ui.add_space(6.0);
        // Вторинна корекція.
        let mut on = g.secondary.is_some();
        if ui.checkbox(&mut on, RichText::new("Вторинна корекція (вибір кольору / вікно)").color(theme::TEXT)).changed() {
            g.secondary = on.then(|| Secondary { qualifier: Some(Qualifier::default()), window: None, hue: 0.0, saturation: 1.0, brightness: 0.0, show_mask: false });
            changed = true;
        }
        if let Some(s) = &mut g.secondary {
            egui::Frame::new().fill(theme::CARD_HI).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut q_on = s.qualifier.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut q_on, "Колір").on_hover_text("Корекція лише там, де колір схожий на вибраний").changed() {
                        s.qualifier = q_on.then(Qualifier::default);
                        changed = true;
                    }
                    if let Some(q) = &mut s.qualifier {
                        let mut col = Color32::from_rgb(q.color[0], q.color[1], q.color[2]);
                        if ui.color_edit_button_srgba(&mut col).changed() {
                            q.color = [col.r(), col.g(), col.b()];
                            changed = true;
                        }
                        let picking = self.color_pick.as_ref() == Some(&(c.id.clone(), PickTarget::Qualifier));
                        if crate::theme::toggle_icon(ui, picking, icon::EYEDROPPER, "Піпетка: клікни по кадру в прев'ю").clicked() {
                            self.color_pick = if picking { None } else { Some((c.id.clone(), PickTarget::Qualifier)) };
                        }
                    }
                });
                if let Some(q) = &mut s.qualifier {
                    changed |= slider_row(ui, "Схожість", &mut q.similarity, 0.01..=1.0, "").changed();
                    changed |= slider_row(ui, "М'якість", &mut q.softness, 0.0..=1.0, "").changed();
                }
                let mut w_on = s.window.is_some();
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut w_on, "Вікно").on_hover_text("Корекція лише всередині фігури").changed() {
                        s.window = w_on.then(Window::default);
                        changed = true;
                    }
                    if let Some(wn) = &mut s.window {
                        changed |= ui.selectable_value(&mut wn.shape, WindowShape::Ellipse, icon::CIRCLE).on_hover_text("Еліпс").changed();
                        changed |= ui.selectable_value(&mut wn.shape, WindowShape::Rect, icon::SQUARE).on_hover_text("Прямокутник").changed();
                        changed |= ui.checkbox(&mut wn.invert, "Зовні").changed();
                    }
                });
                if let Some(wn) = &mut s.window {
                    changed |= slider_row(ui, "Центр X", &mut wn.cx, 0.0..=1.0, "").changed();
                    changed |= slider_row(ui, "Центр Y", &mut wn.cy, 0.0..=1.0, "").changed();
                    changed |= slider_row(ui, "Ширина", &mut wn.w, 0.05..=1.5, "").changed();
                    changed |= slider_row(ui, "Висота", &mut wn.h, 0.05..=1.5, "").changed();
                    changed |= slider_row(ui, "Розмиття краю", &mut wn.feather, 0.0..=1.0, "").changed();
                }
                ui.separator();
                changed |= slider_row(ui, "Відтінок", &mut s.hue, -180.0..=180.0, "°").changed();
                changed |= slider_row(ui, "Насиченість", &mut s.saturation, 0.0..=2.0, "").changed();
                changed |= slider_row(ui, "Яскравість", &mut s.brightness, -1.0..=1.0, "").changed();
                changed |= ui.checkbox(&mut s.show_mask, "Показати маску").on_hover_text("Біле — де діє корекція").changed();
            });
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if !c.grade.is_default() && ui.small_button(format!("{} Скинути колір", icon::ARROW_COUNTER_CLOCKWISE)).clicked() {
                cmds.push(Command::SetGrade { clip: c.id.clone(), grade: Grade::default() });
            }
            if !c.grade.is_default() && ui.small_button(format!("{} На всю доріжку", icon::COPY)).on_hover_text("Скопіювати корекцію на всі відеокліпи цієї доріжки").clicked()
            {
                let p = &self.editor.lock().unwrap().project;
                if let Some((ti, _)) = p.find_clip(&c.id) {
                    for o in p.tracks[ti].clips.iter().filter(|o| o.id != c.id && matches!(o.kind, ClipKind::Media { .. })) {
                        cmds.push(Command::SetGrade { clip: o.id.clone(), grade: c.grade.clone() });
                    }
                }
            }
        });
        changed.then_some(g)
    }
}
