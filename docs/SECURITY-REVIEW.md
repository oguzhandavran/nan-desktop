# Security review

Review of the workspace as of December 2026 (nande, nandm, nanterm 0.2.0):
every `unsafe` block, the `nande msg` IPC socket, the polkit agent and what
the desktop asks polkit for, and fuzzing of the parsers that read outside
data. Fixes made during the review are marked **fixed**. Line numbers are
the ones at the time of the review.

## 1. `unsafe` blocks

`grep -rn unsafe */src` finds 14 blocks, all in nande and nanterm (nandm
has none). Each now carries a `// SAFETY:` comment.

| Where | What | Verdict |
|---|---|---|
| `nande/src/pam.rs` `conversation` | C callback: allocates PAM replies with `calloc`, fills each prompt's answer with `strdup(password)` | **fixed.** Linux-PAM passes `n` message pointers (array-of-pointers layout, `n <= PAM_MAX_NUM_MSG` = 32). Before, a negative `n` made `n as usize` huge, so the loop ran past the arrays. The callback now returns `PAM_CONV_ERR` for `n` outside `1..=32` or null `msgs`/`resp`/`appdata`, and skips null message pointers. PAM frees the memory with `free(3)`, which matches `calloc`/`strdup`. |
| `nande/src/pam.rs` `authenticate` | `pam_start` / `pam_authenticate` / `pam_setcred` / `pam_end` | Sound. Every pointer is a `CString` or a local that outlives the PAM handle. `appdata` points into `secret` (NUL-terminated, kept until after `pam_end`, then zeroed). `h` is used only after `pam_start` and ended once. `pam_strerror`'s result is checked for NULL before `CStr::from_ptr`. The extern signatures match `<security/pam_appl.h>`. |
| `nande/src/lock.rs:48, :57` | `String::as_bytes_mut` to zero the password | Sound: all-zero bytes are valid UTF-8, so the `String` invariant holds. It is a best-effort scrub, and copies made by PAM or the allocator are out of reach. |
| `nande/src/capture.rs:241` | `copy_nonoverlapping` into a client's wl_shm buffer for screencopy | **fixed.** The client chooses the buffer's `offset`. Before, `ptr.add(offset)` ran even when `offset > len`, and pointing past the allocation is undefined behaviour even when 0 bytes are copied. Now the offset is checked first (`offset <= len`, `n <= len - offset`) and the frame fails otherwise. `crop` is our own Vec, so the ranges cannot overlap. |
| `nande/src/tasks.rs:287` | `kill(2)` from the task manager | Memory-safe (plain integers). **fixed:** a TOCTOU problem. The pid was read when the confirmation was asked, and by the time the user pressed `y` the process could have ended and its pid been reused by another of the user's processes. The process start time (`/proc/<pid>/stat` field 22) is now recorded with the question, and the signal is sent only if it still matches. |
| `nande/src/record.rs:60` | `kill(child, SIGINT)` to stop wf-recorder | Sound: it is our own `Child`, not yet waited for, so the pid cannot have been reused. |
| `nande/src/main.rs:223` | `set_var` for `XCURSOR_*` | Sound: this runs at startup before any thread is spawned. |
| `nande/src/theme.rs:116` | `set_var("NANDE_PALETTE")` on every theme load | **Accepted risk.** `setenv` races with `getenv` running at the same moment in C code on another thread (Mesa, libinput, glibc). Rust's own `env::var` takes std's lock, but C code does not. The same pattern exists without an `unsafe` block (edition 2021) in `config.rs` `export_env`, `apply.rs` (NANDE_BG) and `apptheme.rs`. No crash has been seen. The proper fix is to keep these values in a `static` and pass them to children with `Command::env` at the spawn sites (`state.rs` `spawn*`, autostart, launcher), so the process environment is never written after startup. Tracked as a follow-up. It is a prerequisite for moving to edition 2024, where `set_var` becomes `unsafe`. |
| `nande/src/udev.rs:116` | `EGLDisplay::new(gbm)` | Sound: smithay requires the native display to outlive the EGL display. The `GbmDevice` (and the DRM fd under it) is stored in the backend struct next to the renderer. |
| `nande/src/udev.rs:119` | `GlesRenderer::new(context)` | Sound: the context is new and only made current on the main thread. |
| `nande/src/state.rs:1543` | `Generic<Display>::get_mut().dispatch_clients` | Sound: calloop makes `get_mut` unsafe because the IO source must not be dropped or replaced while registered. The display lives as long as the event loop and is never swapped. This is smithay's standard pattern. |
| `nanterm/src/main.rs:1024` | `slice::from_raw_parts(u32 pixels as u8)` | Sound: `u8` has alignment 1, the length is exactly `len * 4` bytes of the same allocation, and the allocation guarantees it fits in `isize`. |
| `nanterm/src/graphics.rs:540, :542` | `unsafe fn register` forwarding to alacritty's `Pty::register` | Sound: the trait method is `unsafe` because the source must stay alive while registered. `GfxPty` owns the `Pty`, and alacritty's event loop keeps the `GfxPty` for the registration's lifetime. |

The FFI declarations (`kill`, `calloc`, `strdup`, the PAM functions) match
their C prototypes on Linux (`pid_t` and `int` are `i32`).

## 2. IPC socket (`nande msg`)

Before the review, `nande/src/ipc.rs` bound
`$XDG_RUNTIME_DIR/nande-<display>.sock` with whatever mode the umask gave
it (normally 0755, so other users could not connect but could see the
socket). Without `XDG_RUNTIME_DIR` it fell back to the shared `/tmp`, where
another user could pre-create the path or replace it. Any local process of
the user can run every config action, including `exec`. That is intended:
it is the same trust boundary as the user's shell.

