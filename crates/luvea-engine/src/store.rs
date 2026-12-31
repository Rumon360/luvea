//! The download list on disk.

use crate::{
    error::Failure,
    http::{RequestDetails, Validator},
    platform,
    queue::{MAIN, Plan, Queue, QueueId},
    segments::SavedSegment,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DownloadId(pub i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Active,
    /// Waits for its turn in a queue.
    Queued,
    Paused,
    Finished,
    Failed,
}

/// Everything known about a download. Segments are stored separately because
/// they change every second.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    #[serde(skip, default = "unsaved")]
    pub id: DownloadId,
    pub url: Url,
    /// Encrypted in its own column, never in the readable one.
    #[serde(skip)]
    pub details: RequestDetails,
    pub dir: PathBuf,
    /// Known once the server has answered.
    pub name: Option<String>,
    /// Set just before the finished file is renamed, so that a crash at that
    /// moment can be told apart from a lost file.
    #[serde(default)]
    pub final_name: Option<String>,
    pub suggested_name: Option<String>,
    pub connections: Option<u8>,
    pub total: Option<u64>,
    /// `None` until the server has answered.
    pub resumable: Option<bool>,
    pub validator: Option<Validator>,
    pub state: State,
    pub failure: Option<Failure>,
    /// Seconds since 1970.
    pub added: u64,
    pub finished: Option<u64>,
    #[serde(default)]
    pub queue: Option<QueueId>,
    /// Lowest goes first in its queue.
    #[serde(default)]
    pub position: i64,
    /// Turns in the queue that ended in failure.
    #[serde(default)]
    pub turns: u8,
    /// Bytes per second for this download alone.
    #[serde(default)]
    pub limit: Option<u64>,
    #[serde(skip)]
    pub segments: Vec<SavedSegment>,
}

fn unsaved() -> DownloadId {
    DownloadId(0)
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, Failure> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // With WAL this can lose the newest checkpoint on power loss, never
        // damage the file. Losing one only means downloading a little again.
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // Deleted cookies must not linger in free pages.
        db.pragma_update(None, "secure_delete", "ON")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS downloads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                record TEXT NOT NULL,
                details BLOB,
                segments TEXT NOT NULL DEFAULT '[]'
            );
            CREATE TABLE IF NOT EXISTS queues (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                queue TEXT NOT NULL
            );
            PRAGMA user_version = 1;",
        )?;
        db.execute(
            "INSERT OR IGNORE INTO queues (id, queue) VALUES (?1, ?2)",
            params![MAIN.0, json(&Queue::new(Plan::new("Main")))],
        )?;
        Ok(Self { db })
    }

    pub fn insert_queue(&self, queue: &Queue) -> Result<QueueId, Failure> {
        self.db
            .execute("INSERT INTO queues (queue) VALUES (?1)", [json(queue)])?;
        Ok(QueueId(self.db.last_insert_rowid()))
    }

    pub fn update_queue(&self, queue: &Queue) -> Result<(), Failure> {
        self.db.execute(
            "UPDATE queues SET queue = ?2 WHERE id = ?1",
            params![queue.id.0, json(queue)],
        )?;
        Ok(())
    }

    pub fn delete_queue(&self, id: QueueId) -> Result<(), Failure> {
        self.db
            .execute("DELETE FROM queues WHERE id = ?1", [id.0])?;
        Ok(())
    }

    pub fn queues(&self) -> Result<Vec<Queue>, Failure> {
        let mut query = self.db.prepare("SELECT id, queue FROM queues")?;
        let rows = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut queues = Vec::new();
        for row in rows {
            let (id, queue) = row?;
            // An unreadable queue keeps its downloads and loses its settings.
            let mut queue: Queue = serde_json::from_str(&queue).unwrap_or_else(|e| {
                tracing::error!("queue {id} is unreadable: {e}");
                Queue::new(Plan::new(if id == MAIN.0 { "Main" } else { "Queue" }))
            });
            queue.id = QueueId(id);
            queues.push(queue);
        }
        Ok(queues)
    }

    pub fn insert(&self, record: &Record) -> Result<DownloadId, Failure> {
        self.db.execute(
            "INSERT INTO downloads (record, details, segments) VALUES (?1, ?2, ?3)",
            params![json(record), seal(&record.details)?, json(&record.segments)],
        )?;
        Ok(DownloadId(self.db.last_insert_rowid()))
    }

    pub fn update(&self, record: &Record) -> Result<(), Failure> {
        self.db.execute(
            "UPDATE downloads SET record = ?2, details = ?3, segments = ?4 WHERE id = ?1",
            params![
                record.id.0,
                json(record),
                seal(&record.details)?,
                json(&record.segments)
            ],
        )?;
        Ok(())
    }

    pub fn save_segments(&self, id: DownloadId, segments: &[SavedSegment]) -> Result<(), Failure> {
        self.db.execute(
            "UPDATE downloads SET segments = ?2 WHERE id = ?1",
            params![id.0, json(segments)],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: DownloadId) -> Result<(), Failure> {
        self.db
            .execute("DELETE FROM downloads WHERE id = ?1", [id.0])?;
        Ok(())
    }

    pub fn all(&self) -> Result<Vec<Record>, Failure> {
        let mut query = self
            .db
            .prepare("SELECT id, record, details, segments FROM downloads ORDER BY id")?;
        let rows = query.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (id, record, details, segments) = row?;
            // One unreadable row shouldn't hide all the others.
            let mut record: Record = match serde_json::from_str(&record) {
                Ok(r) => r,
                Err(e) => {
                    tracing::error!("skipping unreadable download {id}: {e}");
                    continue;
                }
            };
            record.id = DownloadId(id);
            record.details = details.and_then(|d| unseal(&d)).unwrap_or_default();
            record.segments = serde_json::from_str(&segments).unwrap_or_default();
            records.push(record);
        }
        Ok(records)
    }
}

