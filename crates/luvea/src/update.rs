//! Finds, checks and installs new versions of Luvea.
//!
//! A release lists the SHA-256 of its installers in `SHA256SUMS.txt`, and
//! that list is signed. File names hold the version, so an old signed list
//! can't pass for a new release.

use crate::{app, platform};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use ed25519_compact::{PublicKey, Signature};
use gpui_kit::{App, AppContext as _, Context};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Handle, sync::watch, task::AbortHandle};

const LATEST: &str = "https://api.github.com/repos/Rumon360/luvea/releases/latest";
const FILES: &str = "https://github.com/Rumon360/luvea/releases/download";
pub const PAGE: &str = "https://github.com/Rumon360/luvea/releases/latest";
const KEY: &str = include_str!("../assets/update-key.pub.pem");

const SUMS: &str = "SHA256SUMS.txt";
const SIGNATURE: &str = "SHA256SUMS.txt.sig";
const ARCH: &str = if cfg!(target_arch = "x86") {
    "x86"
} else {
    "x64"
};

const DAY: u64 = 24 * 60 * 60;
const SMALL: usize = 1024 * 1024;
const LARGE: usize = 200 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|p| p.parse().ok());
        let version = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(version))
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("a version such as 1.2.3")
    }

    fn installer(self) -> String {
        format!("Luvea-{self}-{ARCH}-setup.exe")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Note {
    Text(String),
    Point(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    pub notes: Vec<Note>,
}

/// The "What's new" part of a release's description, without its markup.
fn whats_new(body: &str) -> Vec<Note> {
    let mut inside = false;
    let mut notes: Vec<Note> = Vec::new();
    let mut joins = false;
    for line in body.lines().map(str::trim) {
        if line.starts_with('#') {
            let title = line.to_lowercase().replace('’', "'");
            inside = title.contains("what's new");
        } else if !inside {
        } else if line.is_empty() {
            joins = false;
        } else if let Some(point) = line.strip_prefix("- ").or(line.strip_prefix("* ")) {
            notes.push(Note::Point(plain(point)));
            joins = true;
        } else if joins && let Some(Note::Text(t) | Note::Point(t)) = notes.last_mut() {
            t.push(' ');
            t.push_str(&plain(line));
        } else {
            notes.push(Note::Text(plain(line)));
            joins = true;
        }
    }
    notes.truncate(20);
    notes
}

fn plain(text: &str) -> String {
    let mut text = text.replace("**", "").replace('`', "");
    // `[label](address)` keeps its label.
    while let Some(middle) = text.find("](")
        && let Some(start) = text[..middle].rfind('[')
        && let Some(end) = text[middle..].find(')')
    {
        let label = text[start + 1..middle].to_owned();
        text.replace_range(start..=middle + end, &label);
    }
    text
}

/// Where releases come from and whose signature they need.
#[derive(Clone)]
struct Source {
    latest: String,
    files: String,
    key: PublicKey,
}

impl Source {
    fn luvea() -> Self {
        // Lets a debug build try an update from this PC. Never in a release.
        #[cfg(debug_assertions)]
        if let (Ok(site), Ok(key)) = (
            std::env::var("LUVEA_UPDATE_SITE"),
            std::env::var("LUVEA_UPDATE_KEY"),
        ) {
            return Self {
                latest: format!("{site}/latest"),
                files: site,
                key: PublicKey::from_pem(&key).expect("a public key"),
            };
        }
        Self {
            latest: LATEST.into(),
            files: FILES.into(),
            key: PublicKey::from_pem(KEY).expect("a public key"),
        }
    }

    fn client(&self) -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder()
            .user_agent(concat!("Luvea/", env!("CARGO_PKG_VERSION")))
            .referer(false)
            // Also refuses to be sent on to a plain address.
            .https_only(self.latest.starts_with("https:"))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()?)
    }

    fn file(&self, version: Version, name: &str) -> String {
        format!("{}/v{version}/{name}", self.files)
    }

    /// The newest release, if it is newer than `current` and all there.
    async fn newer_than(&self, current: Version) -> Result<Option<Release>> {
        #[derive(serde::Deserialize)]
        struct Asset {
            name: String,
        }
        #[derive(serde::Deserialize)]
        struct Latest {
            tag_name: String,
            body: Option<String>,
            assets: Vec<Asset>,
        }
        let bytes = get(&self.client()?, &self.latest, SMALL, |_, _| {}).await?;
        let latest: Latest = serde_json::from_slice(&bytes).context(ODD)?;
        let version = latest.tag_name.strip_prefix('v').and_then(Version::parse);
        let Some(version) = version.filter(|v| *v > current) else {
            return Ok(None);
        };
        // Files can still be on their way up.
        let has = |name: &str| latest.assets.iter().any(|a| a.name == name);
        if !(has(SUMS) && has(SIGNATURE) && has(&version.installer())) {
            return Ok(None);
        }
        Ok(Some(Release {
            version,
            notes: whats_new(&latest.body.unwrap_or_default()),
        }))
    }

    /// Downloads the installer into memory, so what was checked is what gets
    /// written. `progress` hears the share that has arrived.
    async fn installer(&self, version: Version, progress: impl Fn(f32)) -> Result<Vec<u8>> {
        let client = self.client()?;
        let sums = get(&client, &self.file(version, SUMS), SMALL, |_, _| {}).await?;
        let signature = get(&client, &self.file(version, SIGNATURE), SMALL, |_, _| {}).await?;
        let expected = self.expected_hash(&sums, &signature, &version.installer())?;

        let url = self.file(version, &version.installer());
        let file = get(&client, &url, LARGE, |got, total| {
            if let Some(total) = total.filter(|t| *t > 0) {
                progress((got as f32 / total as f32).min(1.));
            }
        })
        .await?;
        let hash: String = (Sha256::digest(&file).iter())
            .map(|b| format!("{b:02x}"))
            .collect();
        ensure!(
            hash == expected,
            "The update arrived damaged, so it wasn't installed. Try again."
        );
        Ok(file)
    }

    fn expected_hash(&self, sums: &[u8], signature: &[u8], name: &str) -> Result<String> {
        const UNSIGNED: &str = "The update isn't signed with Luvea's key, so it wasn't installed.";
        let signature = Signature::from_slice(signature).map_err(|_| anyhow!(UNSIGNED))?;
        (self.key.verify(sums, &signature)).map_err(|_| anyhow!(UNSIGNED))?;
        let text = std::str::from_utf8(sums).context(ODD)?;
        text.lines()
            .filter_map(|line| line.split_once(' '))
            // `*` marks a binary file.
            .find(|(_, file)| file.trim_start_matches([' ', '*']) == name)
            .map(|(hash, _)| hash.to_lowercase())
            .context(ODD)
    }
}

