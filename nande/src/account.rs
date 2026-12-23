//! The user's own account: the name shown at login, the password, the
//! picture. AccountsService first (what login screens read), then the
//! classic tools through pkexec.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub user: String,
    pub uid: u32,
    /// the GECOS full name ("" when none)
    pub real: String,
    /// ~/.face, when there is one, and a small copy to show
    pub picture: Option<PathBuf>,
    pub thumb: Option<(u32, u32, Vec<[u8; 3]>)>,
    /// who greetd logs in at boot without a password (its initial_session)
    pub autologin: Option<String>,
}

/// The name part of a GECOS field: "Ali Veli,,," → "Ali Veli".
pub fn gecos_name(g: &str) -> String {
    g.split(',').next().unwrap_or("").trim().to_string()
}

/// This user from /etc/passwd (by uid, as `id -u` says).
pub fn read() -> Info {
    let uid: u32 = std::process::Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0);
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let mut info = passwd
        .lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() >= 5 && f[2].parse() == Ok(uid)).then(|| Info { user: f[0].into(), uid, real: gecos_name(f[4]), ..Default::default() })
        })
        .unwrap_or_else(|| Info { user: std::env::var("USER").unwrap_or_default(), uid, ..Default::default() });
    let face = crate::files::home().join(".face");
    // ~/.face has no extension: the format comes from the bytes
    let decoded = image::ImageReader::open(&face).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok());
    info.thumb = decoded.map(|img| {
        let small = img.thumbnail(64, 64).to_rgb8();
        let (w, h) = small.dimensions();
        (w, h, small.pixels().map(|p| p.0).collect())
    });
    info.picture = face.exists().then_some(face);
    info.autologin = autologin_user(&std::fs::read_to_string(GREETD_CONFIG).unwrap_or_default());
    info
}

const GREETD_CONFIG: &str = "/etc/greetd/config.toml";

/// initial_session's user in greetd's config.
pub fn autologin_user(greetd_config: &str) -> Option<String> {
    let t: toml::Table = greetd_config.parse().ok()?;
    t.get("initial_session")?.get("user")?.as_str().map(str::to_string)
}

/// The installed nandm, which writes greetd's initial_session for us
/// (`nandm --autologin`, run as root through pkexec: it only ever sets
/// the caller's own account and an installed session).
fn nandm_path() -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("nandm")).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain([std::path::PathBuf::from("/usr/local/bin/nandm"), std::path::PathBuf::from("/usr/bin/nandm")])
        .find(|p| p.is_file())
}

/// This session's id for greetd ("nande"), from what NaNDM passed.
fn session_id() -> String {
    std::env::var("XDG_SESSION_DESKTOP")
        .ok()
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)))
        .unwrap_or_else(|| "nande".into())
}

/// Log in at boot without a password (on), or ask again (off).
pub fn set_autologin(on: bool) -> Result<(), String> {
    let nandm = nandm_path().ok_or_else(|| crate::i18n::t("nandm is not installed").to_string())?;
    let nandm = nandm.to_string_lossy().into_owned();
    let id = session_id();
    if on {
        pkexec(&[&nandm, "--autologin", "on", &id])
    } else {
        pkexec(&[&nandm, "--autologin", "off"])
    }
}

/// AccountsService's object for a user, and a call on it (polkit may ask).
fn accounts_call(user: &str, method: &str, arg: &str) -> Result<(), String> {
    let run = || -> zbus::Result<()> {
        let conn = zbus::blocking::Connection::system()?;
        let accounts = zbus::blocking::Proxy::new(&conn, "org.freedesktop.Accounts", "/org/freedesktop/Accounts", "org.freedesktop.Accounts")?;
        let path: zbus::zvariant::OwnedObjectPath = accounts.call("FindUserByName", &(user,))?;
        let me = zbus::blocking::Proxy::new(&conn, "org.freedesktop.Accounts", path, "org.freedesktop.Accounts.User")?;
        let _: Option<()> = me.call_with_flags(method, zbus::proxy::MethodFlags::AllowInteractiveAuth.into(), &(arg,))?;
        Ok(())
    };
    run().map_err(|e| e.to_string())
}

fn pkexec(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("pkexec").args(args).stdin(std::process::Stdio::null()).output().map_err(|e| format!("pkexec: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("failed").to_string())
    }
}

/// A full name has no ':' (the passwd separator) or ',' (GECOS fields).
pub fn valid_name(n: &str) -> bool {
    !n.contains([':', ',', '\n'])
}

pub fn set_real_name(user: &str, name: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(crate::i18n::t("a name cannot hold : or ,").into());
    }
    accounts_call(user, "SetRealName", name).or_else(|_| pkexec(&["chfn", "-f", name, user]))
}

