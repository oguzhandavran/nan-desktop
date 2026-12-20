//! Syntax colours for the editor: a small line-based highlighter for
//! Rust, Python, shell, TOML, Markdown and JSON. No parser: keywords,
//! strings, comments, numbers and types are enough to read code.

use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Rust,
    Python,
    Shell,
    Toml,
    Markdown,
    Json,
    C,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Plain,
    Keyword,
    Str,
    Comment,
    Number,
    /// types, constants, headings, keys
    Type,
}

/// What carries over from one line to the next.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Carry {
    #[default]
    None,
    /// inside /* … */
    Block,
    /// inside a Python """ or ''' string
    Triple(char),
    /// inside a Markdown ``` fence
    Fence,
}

pub fn detect(path: &Path, first: &str) -> Option<Lang> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    Some(match ext.as_str() {
        "rs" => Lang::Rust,
        "py" | "pyw" => Lang::Python,
        "sh" | "bash" | "zsh" => Lang::Shell,
        "toml" | "ini" | "conf" | "desktop" => Lang::Toml,
        "md" | "markdown" => Lang::Markdown,
        "json" => Lang::Json,
        "c" | "h" | "cpp" | "hpp" | "cc" | "js" | "ts" | "java" | "go" => Lang::C,
        _ if matches!(name, ".bashrc" | ".profile" | ".zshrc" | "PKGBUILD" | ".bash_profile") => Lang::Shell,
        _ if first.starts_with("#!") && first.contains("python") => Lang::Python,
        _ if first.starts_with("#!") && (first.contains("sh")) => Lang::Shell,
        _ => return None,
    })
}

const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static",
    "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
];
const PYTHON: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
    "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or",
    "pass", "raise", "return", "True", "try", "while", "with", "yield", "self",
];
const SHELL: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "in", "function",
    "return", "local", "export", "readonly", "exit", "set", "unset", "source", "echo", "cd",
];
const C: &[&str] = &[
    "break", "case", "char", "class", "const", "continue", "default", "do", "double", "else", "enum", "export",
    "extern", "false", "float", "for", "func", "function", "go", "if", "import", "int", "let", "long", "new", "null",
    "nil", "package", "private", "public", "return", "static", "struct", "switch", "this", "true", "typedef", "var",
    "void", "while", "include", "define",
];
const JSON: &[&str] = &["true", "false", "null"];

fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Rust => RUST,
        Lang::Python => PYTHON,
        Lang::Shell => SHELL,
        Lang::C => C,
        Lang::Json | Lang::Toml => JSON,
        Lang::Markdown => &[],
    }
}

/// The state at the start of line `upto`, scanning from the top.
pub fn carry_at(lang: Lang, lines: &[String], upto: usize) -> Carry {
    let mut c = Carry::None;
    for l in lines.iter().take(upto) {
        // cheap skip: most lines change nothing
        let interesting = match lang {
            Lang::Rust | Lang::C => c == Carry::Block || l.contains("/*"),
            Lang::Python => c != Carry::None || l.contains("\"\"\"") || l.contains("'''"),
            Lang::Markdown => l.trim_start().starts_with("```"),
            _ => false,
        };
        if interesting {
            c = line(lang, l, c).1;
        }
    }
    c
}

