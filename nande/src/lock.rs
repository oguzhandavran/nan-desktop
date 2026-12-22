//! Lock screen: an opaque grid over every screen, password checked by PAM
//! on a worker thread. While locked, clients get no input and are not drawn.

use std::time::Instant;

use smithay::reexports::calloop::channel::Sender;

pub const PAM_SERVICE: &str = "nande";

pub struct Lock {
    pub input: String,
    pub busy: bool,
    pub fails: u32,
    pub error: Option<(String, Instant)>,
    pub since: Instant,
    /// the fingerprint reader, claimed while locked (fprintd)
    pub finger: Option<crate::fingerprint::Finger>,
}

impl Lock {
    pub fn new() -> Self {
        Self { input: String::new(), busy: false, fails: 0, error: None, since: Instant::now(), finger: None }
    }

    /// Lock, and listen for a finger too when there is a reader with prints.
    pub fn with_finger(tx: Option<Sender<Result<(), String>>>) -> Self {
        let mut l = Self::new();
        if let Some(tx) = tx {
            let user = std::env::var("USER").unwrap_or_default();
            l.finger = Some(crate::fingerprint::start(user, tx));
        }
        l
    }

    /// Start a PAM check; the result arrives on `tx`.
    pub fn submit(&mut self, user: String, tx: Sender<Result<(), String>>) {
        if self.busy || self.input.is_empty() {
            return;
        }
        self.busy = true;
        let password = std::mem::take(&mut self.input);
        std::thread::spawn(move || {
            let mut password = password;
            let service = if std::path::Path::new("/etc/pam.d/nande").exists() { PAM_SERVICE } else { "login" };
            let r = crate::pam::authenticate(service, &user, &password);
            // best effort: scrub the copy we own
            // SAFETY: zero bytes are valid UTF-8, so the String stays well-formed
            unsafe { password.as_bytes_mut().iter_mut().for_each(|b| *b = 0) };
            let _ = tx.send(r);
        });
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, so the String stays well-formed
        unsafe { self.input.as_bytes_mut().iter_mut().for_each(|b| *b = 0) };
    }
}
