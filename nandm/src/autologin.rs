//! `nandm --autologin on SESSION | off | status`: greetd's initial_session
//! (log in once at boot without a password), for NaNDE's settings to call
//! through pkexec.
//!
//! Run as root, but it only ever writes one shape of entry: the calling
//! user's own account (PKEXEC_UID, or SUDO_UID), a human account, and the
//! command of an installed wayland-sessions entry picked by its id. No
//! command, user name or path comes from the caller, so a polkit prompt
//! for it can never be turned into "run this as root" or "log in as
//! someone else". pkexec's default policy asks for an admin password; no
//! polkit rule is needed or shipped.

use std::fs;
use std::io::Write;

use crate::sessions::{self, Kind};
use crate::system;

pub const GREETD_CONFIG: &str = "/etc/greetd/config.toml";

const USAGE: &str = "usage: nandm --autologin on SESSION   (as root via pkexec or sudo; SESSION is a wayland-sessions id, e.g. nande)
       nandm --autologin off
       nandm --autologin status";

/// The effective uid, from /proc (no libc crate here).
fn euid() -> Option<u32> {
    let s = fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("Uid:"))?;
    l.split_whitespace().nth(2)?.parse().ok()
}

fn user_by_uid(uid: u32) -> Option<String> {
    let passwd = fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() >= 7 && f[2].parse() == Ok(uid)).then(|| f[0].to_string())
    })
}

/// Single-quote for /bin/sh.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn is_initial_header(line: &str) -> bool {
    let t: String = line.split('#').next().unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
    t == "[initial_session]"
}

/// greetd's config with [initial_session] replaced (Some) or removed
/// (None). Everything else, comments included, stays as it was.
pub fn set_initial_session(text: &str, entry: Option<(&str, &str)>) -> Result<String, String> {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            skipping = is_initial_header(t);
        } else if !skipping && t.starts_with("initial_session") {
            return Err("initial_session is written inline in greetd's config: edit it by hand".into());
        }
        if !skipping {
            out.push(line);
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty() || l.trim() == "# written by nandm --autologin (NaNDE settings)") {
        out.pop();
    }
    let mut s = out.join("\n");
    s.push('\n');
    if let Some((user, command)) = entry {
        s.push_str(&format!(
            "\n# written by nandm --autologin (NaNDE settings)\n[initial_session]\ncommand = {}\nuser = {}\n",
            toml_str(command),
            toml_str(user)
        ));
    }
    // the result must still be a config greetd starts with
    let table: toml::Table = s.parse().map_err(|e: toml::de::Error| format!("greetd config would not parse: {}", e.message()))?;
    if !table.contains_key("default_session") {
        return Err("greetd config has no [default_session]".into());
    }
    if current(&s) != entry.map(|(u, c)| (u.to_string(), c.to_string())) {
        return Err("greetd config did not take the change".into());
    }
    Ok(s)
}

/// (user, command) of [initial_session], if any.
pub fn current(text: &str) -> Option<(String, String)> {
    let table: toml::Table = text.parse().ok()?;
    let init = table.get("initial_session")?.as_table()?;
    Some((init.get("user")?.as_str()?.to_string(), init.get("command")?.as_str()?.to_string()))
}

/// The shell command greetd runs for an installed session: its Exec with
/// the variables nandm itself would pass on a normal login.
fn session_command(id: &str) -> Result<String, String> {
    let s = sessions::load()
        .into_iter()
        .find(|s| s.id == id && s.kind == Kind::Wayland)
        .ok_or_else(|| format!("no wayland session '{id}' installed"))?;
    let (cmd, env) = s.command();
    let mut parts = vec!["env".to_string()];
    parts.extend(env.iter().map(|e| sq(e)));
    parts.push(cmd.join(" "));
    Ok(parts.join(" "))
}

fn write_config(path: &str, text: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(path).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o644);
    let _ = fs::copy(path, format!("{path}.nandm-bak"));
    let tmp = format!("{path}.nandm-tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| format!("{tmp}: {e}"))?;
    f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{tmp}: {e}"))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))
}

pub fn run(args: &[String]) -> i32 {
    match run_inner(args) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("nandm: {e}");
            1
        }
    }
}

