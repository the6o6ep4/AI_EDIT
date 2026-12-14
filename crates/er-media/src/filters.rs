//! Фільтри FFmpeg, спільні для прев'ю та експорту: кадрування, ефекти, кольори.
//! Одні й ті самі рядки фільтрів використовуються в обох місцях, тому прев'ю збігається з результатом.

use er_core::{AudioFx, Clip, Ease, Effect, FitMode, Framing, FrameInterp, Grade, Key, Param, Time, TransitionKind, WindowShape};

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
pub fn effect(e: &Effect, w: u32, h: u32, fps: &str) -> String {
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
        // zoompan видає по кадру на кожен вхідний зі своєю частотою: без fps перед ним кліп 24 к/с стискався
        // в часі, а далі ланцюжок розростався до десятків тисяч кадрів (десятки ГБ пам'яті, «Cannot allocate memory»).
        Effect::Zoom { from, to } => format!(
            "fps={fps},zoompan=z='{from:.3}+({to:.3}-{from:.3})*min(on/150,1)':d=1:x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':s={w}x{h}:fps={fps}"
        ),
        Effect::BlackAndWhite => "hue=s=0".into(),
    }
}

/// Точки кривої для фільтра `curves` ("0/0 0.5/0.6 1/1").
fn curve_pts(c: &[[f32; 2]]) -> Option<String> {
    if c.len() < 2 || er_core::grade::is_identity(c) {
        return None;
    }
    Some(c.iter().map(|p| format!("{:.4}/{:.4}", p[0], p[1])).collect::<Vec<_>>().join(" "))
}

/// Первинна корекція: колеса, насиченість, криві, LUT. Лінійний ланцюжок (починається з коми).
pub fn grade_primary(g: &Grade) -> String {
    let mut f = String::new();
    let mut rgb = vec![];
    if !g.wheels_default() {
        let ch = |i: usize| {
            let (gain, lift, exp) = g.channel(i);
            format!("'pow(clip((val/maxval)*{gain:.5}+{lift:.5}*(1-val/maxval),0,1),{exp:.5})*maxval'")
        };
        rgb.push(format!("lutrgb=r={}:g={}:b={}", ch(0), ch(1), ch(2)));
    }
    let c = &g.curves;
    let curves: Vec<String> = [("master", &c.master), ("r", &c.r), ("g", &c.g), ("b", &c.b)]
        .iter()
        .filter_map(|(n, v)| curve_pts(v).map(|p| format!("{n}='{p}'")))
        .collect();
    if !curves.is_empty() {
        rgb.push(format!("curves={}", curves.join(":")));
    }
    if let Some(lut) = g.lut.as_ref().filter(|l| !l.is_empty()) {
        rgb.push(format!("lut3d=file='{}'", escape_path(lut)));
    }
    if !rgb.is_empty() {
        f += &format!(",format=rgba,{},format=yuva420p", rgb.join(","));
    }
    if (g.saturation - 1.0).abs() > 0.001 {
        f += &format!(",hue=s={:.3}", g.saturation);
    }
    f
}

/// Вторинна корекція з маскою. `p` — унікальний префікс міток, `fps` — частота кадрів.
/// Повертає фрагмент, який вставляється в ланцюжок (містить `;` і власні мітки).
pub fn grade_secondary(g: &Grade, w: u32, h: u32, fps: &str, p: &str) -> String {
    let Some(s) = g.secondary.filter(|s| s.qualifier.is_some() || s.window.is_some()) else { return String::new() };
    let mut out = format!(",split=3[{p}o][{p}c][{p}k];");
    let mut masks = vec![];
    if let Some(q) = s.qualifier {
        out += &format!(
            "[{p}k]format=rgba,colorkey=color=0x{:02x}{:02x}{:02x}:similarity={:.3}:blend={:.3},alphaextract,negate,format=gray[{p}mq];",
            q.color[0], q.color[1], q.color[2], q.similarity, q.softness.max(0.001)
        );
        masks.push(format!("{p}mq"));
    } else {
        out += &format!("[{p}k]nullsink;");
    }
    if let Some(wn) = s.window {
        let d = match wn.shape {
            WindowShape::Ellipse => format!("hypot((X/W-{:.4})/{:.4},(Y/H-{:.4})/{:.4})", wn.cx, wn.w / 2.0, wn.cy, wn.h / 2.0),
            WindowShape::Rect => format!("max(abs(X/W-{:.4})/{:.4},abs(Y/H-{:.4})/{:.4})", wn.cx, wn.w / 2.0, wn.cy, wn.h / 2.0),
        };
        let f = (wn.feather * 0.5).max(0.002);
        let inside = format!("clip((1-{d})/{f:.4}+0.5,0,1)");
        let lum = if wn.invert { format!("255*(1-{inside})") } else { format!("255*{inside}") };
        // Маска рахується один раз і повторюється для кожного кадру.
        out += &format!("color=c=black:s={w}x{h}:r={fps}:d=1,format=gray,trim=end_frame=1,geq=lum='{lum}',loop=loop=-1:size=1,setpts=N/FRAME_RATE/TB[{p}mw];");
        masks.push(format!("{p}mw"));
    }
    let mask = if masks.len() == 2 {
        out += &format!("[{}][{}]blend=all_mode=multiply[{p}m];", masks[0], masks[1]);
        format!("{p}m")
    } else {
        masks[0].clone()
    };
    if s.show_mask {
        out += &format!("[{p}c]nullsink;[{p}o]nullsink;[{mask}]format=yuva420p");
        return out;
    }
    let mut corr = vec![];
    if s.hue.abs() > 0.01 || (s.saturation - 1.0).abs() > 0.001 {
        corr.push(format!("hue=h={:.2}:s={:.3}", s.hue, s.saturation));
    }
    if s.brightness.abs() > 0.001 {
        corr.push(format!("eq=brightness={:.3}", s.brightness * 0.5));
    }
    if corr.is_empty() {
        corr.push("null".into());
    }
    out += &format!("[{p}c]{}[{p}cc];[{p}cc][{mask}]alphamerge[{p}cm];[{p}o][{p}cm]overlay=format=auto,format=yuva420p", corr.join(","));
    out
}

