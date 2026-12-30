//! A small HTTP server that misbehaves on request. Only for tests.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

#[derive(Debug, Clone)]
pub struct Behaviour {
    pub ignore_ranges: bool,
    /// Close each connection after sending this many body bytes.
    pub drop_after: Option<usize>,
    /// Wait this long between the headers and the body.
    pub body_delay: Duration,
    /// Answer 503 when more responses than this are being sent.
    pub max_connections: usize,
    /// Bytes per second for each connection.
    pub throttle: Option<usize>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// Send without a length, ending by closing the connection.
    pub no_length: bool,
    /// Answer everything with this status.
    pub status: Option<u16>,
    pub gzip_header: bool,
    /// Answer 200 to any request with `If-Range`, even when it matches.
    pub broken_if_range: bool,
    /// Lie in `Content-Range`: added to the first byte position.
    pub range_shift: u64,
    /// Sent with every 503, in seconds.
    pub retry_after: Option<u32>,
    /// Redirect requests for `/redirect` here.
    pub redirect_to: Option<String>,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            ignore_ranges: false,
            drop_after: None,
            body_delay: Duration::ZERO,
            max_connections: usize::MAX,
            throttle: None,
            etag: Some("\"v1\"".into()),
            last_modified: None,
            no_length: false,
            status: None,
            gzip_header: false,
            broken_if_range: false,
            range_shift: 0,
            retry_after: None,
            redirect_to: None,
        }
    }
}

#[derive(Debug)]
struct Shared {
    content: Mutex<Arc<Vec<u8>>>,
    behaviour: Mutex<Behaviour>,
    requests: Mutex<Vec<String>>,
    sending: AtomicUsize,
    peak: AtomicUsize,
    refused: AtomicUsize,
}

#[derive(Debug)]
pub struct TestServer {
    addr: SocketAddr,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

/// Repeatable data in which every misplaced block would be noticed.
pub fn sample(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

impl TestServer {
    pub async fn start(content: Vec<u8>, behaviour: Behaviour) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            content: Mutex::new(Arc::new(content)),
            behaviour: Mutex::new(behaviour),
            requests: Mutex::default(),
            sending: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            refused: AtomicUsize::new(0),
        });
        let s = shared.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let s = s.clone();
                tokio::spawn(async move {
                    let _ = serve(stream, s).await;
                });
            }
        });
        Self { addr, shared, task }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}/{path}", self.addr)
    }

    pub fn change(&self, edit: impl FnOnce(&mut Behaviour)) {
        edit(&mut self.shared.behaviour.lock().unwrap());
    }

    pub fn replace_content(&self, content: Vec<u8>) {
        *self.shared.content.lock().unwrap() = Arc::new(content);
    }

    /// Raw request heads received so far.
    pub fn requests(&self) -> Vec<String> {
        self.shared.requests.lock().unwrap().clone()
    }

    /// Requests answered with an error status.
    pub fn refused(&self) -> usize {
        self.shared.refused.load(SeqCst)
    }

    /// The most responses that were being sent at once.
    pub fn peak_connections(&self) -> usize {
        self.shared.peak.load(SeqCst)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Sending<'a>(&'a Shared, usize);

impl<'a> Sending<'a> {
    fn new(s: &'a Shared) -> Self {
        let now = s.sending.fetch_add(1, SeqCst) + 1;
        s.peak.fetch_max(now, SeqCst);
        Self(s, now)
    }
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        self.0.sending.fetch_sub(1, SeqCst);
    }
}

async fn serve(mut stream: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    stream.set_nodelay(true)?;
    let mut pending = Vec::new();
    loop {
        let head = loop {
            if let Some(end) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
                let head: Vec<u8> = pending.drain(..end + 4).collect();
                break String::from_utf8_lossy(&head).into_owned();
            }
            let mut buf = [0; 4096];
            match stream.read(&mut buf).await? {
                0 => return Ok(()),
                n => pending.extend_from_slice(&buf[..n]),
            }
        };
        shared.requests.lock().unwrap().push(head.clone());
        let b = shared.behaviour.lock().unwrap().clone();
        let content = shared.content.lock().unwrap().clone();

        if let Some(to) = b
            .redirect_to
            .as_ref()
            .filter(|_| head.starts_with("GET /redirect"))
        {
            let r = format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n");
            stream.write_all(r.as_bytes()).await?;
            continue;
        }
        let sending = Sending::new(&shared);
        let status = b.status.or((sending.1 > b.max_connections).then_some(503));
        if let Some(status) = status {
            shared.refused.fetch_add(1, SeqCst);
            let wait = b
                .retry_after
                .map_or(String::new(), |s| format!("Retry-After: {s}\r\n"));
            let r = format!("HTTP/1.1 {status} Status\r\n{wait}Content-Length: 0\r\n\r\n");
            stream.write_all(r.as_bytes()).await?;
            continue;
        }

        let len = content.len();
        let condition = match field(&head, "if-range") {
            Some(_) if b.broken_if_range => false,
            Some(v) => Some(v) == b.etag.as_deref() || Some(v) == b.last_modified.as_deref(),
            None => true,
        };
        let range = field(&head, "range")
            .filter(|_| !b.ignore_ranges && condition)
            .and_then(|v| v.strip_prefix("bytes=")?.split_once('-'))
            .map(|(a, z)| {
                let first: usize = a.parse().unwrap();
                (first, z.parse().map_or(len, |z: usize| (z + 1).min(len)))
            });
        let mut out = String::new();
        let (from, to) = match range {
            Some((first, _)) if first >= len => {
                let r = format!(
                    "HTTP/1.1 416 Range\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\n\r\n"
                );
                stream.write_all(r.as_bytes()).await?;
                continue;
            }
            Some((first, end)) => {
                out += &format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{len}\r\n",
                    first as u64 + b.range_shift,
                    end - 1
                );
                (first, end)
            }
            None => {
                out += "HTTP/1.1 200 OK\r\n";
                (0, len)
            }
        };
        if b.no_length {
            out += "Connection: close\r\n";
        } else {
            out += &format!("Content-Length: {}\r\n", to - from);
        }
        if let Some(v) = &b.etag {
            out += &format!("ETag: {v}\r\n");
        }
        if let Some(v) = &b.last_modified {
            out += &format!("Last-Modified: {v}\r\n");
        }
        if b.gzip_header {
            out += "Content-Encoding: gzip\r\n";
        }
        out += "\r\n";
        stream.write_all(out.as_bytes()).await?;

        tokio::time::sleep(b.body_delay).await;
        let body = &content[from..to];
        let body = &body[..body.len().min(b.drop_after.unwrap_or(usize::MAX))];
        match b.throttle {
            None => stream.write_all(body).await?,
            Some(rate) => {
                for piece in body.chunks((rate / 50).max(1)) {
                    stream.write_all(piece).await?;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        if b.no_length || body.len() < to - from {
            stream.shutdown().await?;
            return Ok(());
        }
    }
}

fn field<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case(name).then(|| v.trim())
    })
}
