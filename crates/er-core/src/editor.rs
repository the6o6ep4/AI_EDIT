//! Редактор = проєкт + історія. Undo/redo, журнал дій, запуски агента.

use crate::command::{Command, EditError};
use crate::model::{EditOrigin, Project};
use serde::Serialize;
use std::time::SystemTime;

#[derive(Clone, Debug)]
struct Snapshot {
    label: String,
    /// Ключ злиття: послідовні зміни з тим самим ключем (рух повзунка) — один крок історії.
    merge: Option<String>,
    origin: EditOrigin,
    before: Project,
}

#[derive(Clone, Debug, Serialize)]
pub struct LogEntry {
    pub label: String,
    pub origin: EditOrigin,
    pub changed: Vec<String>,
    #[serde(skip)]
    pub at: SystemTime,
}

#[derive(Clone, Debug)]
struct AgentRun {
    run: u32,
    before: Project,
}

pub struct Editor {
    pub project: Project,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pub log: Vec<LogEntry>,
    /// Лічильник змін; UI використовує його, щоб знати, коли перемальовувати.
    pub revision: u64,
    pub dirty: bool,
    active_run: Option<AgentRun>,
    next_run: u32,
    max_undo: usize,
}

impl Editor {
    pub fn new(project: Project) -> Editor {
        Editor {
            project,
            undo: vec![],
            redo: vec![],
            log: vec![],
            revision: 0,
            dirty: false,
            active_run: None,
            next_run: 1,
            max_undo: 500,
        }
    }

    /// Застосовує команду атомарно: якщо вона не пройшла перевірку, проєкт не змінюється.
    pub fn apply(&mut self, cmd: Command, origin: EditOrigin) -> Result<Vec<String>, EditError> {
        self.apply_merged(cmd, origin, None)
    }

