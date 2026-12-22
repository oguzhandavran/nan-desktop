# Translating NaNDE

NaNDE's interface text lives in small TOML files, one per language. The
English text is the key, as in gettext: the code says `t("restart nande")` and
gets the line for the current language. A line a file does not have stays
English, so a half-done translation still works.

Built-in languages: English (the keys themselves), Turkish (`tr`), German
(`de`), Spanish (`es`) and French (`fr`). The files are in
`nande/data/i18n/`. `tr.toml` is the reference: every other built-in file
has exactly its keys.

## The file format

```toml
# a comment
"restart nande" = "nande neu starten"
"{} crashed and was closed" = "{} ist abgestürzt und wurde geschlossen"
```

- The key is the English text exactly as the code has it, spaces included.
  Many hint lines start or end with spaces, or use two or three spaces between
  items (`"enter open  esc close"`). Keep that spacing in the value: panels
  line text up by it.
- `{}` is a slot the code fills in (a name, a number, a path). The value must
  have the same number of `{}` as the key. They are filled in order, so a
  translation cannot move the second slot before the first. Word the sentence
  so the order stays.
- Keep key names (`enter`, `esc`, `tab`, `space`, `ctrl+s`, single letters),
  file paths, program and protocol names (`nmcli`, `cups.service`, `sftp://`)
  as they are.
- The interface is terse and terminal-like: short lowercase labels. Follow
  the casing of the key (a capitalized key such as `"No events"` gets a
  capitalized value).
- Some hint lines show what you can type, and the parser only knows English
  and Turkish words there. In the reminder and alarm hints (`tomorrow`,
  `daily`, `weekly`, `fri`, `15m`, `1h30m`), keep those words in English.
  Translate only the free text such as "tea" or "call".
- Day and month names (`"Mon"`, `"January"`, ...) translate chrono's English
  dates word by word. `"May"` is both the short and the long name.

## Adding a language for yourself

No build is needed. Put a file at

```
~/.config/nande/lang/<code>.toml
```

where `<code>` is the language code (`it`, `pt`, `nl`, ...). Then set the
language in `~/.config/nande/config.toml`:

```toml
[general]
language = "it"
```

Or leave it unset (or `"auto"`) and NaNDE picks the code from `LC_ALL`,
`LC_MESSAGES` or `LANG` (`it_IT.UTF-8` gives `it`). The user file is read
after the built-in one, so `~/.config/nande/lang/tr.toml` can also fix or
add single Turkish lines.

Start from a copy of `nande/data/i18n/tr.toml` (it has every key) and replace
the values.

## Adding a built-in language

1. Add `nande/data/i18n/<code>.toml` with every key of `tr.toml`, in the same
   order.
2. Add it to `BUILTIN` in `nande/src/i18n.rs`:
   `("it", include_str!("../data/i18n/it.toml")),`
3. Add the code to the `language` choice in `nande/src/settings.rs`, so the
   settings panel offers it.
4. Run the checks:

   ```sh
   tools/i18n-check.py
   cargo test -p nande i18n
   ```

The tests fail when a built-in file does not parse, has a key twice, has a
value with a different number of `{}` than its key, or has keys that differ
from `tr.toml`.

## Keeping files in step

`tools/i18n-check.py` (Python 3.11+, standard library only) prints, for every
language file:

- missing keys: lines added to `tr.toml` that the file does not have yet;
- extra keys: lines the file has but `tr.toml` does not (a typo, or text
  that left the code);
- slot mismatches: values whose `{}` count differs from the key.

Then it lists the literal strings passed to `t("...")` / `tf("...")` in
`nande/src` that no file has, which are new text waiting for a translation.
Labels the code passes as variables, such as settings labels and help rows,
cannot be found this way. Whoever adds such a label also adds it to
`tr.toml`.

Give it file paths to check only those (`tools/i18n-check.py ~/.config/nande/lang/it.toml`).
It exits with status 1 when any file has missing or extra keys or slot
mismatches.

When you add text to the code, add its key to `tr.toml` with the Turkish
line, and to the other built-in files. If you cannot translate it, use the
English text as the value. The tests only check that the keys match, so the
English line keeps the build green until a translator replaces it.

## A Weblate workflow (not set up yet)

[Weblate](https://weblate.org) reads and writes TOML files, so the files can
stay as they are. Setting up a hosted project needs the maintainer's account,
so this section only describes how it would fit:

- One Weblate component, file format "TOML file", file mask
  `nande/data/i18n/*.toml`.
- Weblate treats the key as the source string. The English text is both the
  key and the source, so the monolingual base would be an English file
  (`en.toml` with `"key" = "key"` lines, generated from `tr.toml` by a small
  script), or `tr.toml` as the template.
- Add a check that values keep the `{}` count. Weblate has a placeholder
  check: configure the regex `\{\}`.
- Weblate pushes its changes as commits or pull requests. The `cargo test`
  checks and `tools/i18n-check.py` then run on them like on any other change.
- A new language added in Weblate still needs the `BUILTIN` line and the
  settings choice (steps 2 and 3 above) to ship as built-in. Until then
  users can drop its file into `~/.config/nande/lang/`.
