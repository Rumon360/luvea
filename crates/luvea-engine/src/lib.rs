//! Luvea's download engine. No UI code belongs here.

mod download;
mod engine;
mod error;
mod filename;
mod http;
mod limit;
mod partfile;
mod platform;
mod queue;
mod segments;
mod store;

pub use download::Settings;
pub use engine::{DownloadInfo, Engine, EngineConfig, Event, NewDownload, Progress};
pub use error::{Failure, FailureKind};
pub use filename::clean as clean_file_name;
pub use http::RequestDetails;
pub use queue::{Local, MAIN, Plan, Queue, QueueId, Schedule, Then};
pub use segments::Segment;
pub use store::{DownloadId, State};
