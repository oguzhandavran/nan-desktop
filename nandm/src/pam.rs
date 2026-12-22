//! Reading the PAM conversation greetd relays: what a prompt asks for,
//! what an info line means, why authentication ended.
//!
//! PAM modules speak free text, often translated, so this is matching on
//! words. A wrong guess only changes a label or a hint, never what is sent,
//! except for one rule: the login password is only answered automatically
//! to a prompt that does not look like a PIN, a code or a new password.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    /// the login password ("Password:", "Parola:")
    Password,
    /// the old password during a change ("Current password:")
    Current,
    /// a new password ("New password:")
    New,
    /// the new password again ("Retype new password:")
    Confirm,
    /// a security key or smartcard PIN
    Pin,
    /// a one-time code (pam_oath, pam_google_authenticator, ...)
    Code,
    /// anything else
    Other,
}

fn has(t: &str, words: &[&str]) -> bool {
    words.iter().any(|w| t.contains(w))
}

const PASSWORD: &[&str] = &["password", "parola", "şifre", "passwort", "contraseña", "mot de passe", "passphrase", "kennwort"];

pub fn classify(text: &str) -> PromptKind {
    let t = text.to_lowercase();
    if has(&t, &["retype", "re-enter", "reenter", "again", "confirm", "repeat", "tekrar", "yeniden", "wiederholen", "répét", "retaper", "repita", "vuelva"]) {
        return PromptKind::Confirm;
    }
    if has(&t, &["new ", "new\t", "yeni", "neues", "nouveau", "nueva"]) && has(&t, PASSWORD) {
        return PromptKind::New;
    }
    if has(&t, &["current", "old ", "(current)", "mevcut", "eski", "aktuell", "actuel", "actual"]) && has(&t, PASSWORD) {
        return PromptKind::Current;
    }
    if has(&t, &["pin"]) && !has(&t, PASSWORD) {
        return PromptKind::Pin;
    }
    if has(&t, &["code", "otp", "one-time", "token", "verification", "kod", "doğrulama", "tan:"]) {
        return PromptKind::Code;
    }
    if has(&t, PASSWORD) || t.trim().is_empty() {
        return PromptKind::Password;
    }
    PromptKind::Other
}

/// May the password typed on the login form answer this prompt?
pub fn takes_login_password(kind: PromptKind) -> bool {
    kind == PromptKind::Password
}

/// pam_u2f's cue ("Please touch the device."), pam_pkcs11's
/// "insert your smartcard", fprintd's "Place your finger": the greeter
/// waits on hardware, so say it loudly.
pub fn is_device_cue(text: &str) -> bool {
    let t = text.to_lowercase();
    has(&t, &["touch", "dokun", "insert", "smart card", "smartcard", "yubikey", "security key", "token", "finger", "parmak", "berühr", "touchez", "toque"])
}

/// How an authentication attempt ended, from greetd's error description
/// (it names the PAM call and code, "pam_acct_mgmt: NEW_AUTHTOK_REQD")
/// and the PAM messages seen on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// a wrong password or code: counts toward the lockdown
    Denied,
    /// the password is right but has expired, and the PAM stack could not
    /// change it here (greetd only calls pam_chauthtok in newer builds)
    Expired,
    /// the account itself has expired
    AccountExpired,
    /// pam_faillock / pam_tally said the account is locked
    Locked,
    /// account checks refused a correct password (pam_access, nologin ...)
    NotAllowed,
    /// anything else greetd reports (not counted)
    Other,
}

pub fn failure(error_type: &str, description: &str, messages: &[String]) -> Failure {
    let d = description.to_lowercase();
    let said = messages.join("\n").to_lowercase();
    if d.contains("acct_expired") || said.contains("account has expired") || said.contains("account expired") {
        return Failure::AccountExpired;
    }
    if d.contains("new_authtok_reqd") || d.contains("authtok_expired") || d.contains("cred_expired") {
        return Failure::Expired;
    }
    if said.contains("locked") || said.contains("kilitli") || d.contains("maxtries") {
        return Failure::Locked;
    }
    if d.contains("pam_acct_mgmt") || d.contains("perm_denied") {
        return Failure::NotAllowed;
    }
    if error_type == "auth_error" {
        return Failure::Denied;
    }
    Failure::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts() {
        assert_eq!(classify("Password: "), PromptKind::Password);
        assert_eq!(classify("Parola: "), PromptKind::Password);
        assert_eq!(classify(""), PromptKind::Password);
        assert_eq!(classify("Current password:"), PromptKind::Current);
        assert_eq!(classify("(current) UNIX password:"), PromptKind::Current);
        assert_eq!(classify("New password:"), PromptKind::New);
        assert_eq!(classify("Yeni parola:"), PromptKind::New);
        assert_eq!(classify("Retype new password:"), PromptKind::Confirm);
        assert_eq!(classify("Reenter new Password:"), PromptKind::Confirm);
        assert_eq!(classify("Yeni parolayı tekrar girin:"), PromptKind::Confirm);
        assert_eq!(classify("Enter PIN for /dev/hidraw3:"), PromptKind::Pin);
        assert_eq!(classify("Smart card PIN: "), PromptKind::Pin);
        assert_eq!(classify("Verification code: "), PromptKind::Code);
        assert_eq!(classify("One-time password (OATH) for `ali':"), PromptKind::Code);
        assert_eq!(classify("Favourite colour?"), PromptKind::Other);
    }

    #[test]
    fn only_password_prompts_take_the_login_password() {
        for p in ["Password:", "Parola:"] {
            assert!(takes_login_password(classify(p)));
        }
        for p in ["Enter PIN for /dev/hidraw0:", "New password:", "Verification code:", "Retype new password:"] {
            assert!(!takes_login_password(classify(p)), "{p}");
        }
    }

    #[test]
    fn cues() {
        assert!(is_device_cue("Please touch the device."));
        assert!(is_device_cue("Please insert your smart card"));
        assert!(!is_device_cue("Last login: Mon"));
    }

    #[test]
    fn failures() {
        let none: [String; 0] = [];
        assert_eq!(failure("auth_error", "authentication failed", &none), Failure::Denied);
        assert_eq!(failure("auth_error", "pam_acct_mgmt: NEW_AUTHTOK_REQD", &none), Failure::Expired);
        assert_eq!(failure("auth_error", "pam_acct_mgmt: ACCT_EXPIRED", &none), Failure::AccountExpired);
        assert_eq!(failure("auth_error", "pam_acct_mgmt: PERM_DENIED", &none), Failure::NotAllowed);
        let locked = ["The account is locked due to 3 failed logins.".to_string()];
        assert_eq!(failure("auth_error", "authentication failed", &locked), Failure::Locked);
        assert_eq!(failure("error", "session already active", &none), Failure::Other);
    }
}
