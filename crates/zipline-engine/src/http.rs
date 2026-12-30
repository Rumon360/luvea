//! Talking to servers, and not trusting what they say.

use crate::{
    error::{Failure, FailureKind},
    filename::choose_name,
};
use reqwest::{
    Client, RequestBuilder, Response, StatusCode,
    header::{self, HeaderMap, HeaderName},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use url::Url;

/// What the browser would have sent along with the request.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestDetails {
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub cookies: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
}

impl std::fmt::Debug for RequestDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RequestDetails(hidden)")
    }
}

/// Proves that the file on the server is still the same one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Validator {
    ETag(String),
    LastModified(String),
}

impl Validator {
    fn from_headers(h: &HeaderMap) -> Option<Self> {
        // Weak ETags promise similar content, not identical bytes.
        text(h, header::ETAG)
            .filter(|t| !t.starts_with("W/"))
            .map(|t| Self::ETag(t.to_owned()))
            .or_else(|| text(h, header::LAST_MODIFIED).map(|t| Self::LastModified(t.to_owned())))
    }

    fn value(&self) -> &str {
        match self {
            Self::ETag(v) | Self::LastModified(v) => v,
        }
    }

    /// `None` when the response doesn't carry this kind of validator.
    fn matches(&self, h: &HeaderMap) -> Option<bool> {
        let name = match self {
            Self::ETag(_) => header::ETAG,
            Self::LastModified(_) => header::LAST_MODIFIED,
        };
        text(h, name).map(|v| v == self.value())
    }
}

/// The original link plus what is needed to request it.
#[derive(Debug, Clone)]
pub struct Target {
    pub url: Url,
    pub details: RequestDetails,
}

/// The server's first answer. Its body is the start of the file.
#[derive(Debug)]
pub struct Begun {
    pub response: Response,
    pub total: Option<u64>,
    pub resumable: bool,
    pub validator: Option<Validator>,
    pub name: String,
}

#[derive(Debug)]
pub struct Rejection {
    pub failure: Failure,
    /// The server is up but won't serve this connection right now.
    pub refused: bool,
    pub retry_after: Option<Duration>,
}

impl From<Failure> for Rejection {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            refused: false,
            retry_after: None,
        }
    }
}

pub fn client(connect_timeout: Duration) -> Result<Client, Failure> {
    Client::builder()
        // HTTP/2 would squeeze every segment through one TCP connection.
        .http1_only()
        .referer(false)
        .tcp_nodelay(true)
        .connect_timeout(connect_timeout)
        .pool_max_idle_per_host(32)
        .pool_idle_timeout(Duration::from_secs(15))
        .user_agent(concat!("Zipline/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| Failure::new(FailureKind::Permanent, format!("Unable to start. ({e})")))
}

pub async fn begin(
    client: &Client,
    target: &Target,
    suggested: Option<&str>,
) -> Result<Begun, Rejection> {
    let ranged = request(client, target, &target.url).header(header::RANGE, "bytes=0-");
    let response = send(ranged).await?;
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            if let Some((0, last, Some(total))) = content_range(response.headers())
                && last + 1 == total
            {
                return begun(response, Some(total), true, suggested);
            }
        }
        StatusCode::OK => {
            let total = response.content_length();
            return begun(response, total, false, suggested);
        }
        // An empty file has no byte 0, so servers refuse the range.
        StatusCode::RANGE_NOT_SATISFIABLE => {}
        _ => return Err(refusal(&response)),
    }
    let response = send(request(client, target, &target.url)).await?;
    if response.status() != StatusCode::OK {
        return Err(refusal(&response));
    }
    let total = response.content_length();
    begun(response, total, false, suggested)
}

fn begun(
    response: Response,
    total: Option<u64>,
    resumable: bool,
    suggested: Option<&str>,
) -> Result<Begun, Rejection> {
    let h = response.headers();
    check_encoding(h)?;
    // Header bytes are often UTF-8 even though the standard says otherwise.
    let disposition = h
        .get(header::CONTENT_DISPOSITION)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
    Ok(Begun {
        total,
        resumable,
        validator: Validator::from_headers(h),
        name: choose_name(disposition.as_deref(), suggested, response.url()),
        response,
    })
}