/// Make a square picture (256 px) of `src` as ~/.face (and ~/.face.icon,
/// which some login screens read), then tell AccountsService.
pub fn set_picture(user: &str, src: &Path) -> Result<PathBuf, String> {
    let img = image::ImageReader::open(src)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let side = img.width().min(img.height());
    let (x, y) = ((img.width() - side) / 2, (img.height() - side) / 2);
    let square = img.crop_imm(x, y, side, side).resize_exact(256, 256, image::imageops::FilterType::Triangle);
    let face = crate::files::home().join(".face");
    square.to_rgba8().save_with_format(&face, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    let _ = std::fs::copy(&face, crate::files::home().join(".face.icon"));
    // without AccountsService ~/.face is what there is
    let _ = accounts_call(user, "SetIconFile", &face.to_string_lossy());
    Ok(face)
}

/// `passwd` reads the old password and the new one twice from its input.
pub fn change_password(old: &str, new: &str) -> Result<(), String> {
    use std::io::Write;
    let mut child = std::process::Command::new("passwd")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .env("LC_ALL", "C")
        .spawn()
        .map_err(|e| format!("passwd: {e}"))?;
    if let Some(mut i) = child.stdin.take() {
        let _ = write!(i, "{old}\n{new}\n{new}\n");
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    Err(passwd_error(&text))
}

/// Why passwd failed, from what it printed (prompts and all).
pub fn passwd_error(text: &str) -> String {
    if text.contains("Authentication token manipulation error") || text.contains("Authentication failure") {
        return crate::i18n::t("the current password is wrong").into();
    }
    text.lines()
        .map(|l| {
            let mut l = l.trim();
            for p in ["Current password:", "New password:", "Retype new password:", "passwd:", "BAD PASSWORD:"] {
                l = l.trim_start_matches(p).trim();
            }
            l
        })
        .find(|l| !l.is_empty() && !l.starts_with("Changing password") && !l.contains("password unchanged"))
        .unwrap_or("failed")
        .to_string()
}

/// The account page's state, filled on threads.
#[derive(Default)]
pub struct Page {
    pub info: Info,
    pub msg: Option<(String, bool)>,
    pub busy: bool,
}

pub type Shared = std::sync::Arc<std::sync::Mutex<Page>>;

pub fn load(p: Shared) {
    std::thread::spawn(move || {
        let info = read();
        p.lock().unwrap().info = info;
    });
}

/// Run a change on a thread, then read the account again.
pub fn apply(p: Shared, done: &'static str, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
    {
        let mut g = p.lock().unwrap();
        g.busy = true;
        g.msg = Some((crate::i18n::t("working..").into(), false));
    }
    std::thread::spawn(move || {
        let r = job();
        let info = read();
        let mut g = p.lock().unwrap();
        g.busy = false;
        g.info = info;
        g.msg = Some(match r {
            Ok(()) => (crate::i18n::t(done).into(), false),
            Err(e) => (e, true),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(gecos_name("Ali Veli,,,"), "Ali Veli");
        assert_eq!(gecos_name(""), "");
        assert!(valid_name("Ayşe Yılmaz"));
        assert!(!valid_name("a:b"));
        assert!(!valid_name("a,b"));
    }

    #[test]
    fn passwd_reasons() {
        let wrong = "Current password: passwd: Authentication token manipulation error\npasswd: password unchanged\nChanging password for ali.\n";
        assert_eq!(passwd_error(wrong), "the current password is wrong");
        let weak = "Current password: New password: BAD PASSWORD: The password is shorter than 8 characters\nRetype new password: passwd: password unchanged\n";
        assert_eq!(passwd_error(weak), "The password is shorter than 8 characters");
    }

    #[test]
    fn greetd_autologin() {
        let conf = "[default_session]\ncommand = \"nandm\"\nuser = \"greeter\"\n\n[initial_session]\ncommand = \"nande\"\nuser = \"ali\"\n";
        assert_eq!(autologin_user(conf).as_deref(), Some("ali"));
        assert_eq!(autologin_user("[default_session]\ncommand = \"nandm\"\n"), None);
        assert_eq!(autologin_user("not toml ["), None);
    }

    #[test]
    fn reads_this_user() {
        let i = read();
        assert!(!i.user.is_empty());
    }
}
