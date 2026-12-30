//! The public handle: a list of downloads and what can be done with them.

use crate::{
    download::{End, Facts, Host, Job, Live, Settings, run},
    error::{Failure, FailureKind},
    filename::clean,
    http::{self, RequestDetails},
    partfile::part_path,
    segments::{SavedSegment, Segment, SegmentMap},
    store::{DownloadId, Record, State, Store},
};
use reqwest::Client;
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    runtime::Handle,
    sync::{Notify, broadcast, watch},
};
use tokio_util::sync::CancellationToken;
use url::Url;

/// At most ten progress events a second, however many downloads run.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// Speed is averaged over this long, so it is readable.
const SPEED_WINDOW: usize = 20;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Folder for the download list.
    pub data_dir: PathBuf,
    pub settings: Settings,
}

#[derive(Debug, Clone)]
pub struct NewDownload {
    pub url: Url,
    pub dir: PathBuf,
    pub details: RequestDetails,
    /// Chosen by the user. Wins over whatever the server says.
    pub name: Option<String>,
    /// The browser's idea. Used if the server doesn't name the file.
    pub suggested_name: Option<String>,
    pub connections: Option<u8>,
    pub start: bool,
}

impl NewDownload {
    pub fn new(url: Url, dir: impl Into<PathBuf>) -> Self {
        Self {
            url,
            dir: dir.into(),
            details: RequestDetails::default(),
            name: None,
            suggested_name: None,
            connections: None,
            start: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DownloadInfo {
    pub id: DownloadId,
    pub url: Url,
    pub dir: PathBuf,
    pub name: Option<String>,
    pub total: Option<u64>,
    pub received: u64,
    /// Bytes per second.
    pub speed: u64,
    pub connections: usize,
    pub resumable: Option<bool>,
    pub state: State,
    pub failure: Option<Failure>,
    pub added: u64,
    pub finished: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub id: DownloadId,
    pub received: u64,
    pub total: Option<u64>,
    pub speed: u64,
    pub connections: usize,
}

#[derive(Debug, Clone)]
pub enum Event {
    Added(DownloadId),
    /// Something other than progress changed.
    Changed(DownloadId),
    Removed(DownloadId),
    Progress(Vec<Progress>),
}

/// Cheap to clone. Needs a Tokio runtime when opened, not when used.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    me: Weak<Inner>,
    runtime: Handle,
    client: Client,
    settings: Settings,
    store: Mutex<Store>,
    entries: Mutex<BTreeMap<DownloadId, Entry>>,
    events: broadcast::Sender<Event>,
    online: watch::Sender<bool>,
    closing: CancellationToken,
    activity: Arc<Notify>,
}

struct Entry {
    record: Record,
    running: Option<Running>,
    /// Held for the whole of each user action, so two can never overlap.
    action: Arc<tokio::sync::Mutex<()>>,
}

impl From<Record> for Entry {
    fn from(record: Record) -> Self {
        Self {
            record,
            running: None,
            action: Arc::default(),
        }
    }
}

#[derive(Clone)]
struct Running {
    cancel: CancellationToken,
    done: CancellationToken,
    /// Stopped by the user rather than by quitting.
    stopped: Arc<AtomicBool>,
    live: Arc<Live>,
    speed: Arc<AtomicU64>,
}

impl Entry {
    fn received(&self) -> u64 {
        if let Some(r) = &self.running
            && let Some(map) = &*r.live.map.lock().unwrap()
        {
            return map.received();
        }
        match self.record.state {
            State::Finished => self.record.total.unwrap_or(0),
            _ => (self.record.segments.iter())
                .map(|s| s.done - s.start)
                .sum(),
        }
    }

    fn info(&self) -> DownloadInfo {
        let r = &self.record;
        DownloadInfo {
            id: r.id,
            url: r.url.clone(),
            dir: r.dir.clone(),
            name: r.name.clone(),
            total: r.total,
            received: self.received(),
            speed: self.running.as_ref().map_or(0, |r| r.speed.load(Relaxed)),
            connections: (self.running.as_ref()).map_or(0, |r| r.live.connections.load(Relaxed)),
            resumable: r.resumable,
            state: r.state,
            failure: r.failure.clone(),
            added: r.added,
            finished: r.finished,
        }
    }
}

impl Engine {
    /// Opens the download list and continues whatever was active when
    /// Zipline last stopped, whether it quit or crashed.
    pub fn open(config: EngineConfig) -> Result<Self, Failure> {
        std::fs::create_dir_all(&config.data_dir)?;
        let store = Store::open(&config.data_dir.join("downloads.db"))?;
        let entries: BTreeMap<_, _> = (store.all()?.into_iter())
            .map(|record| (record.id, Entry::from(record)))
            .collect();
        let active: Vec<_> = (entries.values())
            .filter(|e| e.record.state == State::Active)
            .map(|e| e.record.id)
            .collect();
        let client = http::client(Duration::from_secs(15))?;
        let inner = Arc::new_cyclic(|me| Inner {
            me: me.clone(),
            runtime: Handle::current(),
            client,
            settings: config.settings,
            store: Mutex::new(store),
            entries: Mutex::new(entries),
            events: broadcast::channel(1024).0,
            online: watch::channel(true).0,
            closing: CancellationToken::new(),
            activity: Arc::default(),
        });
        tokio::spawn(report_progress(
            inner.me.clone(),
            inner.activity.clone(),
            inner.closing.clone(),
        ));
        for id in active {
            inner.start(id)?;
        }
        Ok(Self { inner })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn add(&self, new: NewDownload) -> Result<DownloadId, Failure> {
        let mut url = new.url;
        let mut details = new.details;
        check_scheme(&url)?;
        take_login(&mut url, &mut details);
        let mut record = Record {
            id: DownloadId(0),
            url,
            details,
            dir: new.dir,
            name: new.name.map(|n| clean(&n)),
            final_name: None,
            suggested_name: new.suggested_name,
            connections: new.connections,
            total: None,
            resumable: None,
            validator: None,
            state: State::Paused,
            failure: None,
            added: now(),
            finished: None,
            segments: Vec::new(),
        };
        let id = self.inner.store.lock().unwrap().insert(&record)?;
        record.id = id;
        self.inner.lock().insert(id, record.into());
        self.inner.send(Event::Added(id));
        if new.start {
            self.inner.start(id)?;
        }
        Ok(id)
    }

    /// Stops a download and keeps its progress. Returns once it is saved.
    pub async fn pause(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id).await
    }

    pub async fn resume(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.start(id)
    }

    /// Throws progress away and downloads the file again. A finished file
    /// stays, and the new one gets a number.
    pub async fn restart(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id).await?;
        self.inner.discard_part(id)?;
        self.inner.change(id, |r| {
            r.segments.clear();
            r.total = None;
            r.resumable = None;
            r.validator = None;
            r.finished = None;
            r.final_name = None;
            r.state = State::Paused;
        })?;
        self.inner.start(id)
    }

    /// Replaces a link that stopped working. Progress is kept if the new
    /// link leads to the same file.
    pub async fn refresh_link(
        &self,
        id: DownloadId,
        mut url: Url,
        mut details: RequestDetails,
    ) -> Result<(), Failure> {
        check_scheme(&url)?;
        take_login(&mut url, &mut details);
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id).await?;
        self.inner.change(id, |r| {
            r.url = url;
            r.details = details;
        })?;
        self.inner.start(id)
    }