/// What a range response has to agree with.
pub struct Expect<'a> {
    pub total: u64,
    pub validator: Option<&'a Validator>,
}

#[derive(Debug)]
pub enum RangeAnswer {
    Ok(Response),
    /// The file is the same but this server mishandles `If-Range`.
    RetryWithoutIfRange,
}

/// Requests `pos..end`. `url` is where earlier requests were redirected to.
pub async fn range(
    client: &Client,
    target: &Target,
    url: &Url,
    (pos, end): (u64, u64),
    expect: &Expect<'_>,
    send_if_range: bool,
) -> Result<RangeAnswer, Rejection> {
    let mut r =
        request(client, target, url).header(header::RANGE, format!("bytes={pos}-{}", end - 1));
    if send_if_range && let Some(v) = expect.validator {
        r = r.header(header::IF_RANGE, v.value());
    }
    let response = send(r).await?;
    let h = response.headers();
    let same = expect.validator.and_then(|v| v.matches(h));
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            check_encoding(h)?;
            if same == Some(false) {
                return Err(Failure::changed().into());
            }
            match content_range(h) {
                Some((_, _, Some(total))) if total != expect.total => {
                    Err(Failure::changed().into())
                }
                Some((first, last, _)) if first == pos && last < end => {
                    Ok(RangeAnswer::Ok(response))
                }
                _ => Err(Failure::new(
                    FailureKind::Permanent,
                    "The server sent the wrong part of the file. Restart the download.",
                )
                .into()),
            }
        }
        StatusCode::OK if send_if_range && same == Some(true) => {
            Ok(RangeAnswer::RetryWithoutIfRange)
        }
        StatusCode::OK if expect.validator.is_some() && same != Some(true) => {
            Err(Failure::changed().into())
        }
        StatusCode::OK => Err(Failure::new(
            FailureKind::Permanent,
            "The server stopped supporting resume for this file. Restart the download.",
        )
        .into()),
        StatusCode::RANGE_NOT_SATISFIABLE => Err(Failure::changed().into()),
        _ => Err(refusal(&response)),
    }
}

fn request(client: &Client, target: &Target, url: &Url) -> RequestBuilder {
    let d = &target.details;
    let mut r = client
        .get(url.clone())
        // Byte positions only make sense for the unmodified file.
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::ACCEPT, "*/*");
    if let Some(v) = &d.referrer {
        r = r.header(header::REFERER, v);
    }
    if let Some(v) = &d.user_agent {
        r = r.header(header::USER_AGENT, v);
    }
    // Secrets only go where they came from, never to a redirect target.
    if url.origin() == target.url.origin() {
        if let Some(v) = &d.cookies {
            r = r.header(header::COOKIE, v);
        }
        if let Some(user) = &d.username {
            r = r.basic_auth(user, d.password.as_ref());
        }
    }
    r
}

async fn send(r: RequestBuilder) -> Result<Response, Rejection> {
    r.send().await.map_err(|e| Rejection {
        refused: true,
        ..network_failure(&e).into()
    })
}

/// Turns a transport error into something a person can act on.
pub fn network_failure(e: &reqwest::Error) -> Failure {
    if e.is_builder() {
        return Failure::new(
            FailureKind::Permanent,
            "The link or its details are not valid. Copy the link again.",
        );
    }
    if e.is_redirect() {
        return Failure::new(
            FailureKind::Permanent,
            "The link redirects in a loop. Copy it again from its page.",
        );
    }
    if is_certificate_error(e) {
        return Failure::new(
            FailureKind::Permanent,
            "This site's security certificate isn't valid, so the download was stopped.",
        );
    }
    Failure::temporary(if e.is_timeout() {
        "The server isn't responding. Check your connection, then resume."
    } else if e.is_connect() {
        "Unable to reach the server. Check your connection, then resume."
    } else {
        "The connection was lost. Check your connection, then resume."
    })
}

