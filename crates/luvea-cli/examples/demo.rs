//! Fills an empty data folder with a realistic list for screenshots, then
//! keeps serving the files: `demo <folder>`. Afterwards start Luvea with
//! `LUVEA_DATA` set to `<folder>\data`.

use luvea_engine::{
    DownloadId, Engine, EngineConfig, MAIN, NewDownload, Plan, Schedule, Settings, State,
};
use luvea_testserver::{Behaviour, TestServer, sample};
use std::{path::PathBuf, time::Duration};

const MB: usize = 1024 * 1024;

#[tokio::main]
async fn main() {
    let root: PathBuf = std::env::args().nth(1).expect("a folder").into();
    std::fs::create_dir_all(&root).unwrap();
    // The app shows this path, so drop the prefix Windows adds.
    let root = root.canonicalize().unwrap();
    let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
    let (data, files) = (root.join("data"), root.join("Downloads"));
    std::fs::create_dir_all(&files).unwrap();
    let engine = Engine::open(EngineConfig {
        data_dir: data,
        settings: Settings::default(),
        speed_limit: None,
    })
    .unwrap();

    let etag = || Some("\"demo\"".to_owned());
    let mut servers = Vec::new();
    let mut add = async |name: &str, mb: usize, behaviour: Behaviour| -> DownloadId {
        let server = TestServer::start(sample(mb * MB, mb as u64), behaviour).await;
        let mut new = NewDownload::new(server.url(name).parse().unwrap(), &files);
        new.connections = Some(8);
        servers.push(server);
        engine.add(new).unwrap()
    };
    let fast = || Behaviour {
        etag: etag(),
        ..Default::default()
    };
    let slow = |per_connection: usize| Behaviour {
        etag: etag(),
        throttle: Some(per_connection),
        ..Default::default()
    };

    for (name, mb) in [
        ("Annual report 2026.pdf", 4),
        ("Field recordings.flac", 38),
        ("Rust in practice.epub", 11),
        ("conference-talk-1080p.mp4", 164),
        ("photo-archive-2025.zip", 212),
        ("node-v22.12.0-x64.msi", 29),
    ] {
        let id = add(name, mb, fast()).await;
        while engine.get(id).unwrap().state == State::Active {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let night = Plan {
        schedule: Some(Schedule {
            start: 60,
            stop: Some(7 * 60),
            days: [true; 7],
        }),
        ..Plan::new("Night")
    };
    let night = engine.add_queue(night).unwrap();
    for (name, mb, queue) in [
        ("rust-course-videos.zip", 640, MAIN),
        ("ambient-collection.flac", 210, MAIN),
        ("map-of-europe.pdf", 58, MAIN),
        ("game-assets-4k.7z", 700, night),
        ("open-dataset-2026.csv", 320, night),
    ] {
        let id = add(name, mb, slow(MB)).await;
        while engine.get(id).unwrap().total.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        engine.pause(id).await.unwrap();
        engine.enqueue(id, Some(queue)).await.unwrap();
    }
    let expired = add("project-backup.7z", 90, slow(MB)).await;
    let paused = add("travel-documentary-4k.mkv", 420, slow(4 * MB)).await;
    add("blender-4.5-windows-x64.zip", 380, slow(700 * 1024)).await;
    add("linux-desktop-26.04-amd64.iso", 900, slow(2 * MB)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    engine.pause(paused).await.unwrap();
    engine.pause(expired).await.unwrap();
    servers[11].change(|b| b.status = Some(403));
    engine.resume(expired).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    for d in engine.list() {
        println!("{:?} {:?} {:?}", d.name, d.state, d.failure.map(|f| f.kind));
    }
    engine.shutdown().await;
    println!("ready");
    std::future::pending::<()>().await;
}
