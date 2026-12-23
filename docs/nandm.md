# NaNDM: login, PAM and boot

NaNDM is a greetd greeter. greetd runs PAM and relays every question and
message to the greeter; NaNDM shows them. This page covers what that means
for passwords, second factors, security keys, accessibility, automatic
login and the boot splash. Try the screens without logging out:

    nandm --demo

The demo password is `nan`. Some demo user names play PAM conversations
that are hard to set up for real:

| user      | what it plays                                                        |
|-----------|----------------------------------------------------------------------|
| `expired` | password expired: current, new, new again (a mismatch asks again)    |
| `locked`  | pam_faillock: "account is locked", "2 minutes left", then a refusal  |
| `otp`     | password, then a one-time code (`123456`)                            |
| `key`     | pam_u2f's "Please touch the device." and a passwordless login       |
| `pin`     | a security key PIN (`1234`) and a touch                              |

## The PAM conversation

- **Prompts.** The password you type on the form answers the first
  password prompt. Any other prompt (a new password, a PIN, a code, or a
  question NaNDM does not know) opens a row under the form with PAM's own
  words and an input field labelled by kind: `current`, `new`, `again`,
  `pin`, `code`, `answer`. Prompts follow one another as long as PAM asks.
  The login password is never sent to a PIN, code or new-password prompt.
  An empty password field means "ask me": the first password prompt then
  shows as a row too (useful when a key or card comes first).
- **Messages.** PAM's info and error lines ("The account is locked due to
  3 failed logins.", "(2 minutes left to unlock)", "Your password will
  expire in 3 days") stay listed under the status line until the next
  attempt, errors in red. After a failure they stay, so the reason is still
  there next to "ACCESS DENIED".
- **Waiting on hardware.** A message that asks you to touch a key, insert
  a card or place a finger turns the status line into a highlighted bar.
  NaNDM draws it before answering greetd, then greetd waits for PAM; keys
  typed meanwhile are ignored. pam_u2f gives up after its own timeout.
- **Escape** cancels the attempt. **Secrets** (password, prompt answers and
  the JSON that carries them) are overwritten in memory after sending.

### Expired passwords

When a password has expired, PAM's account step answers `NEW_AUTHTOK_REQD`.
greetd 0.10 does not call `pam_chauthtok` after that, so no greeter on it can
change the password at login. NaNDM recognises the error, does not count it
as a wrong password, and says what to do: log in once on a text console
(ctrl+alt+f2), where `login` asks for a new password, then come back.

