//! The download list as the interface sees it: a copy of the engine's list,
//! kept current by its events.

use gpui_kit::{AppContext as _, Context, EventEmitter};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};
use tokio::sync::broadcast::error::RecvError;
use zipline_engine::{
    DownloadId, DownloadInfo, Engine, Event, Failure, NewDownload, RequestDetails, Segment, State,
};

const SAMPLE_EVERY: Duration = Duration::from_millis(500);
/// One minute of speed.
pub const SAMPLES: usize = 120;

pub enum Change {
    /// Rows came, went or changed state.
    List,
    /// Only numbers moved.
    Progress,
    /// A download finished or stopped by itself.
    Ended(DownloadId),
    /// Something the user asked for didn't work.
    Error(String),
}

struct History {
    last: Instant,
    speeds: VecDeque<u64>,
}

pub struct Downloads {
    engine: Engine,
    rows: Vec<DownloadInfo>,
    /// Removed from the list, but still undoable.
    hidden: Vec<DownloadId>,
    history: HashMap<DownloadId, History>,
}

impl EventEmitter<Change> for Downloads {}

impl Downloads {
    pub fn new(engine: Engine, cx: &mut Context<Self>) -> Self {
        let mut events = engine.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let event = events.recv().await;
                let alive = this.update(cx, |this, cx| match event {
                    Ok(event) => {
                        this.on_event(event, cx);
                        true
                    }
                    // Too slow to keep up: read the whole list again.
                    Err(RecvError::Lagged(_)) => {
                        this.reload(cx);
                        true
                    }
                    Err(RecvError::Closed) => false,
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        Self {
            rows: engine.list(),
            engine,
            hidden: Vec::new(),
            history: HashMap::new(),
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn rows(&self) -> &[DownloadInfo] {
        &self.rows
    }

    pub fn get(&self, id: DownloadId) -> Option<&DownloadInfo> {
        self.rows.iter().find(|d| d.id == id)
    }

    pub fn segments(&self, id: DownloadId) -> Vec<Segment> {
        self.engine.segments(id)
    }

    pub fn speeds(&self, id: DownloadId) -> Vec<u64> {
        (self.history.get(&id)).map_or_else(Vec::new, |h| h.speeds.iter().copied().collect())
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.rows = self.engine.list();
        self.rows.retain(|d| !self.hidden.contains(&d.id));
        cx.emit(Change::List);
        cx.notify();
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Added(id) | Event::Changed(id) => {
                if self.hidden.contains(&id) {
                    return;
                }
                let Some(new) = self.engine.get(id) else {
                    return;
                };
                if new.state != State::Active {
                    self.history.remove(&id);
                }
                let was = match self.rows.iter_mut().find(|d| d.id == id) {
                    Some(row) => Some(std::mem::replace(row, new.clone()).state),
                    None => {
                        self.rows.push(new.clone());
                        None
                    }
                };
                let ended = was == Some(State::Active)
                    && (new.state == State::Finished || new.failure.is_some())
                    && new.state != State::Active;
                if ended {
                    cx.emit(Change::Ended(id));
                }
                cx.emit(Change::List);
            }
            Event::Removed(id) => {
                self.rows.retain(|d| d.id != id);
                self.hidden.retain(|h| *h != id);
                self.history.remove(&id);
                cx.emit(Change::List);
            }
            Event::Progress(all) => {
                let now = Instant::now();
                for p in all {
                    let Some(row) = self.rows.iter_mut().find(|d| d.id == p.id) else {
                        continue;
                    };
                    row.received = p.received;
                    row.total = p.total;
                    row.speed = p.speed;
                    row.connections = p.connections;
                    let h = self.history.entry(p.id).or_insert_with(|| History {
                        last: now - SAMPLE_EVERY,
                        speeds: VecDeque::with_capacity(SAMPLES),
                    });
                    if now - h.last >= SAMPLE_EVERY {
                        h.last = now;
                        if h.speeds.len() == SAMPLES {
                            h.speeds.pop_front();
                        }
                        h.speeds.push_back(p.speed);
                    }
                }
                cx.emit(Change::Progress);
            }
        }
        cx.notify();
    }

    /// Runs an engine action off the interface thread and reports a failure.
    fn act<F>(&self, cx: &mut Context<Self>, action: impl FnOnce(Engine) -> F)
    where
        F: Future<Output = Result<(), Failure>> + Send + 'static,
    {
        let work = cx.background_spawn(action(self.engine.clone()));
        cx.spawn(async move |this, cx| {
            if let Err(e) = work.await {
                this.update(cx, |_, cx| cx.emit(Change::Error(e.message)))
                    .ok();
            }
        })
        .detach();
    }

    pub fn add(&self, new: NewDownload, cx: &mut Context<Self>) -> Option<DownloadId> {
        match self.engine.add(new) {
            Ok(id) => Some(id),
            Err(e) => {
                cx.emit(Change::Error(e.message));
                None
            }
        }
    }

    pub fn pause(&self, ids: Vec<DownloadId>, cx: &mut Context<Self>) {
        for id in ids {
            self.act(cx, async move |e| e.pause(id).await);
        }
    }

    pub fn resume(&self, ids: Vec<DownloadId>, cx: &mut Context<Self>) {
        for id in ids {
            self.act(cx, async move |e| e.resume(id).await);
        }
    }

    pub fn restart(&self, id: DownloadId, cx: &mut Context<Self>) {
        self.act(cx, async move |e| e.restart(id).await);
    }

    pub fn refresh_link(
        &self,
        id: DownloadId,
        url: url::Url,
        details: RequestDetails,
        cx: &mut Context<Self>,
    ) {
        self.act(cx, async move |e| e.refresh_link(id, url, details).await);
    }

    /// Takes rows off the screen. They leave the list for good with
    /// [`Self::remove`], or come back with [`Self::unhide`].
    pub fn hide(&mut self, ids: &[DownloadId], cx: &mut Context<Self>) {
        self.hidden.extend(ids);
        self.reload(cx);
    }

    pub fn unhide(&mut self, ids: &[DownloadId], cx: &mut Context<Self>) {
        self.hidden.retain(|h| !ids.contains(h));
        self.reload(cx);
    }

    pub fn is_hidden(&self, id: DownloadId) -> bool {
        self.hidden.contains(&id)
    }

    pub fn hidden(&self) -> Vec<DownloadId> {
        self.hidden.clone()
    }

    pub fn remove(&self, ids: Vec<DownloadId>, cx: &mut Context<Self>) {
        for id in ids {
            self.act(cx, async move |e| e.remove(id).await);
        }
    }

    pub fn ids(&self, state: State) -> Vec<DownloadId> {
        (self.rows.iter().filter(|d| d.state == state))
            .map(|d| d.id)
            .collect()
    }
}
