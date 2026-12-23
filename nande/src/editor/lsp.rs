//! A small Language Server Protocol client for the editor: diagnostics
//! (marked under the text), completion (ctrl+space) and go to definition
//! (F12). JSON-RPC over the server's stdin/stdout, with a reader thread;
//! the whole document goes over on each change (full sync), which keeps
//! this small. Servers: rust-analyzer for Rust, pyright (or pylsp) for
//! Python, when they are installed; `NANDE_LSP_RUST` / `NANDE_LSP_PYTHON`
//! name another command (tests use a fake one). `general.lsp = false`
//! turns it all off.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

use serde_json::{json, Value};

/// A problem the server reported, in the editor's terms (char columns).
#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    pub line: usize,
    pub start: usize,
    /// end column, exclusive; on `end_line`
    pub end_line: usize,
    pub end: usize,
    /// 1 error, 2 warning, 3 information, 4 hint
    pub severity: u8,
    pub message: String,
}

impl Diag {
    /// Whether (line, col) is under this diagnostic. An empty range marks
    /// one character.
    pub fn covers(&self, line: usize, col: usize) -> bool {
        let start = (self.line, self.start);
        let end = if (self.end_line, self.end) <= start { (self.line, self.start + 1) } else { (self.end_line, self.end) };
        (line, col) >= start && (line, col) < end
    }
}

/// The completion list under the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    /// (label shown, text inserted, detail)
    pub items: Vec<(String, String, String)>,
    pub sel: usize,
}

/// Which server serves a file: (language id, command line, root folder).
pub fn server_for(path: &Path) -> Option<(&'static str, Vec<String>, PathBuf)> {
    let ext = path.extension()?.to_str()?;
    let (lang, env, candidates, markers): (&str, &str, &[&[&str]], &[&str]) = match ext {
        "rs" => ("rust", "NANDE_LSP_RUST", &[&["rust-analyzer"]], &["Cargo.toml"]),
        "py" => ("python", "NANDE_LSP_PYTHON", &[&["pyright-langserver", "--stdio"], &["pylsp"]], &["pyproject.toml", "setup.py", "setup.cfg", ".git"]),
        _ => return None,
    };
    let cmd = match std::env::var(env).ok().filter(|c| !c.trim().is_empty()) {
        Some(c) => c.split_whitespace().map(str::to_string).collect(),
        None => candidates.iter().find(|c| in_path(c[0]))?.iter().map(|s| s.to_string()).collect(),
    };
    Some((lang, cmd, root(path, markers)))
}

