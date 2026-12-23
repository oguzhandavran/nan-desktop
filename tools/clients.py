#!/usr/bin/env python3
"""Integration test with real clients in a nested NaNDE session.

Starts a nested session on its own Xvfb, inside its own D-Bus session (so
single-instance apps cannot reach the desktop you are sitting at), then for
every client below that is installed: starts it with the session's
environment (WAYLAND_DISPLAY, and DISPLAY for XWayland, as the session gives
its own children: an autostart command writes them out),
waits for its window in `nande msg windows`, takes a screenshot (grim, when
there is one), closes it with `nande msg close` and checks the window went
and the session is still alive. Clients that are not installed are skipped.

    tools/clients.py                   every installed client
    tools/clients.py foot gtk4         only these
    tools/clients.py --list            what it knows

Electron: the `electron` client runs tools/electron-app with $ELECTRON,
`electron` or the newest electronNN on PATH (CI installs it with npm).

Writes target/clients/report.json and the screenshots next to it. Exit 1
when an installed client failed. X11 clients need xwayland-satellite. Needs a build (cargo build -p nande
-p nanterm; --bin-dir for another) and Xvfb.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# name -> (toolkit, program that must exist, command run in the session)
CLIENTS = {
    "nanterm": ("own", "nanterm", "nanterm"),
    "foot": ("terminal", "foot", "foot"),
    "alacritty": ("terminal", "alacritty", "alacritty"),
    "kitty": ("terminal", "kitty", "kitty -o confirm_os_window_close=0"),
    "gtk4": ("GTK 4", "gtk4-demo", "gtk4-demo"),
    "gtk3": ("GTK 3", "gtk3-demo", "gtk3-demo"),
    "zenity": ("GTK", "zenity", "zenity --info --text=nande"),
    "gnome-calculator": ("GTK 4", "gnome-calculator", "gnome-calculator"),
    "pavucontrol": ("GTK", "pavucontrol", "pavucontrol"),
    "thunar": ("GTK 3", "thunar", "thunar"),
    "qt-dolphin": ("Qt 6", "dolphin", "dolphin --new-window"),
    "qt-konsole": ("Qt 6", "konsole", "konsole"),
    "qt-kcalc": ("Qt", "kcalc", "kcalc"),
    "firefox": ("Firefox", "firefox", "firefox --no-remote --new-instance --profile PROFILE about:blank"),
    # ELECTRON: $ELECTRON, `electron` or a versioned electronNN; APP: tools/electron-app
    "electron": ("Electron", "ELECTRON", "ELECTRON --no-sandbox --ozone-platform=wayland APP"),
    "obsidian": ("Electron", "obsidian", "obsidian --no-sandbox --ozone-platform=wayland"),
    "xeyes": ("XWayland", "xeyes", "xeyes"),
    "xterm": ("XWayland", "xterm", "xterm"),
}

# how long a client may take to show its window, seconds
SLOW = {"firefox": 60, "qt-dolphin": 30, "thunar": 20, "electron": 40, "obsidian": 40}


def electron() -> str | None:
    """An Electron binary: $ELECTRON, then `electron`, then the newest electronNN on PATH."""
    if os.environ.get("ELECTRON") and shutil.which(os.environ["ELECTRON"]):
        return shutil.which(os.environ["ELECTRON"])
    if shutil.which("electron"):
        return shutil.which("electron")
    for n in range(60, 20, -1):
        if shutil.which(f"electron{n}"):
            return shutil.which(f"electron{n}")
    return None


def which(prog: str) -> str | None:
    return electron() if prog == "ELECTRON" else shutil.which(prog)


def leftovers(run: Path) -> None:
    """D-Bus activated services of the session (document portal, permission
    store, gvfs) outlive it: stop the ones with our runtime dir, then
    unmount what they left under it."""
    mine = f"XDG_RUNTIME_DIR={run}".encode()
    for env in Path("/proc").glob("[0-9]*/environ"):
        try:
            if mine in env.read_bytes().split(b"\0"):
                os.kill(int(env.parent.name), 15)
        except (OSError, ValueError):
            pass
    time.sleep(0.5)
    for line in Path("/proc/mounts").read_text().splitlines():
        point = line.split()[1]
        if point.startswith(str(run) + "/") and shutil.which("fusermount3"):
            subprocess.run(["fusermount3", "-uz", point], stderr=subprocess.DEVNULL)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("names", nargs="*")
    ap.add_argument("--bin-dir", default=str(ROOT / "target" / "debug"))
    ap.add_argument("--out", default=str(ROOT / "target" / "clients"))
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    if a.list:
        for name, (kit, prog, _) in CLIENTS.items():
            print(f"{name:18} {kit:10} {'installed' if which(prog) else '-'}")
        return 0
    unknown = [n for n in a.names if n not in CLIENTS]
    if unknown:
        print(f"unknown: {' '.join(unknown)} (--list)", file=sys.stderr)
        return 2
    bins = Path(a.bin_dir).resolve()
    nande = bins / "nande"
    if not nande.exists():
        print(f"build first: {nande} is missing", file=sys.stderr)
        return 2
    out = Path(a.out)
    out.mkdir(parents=True, exist_ok=True)

    tmp = Path(tempfile.mkdtemp(prefix="nande-clients-"))
    home, run = tmp / "home", tmp / "run"
    (home / ".config/nande").mkdir(parents=True)
    run.mkdir(mode=0o700)
    (home / ".config/nande/config.toml").write_text('[general]\ncity = "Nowhere"\nterminal = "nanterm"\n')
    rfd, wfd = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(wfd), "-screen", "0", "1280x800x24", "-nolisten", "tcp"],
                            pass_fds=(wfd,), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(wfd)
    with os.fdopen(rfd) as f:
        display = ":" + f.readline().strip()
    env = {
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(run),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "DISPLAY": display,
        "PATH": f"{bins}:{os.environ.get('PATH', '')}",
        "LANG": "C.UTF-8",
        "NANDE_TOUR": "0",
        # the apps talk Wayland to the nested session, not X to Xvfb
        "GDK_BACKEND": "wayland",
        "QT_QPA_PLATFORM": "wayland",
        "MOZ_ENABLE_WAYLAND": "1",
        # no gvfs FUSE mount under the private runtime dir: it outlives the
        # session's D-Bus and leaves a dead mount in /tmp
        "GVFS_DISABLE_FUSE": "1",
        "GIO_USE_VFS": "local",
    }
    cmd = [str(nande), "-c", f"env > {tmp / 'session.env'}"]
    if shutil.which("dbus-run-session"):
        cmd = ["dbus-run-session", "--"] + cmd
    log = open(tmp / "nande.log", "w")
    proc = subprocess.Popen(cmd, env=env, stdout=log, stderr=log)
    report = []
    try:
        sock = None
        for _ in range(100):
            time.sleep(0.2)
            sock = next((p.name for p in run.iterdir() if p.name.startswith("wayland-") and not p.name.endswith(".lock")), None)
            if sock or proc.poll() is not None:
                break
        if sock is None or proc.poll() is not None:
            print(f"the session did not start; log: {tmp / 'nande.log'}", file=sys.stderr)
            return 2
        menv = dict(env, WAYLAND_DISPLAY=sock)
        time.sleep(2)
        # what the session gives its children, with the toolkit choices on top
        # (never Xvfb's DISPLAY: X clients must reach the session's XWayland)
        cenv = dict(menv)
        cenv.pop("DISPLAY")
        senv = tmp / "session.env"
        for _ in range(50):
            if senv.exists() and senv.stat().st_size > 0:
                break
            time.sleep(0.2)
        time.sleep(0.2)
        for line in senv.read_text(errors="replace").splitlines() if senv.exists() else []:
            k, _, v = line.partition("=")
            if k in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XCURSOR_THEME", "XCURSOR_PATH"):
                cenv[k] = v
        children = []

        def msg(*words: str) -> str:
            r = subprocess.run([str(nande), "msg", *words], env=menv, capture_output=True, text=True, timeout=10)
            return r.stdout.strip()

        def windows() -> list:
            try:
                return json.loads(msg("windows") or "[]")
            except json.JSONDecodeError:
                return []

        for name in a.names or list(CLIENTS):
            kit, prog, line = CLIENTS[name]
            row = {"client": name, "toolkit": kit}
            missing = None if which(prog) else "not installed"
            if kit == "XWayland" and not shutil.which("xwayland-satellite"):
                missing = "no xwayland-satellite"
            if missing:
                row["result"] = missing
                report.append(row)
                print(f"{name:18} -  {missing}")
                continue
            line = line.replace("PROFILE", str(tmp / "ff-profile"))
            if prog == "ELECTRON":
                line = line.replace("ELECTRON", electron()).replace("APP", str(ROOT / "tools" / "electron-app"))
            (tmp / "ff-profile").mkdir(exist_ok=True)
            before = len(windows())
            t0 = time.monotonic()
            clog = open(out / f"{name}.log", "w")
            children.append(subprocess.Popen(line.split(), env=cenv, stdout=clog, stderr=clog, start_new_session=True))
            new = None
            while time.monotonic() - t0 < SLOW.get(name, 15):
                ws = windows()
                if len(ws) > before:
                    new = next((w for w in ws if w.get("focused")), ws[-1])
                    break
                time.sleep(0.25)
            if new is None:
                row["result"] = "FAIL: no window"
            else:
                row["seconds_to_window"] = round(time.monotonic() - t0, 2)
                row["app_id"] = new.get("app_id")
                row["geometry"] = new.get("geometry")
                time.sleep(1.5)  # let it draw
                if shutil.which("grim"):
                    shot = out / f"{name}.png"
                    subprocess.run(["grim", str(shot)], env=menv, timeout=10)
                    row["screenshot"] = str(shot)
                msg("close")
                gone = False
                for _ in range(40):
                    if len(windows()) <= before:
                        gone = True
                        break
                    time.sleep(0.25)
                row["result"] = "ok" if gone else "FAIL: window stayed after close"
            if proc.poll() is not None:
                row["result"] = "FAIL: the session ended"
            report.append(row)
            print(f"{name:18} {row['result']}  {row.get('app_id') or ''}  {row.get('seconds_to_window', '')}", flush=True)
            if proc.poll() is not None:
                break
            # a client that ignored the close: leave it, the next starts fresh
            while len(windows()) > before:
                msg("close")
                time.sleep(0.5)
                if len(windows()) > before:
                    break
    finally:
        for c in locals().get("children", []):
            if c.poll() is None:
                c.kill()
        proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            proc.kill()
        xvfb.terminate()
        leftovers(run)
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    failed = [r["client"] for r in report if r["result"].startswith("FAIL")]
    print(f"\nreport: {out / 'report.json'}")
    if failed:
        print(f"failed: {' '.join(failed)}; session log: {tmp / 'nande.log'}")
        return 1
    shutil.rmtree(tmp, ignore_errors=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