**Fixed:**
- The socket is `chmod 0600` right after `bind`. Only our uid can connect,
  because `connect(2)` needs write permission on the socket file.
- The directory must be a real directory (not a symlink) owned by our uid.
  It is created 0700 when missing. If it is open to others there is a
  warning, but the socket is still 0600.
- Without `XDG_RUNTIME_DIR`, the fallback is `/tmp/nande-<uid>` (0700),
  not `/tmp`.
- A request line is read through `take(64 KiB)`, so a client can no longer
  make the compositor buffer an endless line. The 5 s read timeout was
  already there.
- Tests: `ipc::tests::socket_is_private` and
  `ipc::tests::refuses_a_symlinked_dir`.

Not done: checking `SO_PEERCRED`. With 0600 inside a 0700 directory it
adds nothing for other users. root can connect either way.

## 3. polkit

`dist/` ships no polkit `.policy` actions, and none are needed. nande is
an **authentication agent** (`nande/src/polkit.rs`) and a polkit client
through `pkexec`, udisks, NetworkManager and AccountsService.

Agent:
- `BeginAuthentication` is reachable only by polkitd. The system bus
  policy `org.freedesktop.PolicyKit1.conf` allows sending on the
  `org.freedesktop.PolicyKit1.AuthenticationAgent` interface only from
  user `polkitd`, and the default system policy denies all other method
  calls. A rogue local process cannot open a password dialog this way.
- The password goes only to polkit's own helper (the socket-activated
  `/run/polkit/agent-helper.socket`, or the setuid
  `polkit-agent-helper-1`), together with the cookie. It is never logged.
  Control characters are filtered when typing, so a newline cannot inject
  a second line into the helper protocol.
- Identity choice: the session user if offered, otherwise the first
  `unix-user` (usually root). The dialog shows which user.
- Possible improvement (not a vulnerability): show `action_id` in the
  dialog, as GNOME's agent does in its details.

What nande asks polkit for:
- `pkexec chown` (files panel, owner change). **fixed:** the user name and
  path go after `--`, so a name or a file called `-R…` or `--reference=…`
  cannot become an option to a root `chown`.
- `pkexec chfn -f <name> <user>` (settings, account). The name is the
  value of `-f` and `account::valid_name` rejects `:`, `,` and newlines.
- `pkexec lpadmin …` (printers): arguments are built by nande from CUPS's
  own output.
- udisks mount and unmount, NetworkManager and AccountsService calls go
  over D-Bus and use those services' own polkit actions and defaults.

## 4. Parsers and fuzzing

Every parser that reads data nande did not write has a fuzz entry point in
`<crate>/src/fuzz.rs`:

| Target | Input |
|---|---|
| `nande::fuzz::config_toml` | `config.toml`: TOML, renamed-key migration, `Config::build` |
| `nande::fuzz::ipc_action` | `nande msg` lines and `[[bind]]` actions |
| `nande::fuzz::desktop_entry` | .desktop files: launcher, autostart, "open with" `Exec` expansion |
| `nande::fuzz::uri_list` | `text/uri-list` drops (and their round trip) |
| `nande::fuzz::daily_epub` | the daily epub: `container.xml`, the opf, the XHTML pages |
| `nande::fuzz::kanban`, `notes`, `reminders` | `kanban.md`, `notes.txt`, `reminders.txt` and clock durations |
| `nanterm::fuzz::graphics_stream` | the pty filter: text, DCS sixel and APC kitty sequences |
| `nanterm::fuzz::sixel`, `kitty` | sixel bodies; kitty commands including chunked transfers |
| `nanterm::fuzz::config_toml` | `nanterm.toml`, picture links, colours |
| `nandm::fuzz::config_toml`, `session_entry`, `greetd_reply` | `/etc/nandm/config.toml`, session .desktop files, greetd's JSON replies |

There are two ways to run them:
- `cargo test` runs each target over seeded random bytes and mutations of
  a small corpus. The seed is fixed, so a failure repeats. Raise the
  count with `NANDE_FUZZ_ITERS=1000000 cargo test fuzz`.
- `fuzz/` is a cargo-fuzz workspace: `cargo +nightly fuzz run
  nande_config_toml`, and `cargo +nightly fuzz list` for all 15 targets.
  Its `harness/` crates compile each binary crate's module tree as a
  library (`harness/gen.rs`), so the targets call the same functions.

Panics found and **fixed**:
- `reminders.rs` `duration`: `"142949672965m"` overflowed `i64` and then
  chrono's `NaiveDateTime + Duration` panicked. Durations now use checked
  arithmetic and are capped at a hundred years. Event reminder leads use
  `checked_sub_signed`.
- `clocks.rs` `parse_duration`: `u64` overflow on huge minutes or hours.
  Now uses checked arithmetic.
- `nanterm/src/graphics.rs` `raw`: kitty `s=`/`v=` were multiplied
  (`w * h * n`) before the `MAX_SIDE` check, which overflowed. The bounds
  are now checked first.

Other hardening found while reading the parsers:
- **fixed:** `daily.rs` passed member names from the epub's opf straight
  to `unzip -p book.epub <member>`. A name like `-d/somewhere` would have
  been read as an option. Names starting with `-` are now refused.
- **fixed:** nandm allocated whatever length greetd's reply header said
  (up to 4 GiB). Replies over 1 MiB are now an error. greetd runs as root,
  so this was robustness rather than a security boundary.

## 5. Follow-ups

- Stop writing the process environment after startup (see `theme.rs`
  above).
- Run the cargo-fuzz targets on a schedule with a persisted corpus (needs
  nightly in CI). The `fuzz` CI job builds them on every push.
- Show the polkit `action_id` in the agent dialog.
