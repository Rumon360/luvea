//! Runs one download: a coordinator that owns a set of connections.
//!
//! Workers are never aborted. They notice the stop signal, write what they
//! hold and return, so saved positions always match the file.

use crate::{
    error::{Failure, FailureKind},
    http::{self, Expect, RangeAnswer, Rejection, Target, Validator, network_failure},
    limit::Limits,
    partfile::{PartFile, part_path},
    platform,
    queue::Local,
    segments::{Claim, SavedSegment, SegmentMap},
    store::{DownloadId, Record},
};
use bytes::Bytes;
use reqwest::{Client, Response};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    sync::watch,
    task::{JoinSet, spawn_blocking},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;
use url::Url;

/// Bytes collected before each write. Larger writes cost less CPU.
const WRITE_SIZE: usize = 512 * 1024;
/// Slow connections still write this often, so each save has something new.
const WRITE_EVERY: Duration = Duration::from_millis(250);
/// Re-read before a resume point when the server offers no validator.
const OVERLAP: u64 = 64 * 1024;
/// Stands in for "unknown". Far beyond any file, and safe to add to.
const UNKNOWN: u64 = u64::MAX / 2;

#[derive(Debug, Clone)]
pub struct Settings {
    pub connections: u8,
    /// How often positions are saved.
    pub checkpoint: Duration,
    /// Give up on a connection that has been silent this long.
    pub silence: Duration,
    /// First retry delay. It doubles each time, up to `max_backoff`.
    pub backoff: Duration,
    pub max_backoff: Duration,
    /// Failures in a row without a single new byte.
    pub max_attempts: u32,
    /// Pause between opening connections.
    pub ramp: Duration,
    /// How often schedules are compared with the clock.
    pub tick: Duration,
    pub clock: fn() -> Local,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            connections: 8,
            checkpoint: Duration::from_secs(1),
            silence: Duration::from_secs(30),
            backoff: Duration::from_millis(500),
            max_backoff: Duration::from_secs(30),
            max_attempts: 10,
            ramp: Duration::from_millis(50),
            tick: Duration::from_secs(10),
            clock: platform::local_time,
        }
    }
}

/// What the rest of the program can see while a download runs.
#[derive(Debug, Default)]
pub struct Live {
    pub map: Mutex<Option<SegmentMap>>,
    /// Bytes received in this run. Only ever grows, so it suits speed.
    pub wire: AtomicU64,
    pub connections: AtomicUsize,
}

impl Live {
    fn with_map<T>(&self, f: impl FnOnce(&mut SegmentMap) -> T) -> T {
        let mut map = self.map.lock().unwrap();
        f(map.as_mut().expect("set before any worker starts"))
    }
}

/// Facts learned from the server's first answer.
#[derive(Debug, Clone)]
pub struct Facts {
    pub name: String,
    pub total: Option<u64>,
    pub resumable: bool,
    pub validator: Option<Validator>,
}

/// Where a download reports what must be remembered.
pub trait Host: Send + Sync + 'static {
    fn begun(&self, id: DownloadId, facts: &Facts) -> Result<(), Failure>;
    /// The file is about to get this name.
    fn finishing(&self, id: DownloadId, name: &str) -> Result<(), Failure>;
    fn checkpoint(&self, id: DownloadId, segments: Vec<SavedSegment>) -> Result<(), Failure>;
}

pub struct Job {
    pub record: Record,
    pub client: Client,
    pub settings: Settings,
    pub limits: Limits,
    pub online: watch::Receiver<bool>,
    pub cancel: CancellationToken,
    pub live: Arc<Live>,
    pub host: Arc<dyn Host>,
}

#[derive(Debug)]
pub enum End {
    Finished { name: String, total: u64 },
    Cancelled,
    Failed(Failure),
}

enum Stop {
    Cancelled,
    /// Can't continue from here, but starting from zero may work.
    StartOver(Rejection),
    Failed(Failure),
}

impl From<Failure> for Stop {
    fn from(f: Failure) -> Self {
        Self::Failed(f)
    }
}

/// Shared by the connections of one download.
struct Shared {
    client: Client,
    target: Target,
    /// Where the original link leads. Skips the redirect for each segment.
    current: Mutex<Url>,
    file: PartFile,
    total: Option<u64>,
    resumable: bool,
    validator: Option<Validator>,
    if_range: AtomicBool,
    /// Segments whose existing bytes haven't been compared yet.
    unverified: Mutex<HashSet<usize>>,
    live: Arc<Live>,
    limits: Limits,
    silence: Duration,
}

