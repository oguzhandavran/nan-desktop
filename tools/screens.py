#!/usr/bin/env python3
"""Screenshot regression test for NaNDE panels.

Each case starts a nested NaNDE session (under Xvfb when there is no
display), opens panels with NANDE_DEBUG_OVERLAY, takes a screenshot and
compares it with tests/screens/<case>.png. The bar row is masked out
(clock, cpu); everything else must match within a small tolerance.

    tools/screens.py            compare, exit 1 on a difference
    tools/screens.py --update   write new reference images
    tools/screens.py help files only these cases

Needs: a debug build (cargo build -p nande), Xvfb, Pillow, and the VT323
font (fetched once into the fixture home).
"""

import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from PIL import Image, ImageChops

ROOT = Path(__file__).resolve().parent.parent
REFS = ROOT / "tests" / "screens"
BIN = ROOT / "target" / "debug" / "nande"
FONT_URL = "https://raw.githubusercontent.com/google/fonts/main/ofl/vt323/VT323-Regular.ttf"
CACHE = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "nande-screens"

# case -> (NANDE_DEBUG_OVERLAY words, LANG)
CASES = {
    "help": ("help", "C"),
    "help-tr": ("help", "tr_TR.UTF-8"),
    "files": ("files dir=FIXTURE sel=1", "C"),
    "editor": ("edit=FIXTURE/readme.md", "C"),
    "calendar": ("calendar", "C"),
    "lockfail": ("lock lockfail", "C"),
    "launcher": ("launcher query=zz", "C"),
}

BAR_PX = 40  # rows of pixels hidden from the comparison (the bar)
TOLERANCE = 0.002  # share of pixels allowed to differ


def font() -> Path:
    f = CACHE / "VT323-Regular.ttf"
    if not f.exists():
        CACHE.mkdir(parents=True, exist_ok=True)
        urllib.request.urlretrieve(FONT_URL, f)
    return f


def fixture_home(tmp: Path) -> Path:
    home = tmp / "home"
    (home / ".local/share/fonts").mkdir(parents=True)
    shutil.copy(font(), home / ".local/share/fonts/VT323-Regular.ttf")
    (home / ".config/nande").mkdir(parents=True)
    (home / ".config/nande/config.toml").write_text('[general]\ncity = "Nowhere"\n')
    files = home / "fixture"
    files.mkdir()
    stamp = time.mktime((2026, 1, 2, 12, 0, 0, 0, 0, -1))
    for name, text in [("notes.txt", "hello\n"), ("readme.md", "# readme\nsome text\n"), ("data.csv", "a,b\n1,2\n")]:
        p = files / name
        p.write_text(text)
        os.utime(p, (stamp, stamp))
    (files / "folder").mkdir()
    os.utime(files / "folder", (stamp, stamp))
    os.utime(files, (stamp, stamp))
    return home


def shoot(case: str, tmp: Path, display: str) -> Path:
    words, lang = CASES[case]
    home = fixture_home(tmp / case)
    run = tmp / case / "run"
    run.mkdir(mode=0o700)
    env = {
        "HOME": str(home),
        "XDG_RUNTIME_DIR": str(run),
        "DISPLAY": display,
        "PATH": os.environ.get("PATH", ""),
        "LANG": lang,
        "USER": "tester",
        "NANDE_TEST_TIME": "2026-01-02 12:00",
        "NANDE_DEBUG_OVERLAY": words.replace("FIXTURE", str(home / "fixture")) + " shotnow",
    }
    log = tmp / case / "nande.log"
    with open(log, "w") as out:
        subprocess.run(["timeout", "10", str(BIN)], env=env, stdout=out, stderr=out)
    shots = sorted((home / "Pictures/Screenshots").glob("*.png"))
    if not shots:
        tail = "\n".join(log.read_text(errors="replace").splitlines()[-15:])
        raise RuntimeError(f"{case}: no screenshot taken; the session said:\n{tail}")
    return shots[-1]


def masked(img: Image.Image) -> Image.Image:
    img = img.convert("RGB")
    img.paste((0, 0, 0), (0, 0, img.width, BAR_PX))
    return img


def compare(new: Path, ref: Path) -> float:
    a, b = masked(Image.open(new)), masked(Image.open(ref))
    if a.size != b.size:
        return 1.0
    diff = ImageChops.difference(a, b).convert("L").point(lambda v: 255 if v > 24 else 0)
    return diff.histogram()[255] / (a.width * a.height)


def main() -> int:
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    update = "--update" in sys.argv
    cases = args or list(CASES)
    if not BIN.exists():
        print("build first: cargo build -p nande", file=sys.stderr)
        return 2
    xvfb = None
    display = os.environ.get("DISPLAY")
    if not display:
        display = ":77"
        xvfb = subprocess.Popen(["Xvfb", display, "-screen", "0", "1600x900x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)
    failed = []
    try:
        with tempfile.TemporaryDirectory() as t:
            tmp = Path(t)
            REFS.mkdir(parents=True, exist_ok=True)
            for case in cases:
                shot = shoot(case, tmp, display)
                ref = REFS / f"{case}.png"
                if update or not ref.exists():
                    shutil.copy(shot, ref)
                    print(f"{case}: reference written")
                    continue
                share = compare(shot, ref)
                ok = share <= TOLERANCE
                print(f"{case}: {'ok' if ok else 'DIFFERS'} ({share:.4%} of pixels)")
                if not ok:
                    out = ROOT / "target" / "screens"
                    out.mkdir(parents=True, exist_ok=True)
                    shutil.copy(shot, out / f"{case}.png")
                    failed.append(case)
    finally:
        if xvfb:
            xvfb.terminate()
    if failed:
        print(f"new images in target/screens/: {' '.join(failed)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