/// Windows reports these as numbers inside translated text, so look for the
/// numbers: untrusted root, wrong name, expired, unknown, and the CERT_E range.
fn is_certificate_error(e: &reqwest::Error) -> bool {
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        let debug = format!("{s:?}");
        let codes = debug
            .split(|c: char| !(c.is_ascii_digit() || c == '-'))
            .filter_map(|n| n.parse::<i32>().ok())
            .map(|n| n as u32);
        for code in codes {
            if matches!(code, 0x8009_0322 | 0x8009_0325 | 0x8009_0327 | 0x8009_0328)
                || (0x800B_0100..=0x800B_0114).contains(&code)
            {
                return true;
            }
        }
        source = s.source();
    }
    false
}

fn refusal(response: &Response) -> Rejection {
    let status = response.status();
    let (kind, message, refused) = match status.as_u16() {
        401 => (
            FailureKind::LoginRequired,
            "This download needs a user name and password.".to_owned(),
            false,
        ),
        403 | 410 => (
            FailureKind::LinkExpired,
            "The server refused this link. It may have expired. Get a new link to continue."
                .to_owned(),
            true,
        ),
        404 => (
            FailureKind::NotFound,
            "The file is no longer at this link. Get a new link to continue.".to_owned(),
            true,
        ),
        408 | 425 | 429 | 500..=599 => (
            FailureKind::Temporary,
            format!("The server is busy or has a problem ({status}). Try again later."),
            true,
        ),
        _ => (
            FailureKind::Permanent,
            format!("The server can't provide this file ({status})."),
            false,
        ),
    };
    Rejection {
        failure: Failure::new(kind, message),
        refused,
        // The date form is rare and not worth a date parser.
        retry_after: text(response.headers(), header::RETRY_AFTER)
            .and_then(|v| v.trim().parse().ok())
            .map(|s: u64| Duration::from_secs(s.min(3600))),
    }
}

fn check_encoding(h: &HeaderMap) -> Result<(), Failure> {
    match text(h, header::CONTENT_ENCODING) {
        None => Ok(()),
        Some(v) if v.trim().is_empty() || v.trim().eq_ignore_ascii_case("identity") => Ok(()),
        Some(_) => Err(Failure::new(
            FailureKind::Permanent,
            "The server sent this file in a compressed form Zipline can't save correctly. Use your browser for this one.",
        )),
    }
}

fn text(h: &HeaderMap, name: HeaderName) -> Option<&str> {
    h.get(name)?.to_str().ok()
}