enum Ready {
    Transfer(Arc<Shared>, Option<Response>),
    /// The previous run finished the file but didn't get to say so.
    AlreadyFinished(String, u64),
}

pub async fn run(mut job: Job) -> End {
    match job.drive().await {
        Ok((name, total)) => End::Finished { name, total },
        Err(Stop::Cancelled) => End::Cancelled,
        Err(Stop::Failed(f) | Stop::StartOver(Rejection { failure: f, .. })) => End::Failed(f),
    }
}

impl Job {
    async fn drive(&mut self) -> Result<(String, u64), Stop> {
        let mut failures = 0;
        // Starting over is only progress if it gets further than before.
        let mut furthest = 0;
        loop {
            let start = self.live.wire.load(Relaxed);
            self.wait_until_online().await?;
            let outcome = match self.prepare().await {
                Ok(Ready::AlreadyFinished(name, total)) => return Ok((name, total)),
                Ok(Ready::Transfer(shared, first)) => match self.transfer(&shared, first).await {
                    Ok(()) => return self.finish(shared).await.map_err(Stop::Failed),
                    Err(e) => e,
                },
                Err(e) => e,
            };
            let Stop::StartOver(rejection) = outcome else {
                return Err(outcome);
            };
            if rejection.failure.kind != FailureKind::Temporary {
                return Err(Stop::Failed(rejection.failure));
            }
            let reached = self.live.wire.load(Relaxed) - start;
            if reached > furthest {
                furthest = reached;
                failures = 0;
            }
            if *self.online.borrow() {
                failures += 1;
            }
            if failures >= self.settings.max_attempts {
                return Err(Stop::Failed(rejection.failure));
            }
            let delay = self
                .backoff(failures)
                .max(rejection.retry_after.unwrap_or_default());
            tokio::select! {
                () = self.cancel.cancelled() => return Err(Stop::Cancelled),
                () = sleep(delay) => {}
            }
        }
    }

    fn backoff(&self, failures: u32) -> Duration {
        let factor = 2u32.saturating_pow(failures.saturating_sub(1).min(16));
        self.settings
            .backoff
            .saturating_mul(factor)
            .min(self.settings.max_backoff)
    }

    async fn wait_until_online(&mut self) -> Result<(), Stop> {
        tokio::select! {
            () = self.cancel.cancelled() => Err(Stop::Cancelled),
            // An error means the engine is gone, and then so are we.
            r = self.online.wait_for(|online| *online) => {
                r.map(|_| ()).map_err(|_| Stop::Cancelled)
            }
        }
    }

    /// Reopens earlier progress, or asks the server for the file.
    async fn prepare(&mut self) -> Result<Ready, Stop> {
        let r = &self.record;
        if let (Some(name), Some(total), Some(true)) = (&r.name, r.total, r.resumable)
            && let Some(map) = SegmentMap::restore(total, &r.segments)
        {
            let final_name = r.final_name.as_ref().unwrap_or(name);
            let done = r.dir.join(final_name);
            if map.is_complete()
                && !part_path(&r.dir, name).exists()
                && done.metadata().is_ok_and(|m| m.len() == total)
            {
                return Ok(Ready::AlreadyFinished(final_name.clone(), total));
            }
            let file = PartFile::reopen(&r.dir, name, Some(total))?;
            let unverified = match r.validator {
                Some(_) => HashSet::new(),
                None => (map.segments().iter().enumerate())
                    .filter(|(_, s)| s.pos > s.start && s.pos < s.end)
                    .map(|(i, _)| i)
                    .collect(),
            };
            let facts = Facts {
                name: name.clone(),
                total: Some(total),
                resumable: true,
                validator: r.validator.clone(),
            };
            *self.live.map.lock().unwrap() = Some(map);
            return Ok(Ready::Transfer(
                self.share(file, facts, None, unverified),
                None,
            ));
        }

        let target = self.target();
        let suggested = r.suggested_name.as_deref();
        let begun = tokio::select! {
            () = self.cancel.cancelled() => return Err(Stop::Cancelled),
            b = timeout(self.settings.silence, http::begin(&self.client, &target, suggested)) => {
                b.unwrap_or_else(|_| Err(silent().into())).map_err(Stop::StartOver)?
            }
        };
        // A second try keeps the name the user has already seen.
        let name = r.name.clone().unwrap_or(begun.name);
        // Only an answered download has a part file. Before that the name may
        // have been chosen by the user and belong to another download.
        if r.resumable.is_some() {
            let _ = std::fs::remove_file(part_path(&r.dir, &name));
        }
        let file = PartFile::create(&r.dir, &name, begun.total)?;
        let facts = Facts {
            name: file.name().to_owned(),
            total: begun.total,
            resumable: begun.resumable,
            validator: begun.validator,
        };
        self.host.begun(self.record.id, &facts)?;
        self.record.name = Some(facts.name.clone());
        self.record.resumable = Some(facts.resumable);
        *self.live.map.lock().unwrap() = Some(SegmentMap::new(facts.total.unwrap_or(UNKNOWN)));
        let current = begun.response.url().clone();
        Ok(Ready::Transfer(
            self.share(file, facts, Some(current), HashSet::new()),
            Some(begun.response),
        ))
    }

