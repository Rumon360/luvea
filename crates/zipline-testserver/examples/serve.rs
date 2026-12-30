//! Serves random data from memory for speed tests: `serve <megabytes>`.

use zipline_testserver::{Behaviour, TestServer, sample};

#[tokio::main]
async fn main() {
    let mb: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1024);
    let server = TestServer::start(sample(mb * 1024 * 1024, 1), Behaviour::default()).await;
    println!("{}", server.url("speed.bin"));
    std::future::pending::<()>().await;
}
