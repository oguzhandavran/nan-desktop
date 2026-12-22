//! A book of daily readings (one passage a day, headed "January 1st" ...),
//! read from an epub: the day's passage shows under the clock panel of an
//! empty desktop and, for the selected day, in the calendar.
//!
//! The book is `general.daily_book` (a path, `~` allowed), else
//! ~/.local/share/nande/daily.epub. It is read once, off the main thread,
//! with `unzip` (no book text lives in this repository).
//!
//! Books converted from PDF break paragraphs at every printed line and may
//! lose "ll" ligatures ("al  of", "real y"); both are mended here.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub title: String,
    pub quote: String,
    pub source: String,
    pub body: Vec<String>,
}

static BOOK: OnceLock<HashMap<(u32, u32), Entry>> = OnceLock::new();

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The book's file: the setting, else the default place.
pub fn book_path(setting: Option<&str>) -> Option<PathBuf> {
    match setting.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(crate::config::path_arg(p)),
        None => std::env::var_os("HOME").map(|h| Path::new(&h).join(".local/share/nande/daily.epub")),
    }
}

/// Read the book in the background (once).
pub fn start(setting: Option<&str>) {
    let Some(path) = book_path(setting).filter(|p| p.is_file()) else { return };
    std::thread::spawn(move || {
        let html = read_epub(&path);
        let book = parse(&html);
        tracing::info!("daily: {} passages from {}", book.len(), path.display());
        let _ = BOOK.set(book);
    });
}

/// The passage for a day, once the book is read.
pub fn entry(month: u32, day: u32) -> Option<&'static Entry> {
    BOOK.get()?.get(&(month, day))
}

