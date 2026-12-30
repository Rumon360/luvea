use serde::{Deserialize, Serialize};
use std::fmt;

/// Why a download stopped. The UI uses this to pick the next step to offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureKind {
    /// Worth trying again: timeouts, resets, busy servers.
    Temporary,
    /// The link no longer works. A new link can continue the download.
    LinkExpired,
    /// The file on the server is not the one that was started.
    FileChanged,
    /// The server wants a user name and password.
    LoginRequired,
    DiskFull,
    /// The file can't be written: permissions, missing drive, name.
    Disk,
    NotFound,
    /// Anything else that trying again won't fix.
    Permanent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: FailureKind,
    pub message: String,
}

impl Failure {
    pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn temporary(message: impl Into<String>) -> Self {
        Self::new(FailureKind::Temporary, message)
    }

    pub(crate) fn changed() -> Self {
        Self::new(
            FailureKind::FileChanged,
            "The file on the server has changed. Restart the download to get the new version.",
        )
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match e.kind() {
            StorageFull | QuotaExceeded => Self::new(
                FailureKind::DiskFull,
                "The disk is full. Free some space, then resume.",
            ),
            PermissionDenied => Self::new(
                FailureKind::Disk,
                "Zipline can't write to this folder. Choose another folder.",
            ),
            NotFound => Self::new(
                FailureKind::Disk,
                "The partly downloaded file or its folder is missing. Restart the download.",
            ),
            _ => Self::new(
                FailureKind::Disk,
                format!("Unable to write the file. Check the drive and resume. ({e})"),
            ),
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        Self::new(
            FailureKind::Disk,
            format!("Unable to save the download list. ({e})"),
        )
    }
}
