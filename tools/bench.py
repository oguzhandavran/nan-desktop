#!/usr/bin/env python3
"""Performance check for NaNDE: frame time, key-to-screen latency, idle CPU, memory.

Starts a nested session on its own Xvfb (winit's X11 backend: no GPU, no
Wayland host needed, the same way tools/screens.py and tools/soak.py run in
CI), then:

  idle     the session sits still for --idle seconds: CPU share and memory
  load     panels open and close through `nande msg` for --load seconds;
           `nande msg perf` gives the frame times (build + submit, ms)
  latency  nan-probe (tools/bench) presses a key on its own window through
           zwp_virtual_keyboard_v1 and reads the repaint's presentation time

The numbers go to --out as JSON. With a baseline (tests/bench/baseline.json)
each one is compared; it fails when a value passes baseline * --factor plus
a small absolute slack, so only large regressions turn CI red.

    tools/bench.py                     measure and compare (exit 1 on a regression)
    tools/bench.py --update            write the measurement as the new baseline
    tools/bench.py --factor 3          looser limits (other hardware)
    tools/bench.py --runs 3            best of three sessions (a busy machine)

Needs a build (cargo build -p nande -p nan-bench; --bin-dir for another) and Xvfb.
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
BASELINE = ROOT / "tests" / "bench" / "baseline.json"

# metric -> absolute slack added to baseline * factor (all: lower is better)
SLACK = {
    "frame_ms_p50": 2.0,
    "frame_ms_p95": 4.0,
    "latency_ms_p50": 10.0,
    "latency_ms_p95": 20.0,
    "idle_cpu_pct": 5.0,
    "rss_mb": 30.0,
}

LOAD = ["launcher", "launcher", "dashboard", "dashboard", "help", "help", "calendar", "calendar",
        "workspace 2", "workspace 1", "notifications", "notifications", "clipboard", "clipboard"]


def rss_kb(pid: int) -> int:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0


def cpu_s(pid: int) -> float:
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def compare(now: dict, base: dict, factor: float) -> list:
    bad = []
    for key, slack in SLACK.items():
        if key not in now or key not in base:
            continue
        limit = base[key] * factor + slack
        mark = "ok"
        if now[key] > limit:
            mark = "REGRESSION"
            bad.append(key)
        print(f"  {key:16} {now[key]:9.2f}   baseline {base[key]:9.2f}   limit {limit:9.2f}   {mark}")
    return bad


def measure(a, bins: Path):
    """One session: the numbers, or an exit status when it went wrong."""
    nande, probe = bins / "nande", bins / "nan-probe"
    tmp = Path(tempfile.mkdtemp(prefix="nande-bench-"))
    home, run = tmp / "home", tmp / "run"
    (home / ".config/nande").mkdir(parents=True)
    run.mkdir(mode=0o700)
    (home / ".config/nande/config.toml").write_text('[general]\ncity = "Nowhere"\n')
    # Xvfb picks a free display number and writes it to the pipe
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
        "LANG": "C",
        "NANDE_TOUR": "0",
    }
    log = open(tmp / "nande.log", "w")
    proc = subprocess.Popen([str(nande)], env=env, stdout=log, stderr=log)
    result = {}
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

        def msg(line: str) -> str:
            r = subprocess.run([str(nande), "msg", *line.split()], env=menv, capture_output=True, text=True, timeout=10)
            return r.stdout

        time.sleep(3)  # let the start settle (wallpaper, bar, first frames)

        # idle
        c0, t0 = cpu_s(proc.pid), time.monotonic()
        time.sleep(a.idle)
        result["idle_cpu_pct"] = round((cpu_s(proc.pid) - c0) / (time.monotonic() - t0) * 100, 2)
        result["idle_rss_mb"] = round(rss_kb(proc.pid) / 1024, 1)

        # load
        msg("perf reset")
        end = time.monotonic() + a.load
        while time.monotonic() < end and proc.poll() is None:
            for line in LOAD:
                msg(line)
                time.sleep(0.1)
        perf = json.loads(msg("perf") or "{}")
        result.update({k: v for k, v in perf.items() if k.startswith("frame")})
        result["rss_mb"] = round(rss_kb(proc.pid) / 1024, 1)

        # latency
        r = subprocess.run([str(probe), "--samples", str(a.samples)], env=menv, capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            print(f"nan-probe failed: {r.stderr.strip()}", file=sys.stderr)
            return 2
        lat = json.loads(r.stdout)
        result.update({k: lat[k] for k in ("latency_ms_p50", "latency_ms_p95", "latency_ms_max", "key_ms_p50")})
        result["latency_lost"] = lat["lost"]
        if proc.poll() is not None:
            print(f"the session ended during the run; log: {tmp / 'nande.log'}", file=sys.stderr)
            return 1
    finally:
        proc.terminate()
        try:
            proc.wait(5)
        except subprocess.TimeoutExpired:
            proc.kill()
        xvfb.terminate()
    shutil.rmtree(tmp, ignore_errors=True)
    return result


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin-dir", default=str(ROOT / "target" / "debug"), help="where nande and nan-probe are")
    ap.add_argument("--out", default=str(ROOT / "target" / "bench.json"))
    ap.add_argument("--baseline", default=str(BASELINE))
    ap.add_argument("--factor", type=float, default=2.0, help="allowed ratio to the baseline")
    ap.add_argument("--idle", type=float, default=8, help="seconds of idle")
    ap.add_argument("--load", type=float, default=10, help="seconds of panel work")
    ap.add_argument("--samples", type=int, default=40, help="key presses for the latency")
    ap.add_argument("--runs", type=int, default=1, help="sessions to run; each number is the best of them")
    ap.add_argument("--update", action="store_true", help="write the result as the baseline")
    a = ap.parse_args()
    bins = Path(a.bin_dir).resolve()
    nande, probe = bins / "nande", bins / "nan-probe"
    for b in (nande, probe):
        if not b.exists():
            print(f"build first: {b} is missing (cargo build -p nande -p nan-bench)", file=sys.stderr)
            return 2

    runs = []
    for _ in range(a.runs):
        r = measure(a, bins)
        if isinstance(r, int):
            return r
        runs.append(r)
    # the best of the runs: other load on the machine only ever adds
    result = {k: min(r[k] for r in runs) for k in runs[0]}

    Path(a.out).parent.mkdir(parents=True, exist_ok=True)
    Path(a.out).write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
    print(json.dumps(result, indent=2, sort_keys=True))
    if a.update:
        Path(a.baseline).parent.mkdir(parents=True, exist_ok=True)
        Path(a.baseline).write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")
        print(f"baseline written: {a.baseline}")
        return 0
    if not Path(a.baseline).exists():
        print("no baseline yet (tools/bench.py --update)")
        return 0
    print(f"\ncompared with {a.baseline} (factor {a.factor}):")
    bad = compare(result, json.loads(Path(a.baseline).read_text()), a.factor)
    if result.get("latency_lost", 0) > a.samples // 4:
        print(f"  {result['latency_lost']} of {a.samples} key presses never reached the screen")
        bad.append("latency_lost")
    if bad:
        print("FAIL: " + ", ".join(bad))
        return 1
    print("ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
