//! Редактор = проєкт + історія. Undo/redo, журнал дій, запуски агента.

use crate::command::{Command, EditError};
use crate::model::{EditOrigin, Project};
use serde::Serialize;
use std::time::SystemTime;

#[derive(Clone, Debug)]
struct Snapshot {
    label: String,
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
        let mut next = self.project.clone();
        let changed = cmd.apply(&mut next, origin)?;
        let label = cmd.describe();
        let before = std::mem::replace(&mut self.project, next);
        self.undo.push(Snapshot { label: label.clone(), origin, before });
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
        self.redo.push(Snapshot { label: s.label, origin: s.origin, before: after });
        self.touch();
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let before = std::mem::replace(&mut self.project, s.before);
        let label = s.label.clone();
        self.undo.push(Snapshot { label: s.label, origin: s.origin, before });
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
        self.undo.push(Snapshot { label: label.clone(), origin: EditOrigin::User, before });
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
    fn json_roundtrip() {
        let (mut e, m, v) = setup();
        add(&mut e, &m, &v, 0.0, 5.0);
        let s = e.project.to_json().unwrap();
        assert_eq!(Project::from_json(&s).unwrap(), e.project);
    }
}
