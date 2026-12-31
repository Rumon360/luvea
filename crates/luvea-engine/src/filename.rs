//! Picks safe Windows file names from untrusted sources.

use url::Url;

const MAX_UNITS: usize = 200;
/// Longer "extensions" are just names with a dot in them.
const MAX_EXTENSION: usize = 20;

/// Server's name first, then the browser's suggestion, then the link itself.
pub fn choose_name(disposition: Option<&str>, suggested: Option<&str>, url: &Url) -> String {
    let from_url = || {
        let last = url.path_segments()?.next_back()?;
        Some(percent_decode(last))
    };
    disposition
        .and_then(from_disposition)
        .or_else(|| suggested.map(str::to_owned))
        .filter(|n| clean(n) != FALLBACK)
        .or_else(from_url)
        .map_or_else(|| FALLBACK.to_owned(), |n| clean(&n))
}

const FALLBACK: &str = "download";

/// Makes a name safe to create on Windows. Never returns a path.
pub fn clean(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let replaced: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_invisible_direction(*c))
        .map(|c| if r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let trimmed = replaced.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return FALLBACK.to_owned();
    }
    let base = trimmed.split('.').next().unwrap_or_default().trim_end();
    let safe = if is_reserved(base) {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };
    shorten(&safe)
}

/// `report.pdf` becomes `report (1).pdf`.
pub fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = split_extension(name);
    format!("{stem} ({n}){ext}")
}

/// Characters that flip text direction can disguise `exe` as another type.
fn is_invisible_direction(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn is_reserved(base: &str) -> bool {
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let digit = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"));
    digit.is_some_and(|d| {
        let mut c = d.chars();
        matches!(
            (c.next(), c.next()),
            (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
        )
    })
}

fn split_extension(name: &str) -> (&str, &str) {
    let Some(dot) = name.rfind('.').filter(|d| *d > 0) else {
        return (name, "");
    };
    let (stem, ext) = name.split_at(dot);
    if ext.len() > MAX_EXTENSION {
        return (name, "");
    }
    match stem.strip_suffix(".tar") {
        Some(inner) if !inner.is_empty() => name.split_at(inner.len()),
        _ => (stem, ext),
    }
}

fn shorten(name: &str) -> String {
    let units = |s: &str| s.encode_utf16().count();
    if units(name) <= MAX_UNITS {
        return name.to_owned();
    }
    let (stem, ext) = split_extension(name);
    let mut room = MAX_UNITS - units(ext);
    let kept: String = stem
        .chars()
        .take_while(|c| {
            let fits = room >= c.len_utf16();
            room = room.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    format!("{}{ext}", kept.trim_end_matches(['.', ' ']))
}

fn from_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    for (key, value) in parameters(header) {
        match key.as_str() {
            "filename*" => {
                let mut parts = value.splitn(3, '\'');
                let (charset, _, text) = (parts.next()?, parts.next(), parts.next());
                if let Some(text) = text {
                    return Some(if charset.eq_ignore_ascii_case("iso-8859-1") {
                        percent_bytes(text).iter().map(|b| *b as char).collect()
                    } else {
                        percent_decode(text)
                    });
                }
            }
            "filename" => plain = Some(value),
            _ => {}
        }
    }
    // Many servers percent-encode the plain form although they shouldn't.
    plain.map(|p| {
        if p.contains('%') {
            percent_decode(&p)
        } else {
            p
        }
    })
}

/// Splits `a; b=c; d="e;f"` while respecting quotes and escapes.
fn parameters(header: &str) -> Vec<(String, String)> {
    let mut parts = vec![String::new()];
    let (mut quoted, mut escaped) = (false, false);
    for c in header.chars() {
        let current = parts.last_mut().expect("never empty");
        match c {
            _ if escaped => {
                current.push(c);
                escaped = false;
            }
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => parts.push(String::new()),
            _ => current.push(c),
        }
    }
    parts
        .iter()
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect()
}

fn percent_bytes(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .filter(|h| h.iter().all(u8::is_ascii_hexdigit))
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

pub fn percent_decode(text: &str) -> String {
    String::from_utf8_lossy(&percent_bytes(text)).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(disposition: Option<&str>, suggested: Option<&str>, url: &str) -> String {
        choose_name(disposition, suggested, &Url::parse(url).unwrap())
    }

    #[test]
    fn follows_the_source_order() {
        let url = "https://x.test/files/my%20file.zip?token=1";
        assert_eq!(
            pick(
                Some("attachment; filename=\"naive.txt\"; filename*=UTF-8''na%C3%AFve.txt"),
                Some("b.txt"),
                url
            ),
            "naïve.txt"
        );
        assert_eq!(pick(Some("attachment"), Some("b.txt"), url), "b.txt");
        assert_eq!(pick(None, None, url), "my file.zip");
        assert_eq!(pick(None, None, "https://x.test/"), "download");
    }

    #[test]
    fn reads_quotes_and_escapes() {
        assert_eq!(
            pick(
                Some(r#"attachment; filename="a;b \"c\".txt""#),
                None,
                "https://x.test/"
            ),
            "a;b _c_.txt"
        );
    }

    #[test]
    fn never_yields_a_path_or_device() {
        assert_eq!(clean(r"..\..\evil.exe"), "evil.exe");
        assert_eq!(clean("../../evil.exe"), "evil.exe");
        assert_eq!(clean(".."), "download");
        assert_eq!(clean("CON.txt"), "_CON.txt");
        assert_eq!(clean("com1"), "_com1");
        assert_eq!(clean("COM1 .txt"), "_COM1 .txt");
        assert_eq!(clean("common.txt"), "common.txt");
        assert_eq!(clean("a.txt:stream"), "a.txt_stream");
        assert_eq!(clean("name. . ."), "name");
        assert_eq!(clean("a\u{202E}fdp.exe"), "afdp.exe");
        assert_eq!(clean("a\nb\0.txt"), "ab.txt");
    }

    #[test]
    fn long_names_keep_their_extension() {
        let name = clean(&format!("{}.tar.gz", "é".repeat(400)));
        assert_eq!(name.encode_utf16().count(), 200);
        assert!(name.ends_with(".tar.gz"));
        assert!(clean(&"😀".repeat(300)).encode_utf16().count() <= 200);
    }

    #[test]
    fn numbers_go_before_the_extension() {
        assert_eq!(numbered("a.tar.gz", 1), "a (1).tar.gz");
        assert_eq!(numbered("report.pdf", 2), "report (2).pdf");
        assert_eq!(numbered(".gitignore", 1), ".gitignore (1)");
        assert_eq!(numbered("README", 1), "README (1)");
    }
}