    /// Як `apply`, але зміни з однаковим `merge` поспіль об'єднуються в один крок undo
    /// (для повзунків, які змінюють значення в реальному часі).
    pub fn apply_merged(&mut self, cmd: Command, origin: EditOrigin, merge: Option<&str>) -> Result<Vec<String>, EditError> {
        let mut next = self.project.clone();
        let changed = cmd.apply(&mut next, origin)?;
        let label = cmd.describe();
        let before = std::mem::replace(&mut self.project, next);
        let same = merge.is_some() && self.redo.is_empty() && self.undo.last().map(|s| s.merge.as_deref() == merge && s.origin == origin).unwrap_or(false);
        if same {
            self.undo.last_mut().unwrap().label = label.clone();
            self.touch();
            return Ok(changed);
        }
        self.undo.push(Snapshot { label: label.clone(), merge: merge.map(String::from), origin, before });
        if self.undo.len() > self.max_undo {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.log.push(LogEntry { label, origin, changed: changed.clone(), at: SystemTime::now() });
        self.touch();
        Ok(changed)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> Option<String> {
        let s = self.undo.pop()?;
        let after = std::mem::replace(&mut self.project, s.before);
        let label = s.label.clone();
        self.redo.push(Snapshot { label: s.label, merge: None, origin: s.origin, before: after });
        self.touch();
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let before = std::mem::replace(&mut self.project, s.before);
        let label = s.label.clone();
        self.undo.push(Snapshot { label: s.label, merge: None, origin: s.origin, before });
        self.touch();
        Some(label)
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    // ----- Запуски агента -----

    /// Початок запуску агента: запам'ятовуємо стан, щоб потім можна було відкотити все одним кліком.
    pub fn begin_agent_run(&mut self) -> u32 {
        let run = self.next_run;
        self.next_run += 1;
        self.active_run = Some(AgentRun { run, before: self.project.clone() });
        run
    }

    pub fn active_run(&self) -> Option<u32> {
        self.active_run.as_ref().map(|r| r.run)
    }

    /// Прийняти результат агента (стан лишається, історія кроків теж).
    pub fn accept_agent_run(&mut self) {
        self.active_run = None;
    }

    /// Відкотити весь запуск агента. Сам відкат — теж крок історії, тож його можна скасувати Ctrl+Z.
    pub fn revert_agent_run(&mut self) -> bool {
        let Some(run) = self.active_run.take() else { return false };
        let label = format!("Відкат запуску агента #{}", run.run);
        let before = std::mem::replace(&mut self.project, run.before);
        self.undo.push(Snapshot { label: label.clone(), merge: None, origin: EditOrigin::User, before });
        self.redo.clear();
        self.log.push(LogEntry { label, origin: EditOrigin::User, changed: vec![], at: SystemTime::now() });
        self.touch();
        true
    }

    /// Скільки кроків зробив агент у поточному запуску.
    pub fn run_steps(&self, run: u32) -> usize {
        self.log.iter().filter(|l| l.origin == EditOrigin::Agent { run }).count()
    }

    fn touch(&mut self) {
        self.revision += 1;
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use crate::time::Time;

    fn asset(dur: f64) -> MediaAsset {
        MediaAsset {
            id: String::new(),
            path: "/tmp/a.mp4".into(),
            name: "a.mp4".into(),
            duration: Time::from_secs(dur),
            has_video: true,
            has_audio: true,
            width: 1920,
            height: 1080,
            analysis: Default::default(),
        }
    }

    fn setup() -> (Editor, String, String) {
        let mut e = Editor::new(Project::new("t"));
        let m = e.apply(Command::ImportMedia { asset: asset(20.0) }, EditOrigin::User).unwrap()[0].clone();
        let v = e.project.tracks[0].id.clone();
        (e, m, v)
    }

    fn add(e: &mut Editor, m: &str, v: &str, a: f64, b: f64) -> String {
        e.apply(
            Command::AddClip { track: v.into(), asset: m.into(), source_in: Time::from_secs(a), source_out: Time::from_secs(b), start: None },
            EditOrigin::User,
        )
        .unwrap()[0]
            .clone()
    }

    #[test]
    fn add_split_ripple_delete_undo() {
        let (mut e, m, v) = setup();
        let c1 = add(&mut e, &m, &v, 0.0, 10.0);
        let c2 = add(&mut e, &m, &v, 12.0, 15.0);
        assert_eq!(e.project.clip(&c2).unwrap().start, Time::from_secs(10.0));

        let ids = e.apply(Command::SplitClip { clip: c1.clone(), at: Time::from_secs(4.0) }, EditOrigin::User).unwrap();
        let right = &ids[1];
        assert_eq!(e.project.clip(right).unwrap().source_in(), Some(Time::from_secs(4.0)));

        e.apply(Command::DeleteClips { clips: vec![right.clone()], ripple: true }, EditOrigin::User).unwrap();
        assert_eq!(e.project.clip(&c2).unwrap().start, Time::from_secs(4.0));
        assert_eq!(e.project.duration(), Time::from_secs(7.0));

        e.undo();
        assert_eq!(e.project.clip(&c2).unwrap().start, Time::from_secs(10.0));
        e.redo();
        assert_eq!(e.project.clip(&c2).unwrap().start, Time::from_secs(4.0));
    }

    #[test]
    fn overlap_is_rejected_atomically() {
        let (mut e, m, v) = setup();
        let c1 = add(&mut e, &m, &v, 0.0, 5.0);
        let c2 = add(&mut e, &m, &v, 5.0, 8.0);
        let rev = e.revision;
        let err = e.apply(Command::MoveClip { clip: c2.clone(), track: None, start: Time::from_secs(2.0) }, EditOrigin::User);
        assert!(matches!(err, Err(EditError::Overlap { .. })));
        assert_eq!(e.revision, rev);
        assert_eq!(e.project.clip(&c1).unwrap().start, Time::ZERO);
    }

    #[test]
    fn cut_range_removes_silence() {
        let (mut e, m, v) = setup();
        let c1 = add(&mut e, &m, &v, 0.0, 10.0);
        e.apply(Command::CutRange { track: Some(v.clone()), start: Time::from_secs(3.0), end: Time::from_secs(5.0), ripple: true }, EditOrigin::User)
            .unwrap();
        let t = e.project.track(&v).unwrap();
        assert_eq!(t.clips.len(), 2);
        assert_eq!(t.clips[0].id, c1);
        assert_eq!(t.clips[1].start, Time::from_secs(3.0));
        assert_eq!(t.clips[1].source_in(), Some(Time::from_secs(5.0)));
        assert_eq!(e.project.duration(), Time::from_secs(8.0));
    }

    #[test]
    fn speed_and_trim() {
        let (mut e, m, v) = setup();
        let c = add(&mut e, &m, &v, 2.0, 12.0);
        e.apply(Command::SetSpeed { clip: c.clone(), speed: 2.0 }, EditOrigin::User).unwrap();
        assert_eq!(e.project.clip(&c).unwrap().duration, Time::from_secs(5.0));
        e.apply(Command::TrimClip { clip: c.clone(), start: Some(Time::from_secs(1.0)), end: None }, EditOrigin::User).unwrap();
        let cl = e.project.clip(&c).unwrap();
        assert_eq!(cl.source_in(), Some(Time::from_secs(4.0)));
        assert_eq!(cl.duration, Time::from_secs(4.0));
        // Не можна витягнути за кінець медіа.
        assert!(e.apply(Command::TrimClip { clip: c, start: None, end: Time::from_secs(30.0).into() }, EditOrigin::User).is_err());
    }

    #[test]
    fn agent_run_revert_and_locks() {
        let (mut e, m, v) = setup();
        let c1 = add(&mut e, &m, &v, 0.0, 5.0);
        e.apply(Command::SetClipLocked { clip: c1.clone(), locked: true }, EditOrigin::User).unwrap();
        let run = e.begin_agent_run();
        let origin = EditOrigin::Agent { run };
        assert!(matches!(
            e.apply(Command::DeleteClips { clips: vec![c1.clone()], ripple: false }, origin),
            Err(EditError::Locked(_))
        ));
        e.apply(Command::AddClip { track: v.clone(), asset: m.clone(), source_in: Time::ZERO, source_out: Time::from_secs(3.0), start: None }, origin)
            .unwrap();
        assert_eq!(e.run_steps(run), 1);
        assert_eq!(e.project.track(&v).unwrap().clips.len(), 2);
        assert!(e.revert_agent_run());
        assert_eq!(e.project.track(&v).unwrap().clips.len(), 1);
        // Відкат теж можна скасувати.
        e.undo();
        assert_eq!(e.project.track(&v).unwrap().clips.len(), 2);
    }

    #[test]
    fn duplicate_fades_framing() {
        let (mut e, m, v) = setup();
        let c1 = add(&mut e, &m, &v, 0.0, 4.0);
        let c2 = add(&mut e, &m, &v, 4.0, 6.0);
        let d = e.apply(Command::DuplicateClip { clip: c1.clone() }, EditOrigin::User).unwrap()[0].clone();
        // Місце після c1 зайняте c2 -> копія йде в кінець.
        assert_eq!(e.project.clip(&d).unwrap().start, Time::from_secs(6.0));
        let d2 = e.apply(Command::DuplicateClip { clip: d.clone() }, EditOrigin::User).unwrap()[0].clone();
        assert_eq!(e.project.clip(&d2).unwrap().start, Time::from_secs(10.0));
        assert!(e.apply(Command::SetFades { clip: c2.clone(), fade_in: Time::from_secs(1.5), fade_out: Time::from_secs(1.0) }, EditOrigin::User).is_err());
        e.apply(Command::SetFades { clip: c2.clone(), fade_in: Time::from_secs(0.5), fade_out: Time::from_secs(0.5) }, EditOrigin::User).unwrap();
        let f = Framing { mode: FitMode::Fill, zoom: 1.2, pan_x: 3.0, pan_y: 0.0 };
        e.apply(Command::SetFraming { clip: c2.clone(), framing: f }, EditOrigin::User).unwrap();
        assert_eq!(e.project.clip(&c2).unwrap().framing.pan_x, 1.0);
        // Старі проєкти без нових полів читаються.
        let old = r#"{"id":"c1","kind":{"type":"text","text":"x","style":{"size":48.0,"color":[255,255,255,255],"outline":true,"background":false,"y":0.85,"highlight_words":false}},"start":0,"duration":10,"speed":1.0,"volume":1.0,"opacity":1.0,"transition_in":null}"#;
        let c: Clip = serde_json::from_str(old).unwrap();
        assert!(c.framing.is_default());
    }

    #[test]
    fn merged_slider_edits_are_one_undo_step() {
        let (mut e, m, v) = setup();
        let c = add(&mut e, &m, &v, 0.0, 4.0);
        for vol in [0.9, 0.7, 0.5] {
            e.apply_merged(Command::SetVolume { clip: c.clone(), volume: vol }, EditOrigin::User, Some("vol")).unwrap();
        }
        assert_eq!(e.project.clip(&c).unwrap().volume, 0.5);
        e.undo();
        assert_eq!(e.project.clip(&c).unwrap().volume, 1.0);
        e.apply(Command::AddEffect { clip: c.clone(), effect: Effect::BlackAndWhite }, EditOrigin::User).unwrap();
        e.apply(Command::AddEffect { clip: c.clone(), effect: Effect::Blur { radius: 2.0 } }, EditOrigin::User).unwrap();
        e.apply(Command::UpdateEffect { clip: c.clone(), index: 1, effect: Effect::Blur { radius: 5.0 } }, EditOrigin::User).unwrap();
        e.apply(Command::RemoveEffect { clip: c.clone(), index: 0 }, EditOrigin::User).unwrap();
        assert_eq!(e.project.clip(&c).unwrap().effects, vec![Effect::Blur { radius: 5.0 }]);
        assert!(e.apply(Command::RemoveEffect { clip: c, index: 3 }, EditOrigin::User).is_err());
    }

    fn span(e: &Editor, id: &str) -> (f64, f64, f64) {
        let c = e.project.clip(id).unwrap();
        let si = match &c.kind {
            ClipKind::Media { source_in, .. } => source_in.secs(),
            _ => 0.0,
        };
        ((c.start.secs() * 100.0).round() / 100.0, (c.end().secs() * 100.0).round() / 100.0, (si * 100.0).round() / 100.0)
    }

    #[test]
    fn keyframes_and_speed_curve() {
        use crate::keys::{Param, SpeedPoint};
        let (mut e, m, v) = setup();
        let u = EditOrigin::User;
        let t = Time::from_secs;
        let a = add(&mut e, &m, &v, 0.0, 4.0);
        let b = add(&mut e, &m, &v, 10.0, 12.0); // 4..6
        e.apply(Command::SetKey { clip: a.clone(), param: Param::Opacity, at: t(1.0), value: 0.0, ease: None }, u).unwrap();
        e.apply(Command::SetKey { clip: a.clone(), param: Param::Opacity, at: t(3.0), value: 1.0, ease: None }, u).unwrap();
        assert_eq!(e.project.clip(&a).unwrap().value_at(Param::Opacity, t(2.0)), 0.5);
        // Розрізання на 2 с: права половина бачить той самий момент анімації.
        let r = e.apply(Command::SplitClip { clip: a.clone(), at: t(2.0) }, u).unwrap()[1].clone();
        assert_eq!(e.project.clip(&r).unwrap().value_at(Param::Opacity, Time::ZERO), 0.5);
        assert_eq!(e.project.clip(&r).unwrap().value_at(Param::Opacity, t(1.0)), 1.0);
        // Крива швидкості 1x -> 3x (середня 2x): 4 с вмісту стають 2 с, b зсувається.
        e.apply(Command::DeleteClips { clips: vec![r.clone()], ripple: false }, u).unwrap();
        e.apply(Command::TrimClip { clip: a.clone(), start: None, end: Some(t(4.0)) }, u).unwrap();
        let pts = vec![SpeedPoint { pos: 0.0, speed: 1.0 }, SpeedPoint { pos: 1.0, speed: 3.0 }];
        e.apply(Command::SetSpeedCurve { clip: a.clone(), points: pts }, u).unwrap();
        assert_eq!(span(&e, &a), (0.0, 2.0, 0.0));
        assert_eq!(span(&e, &b), (2.0, 4.0, 10.0));
        // Половина часу кліпа = 0.75 від 2x... тобто 1.5 с джерела з 4.
        let c = e.project.clip(&a).unwrap();
        assert!((c.src_at(t(1.0)).secs() - 1.5).abs() < 1e-6);
        let r = e.apply(Command::SplitClip { clip: a.clone(), at: t(1.0) }, u).unwrap()[1].clone();
        assert_eq!(span(&e, &r), (1.0, 2.0, 1.5));
        assert!((e.project.clip(&r).unwrap().source_len().secs() - 2.5).abs() < 1e-6);
        // Стала швидкість знову.
        e.apply(Command::SetSpeedCurve { clip: r.clone(), points: vec![] }, u).unwrap();
        assert!(e.project.clip(&r).unwrap().speed_curve.is_empty());
    }

    #[test]
    fn editing_tools() {
        let (mut e, m, v) = setup();
        let a = add(&mut e, &m, &v, 0.0, 4.0); // 0..4
        let b = add(&mut e, &m, &v, 5.0, 9.0); // 4..8
        let c = add(&mut e, &m, &v, 10.0, 12.0); // 8..10
        let u = EditOrigin::User;
        let t = Time::from_secs;

        // Ripple: кінець a на 3 с — b і c підтягуються.
        e.apply(Command::RippleTrim { clip: a.clone(), start: None, end: Some(t(3.0)) }, u).unwrap();
        assert_eq!(span(&e, &b), (3.0, 7.0, 5.0));
        assert_eq!(span(&e, &c), (7.0, 9.0, 10.0));
        // Ripple голови b: вміст з 6 с, b лишається на 3, далі все зсувається на -1.
        e.apply(Command::RippleTrim { clip: b.clone(), start: Some(t(4.0)), end: None }, u).unwrap();
        assert_eq!(span(&e, &b), (3.0, 6.0, 6.0));
        assert_eq!(span(&e, &c), (6.0, 8.0, 10.0));

        // Rolling: стик a|b з 3 на 3.5 — загальна тривалість та сама.
        let total = e.project.duration();
        e.apply(Command::RollEdit { clip: a.clone(), at: t(3.5) }, u).unwrap();
        assert_eq!(span(&e, &a), (0.0, 3.5, 0.0));
        assert_eq!(span(&e, &b), (3.5, 6.0, 6.5));
        assert_eq!(e.project.duration(), total);

        // Slip: інший фрагмент джерела, межі ті самі.
        e.apply(Command::Slip { clip: c.clone(), delta: t(2.0) }, u).unwrap();
        assert_eq!(span(&e, &c), (6.0, 8.0, 12.0));
        assert!(e.apply(Command::Slip { clip: c.clone(), delta: t(10.0) }, u).is_err());

        // Slide: b вправо на 0.5 — a довшає, c коротшає.
        e.apply(Command::Slide { clip: b.clone(), delta: t(0.5) }, u).unwrap();
        assert_eq!(span(&e, &a), (0.0, 4.0, 0.0));
        assert_eq!(span(&e, &b), (4.0, 6.5, 6.5));
        assert_eq!(span(&e, &c), (6.5, 8.0, 12.5));
        assert_eq!(e.project.duration(), total);

        // Rate stretch: c (1.5 с вмісту) розтягуємо до 3 с => 0.5x.
        e.apply(Command::RateStretch { clip: c.clone(), start: None, end: Some(t(9.5)) }, u).unwrap();
        assert!((e.project.clip(&c).unwrap().speed - 0.5).abs() < 1e-6);
    }

    #[test]
    fn tracks_are_dynamic() {
        let (mut e, m, v) = setup();
        let u = EditOrigin::User;
        let v2 = e.apply(Command::AddTrack { kind: TrackKind::Video, name: None, index: None }, u).unwrap()[0].clone();
        // Нова відеодоріжка — над старою.
        let vi = |e: &Editor, id: &str| e.project.tracks.iter().position(|t| t.id == id).unwrap();
        assert!(vi(&e, &v2) < vi(&e, &v));
        assert_eq!(e.project.track(&v2).unwrap().name, "Відео 2");
        e.apply(Command::RenameTrack { track: v2.clone(), name: "Накладка".into() }, u).unwrap();
        e.apply(Command::MoveTrack { track: v2.clone(), index: 5 }, u).unwrap();
        assert_eq!(e.project.tracks.last().unwrap().id, v2);
        let c = add(&mut e, &m, &v, 0.0, 2.0);
        e.apply(Command::SetTrackState { track: v.clone(), muted: None, hidden: None, locked: Some(true) }, u).unwrap();
        assert!(e.apply(Command::SplitClip { clip: c.clone(), at: Time::from_secs(1.0) }, u).is_err());
        assert!(e.apply(Command::SetVolume { clip: c, volume: 0.5 }, u).is_err());
        e.apply(Command::RemoveTrack { track: v2.clone() }, u).unwrap();
        assert!(e.project.track(&v2).is_none());
        e.undo();
        assert!(e.project.track(&v2).is_some());
    }

    #[test]
    fn json_roundtrip() {
        let (mut e, m, v) = setup();
        add(&mut e, &m, &v, 0.0, 5.0);
        let s = e.project.to_json().unwrap();
        assert_eq!(Project::from_json(&s).unwrap(), e.project);
    }
}