    /// Takes a download off the list. A finished file stays where it is.
    pub async fn remove(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id).await?;
        self.inner.discard_part(id)?;
        self.inner.store.lock().unwrap().delete(id)?;
        self.inner.lock().remove(&id);
        self.inner.send(Event::Removed(id));
        Ok(())
    }

    pub fn list(&self) -> Vec<DownloadInfo> {
        self.inner.lock().values().map(Entry::info).collect()
    }

    pub fn get(&self, id: DownloadId) -> Option<DownloadInfo> {
        self.inner.lock().get(&id).map(Entry::info)
    }

    /// The segment map, for drawing.
    pub fn segments(&self, id: DownloadId) -> Vec<Segment> {
        let entries = self.inner.lock();
        let Some(e) = entries.get(&id) else {
            return Vec::new();
        };
        if let Some(r) = &e.running
            && let Some(map) = &*r.live.map.lock().unwrap()
        {
            return map.segments().to_vec();
        }
        (e.record.total)
            .and_then(|t| SegmentMap::restore(t, &e.record.segments))
            .map_or_else(Vec::new, |m| m.segments().to_vec())
    }

    /// While offline, downloads wait instead of using up their attempts.
    pub fn set_online(&self, online: bool) {
        self.inner.online.send_replace(online);
    }

    /// Saves everything and stops. Active downloads continue next time.
    pub async fn shutdown(&self) {
        self.inner.closing.cancel();
        let running: Vec<_> = (self.inner.lock().values())
            .filter_map(|e| e.running.clone())
            .collect();
        for r in running {
            r.done.cancelled().await;
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<DownloadId, Entry>> {
        self.entries.lock().unwrap()
    }

    fn send(&self, event: Event) {
        // Nobody listening is fine.
        let _ = self.events.send(event);
    }

    fn entry<T>(&self, id: DownloadId, f: impl FnOnce(&mut Entry) -> T) -> Result<T, Failure> {
        self.lock().get_mut(&id).map(f).ok_or_else(|| {
            Failure::new(
                FailureKind::Permanent,
                "This download is no longer on the list.",
            )
        })
    }

    /// Edits a record, saves it and tells everyone.
    fn change(&self, id: DownloadId, edit: impl FnOnce(&mut Record)) -> Result<(), Failure> {
        let record = self.entry(id, |e| {
            edit(&mut e.record);
            e.record.clone()
        })?;
        self.store.lock().unwrap().update(&record)?;
        self.send(Event::Changed(id));
        Ok(())
    }

    fn start(&self, id: DownloadId) -> Result<(), Failure> {
        if self.closing.is_cancelled() {
            return Ok(());
        }
        let running = Running {
            // Closing the engine stops every download.
            cancel: self.closing.child_token(),
            done: CancellationToken::new(),
            stopped: Arc::default(),
            live: Arc::default(),
            speed: Arc::default(),
        };
        let started = self.entry(id, |e| {
            if e.running.is_some() || e.record.state == State::Finished {
                return false;
            }
            e.running = Some(running.clone());
            true
        })?;
        if !started {
            return Ok(());
        }
        let saved = self.change(id, |r| {
            r.state = State::Active;
            r.failure = None;
        });
        if let Err(e) = saved {
            self.entry(id, |e| e.running = None)?;
            return Err(e);
        }
        let host = self.me.upgrade().expect("we are borrowed from it");
        let job = Job {
            record: self.entry(id, |e| e.record.clone())?,
            client: self.client.clone(),
            settings: self.settings.clone(),
            online: self.online.subscribe(),
            cancel: running.cancel.clone(),
            live: running.live.clone(),
            host: host.clone(),
        };
        self.runtime.spawn(async move {
            // Runs even if the download panics, so nobody waits forever.
            let _done = running.done.clone().drop_guard();
            let end = tokio::spawn(run(job)).await.unwrap_or_else(|e| {
                End::Failed(Failure::new(
                    FailureKind::Permanent,
                    format!("Zipline ran into a problem. Resume to try again. ({e})"),
                ))
            });
            host.ended(id, end);
        });
        self.activity.notify_one();
        Ok(())
    }

    /// Waits until no other action runs on this download. Fails if one of
    /// them removed it.
    async fn turn(&self, id: DownloadId) -> Result<tokio::sync::OwnedMutexGuard<()>, Failure> {
        let action = self.entry(id, |e| e.action.clone())?;
        let turn = action.lock_owned().await;
        self.entry(id, |_| turn)
    }

    async fn stop(&self, id: DownloadId) -> Result<(), Failure> {
        if let Some(r) = self.entry(id, |e| e.running.clone())? {
            r.stopped.store(true, Relaxed);
            r.cancel.cancel();
            r.done.cancelled().await;
        }
        Ok(())
    }

    fn ended(&self, id: DownloadId, end: End) {
        let running = self.entry(id, |e| e.running.take()).ok().flatten();
        let stopped = running.is_some_and(|r| r.stopped.load(Relaxed));
        let result = self.change(id, |r| match end {
            End::Finished { name, total } => {
                r.state = State::Finished;
                r.name = Some(name);
                r.total = Some(total);
                r.finished = Some(now());
                r.segments.clear();
                // Cookies and passwords have done their job.
                r.details = RequestDetails::default();
            }
            End::Cancelled if stopped => r.state = State::Paused,
            // Zipline is quitting. Still active, so it continues next time.
            End::Cancelled => {}
            End::Failed(f) => {
                r.state = match f.kind {
                    FailureKind::DiskFull => State::Paused,
                    _ => State::Failed,
                };
                r.failure = Some(f);
            }
        });
        if let Err(e) = result {
            tracing::error!(id = id.0, "could not save the result: {e}");
        }
    }

    /// Deletes the unfinished file, if there is one.
    fn discard_part(&self, id: DownloadId) -> Result<(), Failure> {
        let part = self.entry(id, |e| {
            let r = &e.record;
            (r.state != State::Finished && r.resumable.is_some())
                .then(|| r.name.as_ref().map(|n| part_path(&r.dir, n)))
                .flatten()
        })?;
        match part.map(std::fs::remove_file) {
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

impl Host for Inner {
    fn begun(&self, id: DownloadId, facts: &Facts) -> Result<(), Failure> {
        self.change(id, |r| {
            r.name = Some(facts.name.clone());
            r.total = facts.total;
            r.resumable = Some(facts.resumable);
            r.validator = facts.validator.clone();
            r.segments.clear();
        })
    }

    fn finishing(&self, id: DownloadId, name: &str) -> Result<(), Failure> {
        self.change(id, |r| r.final_name = Some(name.to_owned()))
    }

    fn checkpoint(&self, id: DownloadId, segments: Vec<SavedSegment>) -> Result<(), Failure> {
        self.store.lock().unwrap().save_segments(id, &segments)?;
        self.entry(id, |e| e.record.segments = segments)
    }
}

/// Sleeps completely while nothing is downloading.
async fn report_progress(inner: Weak<Inner>, activity: Arc<Notify>, closing: CancellationToken) {
    let mut history: BTreeMap<DownloadId, VecDeque<(Instant, u64)>> = BTreeMap::new();
    let mut idle = true;
    loop {
        tokio::select! {
            () = closing.cancelled() => return,
            () = activity.notified(), if idle => {}
            () = tokio::time::sleep(PROGRESS_EVERY), if !idle => {}
        }
        let Some(inner) = inner.upgrade() else { return };
        let now = Instant::now();
        let mut report = Vec::new();
        {
            let entries = inner.lock();
            history.retain(|id, _| entries.get(id).is_some_and(|e| e.running.is_some()));
            for (id, e) in entries.iter() {
                let Some(r) = &e.running else { continue };
                let samples = history.entry(*id).or_default();
                let wire = r.live.wire.load(Relaxed);
                if samples.back().is_some_and(|(_, last)| *last > wire) {
                    samples.clear(); // A new run started counting from zero.
                }
                samples.push_back((now, wire));
                if samples.len() > SPEED_WINDOW {
                    samples.pop_front();
                }
                let (since, base) = samples[0];
                let elapsed = now.duration_since(since).as_secs_f64();
                let speed = match elapsed {
                    s if s > 0.0 => ((wire - base) as f64 / s) as u64,
                    _ => 0,
                };
                r.speed.store(speed, Relaxed);
                report.push(Progress {
                    id: *id,
                    received: e.received(),
                    total: e.record.total,
                    speed,
                    connections: r.live.connections.load(Relaxed),
                });
            }
        }
        idle = report.is_empty();
        if !idle {
            inner.send(Event::Progress(report));
        }
    }
}

fn check_scheme(url: &Url) -> Result<(), Failure> {
    if matches!(url.scheme(), "http" | "https") && url.has_host() {
        return Ok(());
    }
    Err(Failure::new(
        FailureKind::Permanent,
        "Zipline can only download links that start with http:// or https://.",
    ))
}

/// Moves `user:password@` out of the link, which is stored in the open.
fn take_login(url: &mut Url, details: &mut RequestDetails) {
    if !url.username().is_empty() {
        let decode = |s: &str| crate::filename::percent_decode(s);
        details.username.get_or_insert(decode(url.username()));
        if let Some(p) = url.password() {
            details.password.get_or_insert(decode(p));
        }
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |d| d.as_secs())
}
