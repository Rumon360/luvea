//! The public handle: a list of downloads and what can be done with them.

use crate::{
    download::{End, Facts, Host, Job, Live, Settings, run},
    error::{Failure, FailureKind},
    filename::clean,
    http::{self, RequestDetails},
    limit::{Limiter, Limits},
    partfile::part_path,
    queue::{Due, MAIN, Plan, Queue, QueueId},
    segments::{SavedSegment, Segment, SegmentMap},
    store::{DownloadId, Record, State, Store},
};
use reqwest::Client;
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering::Relaxed},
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
/// A queued download that failed this often is left alone.
const TURNS: u8 = 3;
/// Speed is averaged over this long, so it is readable.
const SPEED_WINDOW: usize = 20;

#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Folder for the download list.
    pub data_dir: PathBuf,
    pub settings: Settings,
    /// Bytes per second for all downloads together.
    pub speed_limit: Option<u64>,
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
    /// Waits in this queue, whatever `start` says.
    pub queue: Option<QueueId>,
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
            queue: None,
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
    pub queue: Option<QueueId>,
    /// Lowest goes first in its queue.
    pub position: i64,
    /// Bytes per second for this download alone.
    pub limit: Option<u64>,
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
    /// A queue was added, removed, edited, started or stopped.
    Queues,
    /// A queue has nothing left to download.
    QueueFinished(QueueId),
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
    /// Never locked together with `entries`.
    queues: Mutex<BTreeMap<QueueId, Queue>>,
    /// Held while a queue picks its next downloads.
    filling: Mutex<()>,
    limit: Arc<Limiter>,
    /// A schedule changed.
    replanned: Notify,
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
    /// What it becomes when stopped. `None` while running or quitting.
    stopped: Arc<Mutex<Option<State>>>,
    limit: Arc<Limiter>,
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
            queue: r.queue,
            position: r.position,
            limit: r.limit,
        }
    }
}

impl Engine {
    /// Opens the download list and continues whatever was active when
    /// Luvea last stopped, whether it quit or crashed.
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
        let queues = store.queues()?.into_iter().map(|q| (q.id, q)).collect();
        let client = http::client(Duration::from_secs(15))?;
        let inner = Arc::new_cyclic(|me| Inner {
            me: me.clone(),
            runtime: Handle::current(),
            client,
            settings: config.settings,
            store: Mutex::new(store),
            entries: Mutex::new(entries),
            queues: Mutex::new(queues),
            filling: Mutex::default(),
            limit: Arc::new(Limiter::new(config.speed_limit)),
            replanned: Notify::new(),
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
        inner.fill();
        tokio::spawn(follow_clock(inner.me.clone(), inner.closing.clone()));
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
        if let Some(queue) = new.queue {
            self.inner.queue(queue, |_| ())?;
        }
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
            state: match new.queue {
                Some(_) => State::Queued,
                None => State::Paused,
            },
            failure: None,
            added: now(),
            finished: None,
            queue: new.queue,
            position: new.queue.map_or(0, |q| self.inner.last_position(q) + 1),
            turns: 0,
            limit: None,
            segments: Vec::new(),
        };
        let id = self.inner.store.lock().unwrap().insert(&record)?;
        record.id = id;
        self.inner.lock().insert(id, record.into());
        self.inner.send(Event::Added(id));
        if new.queue.is_some() {
            self.inner.fill();
        } else if new.start {
            self.inner.start(id)?;
        }
        Ok(id)
    }

