//! Whole downloads against a server that misbehaves. Every finished file is
//! compared byte for byte through its hash.

use luvea_engine::{
    DownloadId, DownloadInfo, Engine, EngineConfig, Event, FailureKind, NewDownload,
    RequestDetails, Settings, State,
};
use luvea_testserver::{Behaviour, TestServer, sample};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use tempfile::TempDir;
use url::Url;

const MB: usize = 1024 * 1024;

fn settings() -> Settings {
    Settings {
        checkpoint: Duration::from_millis(50),
        silence: Duration::from_secs(5),
        backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(40),
        ramp: Duration::from_millis(5),
        ..Default::default()
    }
}

fn open(dir: &TempDir) -> Engine {
    Engine::open(EngineConfig {
        data_dir: dir.path().join("data"),
        settings: settings(),
        speed_limit: None,
    })
    .unwrap()
}

fn add(e: &Engine, s: &TestServer, dir: &TempDir) -> DownloadId {
    let url = Url::parse(&s.url("file.bin")).unwrap();
    e.add(NewDownload::new(url, dir.path())).unwrap()
}

/// Waits until `want` holds.
async fn until(e: &Engine, id: DownloadId, want: impl Fn(&DownloadInfo) -> bool) -> DownloadInfo {
    for _ in 0..3000 {
        let info = e.get(id).unwrap();
        if want(&info) {
            return info;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out: {:?}", e.get(id));
}

async fn settled(e: &Engine, id: DownloadId) -> DownloadInfo {
    until(e, id, |i| i.state != State::Active).await
}

#[track_caller]
fn assert_file(info: &DownloadInfo, content: &[u8]) {
    assert_eq!(info.state, State::Finished, "{:?}", info.failure);
    let data = std::fs::read(info.dir.join(info.name.as_ref().unwrap())).unwrap();
    assert_eq!(data.len(), content.len());
    assert_eq!(Sha256::digest(&data), Sha256::digest(content));
    assert_eq!(leftovers(&info.dir), 0);
}

fn leftovers(dir: &Path) -> usize {
    (std::fs::read_dir(dir).unwrap())
        .filter(|f| {
            let name = f.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".luvea")
        })
        .count()
}

async fn downloads_correctly(len: usize, b: Behaviour) -> TestServer {
    let content = sample(len, 7);
    let s = TestServer::start(content.clone(), b).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    assert_file(&settled(&e, id).await, &content);
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn uses_several_connections() {
    let slow = Behaviour {
        throttle: Some(10 * MB),
        ..Default::default()
    };
    let s = downloads_correctly(24 * MB, slow).await;
    assert_eq!(s.peak_connections(), 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn works_without_range_support() {
    let b = Behaviour {
        ignore_ranges: true,
        ..Default::default()
    };
    let s = downloads_correctly(5 * MB, b).await;
    assert_eq!(s.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn works_without_a_known_size() {
    let b = Behaviour {
        ignore_ranges: true,
        no_length: true,
        ..Default::default()
    };
    downloads_correctly(3 * MB, b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn handles_empty_and_tiny_files() {
    downloads_correctly(0, Behaviour::default()).await;
    downloads_correctly(1, Behaviour::default()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn survives_constant_disconnects() {
    let b = Behaviour {
        drop_after: Some(300_000),
        ..Default::default()
    };
    let s = downloads_correctly(12 * MB, b).await;
    assert!(s.requests().len() > 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn settles_for_fewer_connections() {
    let b = Behaviour {
        max_connections: 2,
        throttle: Some(8 * MB),
        ..Default::default()
    };
    let s = downloads_correctly(8 * MB, b).await;
    // It must learn the limit, not keep hammering the server.
    assert!(s.requests().len() < 40, "{}", s.requests().len());
}

#[tokio::test(flavor = "multi_thread")]
async fn tolerates_a_broken_if_range() {
    let b = Behaviour {
        broken_if_range: true,
        ..Default::default()
    };
    downloads_correctly(6 * MB, b).await;
}

fn slow() -> Behaviour {
    Behaviour {
        throttle: Some(MB),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_keeps_progress() {
    let content = sample(16 * MB, 3);
    let s = TestServer::start(content.clone(), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 2 * MB as u64).await;
    e.pause(id).await.unwrap();
    let paused = e.get(id).unwrap();
    assert_eq!(paused.state, State::Paused);
    assert!(paused.received > 2 * MB as u64);

    s.change(|b| b.throttle = None);
    let before = s.requests().len();
    e.resume(id).await.unwrap();
    assert_file(&settled(&e, id).await, &content);
    let again = s.requests();
    assert!(again[before..].iter().all(|r| r.contains("if-range")));
    assert!(!again[before..].iter().any(|r| r.contains("bytes=0-")));
}

#[tokio::test(flavor = "multi_thread")]
async fn continues_by_itself_after_reopening() {
    let content = sample(16 * MB, 4);
    let s = TestServer::start(content.clone(), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 2 * MB as u64).await;
    e.shutdown().await;
    drop(e);

    s.change(|b| b.throttle = None);
    let e = open(&d);
    assert!(e.get(id).unwrap().received > 0);
    assert_file(&settled(&e, id).await, &content);
}

async fn changes_while_paused(etag: Option<&str>, new_etag: Option<&str>) {
    let s = TestServer::start(sample(16 * MB, 5), slow()).await;
    s.change(|b| b.etag = etag.map(Into::into));
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 2 * MB as u64).await;
    e.pause(id).await.unwrap();

    let new = sample(16 * MB, 6);
    s.replace_content(new.clone());
    s.change(|b| {
        b.etag = new_etag.map(Into::into);
        b.throttle = None;
    });
    e.resume(id).await.unwrap();
    let info = settled(&e, id).await;
    assert_eq!(info.failure.unwrap().kind, FailureKind::FileChanged);

    e.restart(id).await.unwrap();
    assert_file(&settled(&e, id).await, &new);
}

#[tokio::test(flavor = "multi_thread")]
async fn never_mixes_two_versions() {
    changes_while_paused(Some("\"v1\""), Some("\"v2\"")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn notices_a_change_without_a_validator() {
    changes_while_paused(None, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_without_a_validator() {
    let content = sample(16 * MB, 8);
    let s = TestServer::start(content.clone(), slow()).await;
    s.change(|b| b.etag = None);
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 2 * MB as u64).await;
    e.pause(id).await.unwrap();
    s.change(|b| b.throttle = None);
    e.resume(id).await.unwrap();
    assert_file(&settled(&e, id).await, &content);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_link_continues_an_expired_one() {
    let content = sample(16 * MB, 9);
    let s = TestServer::start(content.clone(), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 2 * MB as u64).await;
    e.pause(id).await.unwrap();
    s.change(|b| b.status = Some(403));
    e.resume(id).await.unwrap();
    let info = settled(&e, id).await;
    assert_eq!(info.failure.unwrap().kind, FailureKind::LinkExpired);
    let kept = info.received;
    assert!(kept > 2 * MB as u64);

    s.change(|b| *b = Behaviour::default());
    let before = s.requests().len();
    let url = Url::parse(&s.url("other.bin?token=2")).unwrap();
    e.refresh_link(id, url, RequestDetails::default())
        .await
        .unwrap();
    let info = settled(&e, id).await;
    assert_eq!(info.name.as_deref(), Some("file.bin"));
    assert_file(&info, &content);
    assert!(
        !s.requests()[before..]
            .iter()
            .any(|r| r.contains("bytes=0-"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_up_after_ten_attempts() {
    let b = Behaviour {
        status: Some(503),
        ..Default::default()
    };
    let s = TestServer::start(sample(MB, 1), b).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    let info = settled(&e, id).await;
    assert_eq!(info.state, State::Failed);
    assert_eq!(info.failure.unwrap().kind, FailureKind::Temporary);
    assert_eq!(s.requests().len(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_while_offline() {
    let content = sample(2 * MB, 2);
    let s = TestServer::start(content.clone(), Behaviour::default()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    e.set_online(false);
    let id = add(&e, &s, &d);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(e.get(id).unwrap().state, State::Active);
    assert!(s.requests().is_empty());
    e.set_online(true);
    assert_file(&settled(&e, id).await, &content);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_cleans_up_only_unfinished_files() {
    let s = TestServer::start(sample(16 * MB, 2), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 0).await;
    e.remove(id).await.unwrap();
    assert!(e.list().is_empty());
    assert_eq!(leftovers(d.path()), 0);

    s.change(|b| b.throttle = None);
    let id = add(&e, &s, &d);
    let info = settled(&e, id).await;
    e.remove(id).await.unwrap();
    assert!(d.path().join(info.name.unwrap()).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn logins_in_links_are_used_and_hidden() {
    let s = TestServer::start(sample(10, 2), Behaviour::default()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let url = s.url("f.bin").replace("http://", "http://me:p%40ss@");
    let id = e
        .add(NewDownload::new(Url::parse(&url).unwrap(), d.path()))
        .unwrap();
    let info = settled(&e, id).await;
    assert!(!info.url.as_str().contains("me"));
    // base64 of "me:p@ss"
    assert!(s.requests()[0].contains("Basic bWU6cEBzcw=="));
    assert!(
        e.add(NewDownload::new(
            Url::parse("file:///C:/a").unwrap(),
            d.path()
        ))
        .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_is_limited_and_stops_when_idle() {
    let s = TestServer::start(sample(4 * MB, 2), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let mut events = e.subscribe();
    let ids: Vec<_> = (0..5).map(|_| add(&e, &s, &d)).collect();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut count = 0;
    while let Ok(event) = events.try_recv() {
        count += usize::from(matches!(event, Event::Progress(_)));
    }
    assert!((3..=11).contains(&count), "{count}");
    assert!(e.list().iter().any(|i| i.speed > 0));
    for id in ids {
        e.pause(id).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    while events.try_recv().is_ok() {}
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(events.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_name_never_touches_another_download() {
    let content = sample(16 * MB, 21);
    let s = TestServer::start(content.clone(), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let named = || {
        let mut n = NewDownload::new(Url::parse(&s.url("x")).unwrap(), d.path());
        n.name = Some("same.bin".into());
        n
    };
    let first = e.add(named()).unwrap();
    until(&e, first, |i| i.received > MB as u64).await;
    e.pause(first).await.unwrap();
    let second = e.add(named()).unwrap();
    until(&e, second, |i| i.received > 0).await;
    let third = e.add(named()).unwrap();
    until(&e, third, |i| i.received > 0).await;

    s.change(|b| b.throttle = None);
    let before = s.requests().len();
    e.resume(first).await.unwrap();
    let mut names = Vec::new();
    for id in [first, second, third] {
        let info = settled(&e, id).await;
        names.push(info.name.clone().unwrap());
        until(&e, id, |i| i.state == State::Finished).await;
        let data = std::fs::read(d.path().join(info.name.unwrap())).unwrap();
        assert!(data == content);
    }
    assert_eq!(names, ["same.bin", "same (1).bin", "same (2).bin"]);
    assert!(
        !s.requests()[before..]
            .iter()
            .any(|r| r.contains("bytes=0-"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_up_when_starting_over_never_gets_further() {
    let b = Behaviour {
        ignore_ranges: true,
        drop_after: Some(200_000),
        ..Default::default()
    };
    let s = TestServer::start(sample(MB, 1), b).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    assert_eq!(settled(&e, id).await.state, State::Failed);
    let tries = s.requests().len();
    assert!((10..=14).contains(&tries), "{tries}");
}

#[tokio::test(flavor = "multi_thread")]
async fn losing_all_connections_at_once_is_one_attempt() {
    let s = TestServer::start(sample(32 * MB, 1), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.connections == 8 && i.received > MB as u64).await;
    // All connections open, then all are lost, without a byte of progress.
    s.change(|b| {
        b.throttle = None;
        b.drop_after = Some(0);
        b.body_delay = Duration::from_millis(100);
    });
    e.pause(id).await.unwrap();
    let before = s.requests().len();
    e.resume(id).await.unwrap();
    assert_eq!(settled(&e, id).await.state, State::Failed);
    let tries = s.requests().len() - before;
    // Ten rounds of about eight, not ten connections.
    assert!((50..=88).contains(&tries), "{tries}");
}

#[tokio::test(flavor = "multi_thread")]
async fn actions_at_the_same_time_never_leave_strays() {
    let s = TestServer::start(sample(16 * MB, 1), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    for round in 0..20 {
        let id = add(&e, &s, &d);
        if round % 2 == 0 {
            until(&e, id, |i| i.received > 0).await;
        }
        let _ = tokio::join!(e.remove(id), e.resume(id), e.restart(id), e.pause(id));
        // Whatever the order was, removing wins and nothing is left behind.
        assert!(e.get(id).is_none());
    }
    e.shutdown().await;
    assert_eq!(leftovers(d.path()), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn restarting_a_finished_file_keeps_the_old_one() {
    let content = sample(MB, 1);
    let s = TestServer::start(content.clone(), Behaviour::default()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    settled(&e, id).await;
    e.restart(id).await.unwrap();
    let info = settled(&e, id).await;
    assert_eq!(info.name.as_deref(), Some("file (1).bin"));
    assert_file(&info, &content);
    assert!(d.path().join("file.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_just_before_quitting_is_remembered() {
    let s = TestServer::start(sample(16 * MB, 1), slow()).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let id = add(&e, &s, &d);
    until(&e, id, |i| i.received > 0).await;
    let (paused, ()) = tokio::join!(e.pause(id), e.shutdown());
    paused.unwrap();
    drop(e);
    assert_eq!(open(&d).get(id).unwrap().state, State::Paused);
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_as_long_as_the_server_asks() {
    let b = Behaviour {
        throttle: Some(2 * MB),
        retry_after: Some(3),
        ..Default::default()
    };
    let content = sample(8 * MB, 1);
    let s = TestServer::start(content.clone(), b).await;
    let d = TempDir::new().unwrap();
    let e = open(&d);
    let mut new = NewDownload::new(Url::parse(&s.url("file.bin")).unwrap(), d.path());
    // Three connections get unequal shares, so one is still busy when the
    // others finish and look for more work.
    new.connections = Some(3);
    let id = e.add(new).unwrap();
    until(&e, id, |i| i.connections == 3 && i.received > MB as u64).await;
    // Running segments still finish, and each frees a connection.
    s.change(|b| b.status = Some(503));
    until(&e, id, |_| s.refused() > 0).await;
    // Requests already on their way may be refused too, but no new ones.
    tokio::time::sleep(Duration::from_millis(150)).await;
    let refused = s.refused();
    until(&e, id, |i| i.connections == 0).await;
    assert_eq!(s.refused(), refused);
    s.change(|b| b.status = None);
    assert_file(&settled(&e, id).await, &content);
}
