//! Minimal PAM client for the lock screen (no extra crates).

use std::ffi::{c_char, c_int, c_void, CStr, CString};

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

#[repr(C)]
struct PamConv {
    conv: extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int,
    appdata: *mut c_void,
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut c_void) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_setcred(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
    fn pam_strerror(pamh: *mut c_void, errnum: c_int) -> *const c_char;
}

extern "C" {
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn strdup(s: *const c_char) -> *mut c_char;
}

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_REFRESH_CRED: c_int = 0x0010;

/// Answers every prompt with the password; info/error messages get no reply.
extern "C" fn conversation(
    n: c_int,
    msgs: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata: *mut c_void,
) -> c_int {
    // Linux-PAM caps n at PAM_MAX_NUM_MSG (32); anything else is a broken caller
    if !(1..=32).contains(&n) || msgs.is_null() || resp.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: PAM passes `n` valid message pointers in `msgs` (Linux-PAM's
    // array-of-pointers layout), a writable `resp`, and `appdata` is the
    // NUL-terminated password buffer `authenticate` keeps alive for the
    // whole pam_start..pam_end span. The replies come from calloc and every
    // resp from strdup, both freed by PAM with free(3) as it requires.
    unsafe {
        let replies = calloc(n as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
        if replies.is_null() {
            return PAM_BUF_ERR;
        }
        let password = appdata as *const c_char;
        for i in 0..n as usize {
            let m = *msgs.add(i);
            if m.is_null() {
                continue;
            }
            let m = &*m;
            if m.msg_style == PAM_PROMPT_ECHO_OFF || m.msg_style == PAM_PROMPT_ECHO_ON {
                (*replies.add(i)).resp = strdup(password);
            }
        }
        *resp = replies;
    }
    PAM_SUCCESS
}

/// Blocking: PAM may sleep for seconds after a wrong password.
/// Only `auth` runs, like other screen lockers: the account was checked at
/// login, and a service file without an `account` line falls through to
/// pam_deny (that locked the user out once).
pub fn authenticate(service: &str, user: &str, password: &str) -> Result<(), String> {
    let service = CString::new(service).map_err(|e| e.to_string())?;
    let user = CString::new(user).map_err(|e| e.to_string())?;
    let mut secret = CString::new(password).map_err(|_| "invalid password".to_string())?.into_bytes_with_nul();
    let conv = PamConv { conv: conversation, appdata: secret.as_mut_ptr() as *mut c_void };
    let mut h: *mut c_void = std::ptr::null_mut();
    // SAFETY: every pointer handed to PAM is a live CString / local owned by
    // this frame; `h` is only used after pam_start set it and is ended once;
    // pam_strerror returns a static string or NULL, checked before reading.
    let result = unsafe {
        let mut rc = pam_start(service.as_ptr(), user.as_ptr(), &conv, &mut h);
        if rc == PAM_SUCCESS {
            rc = pam_authenticate(h, 0);
        }
        if rc == PAM_SUCCESS {
            // refresh e.g. kerberos tickets; failure here is not fatal
            pam_setcred(h, PAM_REFRESH_CRED);
        }
        let msg = if rc == PAM_SUCCESS {
            Ok(())
        } else {
            let s = pam_strerror(h, rc);
            Err(if s.is_null() { format!("pam error {rc}") } else { CStr::from_ptr(s).to_string_lossy().into_owned() })
        };
        if !h.is_null() {
            pam_end(h, rc);
        }
        msg
    };
    secret.iter_mut().for_each(|b| *b = 0);
    result
}