fn unzip(path: &Path, member: &str) -> String {
    // member names come from the book; unzip would read "-d dir" or "-x" as options
    if member.starts_with('-') {
        return String::new();
    }
    std::process::Command::new("unzip")
        .arg("-p")
        .arg(path)
        .arg(member)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The book's pages in reading order (the spine of content.opf).
fn read_epub(path: &Path) -> String {
    read_epub_with(|member| unzip(path, member))
}

/// `read_epub` over any reader of archive members (tests and fuzzing use a
/// map instead of unzip).
pub(crate) fn read_epub_with(unzip: impl Fn(&str) -> String) -> String {
    let container = unzip("META-INF/container.xml");
    let opf_path = attr_after(&container, "full-path=").unwrap_or_else(|| "content.opf".into());
    let opf = unzip(&opf_path);
    let dir = opf_path.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    // id -> href, then the spine's order
    let mut items = HashMap::new();
    for tag in opf.split('<').filter(|t| t.starts_with("item ") || t.starts_with("item\t")) {
        if let (Some(id), Some(href)) = (attr_after(tag, "id="), attr_after(tag, "href=")) {
            items.insert(id, href);
        }
    }
    let mut out = String::new();
    for tag in opf.split('<').filter(|t| t.starts_with("itemref")) {
        if let Some(href) = attr_after(tag, "idref=").and_then(|id| items.get(&id)) {
            out.push_str(&unzip(&format!("{dir}{href}")));
        }
    }
    out
}

/// The quoted value after `key` (key=" or key=').
fn attr_after(s: &str, key: &str) -> Option<String> {
    let i = s.find(key)? + key.len();
    let q = s[i..].chars().next()?;
    let rest = &s[i + q.len_utf8()..];
    Some(rest[..rest.find(q)?].to_string())
}

/// Block elements to lines of text: tags out, entities decoded, spaces
/// collapsed (inline tags join their neighbours).
fn blocks(html: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        cur.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else { break };
        let tag = rest[i + 1..i + j].trim_start_matches('/').to_ascii_lowercase();
        let name: String = tag.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if matches!(name.as_str(), "p" | "br" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "tr" | "body") {
            lines.push(std::mem::take(&mut cur));
        }
        rest = &rest[i + j + 1..];
    }
    cur.push_str(rest);
    lines.push(cur);
    lines.into_iter().map(|l| decode(&l).split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect()
}

fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.find(';').filter(|&e| e < 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
            _ if ent.starts_with('#') => ent[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Lost "ll" ligatures: "al  of" (two spaces, before collapsing), "real y",
/// "compel ed" (a lone suffix after "l ").
fn mend(raw: &str) -> String {
    let s = raw.replace("l  ", "ll ");
    let mut out = String::with_capacity(s.len());
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < c.len() {
        // a letter, "l", " ", then "y" / "ed" / "s" standing alone
        if c[i] == 'l' && i > 0 && c[i - 1].is_alphabetic() && c.get(i + 1) == Some(&' ') {
            let word_end = |k: usize| c.get(k).is_none_or(|ch| !ch.is_alphabetic());
            let tail = if c.get(i + 2) == Some(&'y') && word_end(i + 3) {
                Some(1)
            } else if c.get(i + 2) == Some(&'e') && c.get(i + 3) == Some(&'d') && word_end(i + 4) {
                Some(2)
            } else {
                None
            };
            if let Some(n) = tail {
                out.push_str("ll");
                out.extend(&c[i + 2..i + 2 + n]);
                i += 2 + n;
                continue;
            }
        }
        out.push(c[i]);
        i += 1;
    }
    out
}

/// "December 21st" -> (12, 21)
fn heading(line: &str) -> Option<(u32, u32)> {
    let (m, d) = line.trim().split_once(' ')?;
    let month = MONTHS.iter().position(|x| x.eq_ignore_ascii_case(m))? as u32 + 1;
    let digits: String = d.chars().take_while(|c| c.is_ascii_digit()).collect();
    let suffix = &d[digits.len()..];
    if !matches!(suffix, "" | "st" | "nd" | "rd" | "th") {
        return None;
    }
    let day: u32 = digits.parse().ok()?;
    (1..=31).contains(&day).then_some((month, day))
}

/// Lines broken mid-sentence (no closing punctuation) join the next one.
fn paragraphs(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for l in lines {
        if open {
            let last = out.last_mut().unwrap();
            if last.ends_with('—') || last.ends_with('-') {
                last.push_str(l);
            } else {
                last.push(' ');
                last.push_str(l);
            }
        } else {
            out.push(l.clone());
        }
        let end = out.last().unwrap().trim_end();
        open = !end.ends_with(['.', '?', '!', '”', '"', '’', ')', ':', ';', '…']);
    }
    out
}

pub fn parse(html: &str) -> HashMap<(u32, u32), Entry> {
    let lines: Vec<String> = blocks(&mend(html));
    let mut book = HashMap::new();
    let starts: Vec<(usize, (u32, u32))> = lines.iter().enumerate().filter_map(|(i, l)| heading(l).map(|d| (i, d))).collect();
    for (k, &(i, day)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|s| s.0).unwrap_or(lines.len());
        let Some(title) = lines.get(i + 1).filter(|_| i + 1 < end) else { continue };
        let rest = &lines[(i + 2).min(end)..end];
        // the quote runs to its closing mark; the source starts with a dash
        let src = rest.iter().position(|l| l.starts_with('—') || l.starts_with("— "));
        let (quote, source, body) = match src {
            Some(s) if s <= 12 => (paragraphs(&rest[..s]).join(" "), rest[s].trim_start_matches('—').trim().to_string(), &rest[s + 1..]),
            _ => (String::new(), String::new(), rest),
        };
        let entry = Entry { title: title.trim().to_string(), quote, source, body: paragraphs(body) };
        book.entry(day).or_insert(entry);
    }
    book
}

/// Words to lines of at most `w` characters.
pub fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let need = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if need > w && !line.is_empty() {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_days_quotes_and_mends_text() {
        let html = r#"<html><body>
<p class="c"><a href="x">March 1st: CONTENTS LINE</a></p>
<p class="c"><a id="p1"></a>March 1st </p>
<p class="c"><b>A TITLE HERE </b></p>
<p class="c">&#8220;First half of a quote that</p>
<p class="c">goes on.&#8221; </p>
<p class="c">&#8212;SOMEONE,  <i>A BOOK</i>, 1.2</p>
<p class="c">We real y tried al  of it and were compel ed to</p>
<p class="c">stop. Until you know.</p>
<p class="c">Second paragraph.</p>
<p class="c">March 2nd</p>
<p class="c"><b>NEXT</b></p>
<p class="c">Body only.</p>
</body></html>"#;
        let book = parse(html);
        let e = &book[&(3, 1)];
        assert_eq!(e.title, "A TITLE HERE");
        assert_eq!(e.quote, "“First half of a quote that goes on.”");
        assert_eq!(e.source, "SOMEONE, A BOOK, 1.2");
        assert_eq!(e.body, ["We really tried all of it and were compelled to stop. Until you know.", "Second paragraph."]);
        let n = &book[&(3, 2)];
        assert_eq!((n.title.as_str(), n.quote.as_str()), ("NEXT", ""));
        assert_eq!(n.body, ["Body only."]);
        assert!(heading("December 21st").is_some() && heading("December 21st: X").is_none());
        assert_eq!(wrap("aa bb cc dd", 5), ["aa bb", "cc dd"]);
    }
}

#[cfg(test)]
mod local_book {
    /// cargo test real_book -- --ignored --nocapture (needs the book)
    #[test]
    #[ignore]
    fn real_book() {
        let p = super::book_path(None).unwrap();
        let book = super::parse(&super::read_epub(&p));
        println!("{} days", book.len());
        let missing: Vec<_> = (1..=12u32).flat_map(|m| (1..=31u32).map(move |d| (m, d))).filter(|&(m, d)| chrono::NaiveDate::from_ymd_opt(2024, m, d).is_some() && !book.contains_key(&(m, d))).collect();
        println!("missing {missing:?}");
        let no_quote = book.values().filter(|e| e.quote.is_empty()).count();
        println!("no quote: {no_quote}");
        let e = &book[&(12, 22)];
        println!("{}\n{}\n— {}\n{}", e.title, e.quote, e.source, e.body.join("\n\n"));
    }
}
