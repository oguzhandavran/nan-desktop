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

#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMessageType {
    Visible,
    Secret,
    Info,
    Error,
}

#[derive(Deserialize, Debug)]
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
    fn send(&mut self, req: Request) -> io::Result<Response>;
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
    fn send(&mut self, req: Request) -> io::Result<Response> {
        let body = serde_json::to_vec(&req)?;
        self.stream.write_all(&(body.len() as u32).to_ne_bytes())?;
        self.stream.write_all(&body)?;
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
#[derive(Default)]
pub struct Demo;

pub const DEMO_PASSWORD: &str = "nan";

impl Backend for Demo {
    fn send(&mut self, req: Request) -> io::Result<Response> {
        Ok(match req {
            Request::CreateSession { .. } => Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Request::PostAuthMessageResponse { response } => {
                if response.as_deref() == Some(DEMO_PASSWORD) {
                    Response::Success
                } else {
                    Response::Error {
                        error_type: "auth_error".into(),
                        description: "authentication failed".into(),
                    }
                }
            }
            Request::StartSession { .. } | Request::CancelSession => Response::Success,
        })
    }

    fn is_demo(&self) -> bool {
        true
    }
}
