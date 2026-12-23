//! Other users in settings: list, add, delete, make administrator. All
//! through AccountsService over D-Bus, which asks polkit (the compositor
//! draws the password dialog), so every call runs on a thread.

use crate::syspage::{apply, argv, row, run_with_input, say, Data, Prompt, Row, Shared, Tone};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    pub real: String,
    pub uid: u64,
    pub admin: bool,
    /// the one using this session
    pub me: bool,
}

const BUS: &str = "org.freedesktop.Accounts";

fn accounts(conn: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(conn, BUS, "/org/freedesktop/Accounts", BUS)
}

fn user_proxy(conn: &Connection, path: OwnedObjectPath) -> zbus::Result<Proxy<'static>> {
    Proxy::new(conn, BUS, path, "org.freedesktop.Accounts.User")
}

/// Login names of people (uid 1000 up to 60000) from a passwd file.
pub fn people(passwd: &str) -> Vec<String> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            ((1000..60000).contains(&uid)).then(|| f[0].to_string())
        })
        .collect()
}

/// Everyone AccountsService knows, plus the people in /etc/passwd
/// (AccountsService only caches users who logged in once).
pub fn list() -> Vec<User> {
    let read = || -> zbus::Result<Vec<User>> {
        let conn = Connection::system()?;
        let acc = accounts(&conn)?;
        let mut paths: Vec<OwnedObjectPath> = acc.call("ListCachedUsers", &())?;
        for name in people(&std::fs::read_to_string("/etc/passwd").unwrap_or_default()) {
            if let Ok(p) = acc.call::<_, _, OwnedObjectPath>("FindUserByName", &(name.as_str(),)) {
                if !paths.contains(&p) {
                    paths.push(p);
                }
            }
        }
        let me = std::env::var("USER").unwrap_or_default();
        let mut users: Vec<User> = paths
            .into_iter()
            .filter_map(|p| {
                let u = user_proxy(&conn, p).ok()?;
                let name: String = u.get_property("UserName").ok()?;
                Some(User {
                    me: name == me,
                    real: u.get_property("RealName").unwrap_or_default(),
                    uid: u.get_property("Uid").unwrap_or_default(),
                    admin: u.get_property::<i32>("AccountType").is_ok_and(|t| t == 1),
                    name,
                })
            })
            .collect();
        users.sort_by_key(|u| u.uid);
        Ok(users)
    };
    read().unwrap_or_default()
}

/// A call on a user, by name; polkit may ask for a password.
fn on_user<B>(name: &str, method: &str, body: &B) -> Result<(), String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let run = || -> zbus::Result<()> {
        let conn = Connection::system()?;
        let path: OwnedObjectPath = accounts(&conn)?.call("FindUserByName", &(name,))?;
        let _: Option<()> = user_proxy(&conn, path)?.call_with_flags(method, zbus::proxy::MethodFlags::AllowInteractiveAuth.into(), body)?;
        Ok(())
    };
    run().map_err(|e| e.to_string())
}

/// A call on AccountsService itself.
fn on_accounts<B, R>(method: &str, body: &B) -> Result<Option<R>, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let run = || -> zbus::Result<Option<R>> {
        let conn = Connection::system()?;
        accounts(&conn)?.call_with_flags(method, zbus::proxy::MethodFlags::AllowInteractiveAuth.into(), body)
    };
    run().map_err(|e| e.to_string())
}

/// A login name useradd takes: lowercase letter or _ first, then letters,
/// digits, _ or -, at most 32.
pub fn valid_login(n: &str) -> bool {
    let mut c = n.chars();
    n.len() <= 32
        && c.next().is_some_and(|f| f.is_ascii_lowercase() || f == '_')
        && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
}

/// The SHA-512 crypt of a password (AccountsService takes it hashed),
/// made by `openssl passwd`, the password going in on stdin.
pub fn hash_password(pw: &str) -> Result<String, String> {
    let h = run_with_input(&argv(&["openssl", "passwd", "-6", "-stdin"]), Some(&format!("{pw}\n")))?;
    let h = h.trim().to_string();
    if h.starts_with("$6$") {
        Ok(h)
    } else {
        Err("openssl passwd failed".into())
    }
}

/// Make a user: create, then the password (or "choose one at first login").
pub fn create(name: &str, real: &str, password: &str, admin: bool) -> Result<(), String> {
    on_accounts::<_, OwnedObjectPath>("CreateUser", &(name, real, admin as i32))?;
    if password.is_empty() {
        // 1: the user sets a password at the first login
        on_user(name, "SetPasswordMode", &(1i32,))
    } else {
        on_user(name, "SetPassword", &(hash_password(password)?.as_str(), ""))
    }
}

pub fn rows(users: &[User]) -> Vec<Row> {
    let t = crate::i18n::t;
    users
        .iter()
        .map(|u| {
            let label = if u.me { format!("{} {}", u.name, t("(you)")) } else { u.name.clone() };
            let kind = t(if u.admin { "administrator" } else { "standard" });
            let value = if u.real.is_empty() { kind.to_string() } else { format!("{kind}  {}", u.real) };
            row("user", &u.name, &label, value, if u.admin { Tone::On } else { Tone::Normal })
        })
        .collect()
}