fn json<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).expect("plain data always serializes")
}

fn seal(details: &RequestDetails) -> Result<Option<Vec<u8>>, Failure> {
    if *details == RequestDetails::default() {
        return Ok(None);
    }
    Ok(Some(platform::protect(json(details).as_bytes())?))
}

fn unseal(data: &[u8]) -> Option<RequestDetails> {
    // Fails when the profile moved to another PC. The download still works
    // unless it needed a login, and then the server says so.
    let plain = platform::unprotect(data).ok()?;
    serde_json::from_slice(&plain).ok()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            id: DownloadId(0),
            url: Url::parse("https://x.test/a.bin").unwrap(),
            details: RequestDetails {
                cookies: Some("sid=TOPSECRETCOOKIE".into()),
                ..Default::default()
            },
            dir: r"C:\Downloads".into(),
            name: Some("a.bin".into()),
            final_name: None,
            suggested_name: None,
            connections: None,
            total: Some(10),
            resumable: Some(true),
            validator: Some(Validator::ETag("\"abc\"".into())),
            state: State::Paused,
            failure: None,
            added: 1,
            finished: None,
            queue: None,
            position: 0,
            turns: 0,
            limit: None,
            segments: vec![SavedSegment {
                start: 0,
                done: 4,
                end: 10,
            }],
        }
    }

    /// Reads the database and its log, which SQLite keeps open but shared.
    fn disk_contains(dir: &Path, needle: &[u8]) -> bool {
        ["z.db", "z.db-wal"].iter().any(|f| {
            let bytes = std::fs::read(dir.join(f)).unwrap();
            bytes.windows(needle.len()).any(|w| w == needle)
        })
    }

    #[test]
    fn survives_reopening_without_exposing_cookies() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("z.db");
        let mut r = record();
        {
            let s = Store::open(&path).unwrap();
            r.id = s.insert(&r).unwrap();
            r.segments[0].done = 7;
            s.save_segments(r.id, &r.segments).unwrap();
            assert!(disk_contains(d.path(), b"x.test"));
            assert!(!disk_contains(d.path(), b"TOPSECRETCOOKIE"));
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.all().unwrap(), vec![r.clone()]);
        s.delete(r.id).unwrap();
        assert!(s.all().unwrap().is_empty());
    }
}
