//! Ядро редактора: модель проєкту, команди, історія.

pub mod audio;
pub mod command;
pub mod compose;
pub mod editor;
pub mod grade;
pub mod keys;
pub mod model;
pub mod interchange;
pub mod srt;
pub mod textedit;
pub mod time;

pub use audio::{AudioFx, Compressor, Eq, MasterAudio};
pub use compose::{BgRemove, BlendMode, ChromaKey, FrameInterp, StabAnalysis, Stabilize, TextAlign, TextAnim};
pub use command::{Command, EditError};
pub use editor::{Editor, LogEntry};
pub use grade::{Curves, Grade, Qualifier, Secondary, Wheel, Window, WindowShape, GRADE_PRESETS};
pub use keys::{Ease, Key, Keyframes, Param, SpeedPoint, Transform, SPEED_PRESETS};
pub use model::*;
pub use time::{Time, TICKS_PER_SEC};