pub fn key(p: &Shared, row: Option<&Row>, enter: bool, ch: Option<char>) -> Option<Prompt> {
    if ch == Some('a') {
        return Some(Prompt::new("u-name", "login name: "));
    }
    let r = row?;
    let user = match &p.lock().unwrap().data {
        Some(Data::Users(u)) => u.iter().find(|u| u.name == r.arg).cloned()?,
        _ => return None,
    };
    if (enter || ch == Some('d')) && user.me {
        say(p, crate::i18n::t("not on your own account: another administrator can do it"), true);
        return None;
    }
    if ch == Some('d') {
        let q = Prompt::new("u-delete", &crate::i18n::tf("delete {}? type yes (home folder kept) or all (home folder removed too): ", &[&user.name]));
        return Some(Prompt { parts: vec![user.name], ..q });
    }
    if enter {
        let (name, admin) = (user.name, !user.admin);
        apply(p, if admin { "now an administrator" } else { "now a standard user" }, move || on_user(&name, "SetAccountType", &(admin as i32)));
    }
    None
}

pub fn submit(p: &Shared, q: Prompt) -> Option<Prompt> {
    let t = q.text.trim().to_string();
    match q.tag {
        "u-name" if !valid_login(&t) => {
            say(p, crate::i18n::t("a login name is lowercase letters, digits, _ or -"), true);
            Some(q)
        }
        "u-name" => Some(q.then("u-real", "full name: ")),
        "u-real" if !crate::account::valid_name(&t) => {
            say(p, crate::i18n::t("a name cannot hold : or ,"), true);
            Some(q)
        }
        "u-real" => Some(q.then("u-pass", "password (empty: chosen at first login): ").secret()),
        "u-pass" => Some(q.then("u-admin", "administrator? (y/n): ")),
        "u-admin" => {
            let admin = t.starts_with(['y', 'Y', 'e', 'E']);
            let (name, real, pw) = (q.parts[0].trim().to_string(), q.parts[1].trim().to_string(), q.parts[2].clone());
            apply(p, "user added", move || create(&name, &real, &pw, admin));
            None
        }
        // removing the home folder too cannot be undone: the login name must be typed as well
        "u-delete" if t == "all" || t == crate::i18n::t("all") => {
            let name = q.parts[0].clone();
            Some(q.then("u-delete-all", &crate::i18n::tf("this removes {}'s files for good: type the login name to go on: ", &[&name])))
        }
        "u-delete-all" if t != q.parts[0] => {
            say(p, crate::i18n::t("the name did not match: nothing was deleted"), true);
            None
        }
        "u-delete" | "u-delete-all" if t == "yes" || t == crate::i18n::t("yes") || q.tag == "u-delete-all" => {
            let name = q.parts[0].clone();
            let files = q.tag == "u-delete-all";
            let uid = match &p.lock().unwrap().data {
                Some(Data::Users(u)) => u.iter().find(|u| u.name == name)?.uid as i64,
                _ => return None,
            };
            apply(p, "user deleted", move || on_accounts::<_, ()>("DeleteUser", &(uid, files)).map(|_| ()));
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_with_files_needs_the_name() {
        let p: Shared = std::sync::Arc::new(std::sync::Mutex::new(crate::syspage::Page { kind: crate::syspage::Kind::Users, data: None, msg: None, busy: false }));
        let q = Prompt { parts: vec!["ayse".into()], text: "all".into(), ..Prompt::new("u-delete", "") };
        let next = submit(&p, q).expect("asks for the name");
        assert_eq!(next.tag, "u-delete-all");
        assert_eq!(next.parts, ["ayse", "all"]);
        let wrong = Prompt { text: "ali".into(), ..next };
        assert!(submit(&p, wrong).is_none());
        let page = p.lock().unwrap();
        assert!(!page.busy, "nothing ran");
        assert!(page.msg.as_ref().is_some_and(|m| m.1));
    }

    #[test]
    fn login_names() {
        assert!(valid_login("ali"));
        assert!(valid_login("_svc-2"));
        assert!(!valid_login("Ali"));
        assert!(!valid_login("2ali"));
        assert!(!valid_login("a b"));
        assert!(!valid_login(""));
        assert!(!valid_login(&"a".repeat(33)));
    }

    #[test]
    fn people_from_passwd() {
        let p = "root:x:0:0::/root:/bin/bash\nozi:x:1000:1000:Ozi:/home/ozi:/bin/zsh\nnobody:x:65534:65534::/:/usr/bin/nologin\nayse:x:1001:1001::/home/ayse:/bin/bash\n";
        assert_eq!(people(p), ["ozi", "ayse"]);
    }

    #[test]
    fn hashes_without_touching_anything() {
        if crate::net::have("openssl") {
            let h = hash_password("correct horse").unwrap();
            assert!(h.starts_with("$6$") && h.len() > 50, "{h}");
        }
    }

    #[test]
    fn the_add_questions_in_order() {
        let page = crate::syspage::open(crate::syspage::Kind::Users);
        let mut q = Prompt::new("u-name", "login name: ");
        q.text = "Bad Name".into();
        assert_eq!(submit(&page, q.clone()).unwrap().tag, "u-name");
        q.text = "ayse".into();
        let mut q = submit(&page, q).unwrap();
        assert_eq!(q.tag, "u-real");
        q.text = "Ayşe Y".into();
        let mut q = submit(&page, q).unwrap();
        assert!(q.secret && q.tag == "u-pass");
        q.text = "pw".into();
        let q = submit(&page, q).unwrap();
        assert_eq!((q.tag, q.parts.clone()), ("u-admin", vec!["ayse".into(), "Ayşe Y".into(), "pw".into()]));
    }
}