const ODD: &str = "GitHub sent an answer Luvea doesn't understand. Try again later.";

async fn get(
    client: &reqwest::Client,
    url: &str,
    most: usize,
    progress: impl Fn(usize, Option<u64>),
) -> Result<Vec<u8>> {
    const OFFLINE: &str = "Unable to reach GitHub. Check your connection, then try again.";
    let mut answer = client.get(url).send().await.context(OFFLINE)?;
    let status = answer.status();
    if !status.is_success() {
        bail!("GitHub can't answer right now ({status}). Try again later.");
    }
    let total = answer.content_length();
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.context(OFFLINE)? {
        ensure!(bytes.len() + chunk.len() <= most, ODD);
        bytes.extend_from_slice(&chunk);
        progress(bytes.len(), total);
    }
    Ok(bytes)
}

/// Whether the daily check should happen. A clock set back counts as a day.
fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| now < last || now - last >= DAY)
}

fn now() -> u64 {
    (SystemTime::now().duration_since(UNIX_EPOCH)).map_or(0, |d| d.as_secs())
}

/// Starts the installer, which closes Luvea, replaces it and opens it again.
fn launch(folder: &Path, version: Version, file: &[u8]) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let path = folder.join(version.installer());
    std::fs::write(&path, file)?;
    std::process::Command::new(path)
        .args(["/SP-", "/SILENT", "/NOCANCEL", "/NORESTART", "/UPDATE=yes"])
        .spawn()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Checked {
    Never,
    Now,
    UpToDate,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Install {
    No,
    /// The share downloaded, from 0 to 1.
    Downloading(f32),
    Starting,
    Failed(String),
}

pub struct Updates {
    source: Source,
    runtime: Handle,
    folder: PathBuf,
    found: Option<Release>,
    /// How the last check went, for whoever asked for it.
    checked: Checked,
    install: Install,
    download: Option<AbortHandle>,
}

impl Updates {
    pub fn new(runtime: Handle, data: &Path, cx: &mut Context<Self>) -> Self {
        let this = Self {
            source: Source::luvea(),
            runtime,
            folder: data.join("update"),
            found: None,
            checked: Checked::Never,
            install: Install::No,
            download: None,
        };
        let folder = this.folder.clone();
        cx.spawn(async move |this, cx| {
            // Leaves the first seconds to opening and to downloads.
            cx.background_executor()
                .timer(Duration::from_secs(10))
                .await;
            // The installer that just ran.
            cx.background_spawn(async move { std::fs::remove_dir_all(folder).ok() })
                .await;
            loop {
                let alive = this.update(cx, |this, cx| {
                    let s = app::settings(cx);
                    // One that was waiting shows again after a restart.
                    let waiting = s.update_waiting && this.found.is_none();
                    if s.check_updates && (waiting || due(s.checked_updates, now())) {
                        this.check(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(3600))
                    .await;
            }
        })
        .detach();
        this
    }

    pub fn found(&self) -> Option<&Release> {
        self.found.as_ref()
    }

    pub fn checked(&self) -> &Checked {
        &self.checked
    }

    pub fn install_state(&self) -> &Install {
        &self.install
    }

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.checked == Checked::Now || self.download.is_some() {
            return;
        }
        self.checked = Checked::Now;
        cx.notify();
        let source = self.source.clone();
        let work = (self.runtime).spawn(async move { source.newer_than(Version::current()).await });
        cx.spawn(async move |this, cx| {
            let result = work.await.unwrap_or_else(|e| Err(e.into()));
            this.update(cx, |this, cx| this.on_checked(result, cx)).ok();
        })
        .detach();
    }

    fn on_checked(&mut self, result: Result<Option<Release>>, cx: &mut Context<Self>) {
        match result {
            Ok(found) => {
                app::update_settings(cx, |s| {
                    s.checked_updates = Some(now());
                    s.update_waiting = found.is_some();
                });
                self.found = found;
                self.checked = Checked::UpToDate;
            }
            // Tried again within the hour. Only says so where it was asked.
            Err(e) => {
                tracing::warn!("no answer about updates: {e:#}");
                self.checked = Checked::Failed(e.to_string());
            }
        }
        cx.notify();
    }

    pub fn install(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.found.as_ref().map(|r| r.version) else {
            return;
        };
        if self.download.is_some() || self.install == Install::Starting {
            return;
        }
        self.install = Install::Downloading(0.);
        cx.notify();
        let (send, mut progress) = watch::channel(0.);
        let source = self.source.clone();
        let work = self.runtime.spawn(async move {
            let percent = |share: f32| (share * 100.) as u8;
            let tell = |share: f32| {
                send.send_if_modified(|was| {
                    let moved = percent(*was) != percent(share);
                    *was = share;
                    moved
                });
            };
            source.installer(version, tell).await
        });
        self.download = Some(work.abort_handle());
        let folder = self.folder.clone();
        cx.spawn(async move |this, cx| {
            while progress.changed().await.is_ok() {
                let share = *progress.borrow_and_update();
                this.update(cx, |this, cx| {
                    if let Install::Downloading(shown) = &mut this.install {
                        *shown = share;
                        cx.notify();
                    }
                })
                .ok();
            }
            let file = match work.await {
                Ok(file) => file,
                Err(e) if e.is_cancelled() => return,
                Err(e) => Err(e.into()),
            };
            // Closing the dialog may have come first.
            let wanted = this.update(cx, |this, cx| {
                let wanted = this.download.take().is_some();
                if wanted {
                    this.install = Install::Starting;
                    cx.notify();
                }
                wanted
            });
            if !wanted.unwrap_or(false) {
                return;
            }
            let started = cx.background_spawn(async move { launch(&folder, version, &file?) });
            match started.await {
                Ok(()) => cx.update(app::quit),
                Err(e) => {
                    tracing::error!("the update didn't start: {e:#}");
                    this.update(cx, |this, cx| {
                        this.install = Install::Failed(e.to_string());
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// Stops an update that is still downloading.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(download) = self.download.take() {
            download.abort();
        }
        if self.install != Install::Starting {
            self.install = Install::No;
        }
        cx.notify();
    }
}

pub fn cancel(cx: &mut App) {
    let updates = cx.global::<app::Luvea>().updates.clone();
    updates.update(cx, Updates::cancel);
}

/// Whether the installer put this Luvea here, so it can also replace it.
pub fn can_install() -> bool {
    platform::program_folder().is_some_and(|f| f.join("unins000.exe").exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};
    use std::collections::HashMap;
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpListener,
    };

    const NEW: Version = Version([9, 1, 0]);

    fn keys(seed: u8) -> KeyPair {
        KeyPair::from_seed(Seed::new([seed; 32]))
    }

    /// Serves these paths until the test ends.
    async fn site(files: HashMap<String, Vec<u8>>) -> Source {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = vec![0; 8192];
                let n = stream.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..n]).into_owned();
                let path = request.split(' ').nth(1).unwrap();
                let (status, body) = match files.get(path) {
                    Some(body) => ("200 OK", &body[..]),
                    None => ("404 Not Found", &b""[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                stream.write_all(body).await.ok();
            }
        });
        Source {
            latest: format!("{base}/latest"),
            files: base,
            key: keys(1).pk,
        }
    }

    fn release(version: Version, listed: &str, signer: &KeyPair) -> HashMap<String, Vec<u8>> {
        let hash: String = (Sha256::digest(b"setup").iter())
            .map(|b| format!("{b:02x}"))
            .collect();
        let sums = format!("{}  other.exe\n{hash}  {listed}\n", "0".repeat(64));
        let signature = signer.sk.sign(&sums, None).to_vec();
        let latest = serde_json::json!({
            "tag_name": format!("v{version}"),
            "body": "Hello\n\n## What’s new\n\n- One",
            "assets": [
                { "name": SUMS }, { "name": SIGNATURE }, { "name": version.installer() },
            ],
        });
        let at = |name: &str| format!("/v{version}/{name}");
        HashMap::from([
            ("/latest".into(), latest.to_string().into_bytes()),
            (at(SUMS), sums.into_bytes()),
            (at(SIGNATURE), signature),
            (at(&version.installer()), b"setup".to_vec()),
        ])
    }

    #[test]
    fn the_built_in_key_is_one() {
        PublicKey::from_pem(KEY).unwrap();
        Version::current();
    }

    #[test]
    fn compares_versions() {
        let v = |t| Version::parse(t).unwrap();
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.0"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.3-beta", "a.b.c", "v1.2.3"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn checks_once_a_day() {
        assert!(due(None, 5));
        assert!(!due(Some(1000), 1000 + DAY - 1));
        assert!(due(Some(1000), 1000 + DAY));
        assert!(due(Some(1000), 10), "the clock was set back");
    }

    #[test]
    fn keeps_only_what_is_new() {
        let body = "Intro\r\n\r\n## What's new\r\n\r\n- **Queues** for [nights](https://x.y/z)\r\n  and days\r\n- `Limits`\r\n\r\nMore\r\nsoon.\r\n\r\n## Files\r\n\r\n- x64";
        assert_eq!(
            whats_new(body),
            [
                Note::Point("Queues for nights and days".into()),
                Note::Point("Limits".into()),
                Note::Text("More soon.".into()),
            ]
        );
        assert_eq!(whats_new("Nothing here"), []);
        assert_eq!(plain("a](b [c"), "a](b [c");
    }

    #[tokio::test]
    async fn finds_only_complete_newer_releases() {
        let files = release(NEW, &NEW.installer(), &keys(1));
        let source = site(files.clone()).await;
        let found = source.newer_than(Version([9, 0, 9])).await.unwrap();
        assert_eq!(
            found,
            Some(Release {
                version: NEW,
                notes: vec![Note::Point("One".into())],
            })
        );
        assert_eq!(source.newer_than(NEW).await.unwrap(), None);
        assert_eq!(source.newer_than(Version([10, 0, 0])).await.unwrap(), None);

        let mut half = files;
        let latest = br#"{"tag_name":"v9.1.0","body":null,"assets":[]}"#;
        half.insert("/latest".into(), latest.to_vec());
        let source = site(half).await;
        assert_eq!(source.newer_than(Version([1, 0, 0])).await.unwrap(), None);

        let source = site(HashMap::new()).await;
        assert!(source.newer_than(NEW).await.is_err());
    }

    #[tokio::test]
    async fn accepts_a_signed_installer() {
        let source = site(release(NEW, &NEW.installer(), &keys(1))).await;
        let (send, progress) = watch::channel(0.);
        let file = source.installer(NEW, |p| {
            send.send_replace(p);
        });
        assert_eq!(file.await.unwrap(), b"setup");
        assert_eq!(*progress.borrow(), 1.);
    }

    #[tokio::test]
    async fn refuses_anything_else() {
        let refuse = async |files, why: &str| {
            let e = site(files).await.installer(NEW, |_| {}).await.unwrap_err();
            assert!(e.to_string().contains(why), "{e}");
        };
        let good = || release(NEW, &NEW.installer(), &keys(1));
        let at = |name: &str| format!("/v{NEW}/{name}");

        refuse(release(NEW, &NEW.installer(), &keys(2)), "isn't signed").await;

        let mut files = good();
        files.insert(at(SIGNATURE), Vec::new());
        refuse(files, "isn't signed").await;

        // A list changed after it was signed.
        let mut files = good();
        files.get_mut(&at(SUMS)).unwrap()[0] = b'1';
        refuse(files, "isn't signed").await;

        let mut files = good();
        files.insert(at(&NEW.installer()), b"other".to_vec());
        refuse(files, "damaged").await;

        // An older release, signed properly, under a newer number.
        let old = Version([0, 3, 0]).installer();
        refuse(release(NEW, &old, &keys(1)), "doesn't understand").await;
    }
}
