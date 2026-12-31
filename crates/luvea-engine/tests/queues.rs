//! Queues, schedules and speed limits with real downloads.

use luvea_engine::{
    DownloadId, DownloadInfo, Engine, EngineConfig, Event, Local, MAIN, NewDownload, Plan, QueueId,
    Schedule, Settings, State, Then,
};
use luvea_testserver::{Behaviour, TestServer, sample};
use std::{
    sync::atomic::{AtomicU32, Ordering::SeqCst},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{sync::broadcast::Receiver, time::sleep};

const KB: usize = 1024;

fn settings() -> Settings {
    Settings {
        checkpoint: Duration::from_millis(50),
        backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(20),
        max_attempts: 2,
        ramp: Duration::from_millis(5),
        tick: Duration::from_millis(20),
        ..Default::default()
    }
}

fn open_with(dir: &TempDir, settings: Settings, speed_limit: Option<u64>) -> Engine {
    Engine::open(EngineConfig {
        data_dir: dir.path().join("data"),
        settings,
        speed_limit,
    })
    .unwrap()
}

fn open(dir: &TempDir) -> Engine {
    open_with(dir, settings(), None)
}

fn queued(e: &Engine, s: &TestServer, dir: &TempDir, name: &str, queue: QueueId) -> DownloadId {
    let new = NewDownload {
        queue: Some(queue),
        ..NewDownload::new(s.url(name).parse().unwrap(), dir.path())
    };
    e.add(new).unwrap()
}

fn throttled(per_connection: usize) -> Behaviour {
    Behaviour {
        throttle: Some(per_connection),
        ..Default::default()
    }
}

fn plan(parallel: u8) -> Plan {
    Plan {
        parallel,
        ..Plan::new("Test")
    }
}

async fn wait(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..2000 {
        if done() {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out: {what}");
}

fn running(e: &Engine, id: QueueId) -> bool {
    e.queues().iter().any(|q| q.id == id && q.running)
}

fn count(e: &Engine, state: State) -> usize {
    e.list().iter().filter(|d| d.state == state).count()
}

fn finishes(events: &mut Receiver<Event>) -> usize {
    let mut n = 0;
    while let Ok(e) = events.try_recv() {
        n += usize::from(matches!(e, Event::QueueFinished(_)));
    }
    n
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_in_order_and_never_too_many() {
    let s = TestServer::start(sample(300 * KB, 1), throttled(400 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.change_queue(MAIN, plan(2)).unwrap();
    let ids: Vec<_> = (0..5)
        .map(|n| queued(&e, &s, &d, &format!("{n}.bin"), MAIN))
        .collect();
    sleep(Duration::from_millis(100)).await;
    assert_eq!(count(&e, State::Queued), 5, "waits until started");

    // The last one goes first.
    for _ in 0..4 {
        e.shift(MAIN, &ids[4..], true).unwrap();
    }
    let mut events = e.subscribe();
    e.start_queue(MAIN).await.unwrap();
    assert_eq!(e.get(ids[4]).unwrap().state, State::Active);
    assert_eq!(e.get(ids[0]).unwrap().state, State::Active);
    wait("all to finish", || {
        assert!(count(&e, State::Active) <= 2);
        count(&e, State::Finished) == 5
    })
    .await;
    wait("the queue to stop", || !running(&e, MAIN)).await;
    assert_eq!(finishes(&mut events), 1);
    assert!(e.list().iter().all(|d| d.queue.is_none()));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_keeps_progress_and_does_not_count_as_finished() {
    let s = TestServer::start(sample(800 * KB, 2), throttled(100 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = queued(&e, &s, &d, "a.bin", MAIN);
    let mut events = e.subscribe();
    e.start_queue(MAIN).await.unwrap();
    wait("some bytes", || e.get(id).unwrap().received > 0).await;
    e.stop_queue(MAIN).await.unwrap();
    let stopped = e.get(id).unwrap();
    assert_eq!(stopped.state, State::Queued);
    assert!(stopped.received > 0);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(e.get(id).unwrap().state, State::Queued);
    assert_eq!(finishes(&mut events), 0);

    s.change(|b| b.throttle = None);
    e.start_queue(MAIN).await.unwrap();
    wait("the file", || e.get(id).unwrap().state == State::Finished).await;
    let data = std::fs::read(d.path().join("a.bin")).unwrap();
    assert!(data == sample(800 * KB, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_download_gets_three_turns_and_the_rest_go_on() {
    let bad = Behaviour {
        status: Some(500),
        ..Default::default()
    };
    let (bad, good) = (
        TestServer::start(sample(KB, 3), bad).await,
        TestServer::start(sample(KB, 4), Behaviour::default()).await,
    );
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.change_queue(MAIN, plan(1)).unwrap();
    let broken = queued(&e, &bad, &d, "bad.bin", MAIN);
    let fine = queued(&e, &good, &d, "good.bin", MAIN);
    let mut events = e.subscribe();
    e.start_queue(MAIN).await.unwrap();
    wait("the queue to stop", || !running(&e, MAIN)).await;
    assert_eq!(e.get(fine).unwrap().state, State::Finished);
    let failed = e.get(broken).unwrap();
    assert_eq!(failed.state, State::Failed);
    assert!(failed.failure.is_some());
    assert_eq!(
        bad.requests().len(),
        6,
        "two attempts in each of three turns"
    );
    assert_eq!(finishes(&mut events), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_download_is_skipped_but_not_forgotten() {
    let s = TestServer::start(sample(200 * KB, 5), throttled(200 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.change_queue(MAIN, plan(1)).unwrap();
    let first = queued(&e, &s, &d, "1.bin", MAIN);
    let second = queued(&e, &s, &d, "2.bin", MAIN);
    let mut events = e.subscribe();
    e.start_queue(MAIN).await.unwrap();
    e.pause(first).await.unwrap();
    assert_eq!(e.get(first).unwrap().state, State::Paused);
    wait("the second", || {
        e.get(second).unwrap().state == State::Finished
    })
    .await;
    // Must not switch the PC off with a download left.
    sleep(Duration::from_millis(100)).await;
    assert_eq!(finishes(&mut events), 0);
    e.resume(first).await.unwrap();
    wait("the first", || !running(&e, MAIN)).await;
    assert_eq!(e.get(first).unwrap().state, State::Finished);
    assert_eq!(finishes(&mut events), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_queue_continues_after_a_restart() {
    let s = TestServer::start(sample(400 * KB, 6), throttled(100 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.change_queue(MAIN, plan(1)).unwrap();
    for n in 0..2 {
        queued(&e, &s, &d, &format!("{n}.bin"), MAIN);
    }
    e.start_queue(MAIN).await.unwrap();
    wait("some bytes", || e.list()[0].received > 0).await;
    e.shutdown().await;
    drop(e);
    s.change(|b| b.throttle = None);
    let e = open(&d);
    wait("both", || count(&e, State::Finished) == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_queue_keeps_its_downloads() {
    let s = TestServer::start(sample(400 * KB, 7), throttled(50 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let q = e.add_queue(plan(1)).unwrap();
    let ids = [
        queued(&e, &s, &d, "1.bin", q),
        queued(&e, &s, &d, "2.bin", q),
    ];
    e.start_queue(q).await.unwrap();
    e.remove_queue(q).await.unwrap();
    for id in ids {
        let info = e.get(id).unwrap();
        assert_eq!((info.state, info.queue), (State::Paused, None));
    }
    assert_eq!(e.queues().len(), 1);
    assert!(e.remove_queue(MAIN).await.is_err());
    assert!(e.enqueue(ids[0], Some(q)).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_all_stops_queues_too() {
    let s = TestServer::start(sample(400 * KB, 8), throttled(50 * KB)).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.change_queue(MAIN, plan(1)).unwrap();
    queued(&e, &s, &d, "1.bin", MAIN);
    queued(&e, &s, &d, "2.bin", MAIN);
    let alone = NewDownload::new(s.url("3.bin").parse().unwrap(), d.path());
    e.add(alone).unwrap();
    e.start_queue(MAIN).await.unwrap();
    assert_eq!(count(&e, State::Active), 2);
    assert_eq!(e.pause_all().await.unwrap(), [MAIN]);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(count(&e, State::Active), 0);
    assert_eq!(count(&e, State::Queued), 2);
}

static MINUTE: AtomicU32 = AtomicU32::new(0);

#[tokio::test(flavor = "multi_thread")]
async fn follows_its_schedule() {
    let s = TestServer::start(sample(800 * KB, 9), throttled(50 * KB)).await;
    let d = TempDir::new().unwrap();
    let clock = || Local {
        day: 100,
        minute: MINUTE.load(SeqCst),
    };
    let e = open_with(
        &d,
        Settings {
            clock,
            ..settings()
        },
        None,
    );
    let night = Plan {
        schedule: Some(Schedule {
            start: 60,
            stop: Some(120),
            days: [true; 7],
        }),
        then: Then::Sleep,
        ..plan(1)
    };
    e.change_queue(MAIN, night).unwrap();
    let id = queued(&e, &s, &d, "a.bin", MAIN);
    sleep(Duration::from_millis(100)).await;
    assert_eq!(e.get(id).unwrap().state, State::Queued);
    MINUTE.store(60, SeqCst);
    wait("the start", || e.get(id).unwrap().received > 0).await;
    MINUTE.store(120, SeqCst);
    wait("the stop", || e.get(id).unwrap().state == State::Queued).await;
    assert!(!running(&e, MAIN));
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_to_the_speed_limits() {
    let content = sample(1500 * KB, 10);
    let s = TestServer::start(content.clone(), Behaviour::default()).await;
    let d = TempDir::new().unwrap();
    let e = open_with(&d, settings(), Some(500 * KB as u64));
    let get = |id| -> DownloadInfo { e.get(id).unwrap() };
    let add = |name: &str| {
        e.add(NewDownload::new(s.url(name).parse().unwrap(), d.path()))
            .unwrap()
    };
    let start = Instant::now();
    let both = [add("1.bin"), add("2.bin")];
    wait("both", || {
        both.iter().all(|id| get(*id).state == State::Finished)
    })
    .await;
    // 3000 KB at 500 KB/s for the two together.
    let took = start.elapsed().as_secs_f64();
    assert!((5.0..7.5).contains(&took), "{took}");
    assert!(std::fs::read(d.path().join("1.bin")).unwrap() == content);

    e.set_speed_limit(None);
    let id = add("3.bin");
    e.set_download_limit(id, Some(20 * KB as u64)).unwrap();
    sleep(Duration::from_millis(500)).await;
    assert_eq!(get(id).state, State::Active);
    assert_eq!(get(id).limit, Some(20 * KB as u64));
    let start = Instant::now();
    e.set_download_limit(id, None).unwrap();
    wait("the third", || get(id).state == State::Finished).await;
    assert!(start.elapsed() < Duration::from_secs(2));
}
