//! Фільтри FFmpeg, спільні для прев'ю та експорту: кадрування, ефекти, кольори.
//! Одні й ті самі рядки фільтрів використовуються в обох місцях, тому прев'ю збігається з результатом.

use er_core::{Clip, Ease, Effect, FitMode, Framing, Key, Param, Time, TransitionKind};

/// Вписує/заповнює кадр `w`x`h` з урахуванням масштабу і зсуву.
pub fn framing(f: &Framing, w: u32, h: u32) -> String {
    let z = f.zoom.max(0.05);
    let (sw, sh) = (((w as f32 * z) as u32).max(2) & !1, ((h as f32 * z) as u32).max(2) & !1);
    let mode = match f.mode {
        FitMode::Fit => "decrease",
        FitMode::Fill => "increase",
    };
    // Після масштабування: доповнюємо до мінімум WxH, потім вирізаємо WxH зі зсувом.
    let px = 0.5 + f.pan_x.clamp(-1.0, 1.0) * 0.5;
    let py = 0.5 + f.pan_y.clamp(-1.0, 1.0) * 0.5;
    format!(
        "scale={sw}:{sh}:force_original_aspect_ratio={mode}:force_divisible_by=2,setsar=1,format=yuva420p,pad='max(iw,{w})':'max(ih,{h})':(ow-iw)*{px:.4}:(oh-ih)*{py:.4}:color=black@0,crop={w}:{h}:(iw-{w})*{px:.4}:(ih-{h})*{py:.4}"
    )
}

/// Фільтр одного ефекту для кадру `w`x`h`.
pub fn effect(e: &Effect, w: u32, h: u32) -> String {
    match e {
        Effect::Color { exposure, contrast, saturation, temperature } => {
            let mut s = format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}", exposure * 0.3, 1.0 + contrast, 1.0 + saturation);
            if temperature.abs() > 0.01 {
                s += &format!(",colorbalance=rm={t:.3}:bm={nt:.3}", t = temperature * 0.3, nt = -temperature * 0.3);
            }
            s
        }
        Effect::Blur { radius } => format!("gblur=sigma={radius:.2}"),
        Effect::Sharpen { amount } => format!("unsharp=5:5:{amount:.2}"),
        Effect::Vignette { amount } => format!("vignette=angle={:.3}", 0.2 + amount.clamp(0.0, 1.0) * 0.6),
        // Плавний наїзд за ~5 с (150 кадрів при 30 fps), розмір кадру не змінюється.
        Effect::Zoom { from, to } => format!(
            "zoompan=z='{from:.3}+({to:.3}-{from:.3})*min(on/150,1)':d=1:x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':s={w}x{h}:fps=30"
        ),
        Effect::BlackAndWhite => "hue=s=0".into(),
    }
}

/// Ланцюжок для відеокадрів кліпа (без trim/setpts): кадрування + ефекти.
/// Кольорові ефекти — на кадрі джерела, потім кадрування (з прозорими полями), потім наїзд.
pub fn clip_look(framing_: &Framing, effects: &[Effect], w: u32, h: u32) -> String {
    let mut parts: Vec<String> = effects.iter().filter(|e| !matches!(e, Effect::Zoom { .. })).map(|e| effect(e, w, h)).collect();
    parts.push(framing(framing_, w, h));
    parts.extend(effects.iter().filter(|e| matches!(e, Effect::Zoom { .. })).map(|e| effect(e, w, h)));
    parts.join(",")
}

/// Назва переходу для фільтра `xfade`. `None` — перехід робиться через `fade` з чорного.
pub fn xfade_name(k: TransitionKind) -> Option<&'static str> {
    match k {
        TransitionKind::FadeBlack => None,
        TransitionKind::Dissolve => Some("fade"),
        TransitionKind::SlideLeft => Some("slideleft"),
        TransitionKind::SlideRight => Some("slideright"),
        TransitionKind::Zoom => Some("zoomin"),
        TransitionKind::Wipe => Some("wipeleft"),
        TransitionKind::Blur => Some("hblur"),
    }
}

