//! tree-sitter highlighting for the editor, for Rust and Python: the whole
//! file parsed, the grammar's own highlights query run over it, and each
//! capture mapped onto the editor's few colors (syntax::Kind). Other
//! languages keep syntax.rs's line scanner. Results are kept per file and
//! text, so a frame that changes nothing parses nothing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

use crate::syntax::Kind;

/// Files bigger than this keep the line scanner.
const MAX_BYTES: usize = 1024 * 1024;

pub type Lines = Rc<Vec<Vec<Kind>>>;

struct Grammar {
    lang: Language,
    query: Query,
}

fn grammar(ext: &str) -> Option<&'static Grammar> {
    thread_local! {
        static G: RefCell<HashMap<&'static str, Option<&'static Grammar>>> = RefCell::new(HashMap::new());
    }
    let key: &'static str = match ext {
        "rs" => "rs",
        "py" | "pyw" => "py",
        _ => return None,
    };
    G.with(|g| {
        *g.borrow_mut().entry(key).or_insert_with(|| {
            let (lang, src): (Language, &str) = match key {
                "rs" => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY),
                _ => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY),
            };
            match Query::new(&lang, src) {
                // made once per language and kept for the session
                Ok(query) => Some(&*Box::leak(Box::new(Grammar { lang, query }))),
                Err(e) => {
                    tracing::warn!("tree-sitter query for .{key}: {e}");
                    None
                }
            }
        })
    })
}

/// The editor color for a capture name like "keyword.function" or "string".
pub fn kind_of(capture: &str) -> Kind {
    let head = capture.split('.').next().unwrap_or(capture);
    match head {
        "keyword" | "include" | "repeat" | "conditional" => Kind::Keyword,
        "string" | "escape" | "character" => Kind::Str,
        "comment" => Kind::Comment,
        "number" | "float" | "boolean" => Kind::Number,
        "constant" if capture.contains("builtin") || capture.contains("numeric") => Kind::Number,
        "type" | "constructor" | "constant" | "attribute" | "label" => Kind::Type,
        _ => Kind::Plain,
    }
}

/// Kinds for every char of every line, or None when tree-sitter does not
/// do this file's language.
pub fn highlight(ext: &str, lines: &[String]) -> Option<Vec<Vec<Kind>>> {
    let g = grammar(ext)?;
    let text = lines.join("\n");
    if text.len() > MAX_BYTES {
        return None;
    }
    let mut parser = Parser::new();
    parser.set_language(&g.lang).ok()?;
    let tree = parser.parse(&text, None)?;
    // byte offset of each line's start, and per line its chars' byte offsets
    let mut out: Vec<Vec<Kind>> = lines.iter().map(|l| vec![Kind::Plain; l.chars().count()]).collect();
    let starts: Vec<usize> = lines.iter().scan(0usize, |at, l| {
        let s = *at;
        *at += l.len() + 1;
        Some(s)
    }).collect();
    let char_index: Vec<Vec<usize>> = lines.iter().map(|l| l.char_indices().map(|(b, _)| b).collect()).collect();
    let names = g.query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut caps = cursor.captures(&g.query, tree.root_node(), text.as_bytes());
    while let Some((m, i)) = caps.next() {
        let c = m.captures[*i];
        let kind = kind_of(names[c.index as usize]);
        if kind == Kind::Plain {
            continue;
        }
        let (start, end) = (c.node.start_byte(), c.node.end_byte());
        let first = starts.partition_point(|&s| s <= start).saturating_sub(1);
        for ln in first..lines.len() {
            let ls = starts[ln];
            if ls >= end {
                break;
            }
            for (ci, &b) in char_index[ln].iter().enumerate() {
                let at = ls + b;
                // the first capture of a char wins: the query lists the specific ones first
                if at >= start && at < end && out[ln][ci] == Kind::Plain {
                    out[ln][ci] = kind;
                }
            }
        }
    }
    Some(out)
}

thread_local! {
    static CACHE: RefCell<HashMap<PathBuf, (u64, Lines)>> = RefCell::new(HashMap::new());
}

/// `highlight`, kept per file until its text changes.
pub fn cached(path: &Path, lines: &[String]) -> Option<Lines> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    grammar(&ext)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    lines.hash(&mut h);
    let hash = h.finish();
    if let Some(hit) = CACHE.with(|c| c.borrow().get(path).filter(|(k, _)| *k == hash).map(|(_, l)| l.clone())) {
        return Some(hit);
    }
    let kinds = Rc::new(highlight(&ext, lines)?);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 16 {
            c.clear();
        }
        c.insert(path.to_path_buf(), (hash, kinds.clone()));
    });
    Some(kinds)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_string).collect()
    }

    #[test]
    fn rust_highlights() {
        let l = lines("// note\nfn main() {\n    let s: String = \"hi ğ\"; let n = 42;\n}");
        let k = highlight("rs", &l).unwrap();
        assert!(k[0].iter().all(|x| *x == Kind::Comment), "{:?}", k[0]);
        assert_eq!(k[1][0], Kind::Keyword, "fn");
        let row = &k[2];
        assert_eq!(row[4], Kind::Keyword, "let");
        assert_eq!(row[11], Kind::Type, "String");
        let q = l[2].chars().position(|c| c == '"').unwrap();
        assert_eq!(row[q + 1], Kind::Str);
        let n = l[2].chars().position(|c| c == '4').unwrap();
        assert_eq!(row[n], Kind::Number);
        assert_eq!(row.len(), l[2].chars().count(), "one kind per char, multi-byte letters too");
    }

    #[test]
    fn python_highlights() {
        let l = lines("def f(x):\n    return \"s\"  # c");
        let k = highlight("py", &l).unwrap();
        assert_eq!(k[0][0], Kind::Keyword);
        assert_eq!(k[1][4], Kind::Keyword, "return");
        assert_eq!(*k[1].last().unwrap(), Kind::Comment);
    }

    #[test]
    fn other_languages_are_left_alone() {
        assert!(highlight("toml", &lines("a = 1")).is_none());
        assert!(cached(Path::new("/x/a.md"), &lines("# h")).is_none());
        let p = Path::new("/x/a.rs");
        let l = lines("fn a() {}");
        let a = cached(p, &l).unwrap();
        let b = cached(p, &l).unwrap();
        assert!(Rc::ptr_eq(&a, &b), "the same text is not parsed again");
    }
}