Stacks that ask for the new password inside authentication (SSSD's
`pam_sss` for LDAP / Active Directory accounts: "Password expired. Change
your password now.", then current / new / again) work fully at the NaNDM
form, and so will a greetd that calls `pam_chauthtok`.

Other refusals are told apart too: an expired account ("ask an
administrator"), account rules that refuse a correct password
(`pam_access`, `nologin`: "this account may not log in here") and
pam_faillock locks ("account locked", counted like a wrong password).

## Security keys, smartcards, one-time codes

NaNDM needs nothing of its own: add the module to greetd's PAM file.
`dist/pam.d-greetd-2fa.sample` has ready blocks for:

- pam_u2f instead of the password (`auth sufficient pam_u2f.so cue`
  before the `system-local-login` include) or as a second factor
  (`auth required pam_u2f.so cue` after it);
- pam_u2f with a FIDO2 PIN (`pinverification=1`);
- pam_pkcs11 smartcards (PIN prompt, "insert your smart card");
- pam_oath one-time codes.

Keep a root shell open on another TTY while you change
`/etc/pam.d/greetd`. Fingerprints (pam_fprintd) were already handled the
same way; `install.sh` adds it when fprintd is installed.

## Keyboard layout and language

Two rows in the login box, `keyboard` and `language` (or F3 / F4 from
anywhere), pick the layout and the language of the session you start.
`default` keeps the system's (localectl) or your own settings. The choice
is remembered with the last user.

The session gets `XKB_DEFAULT_LAYOUT` / `XKB_DEFAULT_VARIANT` (read by
most Wayland compositors), `NANDE_XKB_LAYOUT` / `NANDE_XKB_VARIANT`
(NaNDE prefers them to its config file) and `LANG`. Arch's
`/etc/profile.d/locale.sh` keeps a LANG that is already set, so the pick
survives the profile greetd sources. The greeter itself types with the
console keymap (`KEYMAP=` in vconsole.conf), shown at the right of the
password row.

The lists come from `/etc/nandm/config.toml`:

    layouts = ["tr", "tr(f)", "us", "de"]
    languages = ["tr_TR.UTF-8", "en_US.UTF-8"]

Without them: the system layout plus `us`, and the locales generated in
`/etc/locale.gen` plus `C.UTF-8`.

## Accessibility

- **F5 high contrast**: white and bright yellow on black, no rain, no red
  flashes, shaking or glitches.
- **F6 large text**: loads a big console font with `setfont` (the
  greeter's own VT only). It picks the first of `ter-v32b`, `ter-132b`,
  `ter-v28b`, `ter-128b` (`pacman -S terminus-font`), `latarcyrheb-sun32`,
  `solar24x32`, or `[accessibility] large_font`.

Both are remembered in `/var/cache/nandm/state`; `[accessibility]
high_contrast = true` / `large_text = true` turn them on at every start.

**Screen reader.** NaNDM does not speak; the console has a screen reader
already. speakup is the kernel's, espeakup gives it a voice:

    sudo pacman -S espeakup
    sudo systemctl enable --now espeakup

When speakup is loaded (`/sys/accessibility/speakup` exists) NaNDM keeps
the screen still, so there is no rain or glitch for it to read out; the
cursor sits in the field being typed. `[accessibility] screen_reader =
"on"` forces the still screen, `"off"` never.

## Automatic login

NaNDE settings, account page, `login screen` row: enter switches between
"asks for the password" and "automatic, no password at boot". It runs

    pkexec nandm --autologin on nande     # or: off

and polkit asks for an administrator password (pkexec's own default; no
polkit rule is installed). `nandm --autologin` writes greetd's
`[initial_session]` and keeps the rest of `/etc/greetd/config.toml` line
for line (the previous file is kept as `config.toml.nandm-bak`). It only
writes:

- the account of the user who ran pkexec (`PKEXEC_UID`, or `SUDO_UID`),
  and only a human account (uid 1000-59999 with a login shell);
- the command of an installed `wayland-sessions/*.desktop` entry, chosen
  by its id.

So the prompt can never be used to run a command as root or to log in as
someone else. greetd uses `initial_session` once per boot: logging out
shows NaNDM as usual. `nandm --autologin status` needs no root.

Automatic login skips the password, so the keyring (pam_gnome_keyring) is
not unlocked and anyone at the machine gets the session: use it on
machines only you can reach.

### Guest session (not built in)

A guest login needs an account whose home is thrown away and a PAM rule
that lets it in without a password. NaNDM does not create either: a rule
like that is a passwordless way in, so it should be an administrator's
deliberate choice. A recipe:

    sudo useradd -m -s /bin/bash guest && sudo passwd -l guest
    # /etc/pam.d/greetd, first auth line:
    auth  sufficient  pam_succeed_if.so user = guest quiet
    # a tmpfs home, wiped at every boot (/etc/fstab):
    tmpfs  /home/guest  tmpfs  size=1G,uid=guest,gid=guest,mode=0700  0 0

The guest then logs in from NaNDM with an empty password. It has no root
rights (keep it out of `wheel`), but it can use the network and anything
world-readable on the machine.

## Plymouth and the console font

greetd.service starts `After=plymouth-quit-wait.service`: Plymouth is gone
before NaNDM draws. By default Plymouth clears the screen when it quits,
which shows a flash of console text. `dist/plymouth-quit-retain-splash.conf`
is a drop-in for `plymouth-quit.service` that keeps the last splash frame
until NaNDM paints over it:

    sudo install -Dm644 dist/plymouth-quit-retain-splash.conf \
        /etc/systemd/system/plymouth-quit.service.d/retain-splash.conf
    sudo systemctl daemon-reload

It changes how Plymouth leaves, not the order of the units, so it cannot
make the boot wait. Also useful on the kernel command line: `quiet
loglevel=3 rd.udev.log_level=3 systemd.show_status=auto`, so no messages
are printed over the splash. Keep greetd on the VT Plymouth uses
(`[terminal] vt = 1`).

**HiDPI consoles.** The kernel picks an 8x16 font on most screens, which is
tiny at 2x scale. Set a big font for every console, the greeter included:

    sudo pacman -S terminus-font
    # /etc/vconsole.conf
    FONT=ter-132b

With the `sd-vconsole` (or `consolefont`) mkinitcpio hook it is loaded in
the initramfs, before Plymouth. F6 at the login screen does the same for
the greeter alone.

## Seats

NaNDM reads `XDG_SEAT` (logind sets it for greetd's greeter session). On
any seat but `seat0` it shows the seat in the header and remembers its
last user in `/var/cache/nandm/state-<seat>`, so two seats do not overwrite
each other's choice. Running a greeter on a second seat is greetd's part:
greetd drives one VT, and only seat0 has VTs, so a second seat needs its
own greetd instance with its own config, a kiosk compositor for the
greeter and a PAM line that puts the session on that seat; see
[MULTISEAT.md](MULTISEAT.md) and the samples in `dist/`. Remote use goes
through ssh and `nande --headless` instead of a network login screen; see
[REMOTE.md](REMOTE.md).
