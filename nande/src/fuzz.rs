//! Fuzz entry points for every parser that reads data NaNDE did not write
//! itself: config.toml, .desktop files, text/uri-list drops, the daily
//! epub, kanban.md, notes.txt, reminders.txt, durations and `nande msg`
//! lines. Each takes arbitrary bytes and must never panic.
//!
//! Two drivers share them:
//! - `cargo test` runs [`tests`]: seeded random bytes plus mutations of a
//!   small corpus (fixed seed, so a failure repeats; NANDE_FUZZ_ITERS
//!   raises the count).
//! - `fuzz/` (cargo-fuzz, nightly) builds this crate's module tree as a
//!   library and calls the same functions from libFuzzer.

#![allow(dead_code)]

fn text(data: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(data)
}

/// config.toml: TOML, renamed-key migration, then the same checks
/// `nande check` runs.
pub fn config_toml(data: &[u8]) {
    let Ok((table, _notes)) = crate::config::migrate(&text(data)) else {
        return;
    };
    use serde::Deserialize;
    if let Ok(file) = crate::config::File::deserialize(toml::Value::Table(table)) {
        let _ = crate::config::Config::build(&file, true);
    }
}

/// A `nande msg` line or a [[bind]] action.
pub fn ipc_action(data: &[u8]) {
    let _ = crate::config::parse_action(&text(data));
}

/// A .desktop file as the launcher, the autostart list and the "open
/// with" menu read it.
pub fn desktop_entry(data: &[u8]) {
    let t = text(data);
    if let Some(app) = crate::launcher::parse_entry(&t, "fuzz".into(), "tr") {
        let _ = crate::launcher::exec_with_file(&app.exec, "/tmp/a b'c.txt");
    }
    let keys = crate::autostart::keys_text(&t);
    let _ = crate::autostart::command(&keys, "NaNDE");
    if let Some(exec) = keys.get("Exec") {
        let _ = crate::launcher::strip_field_codes(exec);
        let _ = crate::launcher::exec_with_file(exec, "/home/x/y z.png");
    }
}

/// A drop's text/uri-list, and the round trip back to one.
pub fn uri_list(data: &[u8]) {
    let paths = crate::dnd::parse_uri_list(&text(data));
    let again = crate::dnd::parse_uri_list(&crate::dnd::uri_list(&paths));
    assert_eq!(paths, again, "uri-list round trip");
}

/// The daily book: the input is split into archive members (container.xml,
/// the opf, pages) as an epub would hold them, then parsed and wrapped.
pub fn daily_epub(data: &[u8]) {
    let t = text(data);
    let mut parts = t.split('\u{1}');
    let container = parts.next().unwrap_or("").to_string();
    let opf = parts.next().unwrap_or("").to_string();
    let pages: Vec<String> = parts.map(String::from).collect();
    let html = crate::daily::read_epub_with(|member| {
        if member == "META-INF/container.xml" {
            container.clone()
        } else if member.ends_with(".opf") || member == "content.opf" {
            opf.clone()
        } else {
            // pages by a stable pick from the name
            let i = member.bytes().map(usize::from).sum::<usize>();
            pages
                .get(i % pages.len().max(1))
                .cloned()
                .unwrap_or_default()
        }
    });
    let book = crate::daily::parse(&html);
    // the raw text as one page too (the parser sees any html)
    let book2 = crate::daily::parse(&t);
    for e in book.values().chain(book2.values()) {
        for w in [0, 1, 7, 40] {
            for t in e.body.iter().chain([&e.title, &e.quote, &e.source]) {
                let _ = crate::daily::wrap(t, w);
            }
        }
    }
    for w in [0, 1, 3, 20] {
        let _ = crate::daily::wrap(&t, w);
    }
}

/// kanban.md, and its write-out read back to the same board.
pub fn kanban(data: &[u8]) {
    let cols = crate::kanban::parse(&text(data));
    let again = crate::kanban::parse(&crate::kanban::write(&cols));
    assert_eq!(cols.len(), again.len(), "kanban columns survive a write");
}