/// Parses `bytes 0-99/1000` into first, last and total (`None` for `*`).
fn content_range(h: &HeaderMap) -> Option<(u64, u64, Option<u64>)> {
    let v = text(h, header::CONTENT_RANGE)?.trim();
    let (span, total) = v.strip_prefix("bytes ")?.trim().split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let (first, last) = (first.trim().parse().ok()?, last.trim().parse().ok()?);
    let total = match total.trim() {
        "*" => None,
        n => Some(n.parse().ok()?),
    };
    (first <= last && total.is_none_or(|t| last < t)).then_some((first, last, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zipline_testserver::{Behaviour, TestServer, sample};

    async fn try_begin(b: Behaviour, len: usize) -> Result<Begun, Rejection> {
        let s = TestServer::start(sample(len, 1), b).await;
        begin(
            &client(Duration::from_secs(5)).unwrap(),
            &target(&s, "a.bin"),
            None,
        )
        .await
    }

    fn target(s: &TestServer, path: &str) -> Target {
        Target {
            url: Url::parse(&s.url(path)).unwrap(),
            details: RequestDetails::default(),
        }
    }

    async fn try_range(s: &TestServer, total: u64, etag: &str) -> Result<RangeAnswer, Rejection> {
        let t = target(s, "a.bin");
        let v = Validator::ETag(etag.into());
        let expect = Expect {
            total,
            validator: Some(&v),
        };
        let c = client(Duration::from_secs(5)).unwrap();
        range(&c, &t, &t.url, (10, 20), &expect, true).await
    }

    #[tokio::test]
    async fn begin_understands_each_kind_of_server() {
        let b = try_begin(Behaviour::default(), 100).await.unwrap();
        assert_eq!((b.total, b.resumable), (Some(100), true));
        assert_eq!(b.validator, Some(Validator::ETag("\"v1\"".into())));
        assert_eq!(b.name, "a.bin");

        let ignoring = Behaviour {
            ignore_ranges: true,
            ..Default::default()
        };
        let b = try_begin(ignoring, 100).await.unwrap();
        assert_eq!((b.total, b.resumable), (Some(100), false));

        let endless = Behaviour {
            ignore_ranges: true,
            no_length: true,
            ..Default::default()
        };
        assert_eq!(try_begin(endless, 100).await.unwrap().total, None);

        let b = try_begin(Behaviour::default(), 0).await.unwrap();
        assert_eq!(b.total, Some(0));
    }

    #[tokio::test]
    async fn begin_ignores_weak_etags() {
        let b = Behaviour {
            etag: Some("W/\"v1\"".into()),
            last_modified: Some("Mon, 01 Jan 2024 00:00:00 GMT".into()),
            ..Default::default()
        };
        let v = try_begin(b, 9).await.unwrap().validator;
        assert!(matches!(v, Some(Validator::LastModified(_))));
    }

    #[tokio::test]
    async fn begin_explains_refusals() {
        for (status, kind) in [
            (401, FailureKind::LoginRequired),
            (403, FailureKind::LinkExpired),
            (404, FailureKind::NotFound),
            (410, FailureKind::LinkExpired),
            (451, FailureKind::Permanent),
            (503, FailureKind::Temporary),
        ] {
            let b = Behaviour {
                status: Some(status),
                ..Default::default()
            };
            assert_eq!(try_begin(b, 9).await.unwrap_err().failure.kind, kind);
        }
        let zipped = Behaviour {
            gzip_header: true,
            ..Default::default()
        };
        let e = try_begin(zipped, 9).await.unwrap_err();
        assert_eq!(e.failure.kind, FailureKind::Permanent);
    }

    #[tokio::test]
    async fn range_rejects_anything_inconsistent() {
        let s = TestServer::start(sample(100, 1), Behaviour::default()).await;
        assert!(matches!(
            try_range(&s, 100, "\"v1\"").await,
            Ok(RangeAnswer::Ok(_))
        ));
        let kind = |r: Result<RangeAnswer, Rejection>| r.unwrap_err().failure.kind;
        assert_eq!(
            kind(try_range(&s, 101, "\"v1\"").await),
            FailureKind::FileChanged
        );
        assert_eq!(
            kind(try_range(&s, 100, "\"v0\"").await),
            FailureKind::FileChanged
        );
        s.change(|b| b.range_shift = 1);
        assert_eq!(
            kind(try_range(&s, 100, "\"v1\"").await),
            FailureKind::Permanent
        );
        s.change(|b| {
            b.range_shift = 0;
            b.broken_if_range = true;
        });
        assert!(matches!(
            try_range(&s, 100, "\"v1\"").await,
            Ok(RangeAnswer::RetryWithoutIfRange)
        ));
    }

    #[tokio::test]
    async fn secrets_stay_with_their_site() {
        let other = TestServer::start(sample(9, 1), Behaviour::default()).await;
        let s = TestServer::start(
            sample(9, 1),
            Behaviour {
                redirect_to: Some(other.url("moved.bin")),
                ..Default::default()
            },
        )
        .await;
        let mut t = target(&s, "redirect");
        t.details.cookies = Some("sid=1".into());
        let c = client(Duration::from_secs(5)).unwrap();
        let b = begin(&c, &t, None).await.unwrap();
        assert_eq!(b.name, "moved.bin");
        let expect = Expect {
            total: 9,
            validator: None,
        };
        range(&c, &t, b.response.url(), (0, 9), &expect, true)
            .await
            .unwrap();
        assert!(s.requests()[0].contains("sid=1"));
        let seen = other.requests();
        assert_eq!(seen.len(), 2);
        assert!(!seen.iter().any(|r| r.contains("sid=1")));
    }
}