/// Colours for each char of `text`, and the state for the next line.
pub fn line(lang: Lang, text: &str, carry: Carry) -> (Vec<Kind>, Carry) {
    let ch: Vec<char> = text.chars().collect();
    let n = ch.len();
    let mut out = vec![Kind::Plain; n];
    let mut carry = carry;

    if lang == Lang::Markdown {
        let t = text.trim_start();
        if t.starts_with("```") {
            out.fill(Kind::Comment);
            return (out, if carry == Carry::Fence { Carry::None } else { Carry::Fence });
        }
        if carry == Carry::Fence {
            out.fill(Kind::Str);
            return (out, carry);
        }
        if t.starts_with('#') {
            out.fill(Kind::Type);
        } else if t.starts_with('>') {
            out.fill(Kind::Comment);
        } else {
            // `code` spans
            let mut i = 0;
            while i < n {
                if ch[i] == '`' {
                    let end = (i + 1..n).find(|&j| ch[j] == '`').unwrap_or(n - 1);
                    out[i..=end].fill(Kind::Str);
                    i = end + 1;
                } else {
                    i += 1;
                }
            }
            if t.starts_with("- ") || t.starts_with("* ") {
                let lead = n - t.chars().count();
                out[lead] = Kind::Keyword;
            }
        }
        return (out, carry);
    }

    let kws = keywords(lang);
    let hash_comment = matches!(lang, Lang::Python | Lang::Shell | Lang::Toml);
    let slash_comment = matches!(lang, Lang::Rust | Lang::C);
    let mut i = 0;

    // a TOML [section] or key =
    if lang == Lang::Toml {
        let t = text.trim_start();
        let lead = n - t.chars().count();
        if t.starts_with('[') {
            let end = (lead..n).find(|&j| ch[j] == ']').unwrap_or(n - 1);
            out[lead..=end].fill(Kind::Type);
            i = end + 1;
        } else if let Some(eq) = (lead..n).find(|&j| ch[j] == '=') {
            if !t.starts_with('#') {
                out[lead..eq].fill(Kind::Type);
                i = eq;
            }
        }
    }

    while i < n {
        match carry {
            Carry::Block => {
                let end = (i..n.saturating_sub(1)).find(|&j| ch[j] == '*' && ch[j + 1] == '/');
                let stop = end.map(|e| e + 2).unwrap_or(n);
                out[i..stop].fill(Kind::Comment);
                i = stop;
                if end.is_some() {
                    carry = Carry::None;
                }
                continue;
            }
            Carry::Triple(q) => {
                let end = (i..n.saturating_sub(2)).find(|&j| ch[j] == q && ch[j + 1] == q && ch[j + 2] == q);
                let stop = end.map(|e| e + 3).unwrap_or(n);
                out[i..stop].fill(Kind::Str);
                i = stop;
                if end.is_some() {
                    carry = Carry::None;
                }
                continue;
            }
            _ => {}
        }
        let c = ch[i];
        let next = ch.get(i + 1).copied();
        if (hash_comment && c == '#') || (slash_comment && c == '/' && next == Some('/')) {
            out[i..].fill(Kind::Comment);
            break;
        }
        if slash_comment && c == '/' && next == Some('*') {
            out[i] = Kind::Comment;
            out[i + 1] = Kind::Comment;
            i += 2;
            carry = Carry::Block;
            continue;
        }
        if lang == Lang::Python && (c == '"' || c == '\'') && next == Some(c) && ch.get(i + 2) == Some(&c) {
            out[i..i + 3].fill(Kind::Str);
            i += 3;
            carry = Carry::Triple(c);
            continue;
        }
        // Rust lifetimes and char literals share the quote
        let quote = c == '"' || (c == '\'' && lang != Lang::Rust) || (c == '\'' && lang == Lang::Rust && ch.get(i + 2) == Some(&'\''));
        if quote || (c == '\'' && lang == Lang::Rust && next == Some('\\')) {
            let mut j = i + 1;
            while j < n && ch[j] != c {
                if ch[j] == '\\' && lang != Lang::Toml {
                    j += 1;
                }
                j += 1;
            }
            let stop = (j + 1).min(n);
            out[i..stop].fill(Kind::Str);
            // a JSON key: a string followed by ':'
            if lang == Lang::Json && ch[stop..].iter().find(|c| !c.is_whitespace()) == Some(&':') {
                out[i..stop].fill(Kind::Type);
            }
            i = stop;
            continue;
        }
        if lang == Lang::Shell && c == '$' {
            let mut j = i + 1;
            if next == Some('{') {
                j = (i..n).find(|&k| ch[k] == '}').map(|k| k + 1).unwrap_or(n);
            } else {
                while j < n && (ch[j].is_alphanumeric() || ch[j] == '_') {
                    j += 1;
                }
            }
            out[i..j.max(i + 1)].fill(Kind::Type);
            i = j.max(i + 1);
            continue;
        }
        if c.is_ascii_digit() && (i == 0 || !is_ident(ch[i - 1])) {
            let mut j = i;
            while j < n && (ch[j].is_ascii_alphanumeric() || ch[j] == '_' || ch[j] == '.') {
                j += 1;
            }
            out[i..j].fill(Kind::Number);
            i = j;
            continue;
        }
        if is_ident(c) && (i == 0 || !is_ident(ch[i - 1])) {
            let mut j = i;
            while j < n && is_ident(ch[j]) {
                j += 1;
            }
            let word: String = ch[i..j].iter().collect();
            if kws.contains(&word.as_str()) {
                out[i..j].fill(Kind::Keyword);
            } else if matches!(lang, Lang::Rust | Lang::C | Lang::Python) && c.is_uppercase() {
                out[i..j].fill(Kind::Type);
            } else if lang == Lang::Rust && ch.get(j) == Some(&'!') {
                out[i..=j].fill(Kind::Keyword);
                j += 1;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    (out, carry)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(lang: Lang, s: &str) -> String {
        line(lang, s, Carry::None)
            .0
            .iter()
            .map(|k| match k {
                Kind::Plain => '.',
                Kind::Keyword => 'k',
                Kind::Str => 's',
                Kind::Comment => 'c',
                Kind::Number => 'n',
                Kind::Type => 't',
            })
            .collect()
    }

    #[test]
    fn rust_line() {
        assert_eq!(kinds(Lang::Rust, r#"let x = "a\"b"; // hi"#), r#"kkk.....ssssss..ccccc"#);
        assert_eq!(kinds(Lang::Rust, "fn f<'a>(v: Vec<u8>) -> 42"), "kk..........ttt.........nn");
    }

    #[test]
    fn carries_block_comment_and_triple() {
        let lines: Vec<String> = ["/* a", "b */ fn", "x"].iter().map(|s| s.to_string()).collect();
        assert_eq!(carry_at(Lang::Rust, &lines, 1), Carry::Block);
        let (k, c) = line(Lang::Rust, &lines[1], Carry::Block);
        assert_eq!(c, Carry::None);
        assert_eq!(k[0], Kind::Comment);
        assert_eq!(k[5], Kind::Keyword);
        let py: Vec<String> = ["s = \"\"\"doc", "more", "\"\"\" + 1"].iter().map(|s| s.to_string()).collect();
        assert_eq!(carry_at(Lang::Python, &py, 2), Carry::Triple('"'));
        assert_eq!(carry_at(Lang::Python, &py, 3), Carry::None);
    }

    #[test]
    fn toml_json_markdown_shell() {
        assert_eq!(kinds(Lang::Toml, "gap = 8 # px"), "tttt..n.cccc");
        assert_eq!(kinds(Lang::Json, r#"{"a": true}"#), ".ttt..kkkk.");
        assert_eq!(kinds(Lang::Markdown, "# head"), "tttttt");
        assert_eq!(kinds(Lang::Shell, "echo $HOME"), "kkkk.ttttt");
    }

    #[test]
    fn never_panics_on_odd_input() {
        for s in ["\"", "'", "/*", "'''", "$", "${", "`", "```", "#", "[", "a=", "'\\", "\"\\"] {
            for lang in [Lang::Rust, Lang::Python, Lang::Shell, Lang::Toml, Lang::Markdown, Lang::Json, Lang::C] {
                let (k, _) = line(lang, s, Carry::None);
                assert_eq!(k.len(), s.chars().count());
                line(lang, s, Carry::Block);
                line(lang, s, Carry::Triple('\''));
                line(lang, s, Carry::Fence);
            }
        }
    }
}