fn run_inner(args: &[String]) -> Result<String, String> {
    let what = args.first().map(String::as_str).unwrap_or("status");
    if what == "status" {
        let text = fs::read_to_string(GREETD_CONFIG).map_err(|e| format!("{GREETD_CONFIG}: {e}"))?;
        return Ok(match current(&text) {
            Some((user, _)) => format!("autologin: {user}"),
            None => "autologin: off".into(),
        });
    }
    if euid() != Some(0) {
        return Err(format!("--autologin {what} needs root (pkexec nandm --autologin ...)"));
    }
    let entry = match what {
        "on" => {
            let id = args.get(1).ok_or(USAGE)?;
            if !id.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
                return Err(format!("bad session id '{id}'"));
            }
            let uid: u32 = std::env::var("PKEXEC_UID")
                .or_else(|_| std::env::var("SUDO_UID"))
                .ok()
                .and_then(|v| v.parse().ok())
                .ok_or("run through pkexec or sudo: the account is the caller's own")?;
            let user = user_by_uid(uid).ok_or(format!("no account with uid {uid}"))?;
            if !system::users().contains(&user) {
                return Err(format!("'{user}' is not a login account (uid 1000-59999 with a shell)"));
            }
            Some((user, session_command(id)?))
        }
        "off" => None,
        _ => return Err(USAGE.into()),
    };
    let text = fs::read_to_string(GREETD_CONFIG).map_err(|e| format!("{GREETD_CONFIG}: {e}"))?;
    let new = set_initial_session(&text, entry.as_ref().map(|(u, c)| (u.as_str(), c.as_str())))?;
    write_config(GREETD_CONFIG, &new)?;
    Ok(match entry {
        Some((user, _)) => format!("autologin on for {user} (takes effect at the next boot)"),
        None => "autologin off".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "# /etc/greetd/config.toml\n[terminal]\nvt = 1\n\n[default_session]\ncommand = \"/usr/local/bin/nandm\"\nuser = \"greeter\"\n";

    #[test]
    fn adds_replaces_removes() {
        let on = set_initial_session(CONF, Some(("ali", "env 'XDG_SESSION_TYPE=wayland' nande"))).unwrap();
        assert!(on.starts_with("# /etc/greetd/config.toml\n[terminal]"));
        assert_eq!(current(&on), Some(("ali".into(), "env 'XDG_SESSION_TYPE=wayland' nande".into())));
        let again = set_initial_session(&on, Some(("veli", "nande"))).unwrap();
        assert_eq!(again.matches("[initial_session]").count(), 1);
        assert_eq!(current(&again).unwrap().0, "veli");
        let off = set_initial_session(&again, None).unwrap();
        assert_eq!(off, CONF);
        assert_eq!(current(&off), None);
    }

    #[test]
    fn keeps_sections_after_it() {
        let text = "[initial_session]\ncommand = \"x\"\nuser = \"a\"\n\n[default_session]\ncommand = \"nandm\"\nuser = \"greeter\"\n";
        let off = set_initial_session(text, None).unwrap();
        assert_eq!(off, "[default_session]\ncommand = \"nandm\"\nuser = \"greeter\"\n");
    }

    #[test]
    fn quotes_hostile_text() {
        let on = set_initial_session(CONF, Some(("ali", "nande \"quoted\" \\ back\nnew = 1"))).unwrap();
        assert_eq!(current(&on).unwrap().1, "nande \"quoted\" \\ back\nnew = 1");
        assert_eq!(sq("it's"), "'it'\\''s'");
    }

    #[test]
    fn refuses_what_it_cannot_edit() {
        assert!(set_initial_session("initial_session = { command = \"x\", user = \"a\" }\n[default_session]\ncommand = \"n\"\nuser = \"g\"\n", None).is_err());
        assert!(set_initial_session("[terminal]\nvt = 1\n", Some(("a", "b"))).is_err());
    }

    #[test]
    fn session_commands_come_from_installed_sessions_only() {
        assert!(session_command("no-such-session").is_err());
        if let Some(s) = sessions::load().into_iter().find(|s| s.kind == Kind::Wayland) {
            let c = session_command(&s.id).unwrap();
            assert!(c.starts_with("env 'XDG_SESSION_TYPE=wayland'"), "{c}");
            assert!(c.ends_with(&s.exec));
        }
        // the TTY entry is not a session for autologin
        assert!(session_command("tty").is_err());
    }

    #[test]
    fn status_needs_no_root_but_changes_do() {
        if euid() != Some(0) {
            assert!(run_inner(&["off".into()]).unwrap_err().contains("needs root"));
            assert!(run_inner(&["on".into(), "nande".into()]).unwrap_err().contains("needs root"));
        }
    }
}
