//! What the list shows and in which order. No interface code here.

use luvea_engine::{DownloadInfo, FailureKind, Queue, QueueId, Schedule, State, Then};
use std::cmp::Ordering;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Downloading,
    /// Waiting for its turn in a queue.
    Queued,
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
            (State::Queued, _) => Self::Queued,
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
            Self::Queued => "Queued",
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
    Queue(QueueId),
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
            Self::Queue(id) => d.queue == Some(id),
        }
    }
}

/// `01:30`, or `1:30 AM` on PCs that show time that way.
pub fn clock(minutes: u32, hours_24: bool) -> String {
    let (h, m) = (minutes / 60 % 24, minutes % 60);
    if hours_24 {
        return format!("{h:02}:{m:02}");
    }
    let half = if h < 12 { "AM" } else { "PM" };
    format!("{}:{m:02} {half}", (h + 11) % 12 + 1)
}

pub const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn days(on: [bool; 7]) -> String {
    match on {
        [true, true, true, true, true, true, true] => "every day".into(),
        [true, true, true, true, true, false, false] => "Monday to Friday".into(),
        _ => {
            let names: Vec<_> = (DAYS.iter().zip(on))
                .filter(|(_, on)| *on)
                .map(|(day, _)| *day)
                .collect();
            names.join(", ")
        }
    }
}

/// `Starts at 01:00 every day`.
pub fn schedule_text(s: &Schedule, hours_24: bool) -> String {
    let mut text = format!("Starts at {} {}", clock(s.start, hours_24), days(s.days));
    if let Some(stop) = s.stop {
        text += &format!(", stops at {}", clock(stop, hours_24));
    }
    text
}

/// What a queue is doing, or what makes it start.
pub fn queue_text(q: &Queue, hours_24: bool) -> String {
    let mut text = if q.running {
        let mut text = format!("Running, {} at once", q.plan.parallel);
        if let Some(stop) = q.plan.schedule.and_then(|s| s.stop) {
            text += &format!(" until {}", clock(stop, hours_24));
        }
        text
    } else {
        match &q.plan.schedule {
            Some(s) => schedule_text(s, hours_24),
            None => "Stopped".into(),
        }
    };
    text += match q.plan.then {
        Then::Nothing => "",
        Then::Sleep => ". The PC sleeps after it",
        Then::ShutDown => ". The PC shuts down after it",
    };
    text
}

/// Too slow to be useful, and most likely a typing mistake.
const SLOWEST: f64 = 10. * 1024.;

/// Reads `2`, `1.5 MB/s` or `500 kb` as bytes per second. MB if not said.
pub fn read_speed(text: &str) -> Option<u64> {
    let text = text.trim().to_lowercase().replace(',', ".");
    let text = text.strip_suffix("/s").unwrap_or(&text).trim_end();
    let split = text.find(|c: char| c != '.' && !c.is_ascii_digit());
    let (number, unit) = text.split_at(split.unwrap_or(text.len()));
    let unit = match unit.trim() {
        "k" | "kb" => 1024.,
        "" | "m" | "mb" => 1024. * 1024.,
        "g" | "gb" => 1024. * 1024. * 1024.,
        _ => return None,
    };
    let speed = number.parse::<f64>().ok()? * unit;
    (SLOWEST..1e12).contains(&speed).then_some(speed as u64)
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

/// A queue shows what goes first, unless a column was chosen.
pub fn in_queue_order(filter: Filter, sort: Sort) -> bool {
    matches!(filter, Filter::Queue(_)) && sort == Sort::default()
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
    if in_queue_order(filter, sort) {
        rows.sort_by_key(|ix| (all[*ix].position, all[*ix].id));
    } else {
        rows.sort_by(|a, b| sort.compare(&all[*a], &all[*b]));
    }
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
    use luvea_engine::{DownloadId, Failure, MAIN};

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
            queue: None,
            position: 0,
            limit: None,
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
    fn a_queue_shows_its_own_order() {
        let queue = Some(luvea_engine::MAIN);
        let mut all = [
            info(1, "b", State::Queued),
            info(2, "a", State::Queued),
            info(3, "elsewhere", State::Queued),
        ];
        (all[0].queue, all[0].position) = (queue, 1);
        (all[1].queue, all[1].position) = (queue, 0);
        let show = |sort| names(&all, visible(&all, Filter::Queue(MAIN), "", sort));
        assert_eq!(show(Sort::default()), ["a", "b"]);
        let by_name = Sort {
            by: SortBy::Name,
            descending: true,
        };
        assert_eq!(show(by_name), ["b", "a"]);
    }

    #[test]
    fn describes_schedules() {
        let mut s = Schedule {
            start: 0,
            stop: None,
            days: [true; 7],
        };
        assert_eq!(schedule_text(&s, true), "Starts at 00:00 every day");
        s.start = 13 * 60 + 5;
        s.days = [true, true, true, true, true, false, false];
        assert_eq!(
            schedule_text(&s, false),
            "Starts at 1:05 PM Monday to Friday"
        );
        s.days = [false, true, false, false, false, false, true];
        s.stop = Some(30);
        assert_eq!(
            schedule_text(&s, true),
            "Starts at 13:05 Tue, Sun, stops at 00:30"
        );
        assert_eq!(clock(12 * 60, false), "12:00 PM");
        assert_eq!(clock(0, false), "12:00 AM");
    }

    #[test]
    fn reads_speeds() {
        const MB: u64 = 1024 * 1024;
        for (text, want) in [
            ("2", Some(2 * MB)),
            (" 1.5 MB/s ", Some(MB * 3 / 2)),
            ("1,5", Some(MB * 3 / 2)),
            ("500kb", Some(500 * 1024)),
            ("1 kb", None),
            ("0", None),
            ("", None),
            ("fast", None),
            ("5 apples", None),
        ] {
            assert_eq!(read_speed(text), want, "{text}");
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