/// Вираз ffmpeg для анімації: значення ключів як функція змінної `var` (секунди, локальний час).
pub fn key_expr(keys: &[Key], var: &str) -> String {
    let n = |v: f64| format!("({v:.5})");
    let Some(last) = keys.last() else { return "0".into() };
    let mut e = n(last.value as f64);
    for i in (0..keys.len().saturating_sub(1)).rev() {
        let (a, b) = (keys[i], keys[i + 1]);
        let d = (b.at - a.at).secs().max(1e-6);
        let u = format!("(({var}-{})/{d:.5})", n(a.at.secs()));
        let dv = b.value as f64 - a.value as f64;
        let seg = match a.ease {
            Ease::Linear => format!("{}+{}*{u}", n(a.value as f64), n(dv)),
            Ease::Smooth => format!("{}+{}*{u}*{u}*(3-2*{u})", n(a.value as f64), n(dv)),
            Ease::Hold => n(a.value as f64),
        };
        e = format!("if(lt({var},{}),{seg},{e})", n(b.at.secs()));
    }
    let first = keys[0];
    format!("if(lt({var},{}),{},{e})", n(first.at.secs()), n(first.value as f64))
}

/// Значення параметра кліпа як вираз (анімація) або стала.
pub fn param_expr(c: &Clip, p: Param, var: &str) -> String {
    match c.keys.get(&p).filter(|k| !k.is_empty()) {
        Some(k) => key_expr(k, var),
        None => format!("({:.5})", c.static_value(p)),
    }
}

/// Для кривої швидкості: локальний час виходу як функція часу джерела `var` (секунди від початку кліпа).
pub fn speed_curve_pts(c: &Clip, var: &str) -> String {
    let curve = &c.speed_curve;
    let d = c.duration.secs();
    if curve.len() < 2 || d <= 0.0 {
        return format!("{var}/{:.6}", c.speed);
    }
    let mut segs = vec![];
    for w in curve.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (ua, ub) = (d * a.pos as f64, d * b.pos as f64);
        let sa = d * er_core::keys::curve_integral(curve, a.pos as f64);
        let sb = d * er_core::keys::curve_integral(curve, b.pos as f64);
        let (va, vb) = (a.speed as f64, b.speed as f64);
        let du = (ub - ua).max(1e-9);
        let k = (vb - va) / du;
        let x = format!("({var}-{sa:.6})");
        let u = if k.abs() < 1e-6 {
            format!("{ua:.6}+{x}/{va:.6}")
        } else {
            format!("{ua:.6}+(sqrt(max(0,{:.6}+{:.6}*{x}))-{va:.6})/({k:.6})", va * va, 2.0 * k)
        };
        segs.push((sb, u));
    }
    let mut e = segs.last().unwrap().1.clone();
    for (sb, u) in segs.iter().rev().skip(1) {
        e = format!("if(lt({var},{sb:.6}),{u},{e})");
    }
    e
}

pub fn secs(t: Time) -> String {
    format!("{:.4}", t.secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_expression() {
        let k = |t: f64, v: f32| Key { at: Time::from_secs(t), value: v, ease: Ease::Linear };
        let e = key_expr(&[k(1.0, 0.0), k(3.0, 1.0)], "t");
        assert_eq!(e, "if(lt(t,(1.00000)),(0.00000),if(lt(t,(3.00000)),(0.00000)+(1.00000)*((t-(1.00000))/2.00000),(1.00000)))");
    }

    #[test]
    fn framing_filter() {
        let f = framing(&Framing { mode: FitMode::Fill, zoom: 1.0, pan_x: 0.0, pan_y: 0.0 }, 1080, 1920);
        assert!(f.starts_with("scale=1080:1920:force_original_aspect_ratio=increase"), "{f}");
        assert!(f.contains("crop=1080:1920:(iw-1080)*0.5000"), "{f}");
    }
}