    /// Stops a download and keeps its progress. Returns once it is saved.
    pub async fn pause(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id, State::Paused).await?;
        if self.inner.entry(id, |e| e.record.state)? == State::Queued {
            self.inner.change(id, |r| r.state = State::Paused)?;
        }
        Ok(())
    }

    /// Starts a download right away, even before its turn in a queue.
    pub async fn resume(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.entry(id, |e| e.record.turns = 0)?;
        self.inner.start(id)
    }

    /// Pauses everything and stops the queues. Returns the queues that were
    /// running.
    pub async fn pause_all(&self) -> Result<Vec<QueueId>, Failure> {
        let running: Vec<QueueId> = (self.queues().iter())
            .filter(|q| q.running)
            .map(|q| q.id)
            .collect();
        for id in &running {
            self.stop_queue(*id).await?;
        }
        for d in self.list().iter().filter(|d| d.state == State::Active) {
            self.pause(d.id).await?;
        }
        Ok(running)
    }

    /// Bytes per second for all downloads together.
    pub fn set_speed_limit(&self, limit: Option<u64>) {
        self.inner.limit.set(limit);
    }

    /// Bytes per second for one download.
    pub fn set_download_limit(&self, id: DownloadId, limit: Option<u64>) -> Result<(), Failure> {
        self.inner.change(id, |r| r.limit = limit)?;
        self.inner.entry(id, |e| {
            if let Some(r) = &e.running {
                r.limit.set(limit);
            }
        })
    }

    pub fn queues(&self) -> Vec<Queue> {
        self.inner
            .queues
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect()
    }

    pub fn add_queue(&self, plan: Plan) -> Result<QueueId, Failure> {
        let mut queue = Queue::new(Plan::new(""));
        queue.change_plan(plan, (self.inner.settings.clock)());
        queue.id = self.inner.store.lock().unwrap().insert_queue(&queue)?;
        let id = queue.id;
        self.inner.queues.lock().unwrap().insert(id, queue);
        self.inner.send(Event::Queues);
        self.inner.replanned.notify_one();
        Ok(id)
    }

    pub fn change_queue(&self, id: QueueId, plan: Plan) -> Result<(), Failure> {
        let now = (self.inner.settings.clock)();
        self.inner.change_queue(id, |q| q.change_plan(plan, now))?;
        self.inner.replanned.notify_one();
        self.inner.fill();
        Ok(())
    }

    /// Its downloads stay on the list, paused. The main queue can't go.
    pub async fn remove_queue(&self, id: QueueId) -> Result<(), Failure> {
        if id == MAIN {
            return Err(Failure::new(
                FailureKind::Permanent,
                "The main queue can't be deleted.",
            ));
        }
        self.stop_queue(id).await?;
        for d in self.inner.members(id) {
            self.enqueue(d, None).await?;
        }
        self.inner.store.lock().unwrap().delete_queue(id)?;
        self.inner.queues.lock().unwrap().remove(&id);
        self.inner.send(Event::Queues);
        Ok(())
    }

    /// Runs a queue until it is empty or stopped. Paused and failed
    /// downloads in it get another chance.
    pub async fn start_queue(&self, id: QueueId) -> Result<(), Failure> {
        if self.inner.queue(id, |q| q.running)? {
            return Ok(());
        }
        for d in self.inner.members(id) {
            let Ok(_turn) = self.inner.turn(d).await else {
                continue;
            };
            let state = self.inner.entry(d, |e| e.record.state)?;
            if state != State::Active {
                self.inner.change(d, |r| {
                    r.state = State::Queued;
                    r.failure = None;
                    r.turns = 0;
                })?;
            }
        }
        let now = (self.inner.settings.clock)();
        self.inner.change_queue(id, |q| q.started(now))?;
        self.inner.replanned.notify_one();
        self.inner.fill();
        Ok(())
    }

    /// Its active downloads go back to waiting and keep their progress.
    pub async fn stop_queue(&self, id: QueueId) -> Result<(), Failure> {
        self.inner.change_queue(id, Queue::stopped)?;
        for d in self.inner.members(id) {
            if let Ok(_turn) = self.inner.turn(d).await {
                self.inner.stop(d, State::Queued).await?;
            }
        }
        Ok(())
    }

    /// Puts a download at the end of a queue, or takes it out of its queue.
    pub async fn enqueue(&self, id: DownloadId, queue: Option<QueueId>) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        if let Some(queue) = queue {
            self.inner.queue(queue, |_| ())?;
        }
        let (state, old) = self.inner.entry(id, |e| (e.record.state, e.record.queue))?;
        if state == State::Finished || queue == old {
            return Ok(());
        }
        let position = queue.map_or(0, |q| self.inner.last_position(q) + 1);
        self.inner.change(id, |r| {
            r.queue = queue;
            r.position = position;
            r.turns = 0;
            r.state = match (r.state, queue) {
                (State::Active, _) => State::Active,
                (_, Some(_)) => {
                    r.failure = None;
                    State::Queued
                }
                (State::Queued, None) => State::Paused,
                (state, None) => state,
            };
        })
    }

    /// Moves downloads one place up or down in their queue.
    pub fn shift(&self, queue: QueueId, ids: &[DownloadId], up: bool) -> Result<(), Failure> {
        let mut order = self.inner.members(queue);
        shift(&mut order, |id| ids.contains(id), up);
        for (position, id) in (0..).zip(order) {
            if self.inner.entry(id, |e| e.record.position)? != position {
                self.inner.change(id, |r| r.position = position)?;
            }
        }
        Ok(())
    }

    /// Throws progress away and downloads the file again. A finished file
    /// stays, and the new one gets a number.
    pub async fn restart(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id, State::Paused).await?;
        self.inner.discard_part(id)?;
        self.inner.change(id, |r| {
            r.segments.clear();
            r.total = None;
            r.resumable = None;
            r.validator = None;
            r.finished = None;
            r.final_name = None;
            r.turns = 0;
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
        self.inner.stop(id, State::Paused).await?;
        self.inner.change(id, |r| {
            r.url = url;
            r.details = details;
        })?;
        self.inner.start(id)
    }

    /// Takes a download off the list. A finished file stays where it is.
    pub async fn remove(&self, id: DownloadId) -> Result<(), Failure> {
        let _turn = self.inner.turn(id).await?;
        self.inner.stop(id, State::Paused).await?;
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
            limit: Arc::new(Limiter::new(self.entry(id, |e| e.record.limit)?)),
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
            limits: Limits([running.limit.clone(), self.limit.clone()]),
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
                    format!("Luvea ran into a problem. Resume to try again. ({e})"),
                ))
            });
            host.ended(id, end);
        });
        self.activity.notify_one();
        Ok(())
    }

    /// Waits until no other action runs on this download. Fails if one of
    /// them removed it.
    async fn turn(&self, id: DownloadId) -> Result<Turn<'_>, Failure> {
        let action = self.entry(id, |e| e.action.clone())?;
        let turn = Turn {
            inner: self,
            lock: Some(action.lock_owned().await),
        };
        self.entry(id, |_| turn)
    }

    async fn stop(&self, id: DownloadId, becomes: State) -> Result<(), Failure> {
        if let Some(r) = self.entry(id, |e| e.running.clone())? {
            *r.stopped.lock().unwrap() = Some(becomes);
            r.cancel.cancel();
            r.done.cancelled().await;
        }
        Ok(())
    }

    fn ended(&self, id: DownloadId, end: End) {
        let running = self.entry(id, |e| e.running.take()).ok().flatten();
        let stopped = running.and_then(|r| *r.stopped.lock().unwrap());
        let queue = self.entry(id, |e| e.record.queue).ok().flatten();
        let queue = queue.filter(|q| self.queue(*q, |q| q.running) == Ok(true));
        let last = queue.map_or(0, |q| self.last_position(q));
        let result = self.change(id, |r| match end {
            End::Finished { name, total } => {
                r.state = State::Finished;
                r.queue = None;
                r.name = Some(name);
                r.total = Some(total);
                r.finished = Some(now());
                r.segments.clear();
                // Cookies and passwords have done their job.
                r.details = RequestDetails::default();
            }
            End::Cancelled if let Some(state) = stopped => r.state = state,
            // Luvea is quitting. Still active, so it continues next time.
            End::Cancelled => {}
            // Others go first, then it gets another turn. Not when only the
            // user can put it right.
            End::Failed(f)
                if queue.is_some()
                    && r.turns + 1 < TURNS
                    && matches!(f.kind, FailureKind::Temporary | FailureKind::Permanent) =>
            {
                r.turns += 1;
                r.position = last + 1;
                r.state = State::Queued;
            }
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
        self.fill();
    }

    fn queue<T>(&self, id: QueueId, f: impl FnOnce(&mut Queue) -> T) -> Result<T, Failure> {
        (self.queues.lock().unwrap().get_mut(&id).map(f))
            .ok_or_else(|| Failure::new(FailureKind::Permanent, "This queue no longer exists."))
    }

    fn change_queue(&self, id: QueueId, edit: impl FnOnce(&mut Queue)) -> Result<(), Failure> {
        let queue = self.queue(id, |q| {
            edit(q);
            q.clone()
        })?;
        self.store.lock().unwrap().update_queue(&queue)?;
        self.send(Event::Queues);
        Ok(())
    }

    /// What is in a queue, first to last.
    fn members(&self, queue: QueueId) -> Vec<DownloadId> {
        let entries = self.lock();
        let mut all: Vec<_> = (entries.values())
            .filter(|e| e.record.queue == Some(queue))
            .map(|e| (e.record.position, e.record.id))
            .collect();
        all.sort_unstable();
        all.into_iter().map(|(_, id)| id).collect()
    }

    fn last_position(&self, queue: QueueId) -> i64 {
        (self.lock().values())
            .filter(|e| e.record.queue == Some(queue))
            .map(|e| e.record.position)
            .max()
            .unwrap_or(-1)
    }

    /// Starts waiting downloads in every running queue that has room.
    fn fill(&self) {
        if self.closing.is_cancelled() {
            return;
        }
        let _one = self.filling.lock().unwrap();
        let running: Vec<Queue> = (self.queues.lock().unwrap().values())
            .filter(|q| q.running)
            .cloned()
            .collect();
        for queue in running {
            if let Err(e) = self.fill_queue(&queue) {
                tracing::error!(queue = queue.id.0, "queue can't continue: {e}");
            }
        }
    }

    fn fill_queue(&self, queue: &Queue) -> Result<(), Failure> {
        let (mut active, mut left) = (0, 0);
        let mut waiting = Vec::new();
        for e in self.lock().values() {
            let r = &e.record;
            if r.queue != Some(queue.id) {
                continue;
            }
            match r.state {
                State::Active => active += 1,
                State::Queued => waiting.push((r.position, r.id, e.action.clone())),
                // Paused by the user, who may well resume it.
                State::Paused if r.failure.is_none() => left += 1,
                _ => {}
            }
        }
        waiting.sort_unstable_by_key(|(position, id, _)| (*position, *id));
        left += active + waiting.len();
        let mut worked = active > 0;
        for (_, id, action) in waiting {
            if active >= usize::from(queue.plan.parallel.max(1)) {
                break;
            }
            // Something else is being done to it, and calls us again after.
            let Ok(_turn) = action.try_lock_owned() else {
                continue;
            };
            if self.entry(id, |e| e.record.state == State::Queued) == Ok(true) {
                self.start(id)?;
                active += 1;
                worked = true;
            }
        }
        if worked && !queue.worked {
            self.change_queue(queue.id, |q| q.worked = true)?;
        }
        if left == 0 {
            self.change_queue(queue.id, Queue::stopped)?;
            if queue.worked {
                self.send(Event::QueueFinished(queue.id));
            }
        }
        Ok(())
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

/// One action on a download. Its queue may move on once it is over.
struct Turn<'a> {
    inner: &'a Inner,
    lock: Option<tokio::sync::OwnedMutexGuard<()>>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.lock.take();
        self.inner.fill();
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

/// Starts and stops queues on time. Sleeps while none has a schedule.
async fn follow_clock(inner: Weak<Inner>, closing: CancellationToken) {
    loop {
        let Some(inner) = inner.upgrade() else { return };
        let now = (inner.settings.clock)();
        let (mut watching, mut due) = (false, Vec::new());
        for q in inner.queues.lock().unwrap().values() {
            watching |= q.watches_clock();
            due.extend(q.due(now).map(|d| (q.id, d)));
        }
        let tick = inner.settings.tick;
        let engine = Engine { inner };
        for (id, due) in due {
            let done = match due {
                Due::Start => engine.start_queue(id).await,
                Due::Stop => engine.stop_queue(id).await,
            };
            if let Err(e) = done {
                tracing::error!(queue = id.0, "the schedule failed: {e}");
            }
        }
        tokio::select! {
            () = closing.cancelled() => return,
            () = engine.inner.replanned.notified() => {}
            () = tokio::time::sleep(tick), if watching => {}
        }
    }
}

/// Moves the chosen ones past one neighbour each.
fn shift<T>(all: &mut [T], chosen: impl Fn(&T) -> bool, up: bool) {
    if !up {
        all.reverse();
    }
    for ix in 1..all.len() {
        if chosen(&all[ix]) && !chosen(&all[ix - 1]) {
            all.swap(ix, ix - 1);
        }
    }
    if !up {
        all.reverse();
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
        "Luvea can only download links that start with http:// or https://.",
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
