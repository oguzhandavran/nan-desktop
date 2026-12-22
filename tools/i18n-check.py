#!/usr/bin/env python3
"""Check NaNDE translation files for translators.

For every language file in nande/data/i18n (or the files given as arguments)
this prints, compared with tr.toml (the reference):
  - missing keys (in tr.toml, not in the file)
  - extra keys (in the file, not in tr.toml; often a typo or a key that left the code)
  - lines whose value has a different number of {} slots than the key
Then it lists strings the code passes literally to t("...") / tf("...") that no
language file has yet.

Labels the code passes through t() as variables (settings labels, help rows)
cannot be found this way; the reference file holds those.

Usage: tools/i18n-check.py [file.toml ...]
Exit status 1 when a file has missing/extra keys or slot mismatches.
"""

import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
LANG_DIR = ROOT / "nande" / "data" / "i18n"
SRC_DIR = ROOT / "nande" / "src"
REFERENCE = "tr"

# t("..."), tf("...", ...), i18n::t("...") with Rust string escapes inside
CALL = re.compile(r'(?<![A-Za-z0-9_])tf?\(\s*"((?:[^"\\]|\\.)*)"')


def load(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def unescape(s):
    return s.replace('\\"', '"').replace("\\n", "\n").replace("\\t", "\t").replace("\\\\", "\\")


def code_keys():
    found = {}
    for path in sorted(SRC_DIR.rglob("*.rs")):
        if path.name == "i18n.rs":  # its own tests use made-up keys
            continue
        text = path.read_text(encoding="utf-8")
        for m in CALL.finditer(text):
            key = unescape(m.group(1))
            line = text.count("\n", 0, m.start()) + 1
            found.setdefault(key, f"{path.relative_to(ROOT)}:{line}")
    return found


def main(argv):
    files = [pathlib.Path(a) for a in argv] or sorted(LANG_DIR.glob("*.toml"))
    ref_path = LANG_DIR / f"{REFERENCE}.toml"
    ref = load(ref_path)
    bad = False
    known = set(ref)
    for path in files:
        code = path.stem
        try:
            table = load(path)
        except tomllib.TOMLDecodeError as e:
            print(f"[{code}] does not parse: {e}")
            bad = True
            continue
        known |= set(table)
        missing = [k for k in ref if k not in table] if path.resolve() != ref_path.resolve() else []
        extra = [k for k in table if k not in ref]
        slots = [(k, v) for k, v in table.items() if isinstance(v, str) and k.count("{}") != v.count("{}")]
        not_str = [k for k, v in table.items() if not isinstance(v, str)]
        print(f"[{code}] {len(table)} lines, {len(missing)} missing, {len(extra)} extra, {len(slots)} slot mismatches")
        for k in missing:
            print(f"  missing: {k!r}")
        for k in extra:
            print(f"  extra:   {k!r}")
        for k, v in slots:
            print(f"  slots:   {k!r} ({k.count('{}')}) -> {v!r} ({v.count('{}')})")
        for k in not_str:
            print(f"  not a string: {k!r}")
        bad |= bool(missing or extra or slots or not_str)

    untranslated = {k: where for k, where in code_keys().items() if k not in known}
    print(f"[code] {len(untranslated)} literal t()/tf() strings no file has")
    for k, where in sorted(untranslated.items(), key=lambda kv: kv[1]):
        print(f"  {where}: {k!r}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