/// notes.txt (sticky notes).
pub fn notes(data: &[u8]) {
    let list = crate::notes::parse(&text(data));
    let _ = crate::notes::parse(&crate::notes::write(&list));
}

/// reminders.txt lines, alarm lines and typed reminders, plus the
/// schedule maths on whatever parsed.
pub fn reminders(data: &[u8]) {
    let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 23)
        .unwrap()
        .and_hms_opt(12, 0, 0)
        .unwrap();
    for line in text(data).lines() {
        let _ = crate::reminders::mark(line);
        if let Some(r) = crate::reminders::parse(line, now) {
            let _ = r.line();
            if let Some(at) = r.next(now) {
                let _ = r.next(at);
            }
            let _ = r.on(now.date());
        }
        let _ = crate::clocks::parse_duration(line);
    }
}

/// Every target by name, for the cargo-fuzz driver and the test loop.
pub const TARGETS: &[(&str, fn(&[u8]))] = &[
    ("config_toml", config_toml),
    ("ipc_action", ipc_action),
    ("desktop_entry", desktop_entry),
    ("uri_list", uri_list),
    ("daily_epub", daily_epub),
    ("kanban", kanban),
    ("notes", notes),
    ("reminders", reminders),
];

/// Seeds: realistic inputs the mutator starts from.
pub fn corpus(name: &str) -> Vec<&'static [u8]> {
    let c: &[&str] = match name {
        "config_toml" => &[
            crate::config::DEFAULT,
            "[general]\nmod = \"alt\"\ngaps = 2\n[[bind]]\nkey = \"mod+shift+q\"\naction = \"workspace 3\"\n",
            "[night_light]\ntemperature = 4000\nfrom = \"20:00\"\n[[output]]\nname = \"eDP-1\"\nmode = \"1920x1080@60\"\ntransform = \"90\"\n",
            "[[rule]]\napp_id = \"firefox\"\nworkspace = 2\n",
        ],
        "ipc_action" => &["workspace 3", "move_to 9", "exec kitty -e htop", "press Escape ctrl", "files ~/x", "ratio 0.6"],
        "desktop_entry" => &[
            "[Desktop Entry]\nType=Application\nName=Foo\nName[tr]=Fu\nExec=foo %U --x=%% %f\nTerminal=false\nMimeType=image/png;text/plain;\nOnlyShowIn=NaNDE;GNOME;\n",
            "[Desktop Entry]\nType=Application\nName=X\nExec=\"/opt/my app/x\" %F\nTryExec=x\nHidden=false\nX-GNOME-Autostart-enabled=true\n[Desktop Action new]\nExec=y\n",
        ],
        "uri_list" => &["file:///home/u/a%20b.txt\r\nfile:///tmp/%C3%A7\r\n# comment\r\nfile://host/etc/x\r\nhttps://x.org/\r\n"],
        "daily_epub" => &[
            "<container><rootfile full-path=\"OEBPS/content.opf\"/></container>\u{1}<package><manifest><item id=\"a\" href=\"p1.xhtml\"/><item id='b' href='p2.xhtml'/></manifest><spine><itemref idref=\"a\"/><itemref idref='b'/></spine></package>\u{1}<html><body><h2>1 Ocak</h2><p>&ldquo;Bir s&ouml;z.&rdquo; &#8212; Biri</p><p>A&amp;B &#x41; &unknown;</p></body></html>\u{1}<h1>January 2</h1><div>text<br/>more</div>",
        ],
        "kanban" => &["## To do\n- a\n- [ ] b\n## Doing\n* [x] c\n## Done\n", "- orphan card\n##\n- \n"],
        "notes" => &["@note 4 4 28 8 yellow\nfirst line\nsecond\n@note -5 99999 0 0 nosuch\n@note\n"],
        "reminders" => &[
            "daily 09:00 standup !15m\nweekly mon 10:30 review\n2026-12-24 18:00 dinner !1h\ntomorrow 07:00 run\n15m tea\n23:59 late\nalarm: daily 07:00 wake\n25m\n1h30m\n10:00\n90\n",
        ],
        _ => &[],
    };
    c.iter().map(|s| s.as_bytes()).collect()
}