    fn target(&self) -> Target {
        Target {
            url: self.record.url.clone(),
            details: self.record.details.clone(),
        }
    }

    fn share(
        &self,
        file: PartFile,
        facts: Facts,
        current: Option<Url>,
        unverified: HashSet<usize>,
    ) -> Arc<Shared> {
        let target = self.target();
        Arc::new(Shared {
            client: self.client.clone(),
            current: Mutex::new(current.unwrap_or_else(|| target.url.clone())),
            target,
            file,
            total: facts.total,
            resumable: facts.resumable,
            validator: facts.validator,
            if_range: AtomicBool::new(true),
            unverified: Mutex::new(unverified),
            live: self.live.clone(),
            limits: self.limits.clone(),
            silence: self.settings.silence,
        })
    }

    async fn finish(&self, shared: Arc<Shared>) -> Result<(String, u64), Failure> {
        let total = shared.live.with_map(|m| m.received());
        let (host, id) = (self.host.clone(), self.record.id);
        let name = blocking(move || {
            let source = &shared.target.url;
            shared.file.finish(source, |name| host.finishing(id, name))
        })
        .await?;
        Ok((name, total))
    }

    /// Moves all bytes. Saves positions on every way out.
    async fn transfer(
        &mut self,
        shared: &Arc<Shared>,
        first: Option<Response>,
    ) -> Result<(), Stop> {
        // Also stops the workers when one of them hits something fatal.
        let stop = self.cancel.child_token();
        let saver = tokio::spawn(save_regularly(
            shared.clone(),
            self.host.clone(),
            self.record.id,
            self.settings.checkpoint,
            stop.clone(),
        ));
        let mut workers = JoinSet::new();
        let result = self.coordinate(shared, first, &stop, &mut workers).await;
        stop.cancel();
        while workers.join_next().await.is_some() {}
        self.live.connections.store(0, Relaxed);
        let _ = saver.await;
        save(shared, &self.host, self.record.id).await;
        result
    }

    async fn coordinate(
        &mut self,
        shared: &Arc<Shared>,
        first: Option<Response>,
        stop: &CancellationToken,
        workers: &mut JoinSet<(usize, Result<(), Rejection>)>,
    ) -> Result<(), Stop> {
        let wanted = match self.record.connections.unwrap_or(self.settings.connections) {
            _ if !shared.resumable => 1,
            n => usize::from(n.clamp(1, 32)),
        };
        let live = self.live.clone();
        let mut limit = wanted;
        let mut next = Instant::now();
        // Set by failures, and not shortened when another connection does well.
        let mut not_before = next;
        // Times that every connection was lost, and single losses in between.
        let mut rounds = 0;
        let mut strays = 0;
        let mut seen = live.wire.load(Relaxed);

        let spawn = |workers: &mut JoinSet<_>, response| {
            if let Some(claim) = live.with_map(SegmentMap::claim) {
                workers.spawn(work(shared.clone(), claim, response, stop.clone()));
            }
        };
        if first.is_some() {
            spawn(workers, first);
            next += self.settings.ramp;
        }

        loop {
            live.connections.store(workers.len(), Relaxed);
            if workers.is_empty() && live.with_map(|m| m.is_complete()) {
                return Ok(());
            }
            let online = *self.online.borrow_and_update();
            let [own, all] = self.limits.changes();
            let wanted_now = limit.min(self.limits.connections());
            let more = online && workers.len() < wanted_now && live.with_map(|m| m.has_work());
            let (id, result) = tokio::select! {
                biased;
                () = self.cancel.cancelled() => return Err(Stop::Cancelled),
                Some(done) = workers.join_next() => match done {
                    Ok(done) => done,
                    Err(e) => return Err(Failure::new(
                        FailureKind::Permanent,
                        format!("Luvea ran into a problem. Resume to try again. ({e})"),
                    ).into()),
                },
                () = sleep_until(next.max(not_before)), if more => {
                    spawn(workers, None);
                    next = Instant::now() + self.settings.ramp;
                    continue;
                }
                () = own => continue,
                () = all => continue,
                r = self.online.changed() => match r {
                    Ok(()) => continue,
                    Err(_) => return Err(Stop::Cancelled),
                },
            };
            live.with_map(|m| m.release(id));
            let Err(rejection) = result else {
                // Hand the still-open connection its next segment right away.
                next = Instant::now();
                continue;
            };
            if !shared.resumable {
                return Err(Stop::StartOver(rejection));
            }

            let Rejection {
                failure,
                refused,
                retry_after,
            } = rejection;
            let wire = live.wire.load(Relaxed);
            if std::mem::replace(&mut seen, wire) != wire {
                rounds = 0;
                strays = 0;
            }
            if online {
                if workers.is_empty() {
                    rounds += 1;
                } else {
                    strays += 1;
                }
            }
            let link_problem = matches!(
                failure.kind,
                FailureKind::LinkExpired | FailureKind::NotFound
            );
            if !link_problem && failure.kind != FailureKind::Temporary {
                return Err(failure.into());
            }
            tracing::debug!(id = self.record.id.0, "connection failed: {failure}");
            if !workers.is_empty() {
                // The others still work, so this is about this connection.
                if refused {
                    limit = workers.len();
                }
            } else if link_problem {
                // The redirect target may have expired. Ask the original link.
                let mut current = shared.current.lock().unwrap();
                if *current == shared.target.url {
                    return Err(failure.into());
                }
                *current = shared.target.url.clone();
            }
            let attempts = self.settings.max_attempts;
            if rounds >= attempts || strays >= attempts.saturating_mul(wanted as u32) {
                return Err(failure.into());
            }
            let delay = if workers.is_empty() { rounds } else { 1 };
            not_before = Instant::now() + self.backoff(delay).max(retry_after.unwrap_or_default());
        }
    }
}