fn in_path(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

/// The nearest folder above the file holding one of `markers` (the
/// outermost Cargo.toml for a workspace), else the file's folder.
pub fn root(path: &Path, markers: &[&str]) -> PathBuf {
    let dir = path.parent().unwrap_or(Path::new("/"));
    let mut found = None;
    for d in dir.ancestors() {
        if markers.iter().any(|m| d.join(m).exists()) {
            found = Some(d.to_path_buf());
            // a crate inside a workspace: keep looking for the workspace
            if markers != ["Cargo.toml"] {
                break;
            }
        }
    }
    found.unwrap_or_else(|| dir.to_path_buf())
}

pub fn uri(p: &Path) -> String {
    let mut out = String::from("file://");
    for &c in p.to_string_lossy().as_bytes() {
        if c.is_ascii_alphanumeric() || b"/-_.~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let b = rest.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// A char column to LSP's UTF-16 offset in `line`.
pub fn to_utf16(line: &str, col: usize) -> usize {
    line.chars().take(col).map(char::len_utf16).sum()
}

/// LSP's UTF-16 offset back to a char column (clamped to the line).
pub fn from_utf16(line: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in line.chars().enumerate() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    line.chars().count()
}

/// One framed message: header, blank line, JSON body.
pub fn frame(v: &Value) -> Vec<u8> {
    let body = v.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body.as_bytes());
    out
}

/// Read one framed message; None at the end of the stream.
pub fn read_message(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    // no length: skip this header block and try the next
    let len = len.unwrap_or(0).min(64 * 1024 * 1024);
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).ok()?;
    Some(serde_json::from_slice(&buf).unwrap_or(Value::Null))
}

/// Diagnostics from a publishDiagnostics notification, against the
/// document's lines (for the UTF-16 columns).
pub fn parse_diagnostics(params: &Value, lines: &[String]) -> Vec<Diag> {
    let col = |l: usize, u: usize| lines.get(l).map(|s| from_utf16(s, u)).unwrap_or(u);
    params["diagnostics"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| {
                    let r = &d["range"];
                    let (l0, c0) = (r["start"]["line"].as_u64()? as usize, r["start"]["character"].as_u64()? as usize);
                    let (l1, c1) = (r["end"]["line"].as_u64()? as usize, r["end"]["character"].as_u64()? as usize);
                    Some(Diag {
                        line: l0,
                        start: col(l0, c0),
                        end_line: l1,
                        end: col(l1, c1),
                        severity: d["severity"].as_u64().unwrap_or(1).clamp(1, 4) as u8,
                        message: d["message"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Completion items from a completion response (a list or a CompletionList),
/// in the server's order (sortText when given).
pub fn parse_completion(result: &Value) -> Vec<(String, String, String)> {
    let items = result.as_array().or_else(|| result["items"].as_array());
    let mut v: Vec<(String, String, String, String)> = items
        .map(|a| {
            a.iter()
                .filter_map(|it| {
                    let label = it["label"].as_str()?.to_string();
                    let insert = it["textEdit"]["newText"].as_str().or(it["insertText"].as_str()).unwrap_or(&label).to_string();
                    // snippets: keep the text, drop the $1 / ${1:x} placeholders
                    let insert = if it["insertTextFormat"].as_u64() == Some(2) { strip_snippet(&insert) } else { insert };
                    let sort = it["sortText"].as_str().unwrap_or(&label).to_string();
                    Some((label, insert, it["detail"].as_str().unwrap_or("").to_string(), sort))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| a.3.cmp(&b.3));
    v.into_iter().map(|(l, i, d, _)| (l, i, d)).collect()
}

/// "foo(${1:x}, $2)$0" -> "foo(x, )".
pub fn strip_snippet(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(n) = it.next() {
                    out.push(n);
                }
            }
            '$' if it.peek() == Some(&'{') => {
                it.next();
                while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                    it.next();
                }
                if it.peek() == Some(&':') {
                    it.next();
                }
                // the placeholder's text, which may hold placeholders itself
                let mut depth = 1;
                let mut inner = String::new();
                for c in it.by_ref() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    inner.push(c);
                }
                out.push_str(&strip_snippet(&inner));
            }
            '$' if it.peek().is_some_and(|c| c.is_ascii_digit()) => {
                while it.peek().is_some_and(|c| c.is_ascii_digit()) {
                    it.next();
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The first place of a definition response: (file, line, UTF-16 column).
pub fn parse_location(result: &Value) -> Option<(PathBuf, usize, usize)> {
    let first = if result.is_array() { result.get(0)? } else { result };
    let uri = first["uri"].as_str().or(first["targetUri"].as_str())?;
    let range = if first["targetSelectionRange"].is_object() { &first["targetSelectionRange"] } else { &first["range"] };
    Some((path_of(uri)?, range["start"]["line"].as_u64()? as usize, range["start"]["character"].as_u64()? as usize))
}

/// What a request was for, to know what to do with its answer.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    Initialize,
    Completion(PathBuf),
    Definition(PathBuf),
}

/// What came back, for the editor to act on.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Completion(PathBuf, Vec<(String, String, String)>),
    Definition(PathBuf, Option<(PathBuf, usize, usize)>),
}

struct Doc {
    version: i64,
    text: String,
    dirty: bool,
}

/// One running server.
pub struct Client {
    pub lang: &'static str,
    pub root: PathBuf,
    child: Option<Child>,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: u64,
    asked: HashMap<u64, Asked>,
    ready: bool,
    /// messages held until the server answered initialize
    queue: Vec<Value>,
    docs: HashMap<PathBuf, Doc>,
    /// uri -> the raw diagnostics params (turned into columns per document)
    pub diags: HashMap<PathBuf, Value>,
    pub answers: Vec<Answer>,
    pub dead: bool,
}

impl Client {
    pub fn start(lang: &'static str, cmd: &[String], root: PathBuf) -> Result<Self, String> {
        let (prog, args) = cmd.split_first().ok_or("no command")?;
        let mut child = Command::new(prog)
            .args(args)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name(format!("lsp-{lang}"))
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                while let Some(v) = read_message(&mut r) {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let mut c = Client { lang, root: root.clone(), child: Some(child), stdin, rx, next_id: 1, asked: HashMap::new(), ready: false, queue: Vec::new(), docs: HashMap::new(), diags: HashMap::new(), answers: Vec::new(), dead: false };
        let params = json!({
            "processId": std::process::id(),
            "rootUri": uri(&root),
            "workspaceFolders": [{"uri": uri(&root), "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()}],
            "clientInfo": {"name": "nande"},
            "capabilities": {
                "general": {"positionEncodings": ["utf-16"]},
                "textDocument": {
                    "synchronization": {"didSave": true},
                    "publishDiagnostics": {},
                    "completion": {"completionItem": {"snippetSupport": false}},
                    "definition": {"linkSupport": true}
                }
            }
        });
        c.request("initialize", params, Asked::Initialize, true);
        Ok(c)
    }

    fn send(&mut self, v: Value, now: bool) {
        if !self.ready && !now {
            self.queue.push(v);
            return;
        }
        if self.stdin.write_all(&frame(&v)).and_then(|_| self.stdin.flush()).is_err() {
            self.dead = true;
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}), false);
    }

    fn request(&mut self, method: &str, params: Value, what: Asked, now: bool) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.asked.insert(id, what);
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}), now);
        id
    }

    /// Tell the server about the document as it is now: open it the first
    /// time, send it whole when it changed, say when it was saved.
    pub fn sync(&mut self, path: &Path, text: &str, dirty: bool) {
        let u = uri(path);
        match self.docs.get_mut(path) {
            None => {
                self.docs.insert(path.to_path_buf(), Doc { version: 1, text: text.to_string(), dirty });
                let lang = self.lang;
                self.notify("textDocument/didOpen", json!({"textDocument": {"uri": u, "languageId": lang, "version": 1, "text": text}}));
            }
            Some(d) => {
                let saved = d.dirty && !dirty;
                d.dirty = dirty;
                if d.text != text {
                    d.version += 1;
                    d.text = text.to_string();
                    let v = d.version;
                    self.notify("textDocument/didChange", json!({"textDocument": {"uri": u, "version": v}, "contentChanges": [{"text": text}]}));
                }
                if saved {
                    self.notify("textDocument/didSave", json!({"textDocument": {"uri": u}}));
                }
            }
        }
    }

    pub fn close(&mut self, path: &Path) {
        if self.docs.remove(path).is_some() {
            self.notify("textDocument/didClose", json!({"textDocument": {"uri": uri(path)}}));
        }
    }

    pub fn has_docs(&self) -> bool {
        !self.docs.is_empty()
    }

    pub fn open_docs(&self) -> Vec<PathBuf> {
        self.docs.keys().cloned().collect()
    }

    fn position(path: &Path, line: usize, utf16: usize) -> Value {
        json!({"textDocument": {"uri": uri(path)}, "position": {"line": line, "character": utf16}})
    }

    pub fn complete(&mut self, path: &Path, line: usize, utf16: usize) {
        self.request("textDocument/completion", Self::position(path, line, utf16), Asked::Completion(path.to_path_buf()), false);
    }

    pub fn definition(&mut self, path: &Path, line: usize, utf16: usize) {
        self.request("textDocument/definition", Self::position(path, line, utf16), Asked::Definition(path.to_path_buf()), false);
    }

    /// Take in what the server sent.
    pub fn pump(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg);
        }
        if !self.dead && self.child.as_mut().is_some_and(|c| c.try_wait().ok().flatten().is_some()) {
            self.dead = true;
        }
    }

    fn handle(&mut self, msg: Value) {
        // a request from the server (workspace/configuration, ...): a null answer will do
        if let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) {
            let result = if method == "workspace/configuration" {
                Value::Array(vec![Value::Null; msg["params"]["items"].as_array().map_or(0, |a| a.len())])
            } else {
                Value::Null
            };
            self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}), true);
            return;
        }
        if msg["method"] == "textDocument/publishDiagnostics" {
            if let Some(p) = msg["params"]["uri"].as_str().and_then(path_of) {
                self.diags.insert(p, msg["params"].clone());
            }
            return;
        }
        let Some(id) = msg["id"].as_u64() else { return };
        let Some(what) = self.asked.remove(&id) else { return };
        let result = &msg["result"];
        match what {
            Asked::Initialize => {
                self.ready = true;
                self.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}), true);
                for m in std::mem::take(&mut self.queue) {
                    self.send(m, true);
                }
            }
            Asked::Completion(p) => self.answers.push(Answer::Completion(p, parse_completion(result))),
            Asked::Definition(p) => self.answers.push(Answer::Definition(p, parse_location(result))),
        }
    }

    /// Diagnostics for a document, in its char columns.
    pub fn diagnostics(&self, path: &Path, lines: &[String]) -> Vec<Diag> {
        self.diags.get(path).map(|p| parse_diagnostics(p, lines)).unwrap_or_default()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // shutdown, exit, and the process is ended if it lingers
        let id = self.next_id;
        let _ = self.stdin.write_all(&frame(&json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"})));
        let _ = self.stdin.write_all(&frame(&json!({"jsonrpc": "2.0", "method": "exit"})));
        let _ = self.stdin.flush();
        let Some(mut child) = self.child.take() else { return };
        std::thread::spawn(move || {
            for _ in 0..20 {
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// The running servers, one per (language, root).
#[derive(Default)]
pub struct Servers {
    pub clients: Vec<Client>,
    /// (language, root) that failed to start: not tried again this session
    failed: Vec<(String, PathBuf)>,
}

impl Servers {
    /// The server for this file, started when needed. None without one.
    pub fn for_file(&mut self, path: &Path) -> Option<&mut Client> {
        let (lang, cmd, root) = server_for(path)?;
        if let Some(i) = self.clients.iter().position(|c| c.lang == lang && c.root == root && !c.dead) {
            return self.clients.get_mut(i);
        }
        if self.failed.iter().any(|(l, r)| l == lang && *r == root) {
            return None;
        }
        match Client::start(lang, &cmd, root.clone()) {
            Ok(c) => {
                self.clients.push(c);
                self.clients.last_mut()
            }
            Err(e) => {
                tracing::warn!("language server for {}: {e}", path.display());
                self.failed.push((lang.to_string(), root));
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framing_round_trip() {
        let v = json!({"jsonrpc": "2.0", "id": 1, "result": {"x": "ğ"}});
        let mut bytes = frame(&v);
        bytes.extend(frame(&json!({"a": 1})));
        let mut r = std::io::Cursor::new(bytes);
        assert_eq!(read_message(&mut r), Some(v));
        assert_eq!(read_message(&mut r), Some(json!({"a": 1})));
        assert_eq!(read_message(&mut r), None);
    }

    #[test]
    fn utf16_columns() {
        // 😀 is two UTF-16 units, ğ one
        let line = "a😀ğb";
        assert_eq!(to_utf16(line, 2), 3);
        assert_eq!(from_utf16(line, 3), 2);
        assert_eq!(from_utf16(line, 4), 3);
        assert_eq!(from_utf16(line, 99), 4);
    }

    #[test]
    fn uris() {
        let p = Path::new("/home/u/my proj/ş.rs");
        let u = uri(p);
        assert_eq!(u, "file:///home/u/my%20proj/%C5%9F.rs");
        assert_eq!(path_of(&u).unwrap(), p);
    }

    #[test]
    fn diagnostics_and_covering() {
        let lines = vec!["let 😀x = 1;".to_string()];
        let p = json!({"uri": "file:///a.rs", "diagnostics": [
            {"range": {"start": {"line": 0, "character": 6}, "end": {"line": 0, "character": 7}}, "severity": 2, "message": "unused\nmore"},
            {"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "message": "e"}
        ]});
        let d = parse_diagnostics(&p, &lines);
        assert_eq!(d[0], Diag { line: 0, start: 5, end_line: 0, end: 6, severity: 2, message: "unused".into() });
        assert!(d[0].covers(0, 5) && !d[0].covers(0, 6));
        assert_eq!(d[1].severity, 1);
        assert!(d[1].covers(0, 0), "an empty range marks one character");
    }

    #[test]
    fn completion_and_snippets() {
        let r = json!({"isIncomplete": false, "items": [
            {"label": "push", "insertText": "push(${1:value})$0", "insertTextFormat": 2, "sortText": "b"},
            {"label": "pop", "detail": "fn pop()", "textEdit": {"newText": "pop()", "range": {}}, "sortText": "a"}
        ]});
        let c = parse_completion(&r);
        assert_eq!(c, vec![("pop".into(), "pop()".into(), "fn pop()".into()), ("push".into(), "push(value)".into(), String::new())]);
        assert_eq!(strip_snippet("a\\$b ${1:x${2:y}} $0"), "a$b xy ");
    }

    #[test]
    fn locations() {
        let one = json!({"uri": "file:///a/b.rs", "range": {"start": {"line": 3, "character": 4}, "end": {}}});
        assert_eq!(parse_location(&one), Some((PathBuf::from("/a/b.rs"), 3, 4)));
        let links = json!([{"targetUri": "file:///c.py", "targetRange": {}, "targetSelectionRange": {"start": {"line": 1, "character": 2}}}]);
        assert_eq!(parse_location(&links), Some((PathBuf::from("/c.py"), 1, 2)));
        assert_eq!(parse_location(&Value::Null), None);
        assert_eq!(parse_location(&json!([])), None);
    }

    #[test]
    fn roots() {
        let d = std::env::temp_dir().join(format!("nande-lsp-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("ws/crate/src")).unwrap();
        std::fs::write(d.join("ws/Cargo.toml"), "").unwrap();
        std::fs::write(d.join("ws/crate/Cargo.toml"), "").unwrap();
        // the workspace above the crate
        assert_eq!(root(&d.join("ws/crate/src/main.rs"), &["Cargo.toml"]), d.join("ws"));
        assert_eq!(root(&d.join("ws/crate/src/x.py"), &["nothing-here"]), d.join("ws/crate/src"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A fake server in Python: answers initialize, completion and
    /// definition, and reports one diagnostic when a document opens.
    pub const FAKE: &str = r#"
import sys, json
def read():
    n = None
    while True:
        l = sys.stdin.buffer.readline()
        if not l: sys.exit(0)
        l = l.decode().strip()
        if not l: break
        if l.lower().startswith('content-length:'): n = int(l.split(':')[1])
    return json.loads(sys.stdin.buffer.read(n))
def send(v):
    b = json.dumps(v).encode()
    sys.stdout.buffer.write(b'Content-Length: %d\r\n\r\n' % len(b) + b); sys.stdout.buffer.flush()
while True:
    m = read(); meth = m.get('method')
    if meth == 'initialize': send({'jsonrpc':'2.0','id':m['id'],'result':{'capabilities':{}}})
    elif meth == 'textDocument/didOpen':
        u = m['params']['textDocument']['uri']
        send({'jsonrpc':'2.0','method':'textDocument/publishDiagnostics','params':{'uri':u,'diagnostics':[{'range':{'start':{'line':0,'character':3},'end':{'line':0,'character':7}},'severity':1,'message':'fake error'}]}})
    elif meth == 'textDocument/completion': send({'jsonrpc':'2.0','id':m['id'],'result':[{'label':'fake_item'},{'label':'fake_other'}]})
    elif meth == 'textDocument/definition':
        send({'jsonrpc':'2.0','id':m['id'],'result':{'uri':m['params']['textDocument']['uri'],'range':{'start':{'line':1,'character':0},'end':{'line':1,'character':1}}}})
    elif meth == 'shutdown': send({'jsonrpc':'2.0','id':m['id'],'result':None})
    elif meth == 'exit': sys.exit(0)
"#;

    #[test]
    fn talks_to_a_fake_server() {
        let d = std::env::temp_dir().join(format!("nande-lsp-fake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let script = d.join("fake.py");
        std::fs::write(&script, FAKE).unwrap();
        let file = d.join("a.rs");
        let text = "fn main() {}\nfn other() {}\n";
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let mut c = Client::start("rust", &["python3".into(), "-I".into(), script.to_string_lossy().into_owned()], d.clone()).unwrap();
        c.sync(&file, text, false);
        c.complete(&file, 0, 3);
        c.definition(&file, 0, 3);
        let t0 = std::time::Instant::now();
        while (c.answers.len() < 2 || c.diags.is_empty()) && t0.elapsed().as_secs() < 10 {
            c.pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(c.diagnostics(&file, &lines)[0].message, "fake error");
        assert!(c.answers.contains(&Answer::Completion(file.clone(), vec![("fake_item".into(), "fake_item".into(), String::new()), ("fake_other".into(), "fake_other".into(), String::new())])));
        assert!(c.answers.contains(&Answer::Definition(file.clone(), Some((file.clone(), 1, 0)))));
        drop(c);
        let _ = std::fs::remove_dir_all(&d);
    }
}
