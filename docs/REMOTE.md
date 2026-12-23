# Remote desktop: `nande --headless` over VNC

NaNDE can run without a monitor and be used from another computer. The
design follows gnome-remote-desktop's "headless session" idea, in place of
XDMCP: the session runs on the remote machine, and only pixels and input
cross the wire, inside ssh.

    remote machine                           your machine
    ─────────────────                        ─────────────────
    nande --headless                         ssh -L 5901:...  ──┐
      virtual screen (GLES, render node)                        │ ssh
      VNC server on a 0600 Unix socket  ◄───────────────────────┘
                                             vncviewer localhost:5901

## What `--headless` does

- **No DRM master, no VT, no libseat.** One virtual screen (`HEADLESS-1`,
  1280x800 or `--size WxH`) is drawn with GLES into an offscreen texture on
  a GPU render node (`/dev/dri/renderD128`, or `NANDE_RENDER_NODE`). It can
  run beside a session on the local screen, as the same or another user.
- **A built-in VNC server** (RFB 3.3 to 3.8, Raw encoding, any true-colour
  pixel format, only what changed since the viewer's last frame) on a Unix
  socket: `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY-vnc.sock` by default, or
  `--vnc PATH`, or the socket systemd passes (`nande-vnc.socket`).
  `--vnc none` turns it off.
- **wlr-screencopy, wlr-virtual-pointer and virtual-keyboard** work as on a
  normal session, so `grim`, wayvnc or RustDesk can attach to the headless
  screen too (`WAYLAND_DISPLAY` from the log line "listening on").
- Keys arrive from viewers as X keysyms and are mapped to keys of the
  session's xkb layout (Turkish `ı`, `ğ`, `ş` included); the pointer is
  drawn into the picture.

## Security

- **Never on the network.** There is no TCP listener at all, not even on
  localhost. The socket is mode 0600 inside the user's 0700 runtime
  directory, and the server also checks the connecting process's uid
  (`SO_PEERCRED`) and refuses other users.
- **ssh does the login.** To reach the socket from another machine you log
  in with ssh (keys or password, PAM, your sshd rules), which forwards it.
- **The screen starts locked.** The lock screen asks for the account
  password (PAM service `nande`, the same as on the local screen) before
  anything shows, and the session locks again when the last viewer leaves.
  So even someone who can reach the socket sees only the lock screen.
- VNC's own password scheme (DES) is not offered: it is weak and the socket
  is already private. The VNC security type is "None" over the ssh tunnel.

## Setup with systemd (recommended)

Install the user units (`install.sh` does it) and enable the socket once,
on the remote machine:

    systemctl --user enable --now nande-vnc.socket

The first viewer starts `nande-headless.service` (1600x900; copy the unit to
`~/.config/systemd/user/` to change `--size`). For the socket to exist
while you are not logged in, let your user manager linger:

    sudo loginctl enable-linger $USER

From your machine:

    ssh -N -L 5901:/run/user/1000/nande-vnc.sock you@remote
    vncviewer localhost:5901          # TigerVNC; or gvncviewer, Remmina, ...

Use your uid on the remote machine in place of 1000 (`id -u`). Type your
password at the lock screen. The headless session keeps running after you
disconnect (locked); `systemctl --user stop nande-headless` ends it.

The unit clears `WAYLAND_DISPLAY` and `DISPLAY` and does not start
`nande-session.target` or import its environment into the user manager, so
it does not disturb a session on the local screen.

## By hand

    nande --headless --size 1920x1080 -c kitty

The log says where the socket is ("headless: VNC on ..."); the session's
children find it in `NANDE_VNC_SOCKET`. A one-off tunnel without units:

    ssh -t -L 5901:/run/user/1000/wayland-1-vnc.sock you@remote nande --headless

## Login through NaNDM?

Not needed for this: the person connecting has already logged in through
ssh, and the lock screen asks again. An unauthenticated "login screen over
the network" (what XDMCP did) is deliberately not offered.

## Limits

- One virtual screen; its size is fixed at start (no resize from the
  viewer).
- Raw encoding only: fine on a LAN, slow over a thin link (1600x900 is
  about 5.8 MB for a full frame, changes are sent as their bounding box).
- No clipboard sharing over VNC yet, no audio.
- Beside a local session of the same user, session-bus names
  (notifications, tray, portal dialogs) stay with whichever session
  started first; the other logs "notifications disabled".
- RDP: FreeRDP and gnome-remote-desktop are installed on some systems, but
  gnome-remote-desktop needs Mutter's remote-desktop D-Bus API and
  FreeRDP's shadow server needs X11. An RDP front end would sit on the
  same frame and input path as the VNC server (`nande/src/vnc.rs`).

## Testing it

    nande --headless --size 800x500 &           # inside another session
    grim -o HEADLESS-1 shot.png                  # with that WAYLAND_DISPLAY

`NANDE_HEADLESS_UNLOCKED=1` skips the lock for tests, and only for an
instance started from inside another session (nested); a unit or login
session always locks.
