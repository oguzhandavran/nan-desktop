# Configuration

NaNDE reads `~/.config/nande/config.toml` and applies it again whenever the
file is saved. Every key is optional; the full list is in
`man 5 nande.toml`. `nande check` reads the file the way the session does
and says what is wrong, without starting anything.

```toml
[general]
terminal = "nanterm"
mod = "super"          # or "alt"
city = "Istanbul"      # for the weather
autostart = ["nm-applet"]
xdg_autostart = "user" # also start ~/.config/autostart entries

[[rule]]
app_id = "firefox"
workspace = 2

[[rule]]
app_id = "pavucontrol"
float = true

[[bind]]
keys = "mod+shift+b"
exec = "firefox"

[[bind]]
keys = "mod+F2"
action = "tour"
```

## Themes

`general.theme` names a theme; `nan` is the default dark green and white.
GTK and Qt programs follow the theme's colours and font where they can.

## Languages

NaNDE's own text follows `LANG`. Translations live in
`nande/data/i18n/*.toml`; `docs/TRANSLATING.md` explains how to add one.