fn escape_path(p: &str) -> String {
    p.replace('\\', "/").replace(':', "\\:").replace('\'', "\\'")
}

/// Ланцюжок для відеокадрів кліпа (без trim/setpts): кадрування + ефекти + кольорокорекція.
/// Кольорові ефекти — на кадрі джерела, потім кадрування (з прозорими полями), колір, наїзд.
/// `uid` — унікальний префікс міток для вторинної корекції.
pub fn clip_look(c: &Clip, w: u32, h: u32, fps: &str, uid: &str) -> String {
    let (effects, grade) = (&c.effects, &c.grade);
    let mut parts: Vec<String> = vec![];
    if let Some(b) = c.bg_remove {
        parts.push(format!("format=yuva420p,backgroundkey=threshold={:.3}:similarity={:.3}:blend={:.3}", b.threshold, b.similarity, b.blend));
    }
    if let Some(k) = c.chroma {
        parts.push(format!("format=yuva420p,chromakey=color=0x{:02x}{:02x}{:02x}:similarity={:.3}:blend={:.3}", k.color[0], k.color[1], k.color[2], k.similarity, k.blend));
        if k.despill {
            parts.push(format!("format=gbrap,despill=type={}:mix=0.5:expand=0,format=yuva420p", if k.is_blue() { "blue" } else { "green" }));
        }
    }
    parts.extend(effects.iter().filter(|e| !matches!(e, Effect::Zoom { .. })).map(|e| effect(e, w, h, fps)));
    parts.push(framing(&c.framing, w, h) + &grade_primary(grade) + &grade_secondary(grade, w, h, fps, uid));
    parts.extend(effects.iter().filter(|e| matches!(e, Effect::Zoom { .. })).map(|e| effect(e, w, h, fps)));
    parts.join(",")
}

/// Проміжні кадри при сповільненні: спершу зменшуємо джерело до розміру кадру (обгортка),
/// щоб оптичний потік рахувався швидше. Порожньо, якщо кліп не сповільнено.
pub fn frame_interp(c: &Clip, w: u32, h: u32, fps: &str) -> String {
    let slowed = c.speed < 0.999 || c.speed_curve.iter().any(|p| p.speed < 0.999);
    if !slowed {
        return String::new();
    }
    let pre = format!("scale={w}:{h}:force_original_aspect_ratio=increase:force_divisible_by=2,");
    match c.interp {
        FrameInterp::None => String::new(),
        FrameInterp::Blend => format!("{pre}framerate=fps={fps}:interp_start=0:interp_end=255:scene=8,"),
        FrameInterp::Flow => format!("{pre}minterpolate=fps={fps}:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1:scd=fdiff,"),
    }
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

/// Звукові ефекти кліпа: шумозаглушення, EQ, компресор (ланцюжок, що починається з коми).
pub fn audio_fx(fx: &AudioFx) -> String {
    let mut f = String::new();
    if let Some(d) = fx.denoise.filter(|d| *d > 0.001) {
        f += &format!(",afftdn=nr={:.1}:nf=-35:tn=1", 6.0 + d * 30.0);
    }
    if let Some(e) = fx.eq {
        if e.low_cut {
            f += ",highpass=f=80:poles=2";
        }
        if e.low_db.abs() > 0.05 {
            f += &format!(",lowshelf=f=120:g={:.2}", e.low_db);
        }
        if e.mid_db.abs() > 0.05 {
            f += &format!(",equalizer=f={:.0}:t=q:w=1.0:g={:.2}", e.mid_hz, e.mid_db);
        }
        if e.high_db.abs() > 0.05 {
            f += &format!(",highshelf=f=6000:g={:.2}", e.high_db);
        }
    }
    if let Some(c) = fx.compressor {
        f += &format!(
            ",acompressor=threshold={:.5}:ratio={:.2}:attack={:.1}:release={:.1}:makeup={:.4}",
            er_core::audio::db_to_lin(c.threshold_db).max(0.000976563),
            c.ratio,
            c.attack_ms,
            c.release_ms,
            er_core::audio::db_to_lin(c.makeup_db)
        );
    }
    f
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
