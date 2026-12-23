# Keyboard-only use of NaNDE

This audit covers every NaNDE surface. For each one it records how it opens
without a mouse, what its keys do, and what was mouse-only before the audit
and how that gap was closed. `mod` is super on a real session and alt when
nested.

Checked in nested sessions with `nande msg key <keysym> [ctrl] [shift] [alt]
[super|mod]`. That command sends a key through the same path as a real
keyboard, so scripts can repeat the checks. The tests in
`nande/src/input.rs` (`keyboard_paths`) check that every panel with a key of
its own opens from that key.

## Moving between regions

| Key | What it does |
|---|---|
| `mod+F6` | gives the keyboard to the bar, then the desktop folder (tree view, when it has items), the left drawer and the right drawer; after the last one the keys go back to the window |
| arrows | move between items (left/right on the bar, up/down elsewhere); the focused item is drawn inverted |
| `enter` / `space` | does what a left click does |
| `shift+enter` | does what a right click does (tray menu, "show in files") |
| `ctrl+enter` | does what a middle click does (a tray icon's secondary action) |
| `right` / `left` | open / close a folder in a tree |
| `page up` / `page down` | scroll a drawer section or the desktop folder |
| `tab` | next region |
| `esc` | keys back to the window |

## Panels

| Surface | Opens with | Keys | Gap found → fix |
|---|---|---|---|
| Bar | `mod+F6` | left/right, enter, shift+enter, ctrl+enter | media and Claude dropdowns, tray icons and the updates item could only be clicked → bar region (mod+F6). Every other bar item already had a key (workspaces `mod+1..9`, `mod+c`, `mod+w`, `mod+i/b/v`, `mod+shift+space`, `mod+shift+m`, `mod+shift+c`, `mod+shift+b`, `mod+shift+p`, `ctrl+Print`, `mod+shift+a/d`) |
| Media dropdown | bar → enter on the player | space/p play, n/b next/previous, ←/→ seek 5 s, ↑/↓ volume, tab player, esc | a click on the progress bar seeks to any point; the keys seek in 5 s steps |
| Tray menu | bar → enter (activate), shift+enter (menu), ctrl+enter (secondary) | ↑/↓, enter/→ pick, ←/backspace back, esc | the icons were click-only → bar region |
| Launcher | `mod+d` | type, ↑/↓, enter, tab into folder, esc | none |
| Settings | `mod+s` | ↑/↓, ←/→ change, tab section, enter edit, esc | none |
| Shortcut editor, startup apps, account, printers | settings → enter | listed in each hint line | none |
| File manager | `mod+e` | full key set (see its hint line): enter, ←, space mark, c/x/v, d, r, n, /, f, i, P, o, a, tabs ctrl+t/w, places tab | dragging files into an app was mouse-only → `c` also puts the files on the clipboard as `text/uri-list`, so apps can paste them |
| Text editor | file manager `e`, `nande msg edit` | full editor keys | a click puts the cursor and shift+click selects; arrows and shift+arrows do the same |
| Picture viewer | file manager enter on a picture | ←/→, zoom keys, marking keys | freehand drawing on a picture needs a pointer (tools, colours, undo and save are keys) |
| Task manager | `ctrl+shift+Esc` | ↑/↓, x end, X kill, c/m/p/n sort, / filter, u, esc | none |
| Displays | `mod+p` | ↑/↓ field, ←/→ change, enter apply, esc | none |
| Overview | `mod+g` | arrows, tab, enter, shift+arrows carry a window, 1-9, esc | none |
| Window switcher | `alt+tab` | tab / shift+tab, release alt | none |
| Dashboard | `mod+a` | 1-5 quick toggles, esc | none |
| Weather | `mod+w` | esc | none (read only) |
| Key help | `mod+F1` | esc | none (read only) |
| Calendar | `mod+c` | arrows day, < > month, t today, n new, x delete, esc | none |
| Reminders | `mod+r` | listed in its hint line | none |
| Kanban | `mod+shift+t` | ←/→ column, ↑/↓ card, H/L or [ ] move card, space next column, J/K reorder, n add, enter edit, x delete, esc | dragging a card → the move keys already existed |
| Clocks | `mod+z` | listed in its hint line | none |
| Wi-Fi / Bluetooth / sound | `mod+i`, `mod+b`, `mod+v` | listed in each hint line | none |
| Notification center | `mod+shift+n` | ↑/↓, enter default action, x delete, c clear, d do not disturb, esc | a notification's other buttons could only be clicked on its toast → `1..9` run the selected notification's buttons, listed under the list |
| Toasts | appear by themselves | `mod+n` dismisses; their buttons are in the notification center (`1..9`) | buttons were click-only → see above |
| Clipboard history | `mod+shift+v` | ↑/↓, enter, x, c, esc | none |
| Power menu | `mod+shift+p` | ↑/↓, enter, the letter keys shown, esc | none |
| Side drawers | `mod+shift+a` / `mod+shift+d` open them; `mod+F6` gives them the keyboard | ↑/↓ rows, enter (window, file, note, calendar, reminders, kanban, notifications), space folds a section heading, →/← open/close folders, shift+enter shows a file in the file manager, page keys scroll | everything was click or wheel only → drawer regions |
| Desktop folder (tree) | `mod+F6` | as the drawers | click only → desktop folder region. The graph view still needs a pointer; the same folder is in the file manager (`mod+e`) |
| Sticky notes | `mod+y` new; a drawer's notes section, enter, to edit one | type; ctrl+arrows move, ctrl+shift+arrows resize, ctrl+space next colour, ctrl+Delete delete, esc | moving, resizing, colour and close were mouse-only → ctrl keys |
| Clock panel on the empty desktop | — | settings → desktop → clock panel folds it; the day's passage is in the calendar (`mod+c`) | none |
| Monocle tabs | `mod+t` | `mod+j` / `mod+k` | none |
| Floating windows | `mod+f` | `mod+arrows` move, `mod+shift+arrows` resize | none |
| Screenshot region | `Print` | arrows move the pointer 10 px, space marks the first corner and then the second, enter takes the region (or the whole screen when nothing is marked), w window, esc | dragging a region was mouse-only → arrows and space |
| Color picker | `mod+shift+x` | arrows move the pointer 1 px (Home/End/PgUp/PgDn 10 px), enter picks, esc | picking was click-only → arrows and enter |
| On-screen keyboard | `mod+ctrl+k`, or by itself for text fields (`accessibility.osk_auto`) | it is a pointer and touch tool by nature; the real keyboard does everything it does | none |
| Polkit password dialog | appears by itself | type, enter, esc | none |
| Lock screen | `mod+Esc` | type the password, enter; ctrl+space / ctrl+←/→ for music | none |

## Accessibility keys

| Key | What it does |
|---|---|
| `mod+ctrl+=` / `-` / `0` | magnifier closer / back out / off; it follows the pointer, and also the keyboard focus, the text cursor and the panel selection (`accessibility.magnifier_follow`) |
| `mod+ctrl+k` | on-screen keyboard |
| `mod+ctrl+c` | next color filter: protanopia, deuteranopia, tritanopia, none |
| `mod+ctrl+i` | invert colors |
| `mod+ctrl+r` | speak NaNDE's panels on / off |
| `mod+F6` | keyboard to the bar, desktop folder, drawers |

## What is left

- Freehand marks on a picture and the desktop folder's graph view need a pointer.
- Keyboard-driven pointer movement for apps ("mouse keys") is a separate roadmap item.