/// The shared test driver: random bytes and mutated seeds, fixed seed.
#[cfg(test)]
pub mod driver {
    pub struct Rng(pub u64);
    impl Rng {
        pub fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545F4914F6CDD1D)
        }
        pub fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// Bytes that break naive parsers: delimiters, escapes, big numbers.
    const TOKENS: &[&[u8]] = &[
        b"\n",
        b"\r\n",
        b"=",
        b"[",
        b"]",
        b"\"",
        b"'",
        b"%",
        b"%%",
        b"%2",
        b"%G",
        b"<",
        b">",
        b"&",
        b";",
        b"#",
        b"\x1b",
        b"\0",
        b" !",
        b":",
        b"-",
        b"9999999999999999999999",
        b"-2147483649",
        b"4294967296",
        b"0",
        b"\xc3",
        b"\xff",
        "ğüşİ🙂".as_bytes(),
        b"## ",
        b"- ",
        b"@note ",
        b"file://",
        b"[Desktop Entry]\n",
        b"&#",
        b"&#x",
        b"<p>",
        b"<h1>",
        b"full-path=",
    ];

    pub fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
        let mut v = seed.to_vec();
        for _ in 0..1 + rng.below(8) {
            let at = rng.below(v.len() + 1);
            match rng.below(5) {
                0 if !v.is_empty() => {
                    let i = rng.below(v.len());
                    v[i] = rng.next() as u8;
                }
                1 => {
                    let t = TOKENS[rng.below(TOKENS.len())];
                    v.splice(at..at, t.iter().copied());
                }
                2 if !v.is_empty() => {
                    let end = (at + rng.below(32)).min(v.len());
                    v.drain(at..end);
                }
                3 if !v.is_empty() => {
                    // copy a slice of itself somewhere else
                    let s = rng.below(v.len());
                    let e = (s + rng.below(64)).min(v.len());
                    let chunk = v[s..e].to_vec();
                    let at = rng.below(v.len() + 1);
                    v.splice(at..at, chunk);
                }
                _ => v.truncate(at),
            }
        }
        v
    }

    /// Run `f` over `iters` inputs; on a panic, print the input to replay.
    pub fn run(name: &str, seeds: &[&[u8]], f: fn(&[u8]), iters: usize) {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15
            ^ name
                .bytes()
                .fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)));
        for _ in 0..iters {
            let input = if seeds.is_empty() || rng.below(4) == 0 {
                (0..rng.below(256)).map(|_| rng.next() as u8).collect()
            } else {
                let seed = seeds[rng.below(seeds.len())];
                mutate(&mut rng, seed)
            };
            if std::panic::catch_unwind(|| f(&input)).is_err() {
                panic!(
                    "fuzz target {name} panicked on input {:?}",
                    String::from_utf8_lossy(&input)
                );
            }
        }
    }

    pub fn iters(default: usize) -> usize {
        std::env::var("NANDE_FUZZ_ITERS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_pass() {
        for (name, f) in TARGETS {
            for seed in corpus(name) {
                f(seed);
            }
        }
    }

    /// Inputs that once panicked.
    #[test]
    fn regressions() {
        // minutes past i64 / chrono's range (reminders.rs duration, clocks.rs parse_duration)
        super::reminders(b"142949672965m tea\n9223372036854775807m x\n99999999999d y\n");
        super::reminders(b"99999999999999999999:1\n18446744073709551615h\n");
    }

    macro_rules! fuzz_test {
        ($($name:ident),*) => {$(
            #[test]
            fn $name() {
                driver::run(stringify!($name), &corpus(stringify!($name)), super::$name, driver::iters(3000));
            }
        )*};
    }
    fuzz_test!(
        config_toml,
        ipc_action,
        desktop_entry,
        uri_list,
        daily_epub,
        kanban,
        notes,
        reminders
    );

    #[test]
    fn every_target_is_tested() {
        assert_eq!(TARGETS.len(), 8, "a new target needs its fuzz_test! line");
    }
}
