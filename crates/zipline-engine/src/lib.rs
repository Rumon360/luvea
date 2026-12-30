//! Zipline's download engine. No UI code belongs here.

mod error;
mod filename;
mod http;
mod partfile;
mod platform;
mod segments;
mod store;

pub use error::{Failure, FailureKind};
pub use filename::clean as clean_file_name;
pub use segments::{MIN_SPLIT, SavedSegment, Segment};
