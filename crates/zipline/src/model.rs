//! What the list shows and in which order. No interface code here.

use std::cmp::Ordering;
use url::Url;
use zipline_engine::{DownloadInfo, FailureKind, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Downloading,
    Paused,
    Finished,
    /// Something the user can put right.
    Attention(&'static str),
    Failed(&'static str),
}

impl Status {
    pub fn of(d: &DownloadInfo) -> Self {
        let failure = d.failure.as_ref().map(|f| f.kind);
        match (d.state, failure) {
            (State::Finished, _) => Self::Finished,
            (State::Active, _) if d.connections == 0 => Self::Connecting,
            (State::Active, _) => Self::Downloading,
            (State::Paused | State::Failed, Some(kind)) => match kind {
                FailureKind::LinkExpired => Self::Attention("Link expired"),
                FailureKind::FileChanged => Self::Attention("File changed"),
                FailureKind::LoginRequired => Self::Attention("Login needed"),
                FailureKind::DiskFull => Self::Attention("Disk full"),
                FailureKind::Disk => Self::Failed("Can't write file"),
                FailureKind::NotFound => Self::Failed("Not found"),
                FailureKind::Temporary | FailureKind::Permanent => Self::Failed("Failed"),
            },
            (State::Paused, None) => Self::Paused,
            (State::Failed, None) => Self::Failed("Failed"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Downloading => "Downloading",
            Self::Paused => "Paused",
            Self::Finished => "Finished",
            Self::Attention(text) | Self::Failed(text) => text,
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Connecting | Self::Downloading)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Compressed,
    Documents,
    Music,
    Programs,
    Video,
    Other,
}

impl Category {
    pub const ALL: [Self; 6] = [
        Self::Compressed,
        Self::Documents,
        Self::Music,
        Self::Programs,
        Self::Video,
        Self::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compressed => "Compressed",
            Self::Documents => "Documents",
            Self::Music => "Music",
            Self::Programs => "Programs",
            Self::Video => "Video",
            Self::Other => "Other",
        }
    }

    pub fn of(name: &str) -> Self {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        match ext.to_ascii_lowercase().as_str() {
            "zip" | "rar" | "7z" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "tar" | "iso" | "img"
            | "cab" => Self::Compressed,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "txt"
            | "rtf" | "csv" | "epub" | "md" => Self::Documents,
            "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "wma" => Self::Music,
            "exe" | "msi" | "msix" | "appx" | "apk" | "jar" | "deb" | "rpm" | "dmg"
            | "appimage" => Self::Programs,
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "flv" | "m4v" | "ts" => Self::Video,
            _ => Self::Other,
        }
    }
}

/// The name to show, including before the server has named the file.
pub fn display_name(d: &DownloadInfo) -> String {
    d.name.clone().unwrap_or_else(|| {
        (d.url.path_segments())
            .and_then(|mut s| s.next_back())
            .filter(|s| !s.is_empty())
            .or_else(|| d.url.host_str())
            .unwrap_or("Download")
            .to_owned()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Active,
    Paused,
    Finished,
    Failed,
    Category(Category),
}

impl Filter {
    pub fn matches(self, d: &DownloadInfo) -> bool {
        match self {
            Self::All => true,
            Self::Active => Status::of(d).is_active(),
            Self::Paused => Status::of(d) == Status::Paused,
            Self::Finished => Status::of(d) == Status::Finished,
            Self::Failed => matches!(Status::of(d), Status::Failed(_) | Status::Attention(_)),
            Self::Category(c) => Category::of(&display_name(d)) == c,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Added,
    Name,
    Size,
    Progress,
    Speed,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            by: SortBy::Added,
            descending: true,
        }
    }
}

pub fn seconds_left(d: &DownloadInfo) -> Option<u64> {
    let left = d.total?.checked_sub(d.received)?;
    (d.state == State::Active && d.speed > 0).then(|| left.div_ceil(d.speed))
}

fn progress(d: &DownloadInfo) -> f64 {
    match (d.state, d.total) {
        (State::Finished, _) => 1.0,
        (_, Some(total)) if total > 0 => d.received as f64 / total as f64,
        _ => 0.0,
    }
}

impl Sort {
    fn compare(self, a: &DownloadInfo, b: &DownloadInfo) -> Ordering {
        // Unknown values go last whichever way the column is sorted.
        fn known<T: Ord>(a: Option<T>, b: Option<T>, descending: bool) -> Ordering {
            match (a, b) {
                (Some(a), Some(b)) if descending => b.cmp(&a),
                (Some(a), Some(b)) => a.cmp(&b),
                (a, b) => b.is_some().cmp(&a.is_some()),
            }
        }
        let flip = |o: Ordering| if self.descending { o.reverse() } else { o };
        let main = match self.by {
            SortBy::Added => flip((a.added, a.id).cmp(&(b.added, b.id))),
            SortBy::Name => {
                flip((display_name(a).to_lowercase()).cmp(&display_name(b).to_lowercase()))
            }
            SortBy::Size => known(a.total, b.total, self.descending),
            SortBy::Progress => flip(progress(a).total_cmp(&progress(b))),
            SortBy::Speed => flip(a.speed.cmp(&b.speed)),
            SortBy::Left => known(seconds_left(a), seconds_left(b), self.descending),
        };
        // Newest first among equals, so rows never swap at random.
        main.then_with(|| b.id.cmp(&a.id))
    }
}

/// Positions in `all` of the rows to show, in order.
pub fn visible(all: &[DownloadInfo], filter: Filter, search: &str, sort: Sort) -> Vec<usize> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let mut rows: Vec<usize> = (all.iter().enumerate())
        .filter(|(_, d)| filter.matches(d))
        .filter(|(_, d)| {
            if words.is_empty() {
                return true;
            }
            let text = format!("{} {}", display_name(d), d.url).to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .map(|(ix, _)| ix)
        .collect();
    rows.sort_by(|a, b| sort.compare(&all[*a], &all[*b]));
    rows
}

/// Links in pasted text, and the first piece that isn't one.
#[derive(Debug, Default, PartialEq)]
pub struct Links {
    pub urls: Vec<Url>,
    pub invalid: Option<String>,
}

pub fn read_links(text: &str) -> Links {
    let mut links = Links::default();
    for word in text.split_whitespace() {
        match Url::parse(word) {
            Ok(url) if matches!(url.scheme(), "http" | "https") && url.has_host() => {
                if !links.urls.contains(&url) {
                    links.urls.push(url);
                }
            }
            _ => {
                links.invalid.get_or_insert_with(|| word.to_owned());
            }
        }
    }
    links
}

/// Links to fill in from the clipboard. Only when it holds nothing else, so
/// copied paragraphs are left alone.
pub fn clipboard_links(text: &str) -> Option<String> {
    if text.len() > 64 * 1024 {
        return None;
    }
    let links = read_links(text);
    (links.invalid.is_none() && !links.urls.is_empty()).then(|| {
        let urls: Vec<&str> = links.urls.iter().map(Url::as_str).collect();
        urls.join("\n")
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use zipline_engine::{DownloadId, Failure};

    pub fn info(id: i64, name: &str, state: State) -> DownloadInfo {
        DownloadInfo {
            id: DownloadId(id),
            url: Url::parse(&format!("https://example.com/files/{name}")).unwrap(),
            dir: "C:/Downloads".into(),
            name: Some(name.into()),
            total: Some(1000),
            received: 500,
            speed: 0,
            connections: 0,
            resumable: Some(true),
            state,
            failure: None,
            added: 100 + id as u64,
            finished: None,
        }
    }

    fn names(all: &[DownloadInfo], rows: Vec<usize>) -> Vec<String> {
        rows.into_iter().map(|r| display_name(&all[r])).collect()
    }

    #[test]
    fn status_tells_fixable_problems_apart() {
        let mut d = info(1, "a.zip", State::Failed);
        d.failure = Some(Failure::new(FailureKind::LinkExpired, ""));
        assert_eq!(Status::of(&d), Status::Attention("Link expired"));
        d.failure = Some(Failure::new(FailureKind::Permanent, ""));
        assert_eq!(Status::of(&d), Status::Failed("Failed"));
        d.state = State::Paused;
        d.failure = Some(Failure::new(FailureKind::DiskFull, ""));
        assert_eq!(Status::of(&d), Status::Attention("Disk full"));
        assert!(Filter::Failed.matches(&d) && !Filter::Paused.matches(&d));
    }

    #[test]
    fn filters_and_searches() {
        let all = [
            info(1, "Report.PDF", State::Finished),
            info(2, "song.mp3", State::Active),
            info(3, "noext", State::Paused),
        ];
        let show = |f, s| names(&all, visible(&all, f, s, Sort::default()));
        assert_eq!(show(Filter::All, ""), ["noext", "song.mp3", "Report.PDF"]);
        assert_eq!(show(Filter::Active, ""), ["song.mp3"]);
        assert_eq!(
            show(Filter::Category(Category::Documents), ""),
            ["Report.PDF"]
        );
        assert_eq!(show(Filter::Category(Category::Other), ""), ["noext"]);
        assert_eq!(show(Filter::All, "  pdf report "), ["Report.PDF"]);
        assert_eq!(show(Filter::Active, "report"), [""; 0]);
    }

    #[test]
    fn unknown_values_sort_last_both_ways() {
        let mut all = [
            info(1, "small", State::Active),
            info(2, "unknown", State::Active),
            info(3, "big", State::Active),
        ];
        all[1].total = None;
        all[2].total = Some(9000);
        for (descending, want) in [
            (false, ["small", "big", "unknown"]),
            (true, ["big", "small", "unknown"]),
        ] {
            let sort = Sort {
                by: SortBy::Size,
                descending,
            };
            assert_eq!(names(&all, visible(&all, Filter::All, "", sort)), want);
        }
    }

    #[test]
    fn time_left_needs_a_speed() {
        let mut d = info(1, "a", State::Active);
        assert_eq!(seconds_left(&d), None);
        d.speed = 300;
        assert_eq!(seconds_left(&d), Some(2));
        d.received = 2000;
        assert_eq!(seconds_left(&d), None);
    }

    #[test]
    fn reads_links() {
        let l = read_links("https://a.com/x\r\n http://b.com \nhttps://a.com/x");
        assert_eq!(l.urls.len(), 2);
        assert_eq!(l.invalid, None);
        let l = read_links("https://a.com/x ftp://b.com hello");
        assert_eq!(l.urls.len(), 1);
        assert_eq!(l.invalid.as_deref(), Some("ftp://b.com"));
        assert_eq!(clipboard_links("see https://a.com"), None);
        assert_eq!(clipboard_links("  "), None);
        assert_eq!(
            clipboard_links(" https://a.com/x "),
            Some("https://a.com/x".into())
        );
    }

    #[test]
    fn names_a_download_before_the_server_does() {
        let mut d = info(1, "file.zip", State::Active);
        d.name = None;
        assert_eq!(display_name(&d), "file.zip");
        d.url = Url::parse("https://example.com/").unwrap();
        assert_eq!(display_name(&d), "example.com");
    }
}