fn silent() -> Failure {
    Failure::temporary("The server isn't responding. Check your connection, then resume.")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    spawn_blocking(f)
        .await
        .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
}

async fn save_regularly(
    shared: Arc<Shared>,
    host: Arc<dyn Host>,
    id: DownloadId,
    every: Duration,
    stop: CancellationToken,
) {
    let mut last = 0;
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = sleep(every) => {}
        }
        let wire = shared.live.wire.load(Relaxed);
        if std::mem::replace(&mut last, wire) != wire {
            save(&shared, &host, id).await;
        }
    }
}

/// Notes positions, makes the file durable, and only then records them. In
/// any other order a power cut could leave a hole that looks finished.
async fn save(shared: &Arc<Shared>, host: &Arc<dyn Host>, id: DownloadId) {
    if !shared.resumable {
        return;
    }
    let (shared, host) = (shared.clone(), host.clone());
    let result = blocking(move || {
        let saved = shared.live.with_map(|m| m.saved());
        shared.file.sync()?;
        host.checkpoint(id, saved)
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(id = id.0, "could not save progress: {e}");
    }
}

async fn work(
    shared: Arc<Shared>,
    claim: Claim,
    response: Option<Response>,
    stop: CancellationToken,
) -> (usize, Result<(), Rejection>) {
    (claim.id, shared.fetch(claim, response, &stop).await)
}

impl Shared {
    async fn fetch(
        &self,
        claim: Claim,
        response: Option<Response>,
        stop: &CancellationToken,
    ) -> Result<(), Rejection> {
        let check = self.unverified.lock().unwrap().contains(&claim.id);
        let overlap = if check {
            OVERLAP.min(claim.pos - claim.start)
        } else {
            0
        };
        let mut response = match response {
            Some(r) => r,
            None => tokio::select! {
                () = stop.cancelled() => return Ok(()),
                r = self.request(claim.pos - overlap, claim.end) => r?,
            },
        };
        let mut early = Vec::new();
        if overlap > 0 {
            let want = overlap as usize;
            while early.len() < want {
                tokio::select! {
                    () = stop.cancelled() => return Ok(()),
                    c = timeout(self.silence, response.chunk()) => match c {
                        Err(_) => return Err(silent().into()),
                        Ok(Err(e)) => return Err(network_failure(&e).into()),
                        Ok(Ok(None)) => return Err(closed_early().into()),
                        Ok(Ok(Some(bytes))) => early.extend_from_slice(&bytes),
                    }
                }
            }
            let mut ours = vec![0; want];
            self.file
                .read_at(claim.pos - overlap, &mut ours)
                .map_err(Failure::from)?;
            if ours != early[..want] {
                return Err(Failure::changed().into());
            }
            self.unverified.lock().unwrap().remove(&claim.id);
            early.drain(..want);
        }
        self.pump(claim, response, early, stop).await
    }

    async fn request(&self, pos: u64, end: u64) -> Result<Response, Rejection> {
        let url = self.current.lock().unwrap().clone();
        let expect = Expect {
            total: self.total.expect("ranges need a known size"),
            validator: self.validator.as_ref(),
        };
        loop {
            let if_range = self.if_range.load(Relaxed);
            let answer = timeout(
                self.silence,
                http::range(
                    &self.client,
                    &self.target,
                    &url,
                    (pos, end),
                    &expect,
                    if_range,
                ),
            )
            .await
            .unwrap_or_else(|_| Err(silent().into()))?;
            match answer {
                RangeAnswer::Ok(r) => {
                    *self.current.lock().unwrap() = r.url().clone();
                    return Ok(r);
                }
                RangeAnswer::RetryWithoutIfRange => self.if_range.store(false, Relaxed),
            }
        }
    }

    /// Streams a response into the file until its segment ends.
    async fn pump(
        &self,
        claim: Claim,
        mut response: Response,
        early: Vec<u8>,
        stop: &CancellationToken,
    ) -> Result<(), Rejection> {
        let id = claim.id;
        let mut at = claim.pos;
        let mut buffer = Vec::with_capacity(WRITE_SIZE + 64 * 1024);
        let mut written = Instant::now();
        let mut heard = Instant::now();
        let mut finished = !early.is_empty() && self.take(id, &early, &mut buffer);
        // Received, but its turn under the speed limit hasn't come.
        let mut waiting = Bytes::new();
        let tick = WRITE_EVERY.min(self.silence);

        let result = loop {
            if finished {
                break Ok(());
            }
            if buffer.len() >= WRITE_SIZE
                || (!buffer.is_empty() && written.elapsed() >= WRITE_EVERY)
            {
                self.write(id, &mut at, &mut buffer).await?;
                written = Instant::now();
            }
            if !waiting.is_empty() {
                let portion = self.limits.portion(waiting.len());
                tokio::select! {
                    biased;
                    () = stop.cancelled() => break Ok(()),
                    () = self.limits.take(portion) => {}
                }
                heard = Instant::now();
                finished = self.take(id, &waiting.split_to(portion), &mut buffer);
                continue;
            }
            let chunk = tokio::select! {
                biased;
                () = stop.cancelled() => break Ok(()),
                c = timeout(tick, response.chunk()) => c,
            };
            match chunk {
                Ok(Ok(Some(bytes))) => {
                    heard = Instant::now();
                    waiting = bytes;
                }
                Ok(Ok(None)) if self.total.is_none() => {
                    self.live.with_map(|m| m.end_here(id));
                    break Ok(());
                }
                Ok(Ok(None)) => break Err(closed_early().into()),
                Ok(Err(e)) => break Err(network_failure(&e).into()),
                Err(_) if heard.elapsed() >= self.silence => break Err(silent().into()),
                Err(_) => {}
            }
        };
        if !buffer.is_empty() {
            self.write(id, &mut at, &mut buffer).await?;
        }
        if finished && self.live.with_map(|m| m.end_of(id)) == claim.end {
            // Reading the end of the body lets the connection be used again.
            let _ = timeout(Duration::from_millis(20), response.chunk()).await;
        }
        result
    }

    /// Keeps the bytes that belong to this segment. True once it is full.
    fn take(&self, id: usize, bytes: &[u8], buffer: &mut Vec<u8>) -> bool {
        let (accepted, full) = self.live.with_map(|m| {
            let accepted = m.advance(id, bytes.len() as u64);
            (accepted, m.is_full(id))
        });
        self.live.wire.fetch_add(accepted, Relaxed);
        buffer.extend_from_slice(&bytes[..accepted as usize]);
        full
    }

    async fn write(&self, id: usize, at: &mut u64, buffer: &mut Vec<u8>) -> Result<(), Failure> {
        let data = std::mem::take(buffer);
        let file = self.file.writer();
        let offset = *at;
        let (mut data, result) = blocking(move || {
            let r = file.write_at(offset, &data);
            (data, r)
        })
        .await;
        result?;
        *at += data.len() as u64;
        self.live.with_map(|m| m.mark_flushed(id, *at));
        data.clear();
        *buffer = data;
        Ok(())
    }
}

fn closed_early() -> Failure {
    Failure::temporary("The connection was lost. Check your connection, then resume.")
}
