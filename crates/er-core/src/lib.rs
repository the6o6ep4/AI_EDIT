//! Ядро редактора: модель проєкту, команди, історія.

pub mod command;
pub mod editor;
pub mod model;
pub mod time;

pub use command::{Command, EditError};
pub use editor::{Editor, LogEntry};
pub use model::*;
pub use time::{Time, TICKS_PER_SEC};
