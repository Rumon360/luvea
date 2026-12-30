//! Kills the program at awkward moments and checks nothing is lost.

use sha2::{Digest, Sha256};
use std::{
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zipline_testserver::{Behaviour, TestServer, sample};

#[tokio::test(flavor = "multi_thread")]
async fn survives_being_killed_repeatedly() {
    let content = sample(64 * 1024 * 1024, 11);
    let server = TestServer::start(
        content.clone(),
        Behaviour {
            throttle: Some(350_000),
            ..Default::default()
        },
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let command = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_zipline-cli"));
        c.args(args).arg("--data").arg(&data).stdout(Stdio::null());
        c
    };
    let url = server.url("big.bin");
    let folder = dir.path().to_str().unwrap();
    let mut process = command(&["get", &url, "--dir", folder]).spawn().unwrap();

    let mut random = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos() as u64;
    let mut waits = Vec::new();
    for _ in 0..10 {
        random = random.wrapping_mul(6_364_136_223_846_793_005) ^ (random >> 13) ^ 0x5DEE_CE66;
        // Positions are saved every second, so each run gets to keep some.
        let wait = 1300 + random % 1000;
        waits.push(wait);
        tokio::time::sleep(Duration::from_millis(wait)).await;
        assert!(process.try_wait().unwrap().is_none(), "ended too early");
        process.kill().unwrap();
        process.wait().unwrap();
        process = command(&["resume"]).spawn().unwrap();
    }
    process.kill().unwrap();
    process.wait().unwrap();

    server.change(|b| b.throttle = None);
    let before = server.requests().len();
    let status = command(&["resume"]).status().unwrap();
    assert!(status.success(), "waits: {waits:?}");
    let file = std::fs::read(dir.path().join("big.bin")).unwrap();
    assert_eq!(
        Sha256::digest(&file),
        Sha256::digest(&content),
        "waits: {waits:?}"
    );
    // It must have continued, not quietly started over.
    let last = &server.requests()[before..];
    assert!(!last.iter().any(|r| r.contains("bytes=0-")), "{waits:?}");
}
