//! greetd IPC: length-prefixed (native-endian u32) JSON over the GREETD_SOCK unix socket.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

#[derive(Serialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    CreateSession { username: String },
    PostAuthMessageResponse { response: Option<String> },
    StartSession { cmd: Vec<String>, env: Vec<String> },
    CancelSession,
}

impl Request {
    /// Overwrite a secret answer once it has been sent.
    pub fn wipe(&mut self) {
        if let Request::PostAuthMessageResponse { response: Some(s) } = self {
            wipe(s);
        }
    }
}

/// Zero a string's bytes before freeing it (best effort: the optimizer
/// cannot drop the writes because the buffer is observed afterwards).
pub fn wipe(s: &mut String) {
    let mut bytes = std::mem::take(s).into_bytes();
    wipe_bytes(&mut bytes);
}

pub fn wipe_bytes(b: &mut [u8]) {
    for x in b.iter_mut() {
        *x = 0;
    }
    std::hint::black_box(&b);
}

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Success,
    Error {
        error_type: String,
        description: String,
    },
    AuthMessage {
        auth_message_type: AuthMessageType,
        auth_message: String,
    },
}

/// The largest greetd reply accepted.
const MAX_REPLY: usize = 1 << 20;

/// One greetd reply body.
pub fn decode(body: &[u8]) -> io::Result<Response> {
    Ok(serde_json::from_slice(body)?)
}

pub trait Backend {
    fn send(&mut self, req: &Request) -> io::Result<Response>;
    fn is_demo(&self) -> bool {
        false
    }
}

/// Real greetd connection.
pub struct Greetd {
    stream: UnixStream,
}

impl Greetd {
    pub fn connect() -> io::Result<Self> {
        let path = std::env::var("GREETD_SOCK").map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "GREETD_SOCK is not set: run nandm from greetd, or use --demo to try it",
            )
        })?;
        Ok(Self {
            stream: UnixStream::connect(path)?,
        })
    }
}

impl Backend for Greetd {
    fn send(&mut self, req: &Request) -> io::Result<Response> {
        let mut body = serde_json::to_vec(req)?;
        let sent = self
            .stream
            .write_all(&(body.len() as u32).to_ne_bytes())
            .and_then(|_| self.stream.write_all(&body));
        // the JSON may hold a password
        wipe_bytes(&mut body);
        sent?;
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len)?;
        let len = u32::from_ne_bytes(len) as usize;
        // greetd's replies are a few hundred bytes; a bogus length must not allocate gigabytes
        if len > MAX_REPLY {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("greetd reply of {len} bytes")));
        }
        let mut buf = vec![0u8; len];
        self.stream.read_exact(&mut buf)?;
        decode(&buf)
    }
}

/// Fake backend for trying the UI in any terminal. Password is "nan".
/// A few user names play PAM conversations that are hard to set up for
/// real: "expired" (password change at login), "locked" (pam_faillock),
/// "otp" (a second factor, code 123456), "key" (pam_u2f touch cue),
/// "pin" (a security key PIN before the password; PIN 1234).
#[derive(Default)]
pub struct Demo {
    user: String,
    step: u8,
    answers: Vec<String>,
}

pub const DEMO_PASSWORD: &str = "nan";

fn ask(secret: bool, text: &str) -> Response {
    Response::AuthMessage {
        auth_message_type: if secret { AuthMessageType::Secret } else { AuthMessageType::Visible },
        auth_message: text.into(),
    }
}

fn tell(error: bool, text: &str) -> Response {
    Response::AuthMessage {
        auth_message_type: if error { AuthMessageType::Error } else { AuthMessageType::Info },
        auth_message: text.into(),
    }
}

fn denied() -> Response {
    Response::Error {
        error_type: "auth_error".into(),
        description: "authentication failed".into(),
    }
}

impl Demo {
    /// The reply after `step` answers (or acknowledgements) so far.
    fn next(&mut self) -> Response {
        let ans = self.answers.clone();
        let a = |i: usize| ans.get(i).map(String::as_str).unwrap_or("");
        let pw_ok = |i: usize| a(i) == DEMO_PASSWORD;
        let r = match (self.user.as_str(), self.step) {
            ("expired", 0) => ask(true, "Password:"),
            ("expired", 1) if !pw_ok(0) => denied(),
            ("expired", 1) => tell(true, "You are required to change your password immediately (password expired)."),
            ("expired", 2) => ask(true, "Current password:"),
            ("expired", 3) => ask(true, "New password:"),
            ("expired", 4) => ask(true, "Retype new password:"),
            ("expired", _) if a(2) != DEMO_PASSWORD => Response::Error {
                error_type: "auth_error".into(),
                description: "pam_chauthtok: AUTHTOK_ERR".into(),
            },
            ("expired", _) if a(3).is_empty() || a(3) != a(4) => {
                // the acknowledgement of this message stands in for answer 1
                self.step = 2;
                self.answers.truncate(1);
                return tell(true, "Sorry, passwords do not match.");
            }
            ("expired", _) => Response::Success,
            ("locked", 0) => tell(true, "The account is locked due to 3 failed logins."),
            ("locked", 1) => tell(true, "(2 minutes left to unlock)"),
            ("locked", 2) => ask(true, "Password:"),
            ("locked", _) => denied(),
            ("otp", 0) => ask(true, "Password:"),
            ("otp", 1) if !pw_ok(0) => denied(),
            ("otp", 1) => ask(false, "Verification code: "),
            ("otp", _) if a(1) == "123456" => Response::Success,
            ("otp", _) => denied(),
            ("key", 0) => tell(false, "Please touch the device."),
            ("key", _) => Response::Success,
            ("pin", 0) => ask(true, "Enter PIN for /dev/hidraw3:"),
            ("pin", 1) if a(0) != "1234" => denied(),
            ("pin", 1) => tell(false, "Please touch the device."),
            ("pin", _) => Response::Success,
            (_, 0) => ask(true, "Password:"),
            (_, _) if pw_ok(0) => Response::Success,
            _ => denied(),
        };
        self.step += 1;
        r
    }
}

impl Backend for Demo {
    fn send(&mut self, req: &Request) -> io::Result<Response> {
        Ok(match req {
            Request::CreateSession { username } => {
                self.user = username.clone();
                self.step = 0;
                self.answers.clear();
                self.next()
            }
            Request::PostAuthMessageResponse { response } => {
                self.answers.push(response.clone().unwrap_or_default());
                self.next()
            }
            Request::StartSession { .. } | Request::CancelSession => {
                self.step = 0;
                self.answers.clear();
                Response::Success
            }
        })
    }

    fn is_demo(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_clears() {
        let mut s = String::from("secret");
        wipe(&mut s);
        assert!(s.is_empty());
        let mut r = Request::PostAuthMessageResponse { response: Some("pw".into()) };
        r.wipe();
        assert!(matches!(r, Request::PostAuthMessageResponse { response: Some(ref s) } if s.is_empty()));
    }

    #[test]
    fn demo_default_user() {
        let mut d = Demo::default();
        assert!(matches!(d.send(&Request::CreateSession { username: "ozi".into() }).unwrap(), Response::AuthMessage { auth_message_type: AuthMessageType::Secret, .. }));
        assert_eq!(d.send(&Request::PostAuthMessageResponse { response: Some("nan".into()) }).unwrap(), Response::Success);
    }
}
