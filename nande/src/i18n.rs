//! Interface language. The English text is the key, as in gettext: code
//! says `t("restart nande")` and gets the Turkish line when the language is
//! Turkish. Missing lines stay English. Templates use `{}` in order:
//! `tf("{} crashed and was closed", &[name])`.
//!
//! Built-in: `data/i18n/{tr,de,es,fr}.toml` (see docs/TRANSLATING.md). A user file `~/.config/nande/lang/<code>.toml`
//! adds or overrides lines (a new language needs only that file).

use std::collections::HashMap;
use std::sync::RwLock;

static TABLE: RwLock<Option<HashMap<String, &'static str>>> = RwLock::new(None);
static CODE: RwLock<String> = RwLock::new(String::new());

const BUILTIN: &[(&str, &str)] = &[
    ("tr", include_str!("../data/i18n/tr.toml")),
    ("de", include_str!("../data/i18n/de.toml")),
    ("es", include_str!("../data/i18n/es.toml")),
    ("fr", include_str!("../data/i18n/fr.toml")),
];

/// "tr" from tr_TR.UTF-8, from the configured language or the locale.
pub fn detect(configured: Option<&str>) -> String {
    let raw = configured
        .filter(|c| !c.is_empty() && *c != "auto")
        .map(str::to_string)
        .or_else(|| ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())))
        .unwrap_or_default();
    let code: String = raw.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
    if code.is_empty() || code == "c" || code == "posix" {
        "en".into()
    } else {
        code
    }
}

fn parse(text: &str, into: &mut HashMap<String, &'static str>) {
    let Ok(table) = text.parse::<toml::Table>() else {
        tracing::warn!("i18n: a language file does not parse");
        return;
    };
    for (k, v) in table {
        if let Some(s) = v.as_str() {
            // a handful of short lines, loaded once per language change
            into.insert(k, Box::leak(s.to_string().into_boxed_str()));
        }
    }
}

/// Switch the language ("en" turns translation off).
pub fn set(code: &str) {
    if *CODE.read().unwrap() == code && TABLE.read().unwrap().is_some() {
        return;
    }
    let mut map = HashMap::new();
    if code != "en" {
        if let Some((_, text)) = BUILTIN.iter().find(|(c, _)| *c == code) {
            parse(text, &mut map);
        }
        let user = crate::config::path().with_file_name("lang").join(format!("{code}.toml"));
        if let Ok(text) = std::fs::read_to_string(user) {
            parse(&text, &mut map);
        }
    }
    *TABLE.write().unwrap() = Some(map);
    *CODE.write().unwrap() = code.to_string();
}

/// The interface language's code ("tr", "en").
pub fn code() -> String {
    CODE.read().map(|c| c.clone()).unwrap_or_default()
}

/// The line in the interface language.
pub fn t(en: &str) -> &str {
    TABLE.read().ok().and_then(|t| t.as_ref().and_then(|m| m.get(en).copied())).unwrap_or(en)
}

/// A template with `{}` filled in order.
pub fn tf(en: &str, args: &[&str]) -> String {
    let mut out = String::new();
    let mut parts = t(en).split("{}");
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for (i, p) in parts.enumerate() {
        out.push_str(args.get(i).copied().unwrap_or(""));
        out.push_str(p);
    }
    out
}

/// Day and month names in a chrono-formatted date: format in English
/// ("%a %d %b"), then pass the result through here.
pub fn date(formatted: &str) -> String {
    let mut out = String::with_capacity(formatted.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if !word.is_empty() {
            out.push_str(t(word));
            word.clear();
        }
    };
    for c in formatted.chars() {
        if c.is_ascii_alphabetic() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[cfg(test)]
pub fn builtin(code: &str) -> HashMap<String, &'static str> {
    let mut m = HashMap::new();
    if let Some((_, text)) = BUILTIN.iter().find(|(c, _)| *c == code) {
        parse(text, &mut m);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_from_locale_names() {
        assert_eq!(detect(Some("tr_TR.UTF-8")), "tr");
        assert_eq!(detect(Some("en_US.UTF-8")), "en");
        assert_eq!(detect(Some("C")), "en");
        assert_eq!(detect(Some("de")), "de");
    }

    #[test]
    fn turkish_file_parses_and_templates_keep_their_slots() {
        let m = builtin("tr");
        assert!(m.len() > 50, "tr.toml has {} lines", m.len());
        for (en, tr) in &m {
            assert_eq!(en.matches("{}").count(), tr.matches("{}").count(), "slots differ: {en:?} -> {tr:?}");
        }
    }

    #[test]
    fn builtin_files_parse_without_duplicate_keys() {
        // the toml crate refuses a table with a key twice, so parsing is the check
        assert!("\"a\" = \"1\"\n\"a\" = \"2\"\n".parse::<toml::Table>().is_err());
        for (code, text) in BUILTIN {
            let table = text.parse::<toml::Table>().unwrap_or_else(|e| panic!("{code}.toml: {e}"));
            assert!(table.len() > 50, "{code}.toml has {} lines", table.len());
            for (k, v) in &table {
                assert!(v.is_str(), "{code}.toml: {k:?} is not a string");
            }
        }
    }

    #[test]
    fn builtin_values_keep_every_slot() {
        for (code, _) in BUILTIN {
            for (en, line) in &builtin(code) {
                assert_eq!(en.matches("{}").count(), line.matches("{}").count(), "{code}.toml slots differ: {en:?} -> {line:?}");
            }
        }
    }

    #[test]
    fn builtin_files_have_the_same_keys_as_turkish() {
        let tr = builtin("tr");
        for (code, _) in BUILTIN.iter().filter(|(c, _)| *c != "tr") {
            let other = builtin(code);
            let missing: Vec<_> = tr.keys().filter(|k| !other.contains_key(*k)).collect();
            let extra: Vec<_> = other.keys().filter(|k| !tr.contains_key(*k)).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{code}.toml: missing {missing:?}, extra {extra:?} (tools/i18n-check.py lists them)");
        }
    }

    #[test]
    fn date_words_only() {
        // English: unchanged
        assert_eq!(date("Sun 20 Dec  10:27"), "Sun 20 Dec  10:27");
    }

    #[test]
    fn template_fills_in_order() {
        // English (no table): the key itself
        assert_eq!(tf("{} of {}", &["1", "2"]), "1 of 2");
    }
}
