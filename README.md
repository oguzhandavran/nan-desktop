# nan-desktop

An ASCII-world desktop for Linux, written in Rust:

- **NaNDM**: a display manager (a [greetd](https://sr.ht/~kennylevinsen/greetd/) greeter) that runs on the text console.
- **NaNDE**: a Wayland compositor (built on [Smithay](https://github.com/Smithay/smithay)) where everything the desktop draws itself is a character grid. Real Wayland and X11 apps still open in tiles.

One design language throughout: plain terminal UI (ASCII and thin box lines only)
in a dark green and white palette, Departure Mono pixel font. The rules are in [DESIGN.md](DESIGN.md);
what is next is in [ROADMAP.md](ROADMAP.md); the finished first and second phases are in [docs/ROADMAP-1.md](docs/ROADMAP-1.md) and [docs/ROADMAP-2.md](docs/ROADMAP-2.md).

## NaNDE

- Runs on a TTY (DRM/KMS, libinput, libseat) or nested in another compositor for development.
- Master/stack tiling snapped to the character grid, 9 workspaces, multiple monitors and hotplug.
- Floating windows (dialogs float on their own), mouse move/resize, minimize,
  fullscreen (also on the app's request, e.g. F11 or video players) and monocle.
- Window rules (app_id/title → workspace, float, fullscreen, sticky) and extra key bindings
  in `~/.config/nande/config.toml`, applied live when the file is saved.
- Bar with workspaces, live stats and weather; launcher; notification daemon; dashboard.
  When the bar is narrow, the least important parts (memory, weather, ...) drop out first.
  The wheel over the volume changes it; over the workspaces it walks through them.
- Now playing in the bar (MPRIS: Spotify, browsers, mpv, ...); click for a dropdown player:
  an audio visualizer (the output's monitor through `parec`), progress (click to seek), title,
  artist, prev/play/next and volume.
- Claude Code quota in the bar (5-hour and 7-day windows, reset times). Claude Code's statusline
  must be `nande-claude-statusline`, which saves the status JSON and passes it on.
- One cursor everywhere: NaNDE's pixel cursors, drawn for cursor-shape clients and written as the
  Xcursor theme `nande` (XCURSOR_THEME, and gsettings for GTK) for apps that draw their own.
- System tray (StatusNotifierItem): Discord, Steam, nm-applet, ... show up in the bar by name.
  Left click activates, right click opens the app's menu as a NaNDE panel, middle click is the
  secondary action.
- Calendar with events (`~/.config/nande/events.txt`), live weather panel (Open-Meteo).
- Wi-Fi, Bluetooth and volume in the bar, each with its own panel: `mod+i` wifi (scan, join, forget), `mod+b` bluetooth (search, pair, connect), `mod+v` sound (output/input device, volume, mute, port). Needs NetworkManager, BlueZ, pactl.
- Lock screen (PAM), power menu, media/volume/brightness keys with OSD.
- Idle: screen off, lock and suspend after configurable times; video players can hold
  it off (idle-inhibit). The screen locks before every suspend (logind). Low battery warning
  and suspend at a critical level.
- Screenshots (`print` region, `shift+print` window, `mod+print` screen) saved as PNG and
  copied to the clipboard; `grim`, OBS and screen sharing through xdg-desktop-portal-wlr work
  (wlr-screencopy).
- Notification history, do-not-disturb, actions (a click opens the app, other actions are buttons),
  progress bars (the `value` hint); clipboard history.
- Several keyboard layouts with a bar indicator; clipboard managers (data-control),
  pointer lock for games (pointer-constraints, relative-pointer), input methods (text-input v3,
  input-method v2), ext-idle-notify.
- A crash is logged to `~/.local/state/nande/crash.log` and reported at the next start.
- Touchpad tap, natural scrolling and 3/4-finger swipes.
- Background: Brian's Brain cellular automaton, or any picture dithered to ASCII
  (`~/.config/nande/wallpaper.jpg`).
- XWayland via `xwayland-satellite`.
- `mod+shift+r` restarts into a newly installed build without logging out.

| Keys (mod = super on a TTY, alt when nested) | |
|---|---|
| `mod+enter` / `mod+d` | terminal (in the focused terminal's folder) / launcher |
| `mod+j/k`, `mod+shift+j/k`, `mod+h/l`, `mod+space` | focus, swap, resize master, promote |
| `mod+1..9`, `mod+shift+1..9`, `mod+o` | workspace, move window, next screen |
| `mod+f`, mod+drag | float / move (left) and resize (right); a tiled window dropped on another tiled one swaps places with it (the target's frame turns yellow), dropped elsewhere it floats |
| `mod+shift+f`, `mod+t` | fullscreen, tabbed (one window at a time, the others as tabs) |
| `` mod+` ``, `mod+u`, `mod+shift+c` | scratchpad terminal, jump to urgent window, keep awake |
| `mod+shift+b`, `mod+backspace` | night light, previous workspace |
| `alt+tab`, `alt+shift+tab` | window switcher (recent first; release alt to switch) |
| `ctrl+Print` | start / stop screen recording (wf-recorder, desktop audio) |
| `mod+-`, `mod+=` (`mod+*` on tr), `mod+0` | smaller, bigger, default font |
| `mod+s` | settings: look, keyboard, mouse & touchpad, display, sound, network, notifications, power, apps, about; tab switches section, click a value to change it; live items (brightness, volume, power mode, night light, do not disturb, keep awake) apply at once, the rest go to config.toml |
| `mod+e` | files: browse, open, view text or pictures (i), edit in the built-in editor (e) or $EDITOR (E), open with (o), pack into zip / extract archive (a), bookmark folder (b, shared with GTK), copy/cut/paste, copy path (Y), trash (in the trash: r restores, d deletes for good), rename, new folder, filter (/), find below (f), terminal here, eject (u) |
| `ctrl+shift+esc` | tasks: running programs by cpu or memory, filter, end one |
| `mod+shift+x` | color picker: click a pixel, its `#rrggbb` is copied |
| `mod+p` | displays: resolution, rotation, placement, on/off (reverts in 15 s unless kept) |
| picture viewer | `i` on a picture in files, or "open" on a screenshot toast: ←/→ (wheel, click) previous/next in the folder, +/- (ctrl+wheel) zoom, 0 fit, 1 actual size, arrows pan when zoomed, d trash, esc / right click close; png, jpeg, webp, gif, bmp natively, AVIF/HEIC (heif-convert), SVG (rsvg-convert), RAW (dcraw_emu), TIFF and others (magick) when installed; i EXIF info, e crop / resize / brightness / contrast, saved as a new file |
| `edit [PATH]` action | built-in text editor (no path: notes file): shift+arrows select, ctrl+s save, ctrl+shift+s save as, ctrl+z/y undo/redo, ctrl+c/x/v, ctrl+f find, ctrl+g go to line, ctrl+k cut line, ctrl+shift+d duplicate, ctrl+d select word / add next match, alt+click add cursor, alt+shift+↑/↓ column cursors, F9 fold (ctrl+shift+[ / ], shift+F9 unfold all), esc close |
| `mod+shift+s` | pin the focused window (it floats) to every workspace, or unpin it |
| `mod+g` | workspace overview: all nine at once; enter or a click goes, shift+arrows carry a window |
| `mod+shift+Escape` | take shortcuts back from a VM / remote desktop that grabbed them |
| `mod+tab`, `mod+,` / `mod+.` | next layout (tile, bstack, grid, columns, scroll), fewer/more masters |
| `mod+arrows`, `mod+shift+arrows`, `mod+shift+h/l` | focus / swap in a direction, window size |
| `mod+m`, `mod+shift+m` | minimize, restore |
| `mod+a`, `mod+c`, `mod+w` | dashboard (quick toggles: 1-5 or click wifi, bluetooth, quiet, night light, awake), calendar, weather |
| `mod+i`, `mod+b`, `mod+v` | wifi, bluetooth, sound |
| `mod+shift+n`, `mod+shift+v`, `mod+n` | notifications, clipboard history, dismiss toast |
| `print`, `shift+print`, `mod+print` | screenshot: region, window, screen |
| `mod+shift+space`, `mod+F1` | next keyboard layout, all keys |
| `mod+esc`, `mod+shift+p` | lock, power menu |
| `mod+q`, `mod+shift+r`, `mod+shift+e` | close window, restart, quit |

Configuration: `~/.config/nande/config.toml` (written with comments on first start;
see [nande/data/config.toml](nande/data/config.toml)). `NANDE_*` environment variables
(`NANDE_MOD`, `NANDE_TERMINAL`, `NANDE_FONT`, `NANDE_FONT_SIZE`, `NANDE_BG`, `NANDE_CITY`,
`NANDE_XKB_LAYOUT`) override it.

## NaNDM

- Greeter for greetd with sessions from `wayland-sessions`, remembered user and session.
- Same colors as NaNDE (theme `nan` loads the palette into the console).
- Customisable in `/etc/nandm/config.toml` (theme, art, greeting, rain, borders);
  test with `nandm --demo --config /etc/nandm/config.toml`.
- After 3 wrong passwords: a lockdown screen that asks for an unlock pattern
  (`sudo nandm --set-pattern`), with escalating lockouts and an incident log.
  Note: this gate only protects the greeter, not other TTYs or ssh.

**NaNDM login extras.** NaNDM shows the whole PAM conversation: password-change prompts, PINs,
one-time codes, "touch your security key", and lockout messages, which stay on screen. F3/F4 pick
the keyboard layout and language for the session; F5 high contrast, F6 large text (remembered).
Automatic login is a row on NaNDE's account settings page (`pkexec nandm --autologin`). See
[docs/nandm.md](docs/nandm.md); try it with `nandm --demo` (users `expired`, `locked`, `otp`, `key`, `pin`).

## Build and install

Arch Linux packages: `rust greetd xwayland-satellite` (plus `wpctl`, `brightnessctl`,
`playerctl` for media keys, and a monospace font such as JetBrains Mono; Departure Mono or VT323 is used when installed in ~/.local/share/fonts). Wi-Fi, Bluetooth and sound panels use `nmcli`, `bluetoothctl` and `pactl`.

```sh
./install.sh
```

Packages: Arch (`dist/aur/`), Debian/Ubuntu (`dpkg-buildpackage -us -uc -b`), Fedora
(`dist/rpm/nan-desktop.spec`), Nix (`nix build github:oguzhandavran/nan-desktop`; NixOS:
`programs.nande.enable = true` from `nixosModules.default`). All install the same files as
`install.sh`; a staged install is `DESTDIR=/tmp/stage PREFIX=/usr NO_BUILD=1 ./install.sh`.
Details and the release process: [docs/PACKAGING.md](docs/PACKAGING.md). Manual pages:
`man nande`, `man 5 nande.toml`, `man 8 nandm`, `man nanterm`.

**Crash reports.** If NaNDE panics, a report (backtrace, version, kernel, GPU, last 200 log
lines) is written to `~/.local/state/nande/crashes/`. Nothing is sent anywhere; attach one to
an issue yourself if you want to help. Security notes: [docs/SECURITY-REVIEW.md](docs/SECURITY-REVIEW.md).

`nande check` reads config.toml the way the session does (and the theme it
names) and says what is wrong, without starting anything.

## Autostart

Commands in `autostart = [...]` start with the session. NaNDE can also start
the freedesktop autostart entries other desktops use: set
`xdg_autostart = "user"` (only `~/.config/autostart`) or `"all"` (also
`/etc/xdg/autostart`) in `[general]`. Entries hidden, limited to other desktops
(`OnlyShowIn`), tied to a GNOME setting (`AutostartCondition`) or whose program
is missing are skipped. `nande autostart all` lists what would start.

## Themes

`theme = "light"` under `[general]` (or in the settings panel) recolors the whole desktop:
`nan` (the default green), `light`, `amber`, `ice`, `mono`. A theme can also be a file of
role colors; copy `nande/data/theme.example.toml` and point `theme` at it. GTK apps
(with `theme_apps = true`) and nanterm follow.

## nanterm

NaNDE's own terminal, in the desktop's font and palette. Set `terminal = "nanterm"` in
`[general]` to make it the one `mod+enter` opens.

| key | does |
| --- | --- |
| `ctrl+shift+c` / `ctrl+shift+v` | copy / paste |
| `shift+insert`, middle click | paste the selection |
| `shift+pgup` / `shift+pgdn` | scroll back |
| `ctrl+plus` / `ctrl+minus` / `ctrl+0` | font size |
| `ctrl+click` | open the link under the pointer (OSC 8 links too) |
| `ctrl+shift+f` | search the scrollback (enter older, shift+enter newer) |
| `ctrl+shift+n` | new window in the shell's current folder |
| `ctrl+shift+t`, `ctrl+tab`, `ctrl+pgup/pgdn` | new tab, switch tabs (click a tab; middle click closes it) |
| `ctrl+shift+e`, `ctrl+shift+o` | split the pane: side by side, stacked |
| `ctrl+shift+arrows`, `ctrl+shift+alt+arrows` | focus the pane in a direction, move the divider |
| `ctrl+shift+w` | close the pane (a running program asks first: press again) |

Selecting with the mouse copies to the primary selection; double click selects a word,
triple click a line. `nanterm -d DIR -e COMMAND ARGS...` starts in a folder or runs a command.
NANTERM_FONT and NANTERM_FONT_SIZE override the desktop's font.

Shell integration: fish 4 works as is; for bash/zsh source
`/usr/local/share/nanterm/shell-integration.sh`. Finished commands show ✓ / ✗ code;
`ctrl+shift+z` / `ctrl+shift+x` jump between prompts. `clipboard_read = true` lets programs read
the clipboard (OSC 52). Text stays sharp at fractional scales.

## Scripting

`nande msg` talks to the running session:

```sh
nande msg workspaces          # JSON: num, name, focused, visible, layout, windows
nande msg windows             # JSON: app_id, title, workspace, floating, geometry
nande msg focused             # the focused window
nande msg outputs             # monitors
nande msg workspace 3         # any [[bind]] action: move_to 2, cycle_layout, lock ...
nande msg files ~/Downloads   # the files panel there (a file: selected in its folder)
nande msg view ~/a.png        # the picture viewer
nande msg press Return        # a key for the open files panel
```

### The desktop folder

The desktop folder (`XDG_DESKTOP_DIR`) shows at the left edge of the first screen as an
ASCII tree drawn straight onto the background (`general.desk = "tree"`, `"off"` hides it), or over the whole empty desktop as a
live graph (`"graph"`): the clock panel is the root, the folder's entries hang around it and
open folders around them; nodes push apart, links pull like springs and the whole settles;
links are braille dots with signals running along them. Hover lights a node and its
neighbours, drag moves one, click opens or closes a folder, double click opens. In the tree, click a folder to open or close it, double click opens a file with
its default app or a folder in the files panel, right click shows it in the files panel, drag
carries it into an app, the wheel scrolls. Windows cover it unless `desk_pin = true` (or the
`desk_pin` action) keeps them off. It follows the folder as files come and go.

The clock panel of an empty workspace folds to one line (time and date) when clicked, and
opens again on the next click (`general.desk_clock`, kept in config.toml).

A book of daily readings (an epub with "January 1st" ... headings) at
`~/.local/share/nande/daily.epub` (or `general.daily_book`) gives the day's passage: a card
under the clock (a click opens the calendar) and, for the selected day, a third column in the
calendar (space or the wheel scrolls). `general.daily = false` hides it.

Reminders (`mod+r`) keep their own list in `~/.config/nande/reminders.txt` (`2026-12-24 17:30
title`, `daily 09:00 title`, `weekly mon 09:00 title`) and also take calendar events whose title
ends in a mark such as `!30m` (`!0` at the time, `!1h`, `!1d`). In the panel `n` adds one in
plain words (`15m tea`, `18:00 call`, `tomorrow 9:00 x`, `daily 9:00 x`, `weekly fri 17:00 x`),
`x` deletes. When one is due, a notification stays until dismissed and a sound plays; the
calendar's agenda lists the day's reminders.

The kanban board (`mod+shift+t`) keeps its columns in `~/.config/nande/kanban.md` (a `## name`
per column, a `- ` per card). Arrows or hjkl pick, `H`/`L` move a card to the column beside,
space sends it to the next one, `J`/`K` reorder, `n` adds, enter edits, `x` deletes; the mouse
drags cards between columns.

Sticky notes (`mod+y` makes one) sit on the first screen's desktop, under the windows, kept in
`~/.config/nande/notes.txt`. Click one to write in it (esc stops), drag its top strip to move
it and its ◢ corner to size it; ● changes its colour, × deletes it.

Clocks (`mod+z`) has four tabs (tab or 1-4): world clocks (`~/.config/nande/clocks.txt`; `n`
adds a city such as `london` or `new york`, summer time comes from the system's zoneinfo),
alarms (reminders titled `alarm: ...`, every day or on a weekday: `07:00 wake`, `fri 07:30 gym`;
they ring until a key stops them), a stopwatch with laps and a timer (`25m`, `1h30m`, `10:00`)
that rings when done. Both keep running with the panel closed.

Side drawers sit at the two sides of the first screen and push the windows in, like a notes
app's sidebars: `mod+shift+a` or ◧ at the bar's left end opens the left one (open windows, a
file tree of `general.drawer_root`, default home, and the sticky notes), `mod+shift+d` or ◨ at
the right end the right one (the month with today's events, the day's passage, coming
reminders, the kanban's cards in progress, notifications). A section's heading folds it, the
wheel scrolls it; a click on a row opens what it shows.

### Default apps and file dialogs

In a NaNDE session the built-in tools are the default apps: `nande-files.desktop`
(folders), `nande-view.desktop` (pictures) and `nande-edit.desktop` (text) go into
`~/.config/nande-mimeapps.list`, which xdg-open and GIO read only when
`XDG_CURRENT_DESKTOP=NaNDE`; other desktops keep `mimeapps.list`. Settings → default apps
writes the same file. NaNDE also answers `org.freedesktop.FileManager1` ("show in folder")
and is the xdg-desktop-portal FileChooser backend (`nande.portal`), so open / save dialogs
of Firefox, Chrome, Electron and GTK apps open in the files panel: enter chooses, space marks
several, ctrl+enter takes the folder, ctrl+f switches the file type, esc cancels. After the
first install restart the portal once: `systemctl --user restart xdg-desktop-portal`.

Monitors: `[[output]]` in the config (mode, position, transform, enabled), or
`wlr-randr` / `kanshi` at runtime.

**Portal.** NaNDE answers xdg-desktop-portal itself: open/save dialogs (FileChooser), screen
sharing over PipeWire with NaNDE's own screen/window picker (ScreenCast), screenshots and the
colour picker (Screenshot), allow/deny questions (Access), dark preference and accent colour
(Settings) and app shortcuts that work everywhere, after you allow them (GlobalShortcuts).
xdg-desktop-portal and PipeWire need to be installed; building needs libpipewire headers and clang.

**Accessibility.** Colour-blind filters (protanopia, deuteranopia, tritanopia; correct or
simulate) and colour inversion over the whole screen (mod+ctrl+c, mod+ctrl+i); a magnifier that
follows the pointer, keyboard focus, text cursor and the selected panel row; an on-screen keyboard
that can open by itself for text fields; NaNDE's panels read aloud through speech-dispatcher
(mod+ctrl+r) and published on AT-SPI for Orca; sticky, slow, bounce and mouse keys; and full
keyboard use, with mod+F6 moving the keys to the bar, desktop folder and drawers
([docs/KEYBOARD.md](docs/KEYBOARD.md)). Settings: `[accessibility]` or settings > accessibility.

## Languages

NaNDE speaks English, Turkish, German, Spanish and French. It follows `LANG`, or set
`language = "de"` in the `[general]` section of config.toml, or pick one in the settings panel.
Any other language works by dropping a file into `~/.config/nande/lang/<code>.toml`; see
[docs/TRANSLATING.md](docs/TRANSLATING.md).

## Launcher

Below the apps the launcher also finds settings items, open windows, files by name, unit
conversions (`10 km in mi`, `100 f to c`), file contents with `?text` (ripgrep), and whatever
search plugins print: executables in `~/.config/nande/search.d/` get the query as their
argument and print `label<TAB>detail<TAB>shell command` lines (250 ms each).

`mod+d` finds apps (most used first). It also understands:

- `2*(3+4)`, `sqrt(2)`: a calculator; enter copies the result
- `~/` or `/`: browse files; tab goes into a folder, enter opens with `xdg-open`
- `>htop`: run a shell command

## nanterm drawing

nanterm draws with the GPU (EGL and OpenGL ES 2) when it can and falls back to software drawing
where EGL is missing; `renderer = "software"` in `~/.config/nanterm/config.toml` or
`NANTERM_RENDERER=software` picks software anyway.

## Remote and multi-seat

`nande --headless` runs NaNDE without a monitor; viewers connect over VNC through an ssh tunnel
to a private Unix socket (no network listener), and the session starts locked
(`systemctl --user enable --now nande-vnc.socket`, see docs/REMOTE.md). On a machine with several
logind seats each NaNDE session keeps to its own seat's GPU and input devices; greetd samples for
a second seat are in dist/ (docs/MULTISEAT.md).

## Manual and tests

The user manual is in `docs/manual` (`mdbook serve docs/manual`). The first session shows a short
tour (`nande msg tour` shows it again). `tools/bench.py` measures frame time, key-to-screen
latency, idle CPU and memory in a nested session; `tools/clients.py` opens real GTK, Qt, terminal,
Firefox and X11 programs in one; CI runs both plus a coverage report.

## License

MIT, see [LICENSE](LICENSE). Third-party notices in [THIRD_PARTY.md](THIRD_PARTY.md).
