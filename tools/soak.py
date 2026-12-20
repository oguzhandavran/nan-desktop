#!/usr/bin/env python3
"""Long session test: does NaNDE's memory or CPU creep up over hours?

Starts a nested session (under Xvfb when there is no display) and keeps it
busy through `nande msg`: panels open and close, workspaces switch,
terminals open and close. Every --every seconds it samples the compositor's
resident memory and CPU time into a CSV. At the end it fits a line through
the memory after the warm-up and fails when it grows faster than --max-mb-h.

    tools/soak.py --minutes 1440          the 24 hour run
    tools/soak.py --minutes 10            a quick look (default)

Needs a build (cargo build -p nande -p nanterm; --bin-dir for another), Xvfb for headless runs.
"""

import argparse
import csv
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# one round of work; panel toggles come in pairs so each round ends clean
ROUND = [
    "launcher", "launcher", "dashboard", "dashboard", "files", "files", "settings", "settings",
    "tasks", "tasks", "overview", "overview", "notifications", "notifications", "calendar", "calendar",
    "workspace 2", "terminal", "workspace 3", "terminal", "workspace 2", "close", "workspace 3", "close",
    "workspace 1", "help", "help", "clipboard", "clipboard", "weather", "weather",
]


def rss_kb(pid: int) -> int:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0


def cpu_s(pid: int) -> float:
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def slope(xs, ys):
    n = len(xs)
    if n < 2:
        return 0.0
    mx, my = sum(xs) / n, sum(ys) / n
    den = sum((x - mx) ** 2 for x in xs)
    return sum((x - mx) * (y - my) for x, y in zip(xs, ys)) / den if den else 0.0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--minutes", type=float, default=10)
    ap.add_argument("--every", type=float, default=10, help="seconds between samples")
    ap.add_argument("--warmup", type=float, default=0.2, help="share of the run ignored at the start")
    ap.add_argument("--max-mb-h", type=float, default=5.0, help="allowed memory growth, MB per hour")
    ap.add_argument("--csv", default=str(ROOT / "target" / "soak.csv"))
    ap.add_argument("--bin-dir", default=str(ROOT / "target" / "debug"), help="where nande and nanterm are")
    a = ap.parse_args()
    TARGET = Path(a.bin_dir).resolve()

    nande = TARGET / "nande"
    if not nande.exists():
        print(f"build first: {nande} is missing", file=sys.stderr)
        return 2
    tmp = Path(tempfile.mkdtemp(prefix="nande-soak-"))
    home, run = tmp / "home", tmp / "run"
    (home / ".config/nande").mkdir(parents=True)
    run.mkdir(mode=0o700)
    # nanterm opens fast and quits with its window: a cheap client to open and close
    (home / ".config/nande/config.toml").write_text('[general]\nterminal = "nanterm"\ncity = "Nowhere"\n')
    env = dict(os.environ, HOME=str(home), XDG_RUNTIME_DIR=str(run), PATH=f"{TARGET}:{os.environ.get('PATH', '')}")
    env.pop("WAYLAND_DISPLAY", None)
    xvfb = None
    if not env.get("DISPLAY"):
        env["DISPLAY"] = ":78"
        xvfb = subprocess.Popen(["Xvfb", ":78", "-screen", "0", "1600x900x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)
    log = open(tmp / "nande.log", "w")
    proc = subprocess.Popen([str(nande)], env=env, stdout=log, stderr=log)
    time.sleep(4)
    sock = next((p.name for p in run.iterdir() if p.name.startswith("wayland-") and not p.name.endswith(".lock")), None)
    if sock is None or proc.poll() is not None:
        print("the session did not start; log: " + str(tmp / "nande.log"), file=sys.stderr)
        return 2
    msg_env = dict(env, WAYLAND_DISPLAY=sock)

    def msg(line: str) -> None:
        subprocess.run([str(nande), "msg", *line.split()], env=msg_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)

    t0 = time.time()
    end = t0 + a.minutes * 60
    rows, rounds = [], 0
    next_sample = t0
    try:
        while time.time() < end and proc.poll() is None:
            for line in ROUND:
                msg(line)
                time.sleep(0.15)
            rounds += 1
            if time.time() >= next_sample:
                t = time.time() - t0
                rows.append((round(t, 1), rss_kb(proc.pid), round(cpu_s(proc.pid), 2), rounds))
                print(f"{t / 60:7.1f} min  rss {rows[-1][1] / 1024:7.1f} MB  cpu {rows[-1][2]:8.1f} s  rounds {rounds}", flush=True)
                next_sample += a.every
    finally:
        crashed = proc.poll() is not None
        proc.terminate()
        if xvfb:
            xvfb.terminate()
    Path(a.csv).parent.mkdir(parents=True, exist_ok=True)
    with open(a.csv, "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["seconds", "rss_kb", "cpu_s", "rounds"])
        w.writerows(rows)
    if crashed:
        print(f"the session ended during the run; log: {tmp / 'nande.log'}", file=sys.stderr)
        return 1
    keep = [r for r in rows if r[0] >= a.warmup * a.minutes * 60]
    growth = slope([r[0] / 3600 for r in keep], [r[1] / 1024 for r in keep])
    # CPU per round should stay flat too: compare the first and last thirds
    third = max(1, len(keep) // 3)
    def per_round(part):
        (t1, _, c1, r1), (t2, _, c2, r2) = part[0], part[-1]
        return (c2 - c1) / max(1, r2 - r1)
    cpu_first, cpu_last = per_round(keep[:third + 1]), per_round(keep[-third - 1:])
    print(f"\n{rounds} rounds, memory {growth:+.2f} MB/h after warm-up, cpu per round {cpu_first * 1000:.0f} -> {cpu_last * 1000:.0f} ms")
    print(f"samples: {a.csv}")
    bad = growth > a.max_mb_h or (cpu_first > 0 and cpu_last > cpu_first * 1.5 + 0.01)
    print("FAIL: memory or cpu creeps up" if bad else "ok")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
