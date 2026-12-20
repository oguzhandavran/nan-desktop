//! Network places for the file manager: sftp, smb, ftp, webdav... through
//! GVfs (`gio mount`). A mounted share shows up as a folder under
//! $XDG_RUNTIME_DIR/gvfs, which the file manager browses like any other.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where GVfs's FUSE daemon puts mounted shares.
pub fn gvfs_dir() -> PathBuf {
    let run = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/run/user/0"));
    run.join("gvfs")
}

/// (label, folder) of each mounted network share.
pub fn mounted() -> Vec<(String, PathBuf)> {
    let mut v: Vec<_> = std::fs::read_dir(gvfs_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| (label(&e.file_name().to_string_lossy()), e.path()))
        .collect();
    v.sort();
    v
}

/// "sftp:host=nas,user=bob" → "sftp bob@nas"; "smb-share:server=nas,share=media" → "smb nas/media".
pub fn label(dir: &str) -> String {
    let Some((scheme, rest)) = dir.split_once(':') else { return dir.to_string() };
    let get = |k: &str| rest.split(',').find_map(|kv| kv.strip_prefix(&format!("{k}="))).map(|v| v.replace("%20", " "));
    let scheme = scheme.trim_end_matches("-share");
    let host = get("host").or_else(|| get("server")).unwrap_or_default();
    let mut out = format!("{scheme} ");
    if let Some(u) = get("user") {
        out.push_str(&format!("{u}@"));
    }
    out.push_str(&host);
    if let Some(s) = get("share") {
        out.push_str(&format!("/{s}"));
    }
    if let Some(p) = get("port") {
        out.push_str(&format!(":{p}"));
    }
    out
}

/// "nas/media" or "bob@host" typed bare → a URI gio understands; full URIs pass.
pub fn normalize(addr: &str) -> Option<String> {
    let a = addr.trim();
    if a.is_empty() || a.contains(char::is_whitespace) && !a.contains("://") {
        return None;
    }
    if let Some((scheme, rest)) = a.split_once("://") {
        let ok = ["sftp", "ssh", "smb", "ftp", "ftps", "dav", "davs", "nfs", "afp"];
        return (ok.contains(&scheme) && !rest.is_empty()).then(|| a.replacen("ssh://", "sftp://", 1));
    }
    // bob@host or host:/path → sftp, \\server\share → smb
    if let Some(unc) = a.strip_prefix("\\\\") {
        return Some(format!("smb://{}", unc.replace('\\', "/")));
    }
    Some(format!("sftp://{a}"))
}

/// What gio is asking for, from the end of what it printed so far.
#[derive(Debug, PartialEq)]
pub enum Ask {
    User,
    Domain,
    Password,
    /// "the identity of the host can't be verified" and other yes/no questions
    Choice,
}

pub fn ask(out: &str) -> Option<Ask> {
    let tail = out.trim_end_matches(' ');
    let last = tail.rsplit('\n').next().unwrap_or(tail);
    if !last.ends_with(':') && !last.ends_with("]:") {
        return None;
    }
    let l = last.to_lowercase();
    if l.starts_with("password") {
        Some(Ask::Password)
    } else if l.starts_with("user") {
        Some(Ask::User)
    } else if l.starts_with("domain") {
        Some(Ask::Domain)
    } else if l.starts_with("choice") || l.contains("[1]") {
        Some(Ask::Choice)
    } else {
        None
    }
}

/// Mount `uri`, answering gio's questions: defaults for user and domain (the
/// user in the URI wins), `password` once. A second password prompt means it
/// was wrong. Returns the share's label.
pub fn mount(uri: &str, password: &str) -> Result<String, String> {
    let mut child = Command::new("gio")
        .args(["mount", uri])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("gio: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("gio: no stdin")?;
    let mut stdout = child.stdout.take().ok_or("gio: no stdout")?;
    let mut seen = String::new();
    let mut buf = [0u8; 512];
    let mut passwords = 0;
    loop {
        let n = stdout.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
        let answer = match ask(&seen) {
            Some(Ask::Password) => {
                passwords += 1;
                if passwords > 1 {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(crate::i18n::t("wrong password").to_string());
                }
                format!("{password}\n")
            }
            // the first choice is "log in anyway" / "connect"
            Some(Ask::Choice) => "1\n".into(),
            Some(_) => "\n".into(),
            None => continue,
        };
        seen.clear();
        if stdin.write_all(answer.as_bytes()).is_err() {
            break;
        }
    }
    drop(stdin);
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_string(&mut err);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        let msg = err.lines().last().unwrap_or("").trim().trim_start_matches("gio: ").to_string();
        return Err(if msg.is_empty() { crate::i18n::t("could not connect").to_string() } else { msg });
    }
    Ok(crate::i18n::tf("connected to {}", &[uri]))
}

/// Disconnect the share mounted at `dir`.
pub fn unmount(dir: &Path) -> Result<String, String> {
    let out = Command::new("gio").arg("mount").arg("-u").arg(dir).output().map_err(|e| format!("gio: {e}"))?;
    if out.status.success() {
        Ok(crate::i18n::tf("{} disconnected", &[&label(&dir.file_name().unwrap_or_default().to_string_lossy())]))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("gio: ").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label("sftp:host=nas.local,user=bob"), "sftp bob@nas.local");
        assert_eq!(label("smb-share:server=nas,share=media"), "smb nas/media");
        assert_eq!(label("ftp:host=x,port=2121"), "ftp x:2121");
        assert_eq!(label("weird"), "weird");
    }

    #[test]
    fn addresses() {
        assert_eq!(normalize("bob@nas").as_deref(), Some("sftp://bob@nas"));
        assert_eq!(normalize("smb://nas/media").as_deref(), Some("smb://nas/media"));
        assert_eq!(normalize("ssh://h").as_deref(), Some("sftp://h"));
        assert_eq!(normalize("\\\\nas\\media").as_deref(), Some("smb://nas/media"));
        assert_eq!(normalize("http://x"), None);
        assert_eq!(normalize("  "), None);
        assert_eq!(normalize("a b"), None);
    }

    #[test]
    fn prompts() {
        assert_eq!(ask("Authentication Required\nEnter password for bob:\nPassword: "), Some(Ask::Password));
        assert_eq!(ask("Enter user and password\nUser [root]: "), Some(Ask::User));
        assert_eq!(ask("Domain [WORKGROUP]: "), Some(Ask::Domain));
        assert_eq!(ask("Can't verify the identity\n[1] Log In Anyway\n[2] Cancel\nChoice: "), Some(Ask::Choice));
        assert_eq!(ask("Mounted"), None);
    }

    /// A real server: NANDE_NET_URI=sftp://u@host NANDE_NET_PW=... cargo test -- --ignored live
    #[test]
    #[ignore]
    fn live_mount() {
        let uri = std::env::var("NANDE_NET_URI").unwrap();
        let pw = std::env::var("NANDE_NET_PW").unwrap_or_default();
        mount(&uri, &pw).unwrap();
        let (name, dir) = mounted().into_iter().next().unwrap();
        println!("{name} at {}", dir.display());
        unmount(&dir).unwrap();
        assert!(mounted().is_empty());
        assert_eq!(mount(&uri, "wrong"), Err("wrong password".into()));
    }
}
