//! Fingerprint unlock through fprintd (net.reactivated.Fprint on the system
//! bus), beside the password: the lock screen claims the reader while it is
//! up and a match unlocks like a right password. Login goes through PAM
//! (pam_fprintd in greetd's stack), so NaNDM needs nothing of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use smithay::reexports::calloop::channel::Sender;

const BUS: &str = "net.reactivated.Fprint";
const DEVICE: &str = "net.reactivated.Fprint.Device";
/// Wrong fingers before the reader is given up (the password still works).
const MAX_TRIES: u32 = 5;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum State {
    /// no reader, no prints, or fprintd not running
    #[default]
    Off,
    /// waiting for a finger
    Ready,
    /// a scan that did not count, and why ("try again", "too short", ..)
    Retry(String),
    /// gave up: the reason
    Failed(String),
}

/// What a VerifyStatus signal means for us.
#[derive(Debug, PartialEq)]
pub enum Step {
    Match,
    /// a wrong finger: count it, then scan again
    NoMatch,
    /// a bad scan: say why, keep waiting (scan again once `done`)
    Retry(&'static str),
    Fail(&'static str),
}

pub fn react(result: &str) -> Step {
    match result {
        "verify-match" => Step::Match,
        "verify-no-match" => Step::NoMatch,
        "verify-retry-scan" => Step::Retry("scan again"),
        "verify-swipe-too-short" => Step::Retry("swipe was too short"),
        "verify-finger-not-centered" => Step::Retry("center your finger"),
        "verify-remove-and-retry" => Step::Retry("lift your finger and try again"),
        "verify-disconnected" => Step::Fail("the reader was unplugged"),
        _ => Step::Fail("the reader failed"),
    }
}

/// A reader claimed for the lock screen. Dropping it lets the reader go.
pub struct Finger {
    pub state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    conn: Arc<Mutex<Option<(zbus::blocking::Connection, zbus::zvariant::OwnedObjectPath)>>>,
}

impl Finger {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for Finger {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some((conn, path)) = self.conn.lock().unwrap().take() {
            // on a thread: fprintd may be slow to answer
            std::thread::spawn(move || {
                if let Ok(dev) = zbus::blocking::Proxy::new(&conn, BUS, path, DEVICE) {
                    let _: zbus::Result<()> = dev.call("VerifyStop", &());
                    let _: zbus::Result<()> = dev.call("Release", &());
                }
                // ends the signal wait on the other thread
                let _ = conn.close();
            });
        }
    }
}

/// Start waiting for `user`'s finger; a match sends Ok on `tx`.
pub fn start(user: String, tx: Sender<Result<(), String>>) -> Finger {
    let f = Finger { state: Default::default(), stop: Default::default(), conn: Default::default() };
    let (state, stop, slot) = (f.state.clone(), f.stop.clone(), f.conn.clone());
    std::thread::spawn(move || {
        if let Err(e) = verify(&user, &tx, &state, &stop, &slot) {
            tracing::debug!("fingerprint: {e}");
            let mut s = state.lock().unwrap();
            // no reader or no prints is no error to show
            if *s != State::Off {
                *s = State::Failed(crate::i18n::t("the reader failed").into());
            }
        }
    });
    f
}

type Slot = Arc<Mutex<Option<(zbus::blocking::Connection, zbus::zvariant::OwnedObjectPath)>>>;

fn verify(user: &str, tx: &Sender<Result<(), String>>, state: &Mutex<State>, stop: &AtomicBool, slot: &Slot) -> zbus::Result<()> {
    let conn = zbus::blocking::Connection::system()?;
    let manager = zbus::blocking::Proxy::new(&conn, BUS, "/net/reactivated/Fprint/Manager", "net.reactivated.Fprint.Manager")?;
    let path: zbus::zvariant::OwnedObjectPath = manager.call("GetDefaultDevice", &())?;
    let dev = zbus::blocking::Proxy::new(&conn, BUS, path.clone(), DEVICE)?;
    let fingers: Vec<String> = dev.call("ListEnrolledFingers", &(user,))?;
    if fingers.is_empty() || stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    dev.call::<_, _, ()>("Claim", &(user,))?;
    *slot.lock().unwrap() = Some((conn.clone(), path));
    // unlocked while claiming: let it go at once
    if stop.load(Ordering::SeqCst) {
        let _: zbus::Result<()> = dev.call("Release", &());
        return Ok(());
    }
    let signals = dev.receive_signal("VerifyStatus")?;
    dev.call::<_, _, ()>("VerifyStart", &("any",))?;
    *state.lock().unwrap() = State::Ready;
    let mut tries = 0;
    for msg in signals {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok((result, done)) = msg.body().deserialize::<(String, bool)>() else { continue };
        let again = match react(&result) {
            Step::Match => {
                let _ = tx.send(Ok(()));
                break;
            }
            Step::NoMatch => {
                tries += 1;
                if tries >= MAX_TRIES {
                    *state.lock().unwrap() = State::Failed(crate::i18n::t("too many tries: use the password").into());
                    break;
                }
                *state.lock().unwrap() = State::Retry(crate::i18n::t("not recognized, try again").into());
                done
            }
            Step::Retry(why) => {
                *state.lock().unwrap() = State::Retry(crate::i18n::t(why).into());
                done
            }
            Step::Fail(why) => {
                *state.lock().unwrap() = State::Failed(crate::i18n::t(why).into());
                break;
            }
        };
        if again {
            dev.call::<_, _, ()>("VerifyStop", &())?;
            dev.call::<_, _, ()>("VerifyStart", &("any",))?;
        }
    }
    // let the reader go unless the lock already did
    if slot.lock().unwrap().take().is_some() {
        let _: zbus::Result<()> = dev.call("VerifyStop", &());
        let _: zbus::Result<()> = dev.call("Release", &());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses() {
        assert_eq!(react("verify-match"), Step::Match);
        assert_eq!(react("verify-no-match"), Step::NoMatch);
        assert_eq!(react("verify-swipe-too-short"), Step::Retry("swipe was too short"));
        assert_eq!(react("verify-disconnected"), Step::Fail("the reader was unplugged"));
        assert_eq!(react("verify-unknown-error"), Step::Fail("the reader failed"));
    }
}
